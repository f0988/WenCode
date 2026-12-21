//! # webview-vscode
//!
//! WenCode 的 VS Code Webview API 兼容层（P0 / P1）。
//!
//! ```text
//! 扩展（VS Code API 风格）
//!        │  WebviewPanel / WebviewView / WebviewViewProvider
//!        ▼
//! webview-vscode（本 crate）
//!        │  WebviewManager（core）
//!        ▼
//! webview-host / 平台后端
//! ```
//!
//! ## P0（基础面板 API）
//!
//! * `window.createWebviewPanel()` → [`window::Window::create_webview_panel`] /
//!   [`view::WebviewViewRegistry::create_panel`] / [`panel::WebviewPanel::create`]；
//! * `WebviewPanel` → [`panel::WebviewPanel`]；
//! * `webview.html` → [`panel::WebviewPanel::set_html`]；
//! * `postMessage()` → [`panel::WebviewPanel::post_message`]；
//! * `onDidReceiveMessage` → [`panel::WebviewPanel::on_did_receive_message`]；
//! * `asWebviewUri()` → [`panel::WebviewPanel::as_webview_uri`]；
//! * `webview.options` → [`panel::WebviewPanel::options`]；
//! * `localResourceRoots` → `WebviewOptions::local_resource_roots`。
//!
//! ## P1（高级）
//!
//! * `retainContextWhenHidden` → [`panel::WebviewPanel::retain_context_when_hidden`]；
//! * `WebviewPanelSerializer` → [`serializer::WebviewPanelSerializer`] 与
//!   [`window::Window::register_webview_panel_serializer`]；
//! * `WebviewView` / `WebviewViewProvider` → [`view::WebviewView`] /
//!   [`view::WebviewViewProvider`] / [`window::Window::register_webview_view_provider`]；
//! * `onDidChangeViewState` / `onDidDispose` →
//!   [`panel::WebviewPanel::on_did_change_view_state`] /
//!   [`panel::WebviewPanel::on_did_dispose`]。
//!
//! ## 安全边界
//!
//! 该层不直接接触平台 API：所有操作都经过 `WebviewManager`，因此自动继承
//! 归属校验（扩展 ID）、配额、CSP、`localResourceRoots` 白名单与导航策略。

#![warn(rust_2018_idioms)]

pub mod bridge;
pub mod panel;
pub mod serializer;
pub mod view;
pub mod window;

pub use bridge::{vscode_script_injector, vscode_scripts, ACQUIRE_VSCODE_SCRIPT};
pub use panel::{
    DisposeCallback, MessageCallback, StateChangeCallback, WebviewPanel,
};
pub use serializer::{SerializedPanel, WebviewPanelSerializer};
pub use serializer::PanelReviver;
pub use view::{
    attach_view, WebviewView, WebviewViewProvider, WebviewViewRegistry,
};
pub use window::Window;

/// 常用类型的集中导入。
pub mod prelude {
    pub use crate::panel::WebviewPanel;
    pub use crate::serializer::{PanelReviver, SerializedPanel, WebviewPanelSerializer};
    pub use crate::view::{WebviewView, WebviewViewProvider, WebviewViewRegistry};
    pub use crate::window::Window;
    pub use crate::bridge::vscode_script_injector;
}
