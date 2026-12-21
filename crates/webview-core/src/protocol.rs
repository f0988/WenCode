//! Extension Host ↔ Webview Manager 的 IPC 协议。
//!
//! * 消息体：JSON-RPC 2.0（请求 / 响应 / 通知）；
//! * 分帧：LSP 风格的 `Content-Length` 头部，天然支持流式读取与多条消息粘包；
//! * 方法名集中定义在 [`Method`]，并区分方向，避免兼容层与宿主实现漂移。
//!
//! 协议层不依赖任何传输方式：宿主进程使用 stdio，测试或嵌入式场景可以换成
//! 命名管道 / Unix Socket。

use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::WebviewError;

/// JSON-RPC 版本字符串。
pub const JSONRPC_VERSION: &str = "2.0";

/// 单帧最大字节数（防止对端用超大 `Content-Length` 造成内存耗尽）。
pub const MAX_FRAME_BYTES: usize = 32 * 1024 * 1024;

/// 标准与扩展错误码。
pub mod codes {
    /// 解析错误。
    pub const PARSE_ERROR: i64 = -32700;
    /// 非法请求。
    pub const INVALID_REQUEST: i64 = -32600;
    /// 方法不存在。
    pub const METHOD_NOT_FOUND: i64 = -32601;
    /// 参数非法。
    pub const INVALID_PARAMS: i64 = -32602;
    /// 内部错误。
    pub const INTERNAL_ERROR: i64 = -32603;
}

/// 请求 ID。
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RequestId {
    /// 数字 ID。
    Number(i64),
    /// 字符串 ID。
    String(String),
}

impl RequestId {
    /// 转换为字符串（日志/映射使用）。
    pub fn to_key(&self) -> String {
        match self {
            RequestId::Number(n) => n.to_string(),
            RequestId::String(s) => s.clone(),
        }
    }
}

impl From<i64> for RequestId {
    fn from(value: i64) -> Self {
        RequestId::Number(value)
    }
}

impl From<String> for RequestId {
    fn from(value: String) -> Self {
        RequestId::String(value)
    }
}

impl fmt::Display for RequestId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RequestId::Number(n) => write!(f, "{n}"),
            RequestId::String(s) => f.write_str(s),
        }
    }
}

/// JSON-RPC 请求。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RpcRequest {
    /// 固定为 `"2.0"`。
    pub jsonrpc: String,
    /// 请求 ID。
    pub id: RequestId,
    /// 方法名。
    pub method: String,
    /// 参数（对象或数组）。
    #[serde(default)]
    pub params: Value,
}

/// JSON-RPC 通知（无 ID，无需响应）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RpcNotification {
    /// 固定为 `"2.0"`。
    pub jsonrpc: String,
    /// 方法名。
    pub method: String,
    /// 参数。
    #[serde(default)]
    pub params: Value,
}

impl RpcNotification {
    /// 构造通知。
    pub fn new(method: Method, params: Value) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_string(),
            method: method.as_str().to_string(),
            params,
        }
    }
}

/// JSON-RPC 响应。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RpcResponse {
    /// 固定为 `"2.0"`。
    pub jsonrpc: String,
    /// 对应请求的 ID。
    pub id: RequestId,
    /// 成功结果。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    /// 失败信息。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcError>,
}

impl RpcResponse {
    /// 成功响应。
    pub fn ok(id: RequestId, result: Value) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id,
            result: Some(result),
            error: None,
        }
    }

    /// 失败响应。
    pub fn err(id: RequestId, error: RpcError) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id,
            result: None,
            error: Some(error),
        }
    }
}

/// JSON-RPC 错误对象。
#[derive(Clone, Debug, Serialize, Deserialize, thiserror::Error)]
#[error("JSON-RPC 错误 {code}: {message}")]
pub struct RpcError {
    /// 错误码。
    pub code: i64,
    /// 错误信息。
    pub message: String,
    /// 附加数据。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl RpcError {
    /// 构造错误。
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    /// 附带数据。
    pub fn with_data(mut self, data: Value) -> Self {
        self.data = Some(data);
        self
    }

    /// 从核心错误转换。
    pub fn from_webview(err: &WebviewError) -> Self {
        let mut data = serde_json::Map::new();
        data.insert("kind".into(), Value::String(err.kind().to_string()));
        Self {
            code: err.code(),
            message: err.to_string(),
            data: Some(Value::Object(data)),
        }
    }
}

/// 反序列化得到的任意 JSON-RPC 消息。
#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub enum RpcMessage {
    /// 请求。
    Request(RpcRequest),
    /// 通知。
    Notification(RpcNotification),
    /// 响应。
    Response(RpcResponse),
}

