//! WKWebView 视图：原生对象创建、Rust 回调桥接与命令辅助函数。
//!
//! 本模块中的函数都必须在主线程调用（由 [`crate::main_thread`] 保证）。

use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Weak};

use parking_lot::Mutex;
use tokio::sync::oneshot;
use url::Url;

use webview_core::backend::{CloseReason, EventSink, ProcessFailure, WebviewEvent};
use webview_core::config::WebviewConfig;
use webview_core::dispatch::Reply;
use webview_core::error::{Result, WebviewError};
use webview_core::message::{MessageGuard, PageMessage};
use webview_core::resource::ResourceMapper;
use webview_core::security::{NavigationDecision, SecurityPolicy};
use webview_core::types::{
    Bounds, HtmlPayload, ParentWindow, Rgba, WebviewId, WebviewOptions,
};
use webview_core::NewWebview;

use crate::ffi::{self, WencodeWkCallbacks};
use crate::main_thread;

/// 注入页面的原生桥接脚本。
///
/// * 暴露 `window.webview.postMessage(text)`，供 VS Code 兼容脚本回传 JSON 文本；
/// * 定义 `window.__wencodeReceive(json)`，把宿主消息转换为标准 `MessageEvent`。
const BRIDGE_SCRIPT: &str = r#"(function () {
  if (window.__wencodeMacBridge) { return; }
  window.__wencodeMacBridge = true;

  var handlers = (window.webkit && window.webkit.messageHandlers) || {};
  var native = handlers.wencode || null;

  if (!window.webview) { window.webview = {}; }
  if (typeof window.webview.postMessage !== 'function') {
    window.webview.postMessage = function (message) {
      var text;
      try {
        text = typeof message === 'string' ? message : JSON.stringify(message);
      } catch (e) {
        return false;
      }
      try {
        if (native && typeof native.postMessage === 'function') {
          native.postMessage(text);
          return true;
        }
      } catch (e) {
        return false;
      }
      return false;
    };
  }

  if (typeof window.__wencodeReceive !== 'function') {
    window.__wencodeReceive = function (json) {
      var payload;
      try {
        payload = typeof json === 'string' ? JSON.parse(json) : json;
      } catch (e) {
        return;
      }
      try {
        window.dispatchEvent(new MessageEvent('message', { data: payload }));
      } catch (e) {}
    };
  }
})();"#;

/// 可重新加载的最近一次文档来源（挂起后恢复时使用）。
#[derive(Clone)]
pub(crate) enum LoadSource {
    Html(HtmlPayload),
    Url(String),
}

/// 主线程上可变的视图状态。
pub(crate) struct ViewData {
    pub(crate) closed: bool,
    pub(crate) visible: bool,
    pub(crate) suspended: bool,
    pub(crate) options: WebviewOptions,
    pub(crate) bounds: Bounds,
    pub(crate) last_source: Option<LoadSource>,
    pub(crate) last_load_error: Option<String>,
}

/// 单个 Webview 的共享状态。
///
/// 原生 WKWebView 的回调通过裸指针访问此结构，因此只要原生对象还存在，
/// 就必须至少有一个 `Arc<ViewShared>` 持有者（见 `MacWebview`、销毁任务与 `cb_closed`）。
pub(crate) struct ViewShared {
    pub(crate) id: WebviewId,
    pub(crate) event_sink: EventSink,
    pub(crate) security: Arc<SecurityPolicy>,
    pub(crate) mapper: ResourceMapper,
    pub(crate) config: Arc<WebviewConfig>,
    pub(crate) message_guard: MessageGuard,
    pub(crate) state: Mutex<ViewData>,
    pub(crate) handle: AtomicUsize,
    pub(crate) closed: AtomicBool,
    pub(crate) pending: Mutex<HashMap<u64, oneshot::Sender<Result<Reply>>>>,
    pub(crate) next_eval_id: AtomicU64,
    /// 宿主 NSView 指针（0 表示独立窗口）。
    pub(crate) parent_view: AtomicUsize,
}

impl ViewShared {
    pub(crate) fn current_handle(&self) -> *mut c_void {
        self.handle.load(Ordering::Acquire) as *mut c_void
    }
}

