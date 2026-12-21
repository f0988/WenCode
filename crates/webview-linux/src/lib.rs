//! WenCode Webview 子系统：Linux 后端（WebKitGTK）。
//!
//! * 整个后端只启动一个专用 GTK 主线程，所有 GTK / WebKitGTK 调用都在该线程上完成；
//! * 线程间通过命令通道投递创建、命令与关闭消息，由后台分发线程用
//!   `glib::MainContext::invoke` 调度到主循环，调用方通过 `oneshot` 异步等待结果；
//! * 复用唯一的 `WebContext`，每个 Webview 拥有独立的 `UserContentManager` 与消息处理器；
//! * 本地资源通过已注册为安全协议的自定义协议 `wencode-webview://<id>/...`
//!   提供，所有路径都经过 [`webview_core::resource::ResourceMapper`] 的白名单校验；
//! * 页面 → 宿主消息经脚本消息处理器接收并做 JSON 校验与来源校验，宿主 → 页面消息
//!   通过注入的 `window.__wencodeReceive(json)` 派发。
//!
//! 注意：后端直接链接 libwebkit2gtk，因此运行时动态库缺失时程序无法启动；
//! 运行时版本探测（[`detect_webkitgtk`]）用于展示诊断信息与最低版本检查。

#![cfg(target_os = "linux")]
#![allow(clippy::missing_safety_doc)]

mod backend;
mod thread;
mod util;
mod view;

pub use backend::LinuxBackend;
pub use util::{detect_webkitgtk, runtime_version, version_less};