impl RpcMessage {
    /// 解析一帧 JSON 文本。
    pub fn parse(raw: &str) -> Result<Self, RpcError> {
        serde_json::from_str::<RpcMessage>(raw)
            .map_err(|e| RpcError::new(codes::PARSE_ERROR, format!("无法解析 JSON-RPC 消息：{e}")))
    }

    /// 序列化为 JSON 文本。
    pub fn to_json(&self) -> Result<String, RpcError> {
        let value = match self {
            RpcMessage::Request(m) => serde_json::to_value(m),
            RpcMessage::Notification(m) => serde_json::to_value(m),
            RpcMessage::Response(m) => serde_json::to_value(m),
        }
        .map_err(|e| RpcError::new(codes::INTERNAL_ERROR, format!("序列化失败：{e}")))?;
        serde_json::to_string(&value)
            .map_err(|e| RpcError::new(codes::INTERNAL_ERROR, format!("序列化失败：{e}")))
    }
}

/// 消息方向。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// 扩展宿主 → Webview 管理器（请求）。
    HostToCore,
    /// Webview 管理器 → 扩展宿主（通知）。
    CoreToHost,
}

/// 协议方法。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Method {
    /// 创建 Webview。
    Create,
    /// 设置 HTML。
    SetHtml,
    /// 发送消息。
    PostMessage,
    /// 显示。
    Show,
    /// 隐藏。
    Hide,
    /// 设置矩形。
    SetBounds,
    /// 更新选项。
    SetOptions,
    /// 导航。
    Navigate,
    /// 获取焦点。
    Focus,
    /// 重新加载。
    Reload,
    /// 执行脚本。
    Evaluate,
    /// 销毁。
    Dispose,
    /// 列出实例。
    List,
    /// 查询单个实例。
    Info,
    /// 更新面板元数据（标题、图标、激活状态）。
    UpdatePanel,
    /// 揭示面板。
    Reveal,
    /// 设置 WebviewView 可见性。
    ViewVisibility,
    /// 扩展退出，销毁其全部实例。
    DisposeExtension,
    /// 查询宿主能力。
    Capabilities,
    /// 关闭宿主进程。
    Shutdown,
    /// 页面消息通知。
    OnMessage,
    /// 加载状态通知。
    OnLoadState,
    /// 销毁通知。
    OnDidDispose,
    /// 视图状态变化通知。
    OnDidChangeViewState,
    /// 文档标题变化通知。
    OnDocumentTitle,
    /// 导航被拦截通知。
    OnNavigationBlocked,
    /// 请求打开外部链接。
    OnOpenExternal,
    /// 渲染进程异常通知。
    OnProcessFailed,
    /// 日志通知。
    OnLog,
}

impl Method {
    /// 协议中的方法名。
    pub fn as_str(self) -> &'static str {
        match self {
            Method::Create => "webview/create",
            Method::SetHtml => "webview/setHtml",
            Method::PostMessage => "webview/postMessage",
            Method::Show => "webview/show",
            Method::Hide => "webview/hide",
            Method::SetBounds => "webview/setBounds",
            Method::SetOptions => "webview/setOptions",
            Method::Navigate => "webview/navigate",
            Method::Focus => "webview/focus",
            Method::Reload => "webview/reload",
            Method::Evaluate => "webview/evaluate",
            Method::Dispose => "webview/dispose",
            Method::List => "webview/list",
            Method::Info => "webview/info",
            Method::UpdatePanel => "panel/update",
            Method::Reveal => "panel/reveal",
            Method::ViewVisibility => "view/setVisibility",
            Method::DisposeExtension => "extension/dispose",
            Method::Capabilities => "host/capabilities",
            Method::Shutdown => "host/shutdown",
            Method::OnMessage => "webview/message",
            Method::OnLoadState => "webview/loadState",
            Method::OnDidDispose => "webview/didDispose",
            Method::OnDidChangeViewState => "webview/didChangeViewState",
            Method::OnDocumentTitle => "webview/documentTitle",
            Method::OnNavigationBlocked => "webview/navigationBlocked",
            Method::OnOpenExternal => "webview/openExternal",
            Method::OnProcessFailed => "webview/processFailed",
            Method::OnLog => "host/log",
        }
    }

    /// 解析方法名。
    pub fn parse(raw: &str) -> Option<Self> {
        Some(match raw {
            "webview/create" => Method::Create,
            "webview/setHtml" => Method::SetHtml,
            "webview/postMessage" => Method::PostMessage,
            "webview/show" => Method::Show,
            "webview/hide" => Method::Hide,
            "webview/setBounds" => Method::SetBounds,
            "webview/setOptions" => Method::SetOptions,
            "webview/navigate" => Method::Navigate,
            "webview/focus" => Method::Focus,
            "webview/reload" => Method::Reload,
            "webview/evaluate" => Method::Evaluate,
            "webview/dispose" => Method::Dispose,
            "webview/list" => Method::List,
            "webview/info" => Method::Info,
            "panel/update" => Method::UpdatePanel,
            "panel/reveal" => Method::Reveal,
            "view/setVisibility" => Method::ViewVisibility,
            "extension/dispose" => Method::DisposeExtension,
            "host/capabilities" => Method::Capabilities,
            "host/shutdown" => Method::Shutdown,
            "webview/message" => Method::OnMessage,
            "webview/loadState" => Method::OnLoadState,
            "webview/didDispose" => Method::OnDidDispose,
            "webview/didChangeViewState" => Method::OnDidChangeViewState,
            "webview/documentTitle" => Method::OnDocumentTitle,
            "webview/navigationBlocked" => Method::OnNavigationBlocked,
            "webview/openExternal" => Method::OnOpenExternal,
            "webview/processFailed" => Method::OnProcessFailed,
            "host/log" => Method::OnLog,
            _ => return None,
        })
    }

    /// 方向。
    pub fn direction(self) -> Direction {
        match self {
            Method::OnMessage
            | Method::OnLoadState
            | Method::OnDidDispose
            | Method::OnDidChangeViewState
            | Method::OnDocumentTitle
            | Method::OnNavigationBlocked
            | Method::OnOpenExternal
            | Method::OnProcessFailed
            | Method::OnLog => Direction::CoreToHost,
            _ => Direction::HostToCore,
        }
    }
}

