//! 扩展宿主桥接：IDE 主程序 ⇄ `webview-host` 的 JSON-RPC 2.0 传真（Content-Length 分帧）。
//!
//! 该模块是 IDE 与 Webview / 扩展宿主子系统之间缺失的那一段**纯逻辑**：
//! * 发叠请求帧（构造函数只产文本，不做好坏输出，方便单测）；
//! * 增量解帧并归类为 [`HostIn`]；
//! * [`HostLink`] 维护请求 ID、待回响应与宿主能力缓存。
//!
//! 传输层（标准输入输出管道 / 命名管道）由 GUI 层 `wencode-ide` 提供，
//! 因此本模块保持平台无关、零 I/O、`#![forbid(unsafe_code)]`。

use webview_core::protocol::{
    encode_frame, FrameDecoder, Method, RpcMessage, RpcResponse, MAX_FRAME_BYTES,
};
use std::collections::HashMap;

/// 宿主报告的一个能力条目的最大字符数（防对端用超大文本刷屏）。
const MAX_CAPABILITY_STRING: usize = 300;

/// 从宿主收到的一条消息。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostIn {
    /// 对某个请求的响应（`id` 为请求序号）。
    Response {
        /// 请求序号。
        id: i64,
        /// 成功结果（串行 JSON 文本）；失败时为 `None`。
        result: Option<String>,
        /// 失败信息；成功时为 `None`。
        error: Option<String>,
    },
    /// 宿主主动通知（页面消息、加载状态、日志等）。
    Notification {
        /// 方法名（如 `webview/message`）。
        method: String,
        /// 参数 JSON 文本。
        params: String,
    },
    /// 无法归类的消息（对应不上请求 ID 的响应等）。
    Unknown,
}

