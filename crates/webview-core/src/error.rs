//! 统一错误类型。
//!
//! 后端、管理器、协议层共用同一套错误，避免每层各自定义一遍再互相转换。
//! [`WebviewError::code`] 返回 JSON-RPC 错误码，可直接透传给扩展宿主。

use std::time::Duration;

/// Webview 子系统统一错误。
#[derive(Debug, thiserror::Error)]
pub enum WebviewError {
    /// 当前平台没有可用的浏览器运行时（例如未安装 WebView2 Evergreen Runtime）。
    #[error("Webview 后端不可用：{0}")]
    BackendUnavailable(String),

    /// 指定的 Webview 不存在。
    #[error("找不到 Webview：{0}")]
    NotFound(String),

    /// Webview 已销毁，后续操作不再生效。
    #[error("Webview 已销毁：{0}")]
    Disposed(String),

    /// 超出配额限制（实例数、消息体积、HTML 体积等）。
    #[error("超出配额限制：{0}")]
    QuotaExceeded(String),

    /// 被安全策略拒绝。
    #[error("安全策略拒绝：{0}")]
    Denied(String),

    /// 参数非法。
    #[error("参数非法：{0}")]
    InvalidArgument(String),

    /// 平台层错误（COM HRESULT、GTK 警告、Objective-C 异常等）。
    #[error("平台错误：{0}")]
    Platform(String),

    /// 平台线程或命令通道已关闭。
    #[error("平台线程已退出，命令无法送达")]
    ChannelClosed,

    /// 操作超时。
    #[error("操作超时（{} ms）", .0.as_millis())]
    Timeout(Duration),

    /// IPC 协议错误（帧格式、方法名、参数结构）。
    #[error("协议错误：{0}")]
    Protocol(String),

    /// 不支持的操作用于该后端。
    #[error("后端不支持该操作：{0}")]
    Unsupported(String),

    /// IO 错误。
    #[error("IO 错误：{0}")]
    Io(#[from] std::io::Error),

    /// JSON 序列化错误。
    #[error("JSON 错误：{0}")]
    Json(#[from] serde_json::Error),
}

/// 便捷结果别名。
pub type Result<T> = std::result::Result<T, WebviewError>;

impl WebviewError {
    /// 映射为 JSON-RPC 错误码。
    ///
    /// 标准码使用 `-32xxx`，应用级错误使用 `4xxx`，便于扩展宿主区分
    /// “协议写错了”和“运行时确实不可用”。
    pub fn code(&self) -> i64 {
        match self {
            WebviewError::InvalidArgument(_) => -32602,
            WebviewError::Protocol(_) => -32600,
            WebviewError::Json(_) => -32700,
            WebviewError::BackendUnavailable(_) => 4100,
            WebviewError::NotFound(_) => 4101,
            WebviewError::Disposed(_) => 4102,
            WebviewError::QuotaExceeded(_) => 4103,
            WebviewError::Denied(_) => 4104,
            WebviewError::ChannelClosed => 4105,
            WebviewError::Timeout(_) => 4106,
            WebviewError::Unsupported(_) => 4107,
            WebviewError::Platform(_) | WebviewError::Io(_) => -32603,
        }
    }

    /// 稳定的机器可读错误标识，用于前端提示与日志聚合。
    pub fn kind(&self) -> &'static str {
        match self {
            WebviewError::BackendUnavailable(_) => "backend_unavailable",
            WebviewError::NotFound(_) => "not_found",
            WebviewError::Disposed(_) => "disposed",
            WebviewError::QuotaExceeded(_) => "quota_exceeded",
            WebviewError::Denied(_) => "denied",
            WebviewError::InvalidArgument(_) => "invalid_argument",
            WebviewError::Platform(_) => "platform",
            WebviewError::ChannelClosed => "channel_closed",
            WebviewError::Timeout(_) => "timeout",
            WebviewError::Protocol(_) => "protocol",
            WebviewError::Unsupported(_) => "unsupported",
            WebviewError::Io(_) => "io",
            WebviewError::Json(_) => "json",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 错误码映射稳定() {
        assert_eq!(WebviewError::NotFound("x".into()).code(), 4101);
        assert_eq!(WebviewError::Denied("x".into()).code(), 4104);
        assert_eq!(WebviewError::InvalidArgument("x".into()).code(), -32602);
        assert_eq!(WebviewError::ChannelClosed.kind(), "channel_closed");
    }
}