impl fmt::Display for Method {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 协议层错误（帧格式错误）。
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FrameError {
    /// 头部缺少 `Content-Length`。
    #[error("帧头缺少 Content-Length")]
    MissingContentLength,
    /// `Content-Length` 不是合法数字。
    #[error("Content-Length 非法：{0}")]
    InvalidContentLength(String),
    /// 帧超过大小上限。
    #[error("帧长度 {size} 超过上限 {limit}")]
    TooLarge {
        /// 声明的长度。
        size: usize,
        /// 上限。
        limit: usize,
    },
    /// 头部不是合法 UTF-8。
    #[error("帧头不是合法 UTF-8")]
    InvalidHeaderEncoding,
    /// 帧体不是合法 UTF-8。
    #[error("帧体不是合法 UTF-8")]
    InvalidBodyEncoding,
    /// 流结束时仍有未完成的帧。
    #[error("流结束时仍有 {0} 字节未完成的帧")]
    TrailingBytes(usize),
}

/// 把 JSON 文本编码为一帧。
pub fn encode_frame(payload: &str) -> Vec<u8> {
    let header = format!("Content-Length: {}\r\n\r\n", payload.len());
    let mut out = Vec::with_capacity(header.len() + payload.len());
    out.extend_from_slice(header.as_bytes());
    out.extend_from_slice(payload.as_bytes());
    out
}

/// 增量帧解码器。
pub struct FrameDecoder {
    buffer: Vec<u8>,
    max_frame: usize,
}

impl FrameDecoder {
    /// 创建解码器。
    pub fn new(max_frame: usize) -> Self {
        Self {
            buffer: Vec::with_capacity(8 * 1024),
            max_frame,
        }
    }

    /// 当前缓冲区字节数。
    pub fn buffered(&self) -> usize {
        self.buffer.len()
    }

    /// 喂入新数据，返回已完整解码的帧（可能为空）。
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<String>, FrameError> {
        self.buffer.extend_from_slice(chunk);
        let mut frames = Vec::new();
        loop {
            let Some(header_end) = find_header_end(&self.buffer) else {
                // 头部尚未收全：防止对端无限发送头部。
                if self.buffer.len() > 16 * 1024 {
                    return Err(FrameError::TooLarge {
                        size: self.buffer.len(),
                        limit: 16 * 1024,
                    });
                }
                break;
            };
            let header_bytes = &self.buffer[..header_end];
            let header = std::str::from_utf8(header_bytes)
                .map_err(|_| FrameError::InvalidHeaderEncoding)?;
            let content_length = parse_content_length(header)?;
            if content_length > self.max_frame {
                return Err(FrameError::TooLarge {
                    size: content_length,
                    limit: self.max_frame,
                });
            }
            let body_start = header_end + 4;
            let frame_end = body_start + content_length;
            if self.buffer.len() < frame_end {
                break;
            }
            let body = &self.buffer[body_start..frame_end];
            let text = std::str::from_utf8(body)
                .map_err(|_| FrameError::InvalidBodyEncoding)?
                .to_string();
            frames.push(text);
            self.buffer.drain(..frame_end);
        }
        Ok(frames)
    }