/// 拼接 `host/capabilities` 请求的 JSON 文本。
pub fn capabilites_json(id: i64) -> String {
    format!(r#"{{"jsonrpc":"2.0","id":{id},"method":"{}","params":{{}}}}"#, Method::Capabilities.as_str())
}

/// 拼接任意请求的 JSON 文本；`params_json` 为空时用空对象。
pub fn request_json(id: i64, method: &str, params_json: &str) -> String {
    let params = if params_json.is_empty() {
        "{}"
    } else {
        params_json
    };
    format!(r#"{{"jsonrpc":"2.0","id":{id},"method":"{method}","params":{params}}}"#)
}

/// IDE 侧的宿主连接状态机。
pub struct HostLink {
    decoder: FrameDecoder,
    next_id: i64,
    /// 每当宿主能力回传后被更新为一条摘要串（供状态栏 / 侧边栏展示）。
    capabilites_summary: Option<String>,
    /// 尚未得到响应的请求数。
    pending: usize,
    /// 宿主已就绪（收到任意响应）与否。
    connected: bool,
    /// 已发出、尚未收到响应的请求方法。响应本身不再携带 method，
    /// 必须按 id 关联才能知道一条成功结果属于哪个请求。
    pending_methods: HashMap<i64, String>,
}

impl HostLink {
    /// 创建连接状态机。
    pub fn new() -> Self {
        Self {
            decoder: FrameDecoder::new(MAX_FRAME_BYTES),
            next_id: 1,
            capabilites_summary: None,
            pending: 0,
            connected: false,
            pending_methods: HashMap::new(),
        }
    }

    /// 宿主能力摘要（收到 `host/capabilities` 响应之后才非空）。
    pub fn capabilites(&self) -> Option<&str> {
        self.capabilites_summary.as_ref().map(|s| s.as_str())
    }

    /// 连接是否已就绪。
    pub fn is_connected(&self) -> bool {
        self.connected
    }

    /// 尚未得到响应的请求数。
    pub fn pending(&self) -> usize {
        self.pending
    }

    /// 接下来的请求序号。
    pub fn next_id(&self) -> i64 {
        self.next_id
    }

    /// 构造一帧请求（已含 Content-Length 头）。
    pub fn frame_request(&mut self, method: &str, params_json: &str) -> Vec<u8> {
        let id = self.next_id;
        self.next_id += 1;
        self.pending += 1;
        self.pending_methods.insert(id, method.to_string());
        encode_frame(&request_json(id, method, params_json))
    }

    /// 构造 `host/capabilities` 请求帧。
    pub fn frame_capabilites(&mut self) -> Vec<u8> {
        self.frame_request(Method::Capabilities.as_str(), "{}")
    }

    /// 构造 `host/shutdown` 请求帧。
    pub fn frame_shutdown(&mut self) -> Vec<u8> {
        self.frame_request(Method::Shutdown.as_str(), "{}")
    }

    /// 喂入从宿主读到的字节，返回已归类的消息。
    pub fn feed(&mut self, chunk: &[u8]) -> Result<Vec<HostIn>, String> {
        let frames = self
            .decoder
            .push(chunk)
            .map_err(|e| format!("宿主帧错误：{e}"))?;
        let mut out = Vec::new();
        for raw in frames {
            out.push(self.classify(&raw));
        }
        Ok(out)
    }

    fn classify(&mut self, raw: &str) -> HostIn {
        let message = match RpcMessage::parse(raw) {
            Ok(m) => m,
            Err(_) => return HostIn::Unknown,
        };
        match message {
            RpcMessage::Response(response) => self.on_response(response),
            RpcMessage::Notification(notif) => HostIn::Notification {
                method: notif.method,
                params: value_to_text(&notif.params),
            },
            RpcMessage::Request(_) => HostIn::Unknown,
        }
    }

    fn on_response(&mut self, response: RpcResponse) -> HostIn {
        self.connected = true;
        self.pending = self.pending.saturating_sub(1);
        let id = match &response.id {
            webview_core::protocol::RequestId::Number(n) => *n,
            webview_core::protocol::RequestId::String(_) => -1,
        };
        let error = response.error.map(|e| {
            format!("{}: {}", e.code, e.message)
        });
        let result = response.result.and_then(|v| {
            let text = serde_json::to_string(&v).ok()?;
            Some(text)
        });
        // 只有 host/capabilities 的响应才是能力摘要；扩展列表、激活结果
        // 和命令返回值不能覆盖这个缓存。
        if let Some(text) = &result {
            if self.pending_methods.get(&id).map(String::as_str)
                == Some(Method::Capabilities.as_str())
            {
                self.capabilites_summary = Some(summrize_capabilites(text));
            }
        }
        HostIn::Response { id, result, error }
    }

    /// 取走某个响应 id 当时对应的请求方法。返回 `None` 表示该 id 不是
    /// 本连接发出的请求（例如对端发来的陌生响应）。
    pub fn take_response_method(&mut self, id: i64) -> Option<String> {
        self.pending_methods.remove(&id)
    }

    /// 宿主进程退出 / 重启时丢弃上一会话的传输状态。
    pub fn reset(&mut self) {
        self.decoder = FrameDecoder::new(MAX_FRAME_BYTES);
        self.capabilites_summary = None;
        self.pending = 0;
        self.connected = false;
        self.pending_methods.clear();
    }
}

/// 把 `host/capabilities` 的 JSON 文本压成一行摘要（仅抽取常见的 `key: value` 串）。
fn summrize_capabilites(text: &str) -> String {
    let text = text.trim();
    if text.chars().count() <= MAX_CAPABILITY_STRING {
        text.to_string()
    } else {
        let short: String = text.chars().take(MAX_CAPABILITY_STRING).collect();
        format!("{short}…")
    }
}

/// 把 `Value` 序列化为文本。
fn value_to_text(value: &serde_json::Value) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 请求帧与能力响应闭循() {
        let mut link = HostLink::new();
        assert!(!link.is_connected());
        assert_eq!(link.next_id(), 1);
        let frame = link.frame_capabilites();
        // 帧头与 JSON 正文都在
        let text = String::from_utf8_lossy(&frame);
        assert!(text.starts_with("Content-Length: "));
        assert!(text.contains(r#""method":"host/capabilities""#));
        assert_eq!(link.pending(), 1);
        assert_eq!(link.next_id(), 2);

        let response = r#"{"jsonrpc":"2.0","id":1,"result":{"backends":["windows"],"version":"0.1"}}"#;
        let inbox = link.feed(&encode_frame(response)).unwrap();
        assert_eq!(inbox.len(), 1);
        match &inbox[0] {
            HostIn::Response { id, result, error } => {
                assert_eq!(*id, 1);
                assert!(error.is_none());
                assert!(result.is_some());
            }
            _ => assert!(false),
        }
        assert!(link.is_connected());
        assert_eq!(link.pending(), 0);
        assert!(link.capabilites().is_some());
    }

    #[test]
    fn 粘包与分块读取() {
        let mut link = HostLink::new();
        let first = r#"{"jsonrpc":"2.0","id":1,"result":{"ok":true}}"#;
        let second = r#"{"jsonrpc":"2.0","method":"webview/message","params":{"data":1}}"#;
        let mut all = encode_frame(first);
        all.extend_from_slice(&encode_frame(second));
        // 分两半喂入
        let half = all.len() / 2;
        let inbox1 = link.feed(&all[..half]).unwrap();
        let inbox2 = link.feed(&all[half..]).unwrap();
        assert_eq!(inbox1.len() + inbox2.len(), 2);
    }

    #[test]
    fn 非法帧返回错误而不恐慌() {
        let mut link = HostLink::new();
        assert!(link.feed(b"garbage").is_ok()); // 头部未全：等后续字节

        // 新连接中的非法帧：帧长度不足，仍然等待后续字节，不恐慌
        let mut link = HostLink::new();
        let bad = format!("Content-Length: 99\r\n\r\n{}", "not json");
        assert!(link.feed(bad.as_bytes()).is_ok());
    }

    #[test]
    fn 响应按请求序号关联方法且只缓存能力结果() {
        let mut link = HostLink::new();
        let _ = link.frame_capabilites();
        let _ = link.frame_request("extensions/list", "{}");
        assert_eq!(link.pending(), 2);
        let list = r#"{"jsonrpc":"2.0","id":2,"result":{"extensions":[]}}"#;
        let inbox = link.feed(&encode_frame(list)).unwrap();
        assert_eq!(inbox.len(), 1);
        assert_eq!(link.take_response_method(2).as_deref(), Some("extensions/list"));
        // 扩展列表不是能力摘要：未知方法的结果不能污染缓存。
        assert!(link.capabilites().is_none());
        let caps = r#"{"jsonrpc":"2.0","id":1,"result":{"version":1}}"#;
        let _ = link.feed(&encode_frame(caps)).unwrap();
        assert_eq!(link.take_response_method(1).as_deref(), Some("host/capabilities"));
        assert!(link.capabilites().is_some());
        assert_eq!(link.pending(), 0);
    }

    #[test]
    fn 重置会话保留递增序号但清空请求关联() {
        let mut link = HostLink::new();
        let _ = link.frame_capabilites();
        let next = link.next_id();
        link.reset();
        assert!(!link.is_connected());
        assert!(link.capabilites().is_none());
        assert_eq!(link.pending(), 0);
        assert_eq!(link.next_id(), next);
        assert!(link.take_response_method(1).is_none());
    }
}
