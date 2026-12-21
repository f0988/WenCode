//! # webview-core
//!
//! WenCode Webview 子系统的核心层。该 crate **不包含任何平台专属代码**，
//! 只定义后端契约、管理器、安全策略、资源映射与 IPC 协议。
//!
//! ```text
//! Extension Host (Node.js)
//!        │  VS Code Webview API
//!        ▼
//! webview-vscode   ── 兼容层：WebviewPanel / WebviewView / Serializer / asWebviewUri
//!        │  JSON-RPC 2.0（webview-protocol）
//!        ▼
//! webview-host     ── 宿主进程：stdio 传输、后端选择、事件泵
//!        │
//!        ▼
//! webview-core     ── WebviewBackend / Webview trait、WebviewManager、安全与资源策略
//!        │
//!        ▼
//! webview-windows / webview-linux / webview-macos / webview-cef
//!        │
//!        ▼
//! WebView2 / WebKitGTK / WKWebView / CEF
//! ```
//!
//! ## 线程模型
//!
//! 每个平台后端都拥有自己的原生事件循环线程（Win32 消息泵 / GTK 主循环 /
//! macOS 主线程）。核心层与平台层之间通过 [`dispatch::PlatformLink`] 传递命令，
//! 平台线程完成操作后通过 `tokio::sync::oneshot` 回传结果，因此：
//!
//! * 核心层可以自由地在任意 tokio 线程上并发调用；
//! * 平台专属的线程亲和性（COM STA、GTK 主线程、AppKit 主线程）被封装在各自 crate 内部；
//! * 阻塞式原生调用不会阻塞 IDE 的 UI 线程。
//!
//! ## 安全模型
//!
//! Webview 内容被视为**不可信**。所有页面都运行在独立的虚拟源
//! `wencode-webview://<webview-id>` 下，只能通过 [`resource::ResourceMapper`]
//! 访问 `localResourceRoots` 白名单内的文件；通信、导航、权限均经过
//! [`security`] 模块校验。

#![forbid(unsafe_code)]
#![warn(rust_2018_idioms)]

pub mod backend;
pub mod config;
pub mod dispatch;
pub mod error;
pub mod manager;
pub mod message;
pub mod mock;
pub mod protocol;
pub mod resource;
pub mod security;
pub mod types;

pub use backend::{
    Availability, BackendCapabilities, BackendDescriptor, BackendPreference, BackendRegistry,
    EventSink, NewWebview, Webview, WebviewBackend, WebviewEvent,
};
pub use config::{Limits, RuntimePolicy, SecurityProfile, WebviewConfig};
pub use dispatch::{Command, PlatformLink, PlatformPort, Reply};
pub use error::{Result, WebviewError};
pub use manager::{CreateWebview, ManagerStats, WebviewInfo, WebviewManager, WebviewRecord};
pub use message::{MessageGuard, PageMessage, WebviewMessage};
pub use resource::{ResourceBody, ResourceMapper, ResourceResponse};
pub use security::{Csp, NavigationDecision, NavigationPolicy, PermissionPolicy, SecurityPolicy};
pub use types::{
    BackendKind, Bounds, ExtensionId, HtmlPayload, ParentWindow, PortMapping, Rgba, WebviewId,
    WebviewOptions,
};

/// 常用类型的集中导入。
pub mod prelude {
    pub use crate::backend::{
        Availability, BackendDescriptor, EventSink, NewWebview, Webview, WebviewBackend,
        WebviewEvent,
    };
    pub use crate::config::WebviewConfig;
    pub use crate::error::{Result, WebviewError};
    pub use crate::manager::WebviewManager;
    pub use crate::message::WebviewMessage;
    pub use crate::types::{
        BackendKind, Bounds, ExtensionId, HtmlPayload, ParentWindow, Rgba, WebviewId,
        WebviewOptions,
    };
}