// ---------------------------------------------------------------------------
// 基础辅助
// ---------------------------------------------------------------------------

unsafe fn shared_from_ctx<'a>(ctx: *mut c_void) -> Option<&'a ViewShared> {
    if ctx.is_null() {
        None
    } else {
        Some(&*(ctx as *const ViewShared))
    }
}

/// 从回调上下文克隆一个 `Arc`；调用方必须保证原生对象存活期间存在强引用。
unsafe fn arc_from_ctx(ctx: *mut c_void) -> Option<Arc<ViewShared>> {
    if ctx.is_null() {
        return None;
    }
    let ptr = ctx as *const ViewShared;
    Arc::increment_strong_count(ptr);
    Some(Arc::from_raw(ptr))
}

unsafe fn cstr_to_string(ptr: *const c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    CStr::from_ptr(ptr).to_string_lossy().into_owned()
}

fn origin_of(raw: &str) -> String {
    if raw.is_empty() || raw == "null" || raw == "about:blank" {
        return "null".to_string();
    }
    match Url::parse(raw) {
        Ok(url) => match url.host_str() {
            Some(host) => format!("{}://{}", url.scheme(), host),
            None => "null".to_string(),
        },
        Err(_) => "null".to_string(),
    }
}

/// 让所有挂起中的 `evaluate` 立即失败。
pub(crate) fn fail_pending(shared: &ViewShared, message: &str) {
    let pending: Vec<oneshot::Sender<Result<Reply>>> = shared
        .pending
        .lock()
        .drain()
        .map(|(_, sender)| sender)
        .collect();
    for sender in pending {
        let _ = sender.send(Err(WebviewError::Disposed(message.to_string())));
    }
}

/// 销毁当前原生 handle（不影响 `closed` 标志）。
pub(crate) fn destroy_native_handle(shared: &ViewShared) {
    let handle = shared.handle.swap(0, Ordering::AcqRel) as *mut c_void;
    if !handle.is_null() {
        unsafe { ffi::wencode_wk_destroy(handle) };
    }
}

/// 标记为已关闭并清理挂起的脚本执行请求。
pub(crate) fn mark_closed(shared: &ViewShared) {
    shared.closed.store(true, Ordering::Release);
    shared.state.lock().closed = true;
    fail_pending(shared, &format!("Webview {} 已关闭", shared.id));
}

// ---------------------------------------------------------------------------
// Objective-C 回调
// ---------------------------------------------------------------------------

extern "C" fn cb_load_start(ctx: *mut c_void, url: *const c_char) {
    let Some(shared) = (unsafe { shared_from_ctx(ctx) }) else {
        return;
    };
    if shared.closed.load(Ordering::Acquire) {
        return;
    }
    let url = unsafe { cstr_to_string(url) };
    shared.state.lock().last_load_error = None;
    (shared.event_sink)(WebviewEvent::LoadStarted {
        id: shared.id.clone(),
        url: if url.is_empty() { None } else { Some(url) },
    });
}

extern "C" fn cb_load_finish(
    ctx: *mut c_void,
    url: *const c_char,
    ok: c_int,
    error: *const c_char,
) {
    let Some(shared) = (unsafe { shared_from_ctx(ctx) }) else {
        return;
    };
    if shared.closed.load(Ordering::Acquire) {
        return;
    }
    let url = unsafe { cstr_to_string(url) };
    let error = unsafe { cstr_to_string(error) };
    if ok == 0 {
        shared.state.lock().last_load_error = Some(error.clone());
        (shared.event_sink)(WebviewEvent::LoadFinished {
            id: shared.id.clone(),
            url,
            ok: false,
            error: Some(error),
        });
    } else {
        // 失败后 WebKit 一般不会再回调 didFinish；这里只做防御性检查。
        let failed = shared.state.lock().last_load_error.take();
        if failed.is_none() {
            (shared.event_sink)(WebviewEvent::LoadFinished {
                id: shared.id.clone(),
                url: if url.is_empty() {
                    "about:blank".to_string()
                } else {
                    url
                },
                ok: true,
                error: None,
            });
        }
    }
}

