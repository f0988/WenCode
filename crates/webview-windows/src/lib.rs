//! WenCode Webview 子系统：Windows 后端（Microsoft WebView2）。
//!
//! * 通过 `webview2-com` 直接调用 WebView2 COM API，不依赖跨平台封装库；
//! * 所有 WebView2 调用都在一个专用 STA 线程上进行，该线程运行 Win32 消息泵；
//! * 整个后端只创建一个 `ICoreWebView2Environment`（复用浏览器进程），
//!   每个 Webview 只创建一个 `ICoreWebView2Controller`；
//! * 本地资源通过已注册的安全自定义协议 `wencode-webview://<id>/...`
//!   由 `WebResourceRequested` 事件提供，所有路径都经过
//!   [`webview_core::resource::ResourceMapper`] 的白名单校验。

#![cfg(target_os = "windows")]
#![allow(clippy::missing_safety_doc)]

mod backend;
mod thread;
mod util;
mod view;

pub use backend::WindowsBackend;