    /// 流结束检查。
    pub fn finish(&mut self) -> Result<(), FrameError> {
        if self.buffer.is_empty() {
            Ok(())
        } else {
            Err(FrameError::TrailingBytes(self.buffer.len()))
        }
    }
}

fn find_header_end(buffer: &[u8]) -> Option<usize> {
    buffer.windows(4).position(|w| w == b"\r\n\r\n")
}

fn parse_content_length(header: &str) -> Result<usize, FrameError> {
    let mut found: Option<usize> = None;
    for line in header.split("\r\n") {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        if name.trim().eq_ignore_ascii_case("content-length") {
            let value = value.trim();
            let len = value
                .parse::<usize>()
                .map_err(|_| FrameError::InvalidContentLength(value.to_string()))?;
            found = Some(len);
        }
    }
    found.ok_or(FrameError::MissingContentLength)
}

impl From<FrameError> for WebviewError {
    fn from(value: FrameError) -> Self {
        WebviewError::Protocol(value.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn 帧编解码_分片与粘包() {
        let a = r#"{"jsonrpc":"2.0","id":1,"method":"webview/create","params":{}}"#;
        let b = r#"{"jsonrpc":"2.0","method":"webview/message","params":{"x":1}}"#;
        let mut wire = encode_frame(a);
        wire.extend_from_slice(&encode_frame(b));

        let mut decoder = FrameDecoder::new(MAX_FRAME_BYTES);
        // 逐字节喂入，模拟最坏分片
        let mut frames = Vec::new();
        for byte in &wire {
            frames.extend(decoder.push(std::slice::from_ref(byte)).unwrap());
        }
        assert_eq!(frames, vec![a.to_string(), b.to_string()]);
        decoder.finish().unwrap();
    }

    #[test]
    fn 非法帧头被拒绝() {
        let mut decoder = FrameDecoder::new(MAX_FRAME_BYTES);
        assert_eq!(
            decoder.push(b"X-Foo: 1\r\n\r\n{}").unwrap_err(),
            FrameError::MissingContentLength
        );
        let mut decoder = FrameDecoder::new(MAX_FRAME_BYTES);
        assert!(matches!(
            decoder.push(b"Content-Length: abc\r\n\r\n").unwrap_err(),
            FrameError::InvalidContentLength(_)
        ));
    }

    #[test]
    fn 超大帧被拒绝() {
        let mut decoder = FrameDecoder::new(16);
        let err = decoder
            .push(b"Content-Length: 1000000\r\n\r\n")
            .unwrap_err();
        assert!(matches!(err, FrameError::TooLarge { .. }));
    }

    #[test]
    fn 请求与通知的区分() {
        let req = RpcMessage::parse(
            r#"{"jsonrpc":"2.0","id":"a1","method":"webview/postMessage","params":{"x":1}}"#,
        )
        .unwrap();
        match req {
            RpcMessage::Request(r) => {
                assert_eq!(r.id, RequestId::String("a1".into()));
                assert_eq!(Method::parse(&r.method), Some(Method::PostMessage));
            }
            other => panic!("应为请求：{other:?}"),
        }

        let notif =
            RpcMessage::parse(r#"{"jsonrpc":"2.0","method":"webview/message","params":{}}"#)
                .unwrap();
        assert!(matches!(notif, RpcMessage::Notification(_)));

        let resp = RpcMessage::parse(r#"{"jsonrpc":"2.0","id":1,"result":{"ok":true}}"#).unwrap();
        assert!(matches!(resp, RpcMessage::Response(_)));
    }

    #[test]
    fn 错误转换保留错误码() {
        let err = RpcError::from_webview(&WebviewError::Denied("no".into()));
        assert_eq!(err.code, 4104);
        assert_eq!(err.data.unwrap()["kind"], "denied");
    }

    #[test]
    fn 方法名往返() {
        for method in [
            Method::Create,
            Method::PostMessage,
            Method::OnMessage,
            Method::OnDidChangeViewState,
            Method::Shutdown,
        ] {
            assert_eq!(Method::parse(method.as_str()), Some(method));
        }
        assert_eq!(Method::parse("nope"), None);
        assert_eq!(Method::OnMessage.direction(), Direction::CoreToHost);
        assert_eq!(Method::Create.direction(), Direction::HostToCore);
    }

    #[test]
    fn 响应序列化省略空字段() {
        let resp = RpcResponse::ok(RequestId::Number(7), json!({"id":"wv-1"}));
        let text = serde_json::to_string(&resp).unwrap();
        assert!(text.contains("\"result\""));
        assert!(!text.contains("\"error\""));
    }
}