extern "C" fn cb_title(ctx: *mut c_void, title: *const c_char) {
    let Some(shared) = (unsafe { shared_from_ctx(ctx) }) else {
        return;
    };
    if shared.closed.load(Ordering::Acquire) {
        return;
    }
    (shared.event_sink)(WebviewEvent::DocumentTitle {
        id: shared.id.clone(),
        title: unsafe { cstr_to_string(title) },
    });
}

extern "C" fn cb_focus(ctx: *mut c_void, focused: c_int) {
    let Some(shared) = (unsafe { shared_from_ctx(ctx) }) else {
        return;
    };
    if shared.closed.load(Ordering::Acquire) {
        return;
    }
    (shared.event_sink)(WebviewEvent::FocusChanged {
        id: shared.id.clone(),
        focused: focused != 0,
    });
}

extern "C" fn cb_process_failed(ctx: *mut c_void, kind: c_int, detail: *const c_char) {
    let Some(shared) = (unsafe { shared_from_ctx(ctx) }) else {
        return;
    };
    if shared.closed.load(Ordering::Acquire) {
        return;
    }
    {
        let state = shared.state.lock();
        if state.closed || state.suspended {
            return;
        }
    }
    let kind = match kind {
        0 => ProcessFailure::Renderer,
        1 => ProcessFailure::Browser,
        2 => ProcessFailure::Gpu,
        _ => ProcessFailure::Unknown,
    };
    (shared.event_sink)(WebviewEvent::ProcessFailed {
        id: shared.id.clone(),
        kind,
        detail: unsafe { cstr_to_string(detail) },
    });
}

extern "C" fn cb_closed(ctx: *mut c_void) {
    let Some(shared) = (unsafe { arc_from_ctx(ctx) }) else {
        return;
    };
    if shared.closed.swap(true, Ordering::AcqRel) {
        return;
    }
    shared.state.lock().closed = true;
    fail_pending(&shared, &format!("Webview {} 已关闭", shared.id));
    (shared.event_sink)(WebviewEvent::Closed {
        id: shared.id.clone(),
        reason: CloseReason::Backend,
    });
    // 当前仍处在 windowWillClose 调用栈中：销毁延迟到下一次主队列迭代，
    // 并由本任务继续保持 Arc 存活直到原生对象释放完成。
    let destroy_shared = shared.clone();
    main_thread::spawn_main_detached(move || {
        destroy_native_handle(&destroy_shared);
    });
}

extern "C" fn cb_message(
    ctx: *mut c_void,
    json: *const c_char,
    len: usize,
    origin: *const c_char,
) {
    let Some(shared) = (unsafe { shared_from_ctx(ctx) }) else {
        return;
    };
    if shared.closed.load(Ordering::Acquire) || json.is_null() {
        return;
    }
    let bytes = unsafe { std::slice::from_raw_parts(json as *const u8, len) };
    let Ok(text) = std::str::from_utf8(bytes) else {
        tracing::warn!(webview = %shared.id, "丢弃非 UTF-8 的页面消息");
        return;
    };
    match shared.message_guard.parse(text) {
        Ok(data) => {
            let raw_origin = unsafe { cstr_to_string(origin) };
            let normalized = origin_of(&raw_origin);
            if let Err(err) = shared.security.check_message_origin(&normalized) {
                tracing::warn!(webview = %shared.id, error = %err, "拒绝来源不匹配的页面消息");
                return;
            }
            (shared.event_sink)(WebviewEvent::Message {
                id: shared.id.clone(),
                message: PageMessage::new(data, normalized),
            });
        }
        Err(err) => {
            tracing::warn!(webview = %shared.id, error = %err, "丢弃格式非法的页面消息");
        }
    }
}

