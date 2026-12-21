//! WenCode Webview 子系统：macOS 后端（WKWebView）。
//!
//! * AppKit / WKWebView 要求 UI 操作在**进程主线程**执行；后端把每条命令通过
//!   `dispatch_async_f(dispatch_get_main_queue(), ...)` 投递到主队列，调用方以
//!   `oneshot` 异步等待结果；
//! * 原生对象由 Objective-C shim（`shim.m`）持有与释放，Rust 侧只保存不透明 handle，
//!   所有回调都回到 `view.rs` 中的 C 函数；
//! * 使用自定义 `WKURLSchemeHandler` 提供 `wencode-webview://<id>/...` 资源，并在
//!   Rust 侧通过 [`webview_core::resource::ResourceMapper`] 做白名单校验；
//! * 页面消息经 `WKScriptMessageHandler` 接收，校验 JSON 与来源后上报；
//!   `WKNavigationDelegate` 按安全策略允许/拦截导航并把外部链接交给宿主；
//! * `suspend` 会销毁 WKWebView 以释放内存，`resume` 时重新创建并重放最近一次文档。
//!
//! 宿主进程需要在主线程调用 [`run_main_loop`]（或 [`run_main_loop_with`]），
//! 并把 Webview 管理器与 JSON-RPC 服务放到后台线程的事件循环里运行。

#![cfg(target_os = "macos")]
#![allow(clippy::missing_safety_doc)]

mod backend;
mod ffi;
mod main_thread;
mod util;
mod view;

pub use backend::MacosBackend;
pub use util::{detect_wkwebview, runtime_version, version_less};

use std::ffi::c_void;

/// 投递到主队列的启动任务。
struct MainJob {
    task: Box<dyn FnOnce() + Send>,
}

extern "C" fn run_job(ptr: *mut c_void) {
    if ptr.is_null() {
        return;
    }
    let job = unsafe { Box::from_raw(ptr as *mut MainJob) };
    (job.task)();
}

/// 在主线程启动 NSApplication 事件循环；阻塞直到进程退出或调用 [`stop_main_loop`]。
pub fn run_main_loop() {
    unsafe { ffi::wencode_run_main_loop() };
}

/// 先在主队列投递 `start`，再启动事件循环。
///
/// `start` 会在事件循环开始运行后于主线程执行，适合在其中启动后台运行时线程；
/// 这样即使后台线程很快结束并请求停止，停止请求也不会早于主循环启动而丢失。
pub fn run_main_loop_with<F>(start: F)
where
    F: FnOnce() + Send + 'static,
{
    let job = MainJob {
        task: Box::new(start),
    };
    let ptr = Box::into_raw(Box::new(job)) as *mut c_void;
    unsafe {
        ffi::wencode_main_async(run_job, ptr);
        ffi::wencode_run_main_loop();
    }
}

/// 请求停止事件循环（可在任意线程调用）。
pub fn stop_main_loop() {
    unsafe { ffi::wencode_stop_main_loop() };
}
