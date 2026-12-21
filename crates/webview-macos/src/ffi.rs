//! 与 Objective-C shim（`shim.m`）的 FFI 声明。
//!
//! 所有函数都必须在主线程调用；[`crate::main_thread`] 负责把命令投递到主队列。

#![allow(dead_code)]

use std::ffi::{c_char, c_int, c_void};

/// 开始加载回调。
pub type LoadStartCallback = extern "C" fn(*mut c_void, *const c_char);
/// 加载结束回调（`ok != 0` 表示成功）。
pub type LoadFinishCallback = extern "C" fn(*mut c_void, *const c_char, c_int, *const c_char);
/// 标题变化回调。
pub type TitleCallback = extern "C" fn(*mut c_void, *const c_char);
/// 页面消息回调（消息体带长度，来源为当前文档 URL）。
pub type MessageCallback = extern "C" fn(*mut c_void, *const c_char, usize, *const c_char);
/// 焦点变化回调。
pub type FocusCallback = extern "C" fn(*mut c_void, c_int);
/// WebContent 进程异常回调。
pub type ProcessFailedCallback = extern "C" fn(*mut c_void, c_int, *const c_char);
/// 独立窗口被关闭回调。
pub type ClosedCallback = extern "C" fn(*mut c_void);
/// 导航决策回调：返回非 0 允许，0 取消。
pub type NavDecisionCallback =
    extern "C" fn(*mut c_void, *const c_char, c_int, c_int, c_int) -> c_int;
/// 自定义协议资源回调：成功返回非 0，并由回调分配 `out_bytes`/`out_mime`（调用方 free）。
pub type ResourceCallback = extern "C" fn(
    *mut c_void,
    *const c_char,
    *mut *mut u8,
    *mut usize,
    *mut *mut c_char,
) -> c_int;
/// 脚本执行完成回调。
pub type EvalDoneCallback =
    extern "C" fn(*mut c_void, c_int, *const c_char, *const c_char);
/// 投递到主队列的任务。
pub type AsyncFn = extern "C" fn(*mut c_void);

/// 传给 shim 的回调表（与 `shim.h` 中的 `WencodeWkCallbacks` 布局一致）。
#[repr(C)]
pub struct WencodeWkCallbacks {
    /// Rust 侧上下文（这里指向 `ViewShared`）。
    pub ctx: *mut c_void,
    pub on_load_start: Option<LoadStartCallback>,
    pub on_load_finish: Option<LoadFinishCallback>,
    pub on_title: Option<TitleCallback>,
    pub on_message: Option<MessageCallback>,
    pub on_focus: Option<FocusCallback>,
    pub on_process_failed: Option<ProcessFailedCallback>,
    pub on_closed: Option<ClosedCallback>,
    pub decide_navigation: Option<NavDecisionCallback>,
    pub resolve_resource: Option<ResourceCallback>,
}

extern "C" {
    pub fn wencode_wk_create(
        callbacks: *const WencodeWkCallbacks,
        scheme: *const c_char,
        bridge_script: *const c_char,
        parent_nsview: *mut c_void,
        transparent: c_int,
        devtools: c_int,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        title: *const c_char,
        user_agent: *const c_char,
    ) -> *mut c_void;

    pub fn wencode_wk_destroy(handle: *mut c_void);
    pub fn wencode_wk_load_html(handle: *mut c_void, html: *const c_char, base_url: *const c_char);
    pub fn wencode_wk_load_url(handle: *mut c_void, url: *const c_char);
    pub fn wencode_wk_post_message(handle: *mut c_void, json: *const c_char, len: usize);
    pub fn wencode_wk_set_visible(handle: *mut c_void, visible: c_int);
    pub fn wencode_wk_set_bounds(handle: *mut c_void, x: f64, y: f64, width: f64, height: f64);
    pub fn wencode_wk_set_zoom(handle: *mut c_void, zoom: f64);
    pub fn wencode_wk_set_background(handle: *mut c_void, r: f64, g: f64, b: f64, a: f64);
    pub fn wencode_wk_set_scripts_enabled(handle: *mut c_void, enabled: c_int);
    pub fn wencode_wk_focus(handle: *mut c_void);
    pub fn wencode_wk_reload(handle: *mut c_void, ignore_cache: c_int);
    pub fn wencode_wk_evaluate(
        handle: *mut c_void,
        script: *const c_char,
        done: Option<EvalDoneCallback>,
        done_ctx: *mut c_void,
    );
    pub fn wencode_main_async(fn_cb: AsyncFn, ctx: *mut c_void);
    pub fn wencode_run_main_loop();
    pub fn wencode_stop_main_loop();
}

extern "C" {
    pub fn malloc(size: usize) -> *mut c_void;
    pub fn free(ptr: *mut c_void);
}