extern "C" fn cb_decide_navigation(
    ctx: *mut c_void,
    url: *const c_char,
    is_new_window: c_int,
    _is_main_frame: c_int,
    _is_user_initiated: c_int,
) -> c_int {
    let Some(shared) = (unsafe { shared_from_ctx(ctx) }) else {
        return 0;
    };
    if shared.closed.load(Ordering::Acquire) {
        return 0;
    }
    let raw = unsafe { cstr_to_string(url) };
    let Ok(parsed) = Url::parse(&raw) else {
        (shared.event_sink)(WebviewEvent::NavigationBlocked {
            id: shared.id.clone(),
            url: raw,
            reason: "无法解析导航 URL".to_string(),
        });
        return 0;
    };
    match shared.security.decide_navigation(&parsed) {
        NavigationDecision::Allow => {
            if is_new_window != 0 {
                (shared.event_sink)(WebviewEvent::NavigationBlocked {
                    id: shared.id.clone(),
                    url: raw,
                    reason: "禁止在 WebView 中打开新窗口".to_string(),
                });
                return 0;
            }
            1
        }
        NavigationDecision::OpenExternal { url } => {
            (shared.event_sink)(WebviewEvent::OpenExternal {
                id: shared.id.clone(),
                url: url.to_string(),
            });
            0
        }
        NavigationDecision::Command { id: command_id } => {
            (shared.event_sink)(WebviewEvent::NavigationBlocked {
                id: shared.id.clone(),
                url: raw,
                reason: format!("command:{command_id}"),
            });
            0
        }
        NavigationDecision::Block { reason } => {
            (shared.event_sink)(WebviewEvent::NavigationBlocked {
                id: shared.id.clone(),
                url: raw,
                reason,
            });
            0
        }
    }
}

extern "C" fn cb_resolve_resource(
    ctx: *mut c_void,
    url: *const c_char,
    out_bytes: *mut *mut u8,
    out_len: *mut usize,
    out_mime: *mut *mut c_char,
) -> c_int {
    let Some(shared) = (unsafe { shared_from_ctx(ctx) }) else {
        return 0;
    };
    if out_bytes.is_null() || out_len.is_null() || out_mime.is_null() {
        return 0;
    }
    let raw = unsafe { cstr_to_string(url) };
    let Ok(parsed) = Url::parse(&raw) else {
        return 0;
    };
    let Ok(mut response) = shared.mapper.resolve(&parsed) else {
        return 0;
    };
    let mime = response.mime.clone();
    let Ok(bytes) = response.bytes() else {
        return 0;
    };
    let len = bytes.len();

    let buffer = unsafe { ffi::malloc(len.max(1)) } as *mut u8;
    if buffer.is_null() {
        return 0;
    }
    if len > 0 {
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), buffer, len) };
    }
    let Ok(mime_c) = CString::new(mime) else {
        unsafe { ffi::free(buffer as *mut c_void) };
        return 0;
    };
    let mime_len = mime_c.as_bytes().len();
    let mime_buffer = unsafe { ffi::malloc(mime_len + 1) } as *mut u8;
    if mime_buffer.is_null() {
        unsafe { ffi::free(buffer as *mut c_void) };
        return 0;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(mime_c.as_ptr() as *const u8, mime_buffer, mime_len);
        *mime_buffer.add(mime_len) = 0;
        *out_bytes = buffer;
        *out_len = len;
        *out_mime = mime_buffer as *mut c_char;
    }
    1
}

// ---------------------------------------------------------------------------
// 脚本执行
// ---------------------------------------------------------------------------

/// `evaluate` 完成回调的上下文。
struct EvalDoneCtx {
    shared: Weak<ViewShared>,
    id: u64,
}

fn reply_from_json(raw: &str) -> Result<Reply> {
    let value: serde_json::Value = serde_json::from_str(raw)?;
    match value {
        serde_json::Value::Null => Ok(Reply::Done),
        serde_json::Value::String(text) => Ok(Reply::Text(text)),
        other => Ok(Reply::Value(other)),
    }
}

extern "C" fn cb_eval_done(
    done_ctx: *mut c_void,
    ok: c_int,
    json: *const c_char,
    error: *const c_char,
) {
    if done_ctx.is_null() {
        return;
    }
    let ctx = unsafe { Box::from_raw(done_ctx as *mut EvalDoneCtx) };
    let Some(shared) = ctx.shared.upgrade() else {
        return;
    };
    let sender = shared.pending.lock().remove(&ctx.id);
    let Some(sender) = sender else {
        return;
    };
    let result = if ok != 0 {
        let raw = unsafe { cstr_to_string(json) };
        reply_from_json(&raw)
    } else {
        let message = unsafe { cstr_to_string(error) };
        Err(WebviewError::Platform(format!(
            "执行脚本失败：{message}"
        )))
    };
    let _ = sender.send(result);
}

/// 发起一次脚本执行，返回接收结果的通道。
pub(crate) fn start_evaluate(
    shared: &Arc<ViewShared>,
    handle: *mut c_void,
    script: &str,
) -> Result<oneshot::Receiver<Result<Reply>>> {
    if shared.closed.load(Ordering::Acquire) || handle.is_null() {
        return Err(WebviewError::Disposed(format!(
            "Webview {} 已关闭或已挂起",
            shared.id
        )));
    }
    let source = CString::new(script)
        .map_err(|_| WebviewError::InvalidArgument("脚本包含 NUL 字符".into()))?;
    let id = shared.next_eval_id.fetch_add(1, Ordering::Relaxed) + 1;
    let (sender, receiver) = oneshot::channel();
    shared.pending.lock().insert(id, sender);
    let done_ctx = Box::new(EvalDoneCtx {
        shared: Arc::downgrade(shared),
        id,
    });
    let done_ptr = Box::into_raw(done_ctx) as *mut c_void;
    unsafe {
        ffi::wencode_wk_evaluate(handle, source.as_ptr(), Some(cb_eval_done), done_ptr);
    }
    Ok(receiver)
}

// ---------------------------------------------------------------------------
// 原生对象创建 / 选项 / 加载
// ---------------------------------------------------------------------------

fn callback_table(shared: &Arc<ViewShared>) -> WencodeWkCallbacks {
    WencodeWkCallbacks {
        ctx: Arc::as_ptr(shared) as *mut c_void,
        on_load_start: Some(cb_load_start),
        on_load_finish: Some(cb_load_finish),
        on_title: Some(cb_title),
        on_message: Some(cb_message),
        on_focus: Some(cb_focus),
        on_process_failed: Some(cb_process_failed),
        on_closed: Some(cb_closed),
        decide_navigation: Some(cb_decide_navigation),
        resolve_resource: Some(cb_resolve_resource),
    }
}

/// 在当前主线程上创建一个原生 WKWebView。
pub(crate) fn create_native(shared: &Arc<ViewShared>, bounds: Bounds) -> Result<*mut c_void> {
    let options = shared.state.lock().options.clone();
    let devtools = options.devtools && shared.config.runtime.allow_devtools;
    let scheme = CString::new(shared.config.scheme.clone())
        .map_err(|_| WebviewError::InvalidArgument("协议名包含 NUL 字符".into()))?;
    let bridge = CString::new(BRIDGE_SCRIPT)
        .map_err(|_| WebviewError::InvalidArgument("桥接脚本包含 NUL 字符".into()))?;
    let title = CString::new(format!("WenCode Webview ({})", shared.id))
        .map_err(|_| WebviewError::InvalidArgument("窗口标题包含 NUL 字符".into()))?;
    let user_agent = CString::new(shared.config.runtime.user_agent.clone().unwrap_or_default())
        .map_err(|_| WebviewError::InvalidArgument("User-Agent 包含 NUL 字符".into()))?;

    let callbacks = callback_table(shared);
    let parent_ptr = shared.parent_view.load(Ordering::Acquire) as *mut c_void;
    let width = bounds.width.max(1) as f64;
    let height = bounds.height.max(1) as f64;

    let handle = unsafe {
        ffi::wencode_wk_create(
            &callbacks,
            scheme.as_ptr(),
            bridge.as_ptr(),
            parent_ptr,
            if options.transparent { 1 } else { 0 },
            if devtools { 1 } else { 0 },
            bounds.x as f64,
            bounds.y as f64,
            width,
            height,
            title.as_ptr(),
            user_agent.as_ptr(),
        )
    };
    if handle.is_null() {
        return Err(WebviewError::Platform("创建 WKWebView 失败".into()));
    }
    Ok(handle)
}

/// 把当前选项应用到已创建的原生对象。
pub(crate) fn apply_native_options(shared: &ViewShared, handle: *mut c_void) {
    let options = shared.state.lock().options.clone();
    let rgba = if options.transparent {
        Rgba::TRANSPARENT
    } else {
        options.background
    };
    unsafe {
        ffi::wencode_wk_set_zoom(handle, options.zoom);
        ffi::wencode_wk_set_background(
            handle,
            rgba.r as f64 / 255.0,
            rgba.g as f64 / 255.0,
            rgba.b as f64 / 255.0,
            rgba.a as f64 / 255.0,
        );
        ffi::wencode_wk_set_scripts_enabled(handle, if options.enable_scripts { 1 } else { 0 });
    }
}

/// 加载完整的 HTML 文档；未指定 base 时使用 Webview 的虚拟源。
pub(crate) fn load_html_now(
    shared: &ViewShared,
    handle: *mut c_void,
    payload: &HtmlPayload,
) -> Result<()> {
    let html = CString::new(payload.html.as_str())
        .map_err(|_| WebviewError::InvalidArgument("HTML 内容包含 NUL 字符".into()))?;
    let base = payload
        .base
        .clone()
        .unwrap_or_else(|| shared.mapper.origin());
    let base_c = CString::new(base)
        .map_err(|_| WebviewError::InvalidArgument("base URI 包含 NUL 字符".into()))?;
    unsafe {
        ffi::wencode_wk_load_html(handle, html.as_ptr(), base_c.as_ptr());
    }
    Ok(())
}

/// 导航到指定 URL。
pub(crate) fn load_url_now(handle: *mut c_void, url: &str) -> Result<()> {
    let url_c = CString::new(url)
        .map_err(|_| WebviewError::InvalidArgument("URL 包含 NUL 字符".into()))?;
    unsafe { ffi::wencode_wk_load_url(handle, url_c.as_ptr()) };
    Ok(())
}

/// 按最近一次文档来源重新加载。
pub(crate) fn load_source_now(
    shared: &ViewShared,
    handle: *mut c_void,
    source: &LoadSource,
) -> Result<()> {
    match source {
        LoadSource::Html(payload) => load_html_now(shared, handle, payload),
        LoadSource::Url(url) => {
            let url_c = CString::new(url.as_str())
                .map_err(|_| WebviewError::InvalidArgument("URL 包含 NUL 字符".into()))?;
            unsafe { ffi::wencode_wk_load_url(handle, url_c.as_ptr()) };
            Ok(())
        }
    }
}

/// 创建视图并连接所有原生回调。必须在主线程调用。
pub(crate) fn create_view(request: NewWebview) -> Result<Arc<ViewShared>> {
    let NewWebview {
        id,
        parent,
        bounds,
        options,
        initial_html,
        visible,
        event_sink,
        resources,
        security,
        config,
    } = request;

    let parent_view = match parent {
        ParentWindow::Detached => 0usize,
        ParentWindow::MacOs { ns_view } => {
            if ns_view == 0 {
                return Err(WebviewError::InvalidArgument(
                    "macOS 宿主视图指针为空".into(),
                ));
            }
            ns_view
        }
        other => {
            return Err(WebviewError::InvalidArgument(format!(
                "macOS 后端不支持该宿主类型：{other:?}"
            )));
        }
    };

    let message_guard = config.message_guard();
    let shared = Arc::new(ViewShared {
        id: id.clone(),
        event_sink,
        security,
        mapper: resources,
        config,
        message_guard,
        state: Mutex::new(ViewData {
            closed: false,
            visible,
            suspended: false,
            options: options.clone(),
            bounds,
            last_source: initial_html.clone().map(LoadSource::Html),
            last_load_error: None,
        }),
        handle: AtomicUsize::new(0),
        closed: AtomicBool::new(false),
        pending: Mutex::new(HashMap::new()),
        next_eval_id: AtomicU64::new(0),
        parent_view: AtomicUsize::new(parent_view),
    });

    let handle = create_native(&shared, bounds)?;
    shared.handle.store(handle as usize, Ordering::Release);

    apply_native_options(&shared, handle);
    if !visible {
        unsafe { ffi::wencode_wk_set_visible(handle, 0) };
    }

    if let Some(payload) = initial_html {
        if let Err(err) = load_html_now(&shared, handle, &payload) {
            destroy_native_handle(&shared);
            mark_closed(&shared);
            return Err(err);
        }
    }

    (shared.event_sink)(WebviewEvent::Created { id });
    Ok(shared)
}
