//! 单个 WebView2 实例：句柄、命令分发、事件回调与资源响应。
//!
//! 所有方法都只在专用 STA 平台线程上执行。`ViewShared` 用 `Mutex` 包裹只是为了
//! 让事件回调闭包能够安全共享引用（回调同样在平台线程上触发），并不存在跨线程竞争；
//! 调用可能触发回调的 COM 方法前会先释放锁，避免重入死锁。

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crossbeam_channel::Sender;
use parking_lot::Mutex;
use tokio::sync::oneshot;
use url::Url;
use windows::core::{w, Interface, BOOL};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, ShowWindow, CW_USEDEFAULT, SW_HIDE, SW_SHOW,
    WINDOW_EX_STYLE, WINDOW_STYLE, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};

use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    AddScriptToExecuteOnDocumentCreatedCompletedHandler,
    CreateCoreWebView2ControllerCompletedHandler, DocumentTitleChangedEventHandler,
    DownloadStartingEventHandler, ExecuteScriptCompletedHandler,
    NavigationCompletedEventHandler, NavigationStartingEventHandler,
    NewWindowRequestedEventHandler, PermissionRequestedEventHandler,
    ProcessFailedEventHandler, TrySuspendCompletedHandler, WebMessageReceivedEventHandler,
    WebResourceRequestedEventHandler,
};

use webview_core::backend::{CloseReason, ProcessFailure};
use webview_core::dispatch::{Command, Envelope, Reply};
use webview_core::security::PermissionKind;
use webview_core::{
    BackendKind, Bounds, EventSink, HtmlPayload, NavigationDecision, NewWebview, PageMessage,
    ParentWindow, ResourceMapper, SecurityPolicy, Webview, WebviewConfig, WebviewError,
    WebviewEvent, WebviewId, WebviewMessage, WebviewOptions,
};

use crate::thread::{wake_thread, Shared, ThreadMsg};
use crate::util::{hstr, stream_from_bytes, take_pwstr};

type WvResult<T> = webview_core::Result<T>;

/// 文档开始加载时注入的最小 JS 桥。
///
/// 页面 → 宿主使用 WebView2 原生的 `window.chrome.webview.postMessage`；
/// 宿主 → 页面通过上面注入的 `window.__wencodeReceive(json)` 派发
/// 标准 `MessageEvent`，使页面侧脚本（如 `acquireVsCodeApi` shim）可以跨平台地
/// 用 `window.addEventListener('message', ...)` 接收消息。
const BRIDGE_SCRIPT: &str = r#"(function () {
  if (window.__wencodeReceive) { return; }
  window.__wencodeReceive = function (json) {
    try {
      var data = typeof json === 'string' ? JSON.parse(json) : json;
      window.dispatchEvent(new MessageEvent('message', { data: data }));
    } catch (e) {
      try { console.error('[wencode] 无法解析宿主消息', e); } catch (_) {}
    }
  };
})();"#;

/// 单个 Webview 实例在平台线程内的共享状态。
pub(crate) struct ViewShared {
    pub id: WebviewId,
    pub sink: EventSink,
    pub resources: ResourceMapper,
    pub security: Arc<SecurityPolicy>,
    pub config: Arc<WebviewConfig>,
    pub options: WebviewOptions,
    pub bounds: Bounds,
    pub visible: bool,
    pub suspended: bool,
    pub closed: bool,
    /// 是否为 `Detached` 模式自建的顶层窗口。
    pub owns_window: bool,
    /// 自建窗口的 `HWND` 整数值；非自建时为 0。
    pub window: isize,
    pub controller: Option<ICoreWebView2Controller>,
    pub webview: Option<ICoreWebView2>,
    pub bridge_script_id: Option<String>,
}

// SAFETY: 上述 COM 对象与 `ResourceMapper` 只在专用平台线程中访问；`Mutex` 仅用于
// 在闭包之间共享引用，不会从其他线程加锁。COM 接口本身是线程亲和（apartment）的。
unsafe impl Send for ViewShared {}

/// 平台线程实例表中的一项。
pub(crate) struct ViewEntry {
    pub shared: Arc<Mutex<ViewShared>>,
}

/// 交给核心层与 VS Code 层的实例句柄。
pub(crate) struct WindowsWebview {
    id: WebviewId,
    tx: Sender<ThreadMsg>,
    wake: isize,
    closed: Arc<AtomicBool>,
}

impl WindowsWebview {
    async fn call(&self, command: Command) -> WvResult<Reply> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(WebviewError::Disposed(self.id.to_string()));
        }
        let (tx, rx) = oneshot::channel();
        let envelope = Envelope {
            command,
            reply: Some(tx),
        };
        self.tx
            .send(ThreadMsg::Command {
                id: self.id.clone(),
                envelope,
            })
            .map_err(|_| WebviewError::ChannelClosed)?;
        wake_thread(self.wake);
        match rx.await {
            Ok(result) => result,
            Err(_) => Err(WebviewError::ChannelClosed),
        }
    }
}

#[async_trait::async_trait]
impl Webview for WindowsWebview {
    fn id(&self) -> &WebviewId {
        &self.id
    }

    fn kind(&self) -> BackendKind {
        BackendKind::Windows
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    async fn load_html(&self, payload: HtmlPayload) -> WvResult<()> {
        self.call(Command::LoadHtml(payload)).await.map(|_| ())
    }

    async fn navigate(&self, url: &str) -> WvResult<()> {
        self.call(Command::Navigate(url.to_string())).await.map(|_| ())
    }

    async fn post_message(&self, message: WebviewMessage) -> WvResult<()> {
        self.call(Command::PostMessage(message)).await.map(|_| ())
    }

    async fn set_visible(&self, visible: bool) -> WvResult<()> {
        self.call(Command::SetVisible(visible)).await.map(|_| ())
    }

    async fn set_bounds(&self, bounds: Bounds) -> WvResult<()> {
        self.call(Command::SetBounds(bounds)).await.map(|_| ())
    }

    async fn set_options(&self, options: WebviewOptions) -> WvResult<()> {
        self.call(Command::SetOptions(Box::new(options)))
            .await
            .map(|_| ())
    }

    async fn set_zoom(&self, zoom: f64) -> WvResult<()> {
        self.call(Command::SetZoom(zoom)).await.map(|_| ())
    }

    async fn focus(&self) -> WvResult<()> {
        self.call(Command::Focus).await.map(|_| ())
    }

    async fn reload(&self, ignore_cache: bool) -> WvResult<()> {
        self.call(Command::Reload { ignore_cache })
            .await
            .map(|_| ())
    }

    async fn evaluate(&self, script: &str) -> WvResult<Option<String>> {
        match self
            .call(Command::Evaluate {
                script: script.to_string(),
            })
            .await?
        {
            Reply::Text(text) => Ok(Some(text)),
            Reply::Value(value) => Ok(Some(value.to_string())),
            Reply::Done => Ok(None),
        }
    }

    async fn suspend(&self) -> WvResult<()> {
        self.call(Command::Suspend).await.map(|_| ())
    }

    async fn resume(&self) -> WvResult<()> {
        self.call(Command::Resume).await.map(|_| ())
    }

    async fn close(&self) -> WvResult<()> {
        let result = self.call(Command::Close).await.map(|_| ());
        self.closed.store(true, Ordering::SeqCst);
        result
    }
}

/// 通过实例锁拷贝出事件上报函数并释放锁后调用，避免回调内重入加锁。
fn emit(shared: &Arc<Mutex<ViewShared>>, event: WebviewEvent) {
    let sink = shared.lock().sink.clone();
    sink(event);
}

fn reply_with(
    reply: Option<oneshot::Sender<WvResult<Reply>>>,
    result: WvResult<Reply>,
) {
    if let Some(tx) = reply {
        let _ = tx.send(result);
    }
}

fn platform_err(context: &str, err: impl std::fmt::Display) -> WebviewError {
    WebviewError::Platform(format!("{context}：{err}"))
}

/// 一次性发送创建结果；创建回调与同步失败路径都可能调用，只有第一次生效。
fn send_create_reply(
    reply: &Arc<Mutex<Option<oneshot::Sender<WvResult<Arc<dyn Webview>>>>>>,
    result: WvResult<Arc<dyn Webview>>,
) {
    let tx = reply.lock().take();
    if let Some(tx) = tx {
        let _ = tx.send(result);
    }
}

/// 平台线程入口：为创建请求建立 WebView2 控制器。
pub(crate) fn start_controller(
    shared_thread: &Arc<Mutex<Shared>>,
    request: NewWebview,
    reply: oneshot::Sender<WvResult<Arc<dyn Webview>>>,
) {
    let env = match shared_thread.lock().env.clone() {
        Some(env) => env,
        None => {
            let _ = reply.send(Err(WebviewError::BackendUnavailable(
                "WebView2 环境尚未就绪".into(),
            )));
            return;
        }
    };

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

    let reply = Arc::new(Mutex::new(Some(reply)));

    // 解析父窗口；Detached 时自建顶层窗口。
    let (parent_hwnd, owns_window) = match parent {
        ParentWindow::Windows { hwnd } if hwnd != 0 => (HWND(hwnd as *mut c_void), false),
        ParentWindow::Detached => match create_own_window(&bounds, visible) {
            Ok(hwnd) => (hwnd, true),
            Err(err) => {
                send_create_reply(&reply, Err(err));
                return;
            }
        },
        ParentWindow::Windows { .. } => {
            send_create_reply(
                &reply,
                Err(WebviewError::InvalidArgument(
                    "Windows 后端需要有效的父窗口 HWND".into(),
                )),
            );
            return;
        }
        _ => {
            send_create_reply(
                &reply,
                Err(WebviewError::InvalidArgument(
                    "Windows 后端只支持 ParentWindow::Windows 或 ParentWindow::Detached".into(),
                )),
            );
            return;
        }
    };

    let view = Arc::new(Mutex::new(ViewShared {
        id: id.clone(),
        sink: event_sink,
        resources,
        security,
        config,
        options,
        bounds,
        visible,
        suspended: false,
        closed: false,
        owns_window,
        window: if owns_window {
            parent_hwnd.0 as isize
        } else {
            0
        },
        controller: None,
        webview: None,
        bridge_script_id: None,
    }));

    let shared_for_cb = shared_thread.clone();
    let view_for_cb = view.clone();
    let id_for_cb = id.clone();
    let reply_for_cb = reply.clone();
    let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
        move |result, controller| {
            let setup = finish_setup(
                &shared_for_cb,
                &view_for_cb,
                &id_for_cb,
                result,
                controller,
                initial_html,
            );
            match setup {
                Ok(()) => {
                    let (tx, wake) = {
                        let guard = shared_for_cb.lock();
                        (guard.tx.clone(), guard.wake)
                    };
                    shared_for_cb
                        .lock()
                        .views
                        .insert(id_for_cb.clone(), ViewEntry { shared: view_for_cb.clone() });
                    let handle: Arc<dyn Webview> = Arc::new(WindowsWebview {
                        id: id_for_cb.clone(),
                        tx,
                        wake,
                        closed: Arc::new(AtomicBool::new(false)),
                    });
                    send_create_reply(&reply_for_cb, Ok(handle));
                }
                Err(err) => {
                    // 清理已创建的资源。
                    let (controller, window) = {
                        let mut guard = view_for_cb.lock();
                        guard.closed = true;
                        let controller = guard.controller.take();
                        let window = if guard.owns_window && guard.window != 0 {
                            Some(guard.window)
                        } else {
                            None
                        };
                        guard.webview = None;
                        (controller, window)
                    };
                    if let Some(controller) = controller {
                        unsafe {
                            let _ = controller.Close();
                        }
                    }
                    if let Some(window) = window {
                        unsafe {
                            let _ = DestroyWindow(HWND(window as *mut c_void));
                        }
                    }
                    send_create_reply(&reply_for_cb, Err(err));
                }
            }
            Ok(())
        },
    ));

    let create = unsafe {
        env.CreateCoreWebView2Controller(parent_hwnd, &handler)
    };
    if let Err(err) = create {
        if owns_window {
            unsafe {
                let _ = DestroyWindow(parent_hwnd);
            }
        }
        send_create_reply(
            &reply,
            Err(platform_err("启动 WebView2 控制器创建失败", err)),
        );
    }
}

/// 创建 `Detached` 模式使用的顶层窗口。
fn create_own_window(bounds: &Bounds, visible: bool) -> WvResult<HWND> {
    let module = unsafe { GetModuleHandleW(None) }
        .map_err(|err| platform_err("获取模块句柄失败", err))?;
    let style = WS_OVERLAPPEDWINDOW | if visible { WS_VISIBLE } else { WINDOW_STYLE(0) };
    let width = bounds.width.max(1).min(i32::MAX as u32) as i32;
    let height = bounds.height.max(1).min(i32::MAX as u32) as i32;
    let title = hstr("WenCode Webview");
    unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("WenCodeWebviewThread"),
            &title,
            style,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            width,
            height,
            None,
            None,
            Some(module.into()),
            None,
        )
    }
    .map_err(|err| platform_err("创建 Webview 窗口失败", err))
}

/// 控制器创建完成后的配置：设置、事件订阅、桥接脚本与初始文档。
fn finish_setup(
    shared_thread: &Arc<Mutex<Shared>>,
    view: &Arc<Mutex<ViewShared>>,
    id: &WebviewId,
    result: windows::core::Result<()>,
    controller: Option<ICoreWebView2Controller>,
    initial_html: Option<HtmlPayload>,
) -> WvResult<()> {
    result.map_err(|err| platform_err("创建 WebView2 控制器失败", err))?;
    let controller = controller.ok_or_else(|| {
        WebviewError::Platform("创建 WebView2 控制器失败：未返回控制器对象".into())
    })?;
    let webview = unsafe { controller.CoreWebView2() }
        .map_err(|err| platform_err("获取 CoreWebView2 失败", err))?;

    // 先保存控制器，后续步骤失败时由调用方统一清理。
    {
        let mut guard = view.lock();
        guard.controller = Some(controller.clone());
        guard.webview = Some(webview.clone());
    }

    let (options, bounds, visible, scheme) = {
        let guard = view.lock();
        (
            guard.options.clone(),
            guard.bounds,
            guard.visible,
            guard.resources.scheme().to_string(),
        )
    };

    // 设置：默认关闭宿主对象、脚本对话框、状态栏与内置错误页。
    unsafe {
        let settings = webview
            .Settings()
            .map_err(|err| platform_err("读取 WebView2 设置失败", err))?;
        let _ = settings.SetIsScriptEnabled(options.enable_scripts);
        let _ = settings.SetIsWebMessageEnabled(true);
        let _ = settings.SetAreHostObjectsAllowed(false);
        let _ = settings.SetAreDefaultScriptDialogsEnabled(false);
        let _ = settings.SetAreDefaultContextMenusEnabled(options.devtools);
        let allow_devtools = options.devtools && {
            let guard = view.lock();
            guard.config.runtime.allow_devtools
        };
        let _ = settings.SetAreDevToolsEnabled(allow_devtools);
        let _ = settings.SetIsStatusBarEnabled(false);
        let _ = settings.SetIsZoomControlEnabled(false);
        let _ = settings.SetIsBuiltInErrorPageEnabled(false);
    }

    // 尺寸、可见性、缩放与背景色。
    apply_bounds(&controller, &bounds);
    let _ = unsafe { controller.SetIsVisible(visible) };
    let _ = unsafe { controller.SetZoomFactor(options.zoom.clamp(0.25, 5.0)) };
    apply_background(&controller, &options);

    // 本地资源过滤器：只拦截本实例的自定义协议。
    let filter = hstr(format!("{scheme}://*/*"));
    unsafe {
        webview
            .AddWebResourceRequestedFilter(&filter, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)
            .map_err(|err| platform_err("注册本地资源过滤器失败", err))?;
    }

    register_events(shared_thread, view, id, &webview)?;

    // 注入文档开始时的桥接脚本。
    let view_for_script = view.clone();
    let script_handler = AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(
        move |result, script_id| {
            if let Err(err) = result {
                tracing::warn!("注入 Webview 桥接脚本失败：{err}");
            } else if !script_id.is_empty() {
                view_for_script.lock().bridge_script_id = Some(script_id);
            }
            Ok(())
        },
    ));
    unsafe {
        webview
            .AddScriptToExecuteOnDocumentCreated(&hstr(BRIDGE_SCRIPT), &script_handler)
            .map_err(|err| platform_err("注册 Webview 桥接脚本失败", err))?;
    }

    // 初始文档。
    if let Some(payload) = initial_html {
        unsafe {
            webview
                .NavigateToString(&hstr(&payload.html))
                .map_err(|err| platform_err("加载初始 HTML 失败", err))?;
        }
    }

    Ok(())
}

fn apply_bounds(controller: &ICoreWebView2Controller, bounds: &Bounds) {
    let rect = RECT {
        left: bounds.x,
        top: bounds.y,
        right: bounds.x.saturating_add(bounds.width.min(i32::MAX as u32) as i32),
        bottom: bounds
            .y
            .saturating_add(bounds.height.min(i32::MAX as u32) as i32),
    };
    let _ = unsafe { controller.SetBounds(rect) };
}

/// 设置页面默认背景色（需要 WebView2 控制器支持 `ICoreWebView2Controller2`）。
fn apply_background(controller: &ICoreWebView2Controller, options: &WebviewOptions) {
    if let Ok(ext) = controller.cast::<ICoreWebView2Controller2>() {
        let _ = unsafe { ext.SetDefaultBackgroundColor(color_from(options)) };
    }
}

fn color_from(options: &WebviewOptions) -> COREWEBVIEW2_COLOR {
    let bg = options.background;
    COREWEBVIEW2_COLOR {
        A: if options.transparent { 0 } else { bg.a },
        R: bg.r,
        G: bg.g,
        B: bg.b,
    }
}

/// 注册 WebView2 事件处理器。所有回调都在平台线程执行。
fn register_events(
    shared_thread: &Arc<Mutex<Shared>>,
    view: &Arc<Mutex<ViewShared>>,
    id: &WebviewId,
    webview: &ICoreWebView2,
) -> WvResult<()> {
    let mut token: i64 = 0;

    // 页面 → 宿主消息。
    let view_msg = view.clone();
    let message_handler = WebMessageReceivedEventHandler::create(Box::new(move |_sender, args| {
        if let Some(args) = args {
            let source = unsafe { take_pwstr(|p| args.Source(p)) }.unwrap_or_default();
            let raw = unsafe { take_pwstr(|p| args.TryGetWebMessageAsString(p)) }
                .or_else(|_| unsafe { take_pwstr(|p| args.WebMessageAsJson(p)) })
                .unwrap_or_default();
            handle_page_message(&view_msg, raw, source);
        }
        Ok(())
    }));
    unsafe {
        webview
            .add_WebMessageReceived(&message_handler, &mut token)
            .map_err(|err| platform_err("订阅 WebMessageReceived 失败", err))?;
    }

    // 导航决策。
    let view_nav = view.clone();
    let nav_starting = NavigationStartingEventHandler::create(Box::new(move |_sender, args| {
        if let Some(args) = args {
            let uri = unsafe { take_pwstr(|p| args.Uri(p)) }.unwrap_or_default();
            let (id, security) = {
                let guard = view_nav.lock();
                (guard.id.clone(), guard.security.clone())
            };
            match Url::parse(&uri) {
                Ok(url) => match security.decide_navigation(&url) {
                    NavigationDecision::Allow => {
                        emit(
                            &view_nav,
                            WebviewEvent::LoadStarted {
                                id,
                                url: Some(uri.clone()),
                            },
                        );
                    }
                    NavigationDecision::OpenExternal { url } => {
                        unsafe {
                            let _ = args.SetCancel(true);
                        }
                        emit(&view_nav, WebviewEvent::OpenExternal { id, url });
                    }
                    NavigationDecision::Command { id: command } => {
                        unsafe {
                            let _ = args.SetCancel(true);
                        }
                        emit(
                            &view_nav,
                            WebviewEvent::NavigationBlocked {
                                id,
                                url: uri.clone(),
                                reason: format!("已拦截命令式 URI（{command}）"),
                            },
                        );
                    }
                    NavigationDecision::Block { reason } => {
                        unsafe {
                            let _ = args.SetCancel(true);
                        }
                        emit(
                            &view_nav,
                            WebviewEvent::NavigationBlocked {
                                id,
                                url: uri.clone(),
                                reason,
                            },
                        );
                    }
                },
                Err(_) => {
                    unsafe {
                        let _ = args.SetCancel(true);
                    }
                    emit(
                        &view_nav,
                        WebviewEvent::NavigationBlocked {
                            id,
                            url: uri.clone(),
                            reason: "无法解析的导航目标".into(),
                        },
                    );
                }
            }
        }
        Ok(())
    }));
    unsafe {
        webview
            .add_NavigationStarting(&nav_starting, &mut token)
            .map_err(|err| platform_err("订阅 NavigationStarting 失败", err))?;
    }

    // 加载完成。
    let view_done = view.clone();
    let nav_completed =
        NavigationCompletedEventHandler::create(Box::new(move |sender, args| {
            let id = view_done.lock().id.clone();
            let url = sender
                .and_then(|s| unsafe { take_pwstr(|p| s.Source(p)) }.ok())
                .unwrap_or_default();
            let (ok, status) = match args {
                Some(args) => unsafe {
                    let mut success = BOOL(0);
                    let _ = args.IsSuccess(&mut success);
                    let mut status = COREWEBVIEW2_WEB_ERROR_STATUS_UNKNOWN;
                    let _ = args.WebErrorStatus(&mut status);
                    (success.as_bool(), status)
                },
                None => (false, COREWEBVIEW2_WEB_ERROR_STATUS_UNKNOWN),
            };
            let error = if ok {
                None
            } else {
                Some(format!("WebView2 加载失败：{status:?}"))
            };
            emit(
                &view_done,
                WebviewEvent::LoadFinished {
                    id,
                    url,
                    ok,
                    error,
                },
            );
            Ok(())
        }));
    unsafe {
        webview
            .add_NavigationCompleted(&nav_completed, &mut token)
            .map_err(|err| platform_err("订阅 NavigationCompleted 失败", err))?;
    }

    // 文档标题。
    let view_title = view.clone();
    let id_title = id.clone();
    let title_handler = DocumentTitleChangedEventHandler::create(Box::new(move |sender, _args| {
        if let Some(webview) = sender {
            let title = unsafe { take_pwstr(|p| webview.DocumentTitle(p)) }.unwrap_or_default();
            if !title.is_empty() {
                emit(
                    &view_title,
                    WebviewEvent::DocumentTitle {
                        id: id_title.clone(),
                        title,
                    },
                );
            }
        }
        Ok(())
    }));
    unsafe {
        webview
            .add_DocumentTitleChanged(&title_handler, &mut token)
            .map_err(|err| platform_err("订阅 DocumentTitleChanged 失败", err))?;
    }

    // 新窗口请求：绝不弹窗，按导航策略处理。
    let view_new = view.clone();
    let new_window = NewWindowRequestedEventHandler::create(Box::new(move |sender, args| {
        let Some(args) = args else {
            return Ok(());
        };
        unsafe {
            let _ = args.SetHandled(true);
        }
        let uri = unsafe { take_pwstr(|p| args.Uri(p)) }.unwrap_or_default();
        let (id, security, fallback_webview) = {
            let guard = view_new.lock();
            (
                guard.id.clone(),
                guard.security.clone(),
                guard.webview.clone(),
            )
        };
        let target = sender.or(fallback_webview);
        match Url::parse(&uri) {
            Ok(url) => match security.decide_navigation(&url) {
                NavigationDecision::Allow => {
                    if let Some(target) = target {
                        if let Err(err) = unsafe { target.Navigate(&hstr(&uri)) } {
                            tracing::warn!("处理新窗口导航失败：{err}");
                        }
                    }
                }
                NavigationDecision::OpenExternal { url } => {
                    emit(&view_new, WebviewEvent::OpenExternal { id, url });
                }
                NavigationDecision::Command { id: command } => {
                    emit(
                        &view_new,
                        WebviewEvent::NavigationBlocked {
                            id,
                            url: uri.clone(),
                            reason: format!("已拦截命令式 URI（{command}）"),
                        },
                    );
                }
                NavigationDecision::Block { reason } => {
                    emit(
                        &view_new,
                        WebviewEvent::NavigationBlocked {
                            id,
                            url: uri.clone(),
                            reason,
                        },
                    );
                }
            },
            Err(_) => {
                emit(
                    &view_new,
                    WebviewEvent::NavigationBlocked {
                        id,
                        url: uri.clone(),
                        reason: "无法解析的弹窗目标".into(),
                    },
                );
            }
        }
        Ok(())
    }));
    unsafe {
        webview
            .add_NewWindowRequested(&new_window, &mut token)
            .map_err(|err| platform_err("订阅 NewWindowRequested 失败", err))?;
    }

    // 权限请求：按 PermissionPolicy 默认拒绝。
    let view_perm = view.clone();
    let permission = PermissionRequestedEventHandler::create(Box::new(move |_sender, args| {
        if let Some(args) = args {
            let mut raw_kind = COREWEBVIEW2_PERMISSION_KIND_UNKNOWN_PERMISSION;
            let _ = unsafe { args.PermissionKind(&mut raw_kind) };
            let kind = map_permission_kind(raw_kind);
            let security = view_perm.lock().security.clone();
            let allowed = security.allows_permission(&kind);
            unsafe {
                let state = if allowed {
                    COREWEBVIEW2_PERMISSION_STATE_ALLOW
                } else {
                    COREWEBVIEW2_PERMISSION_STATE_DENY
                };
                let _ = args.SetState(state);
            }
            if !allowed {
                tracing::info!(?kind, "已拒绝页面权限请求");
            }
        }
        Ok(())
    }));
    unsafe {
        webview
            .add_PermissionRequested(&permission, &mut token)
            .map_err(|err| platform_err("订阅 PermissionRequested 失败", err))?;
    }

    // 下载：默认一律禁止。
    let download = DownloadStartingEventHandler::create(Box::new(move |_sender, args| {
        if let Some(args) = args {
            unsafe {
                let _ = args.SetCancel(true);
                let _ = args.SetHandled(true);
            }
            tracing::warn!("已拦截页面下载请求");
        }
        Ok(())
    }));
    unsafe {
        match webview.cast::<ICoreWebView2_4>() {
            Ok(ext) => {
                let _ = ext.add_DownloadStarting(&download, &mut token);
            }
            Err(_) => tracing::debug!("当前 WebView2 版本不支持 DownloadStarting 事件"),
        }
    }

    // 渲染/浏览器进程异常。
    let view_proc = view.clone();
    let process_failed = ProcessFailedEventHandler::create(Box::new(move |_sender, args| {
        let id = view_proc.lock().id.clone();
        let (kind, detail) = match args {
            Some(args) => unsafe {
                let mut raw = COREWEBVIEW2_PROCESS_FAILED_KIND_UNKNOWN_PROCESS_EXITED;
                let _ = args.ProcessFailedKind(&mut raw);
                let description = match args.cast::<ICoreWebView2ProcessFailedEventArgs2>() {
                    Ok(ext) => take_pwstr(|p| ext.ProcessDescription(p)).unwrap_or_default(),
                    Err(_) => String::new(),
                };
                let kind = map_process_failure(raw);
                (
                    kind,
                    if description.is_empty() {
                        format!("{raw:?}")
                    } else {
                        format!("{raw:?}：{description}")
                    },
                )
            },
            None => (ProcessFailure::Unknown, "未知进程失败".into()),
        };
        emit(&view_proc, WebviewEvent::ProcessFailed { id, kind, detail });
        Ok(())
    }));
    unsafe {
        webview
            .add_ProcessFailed(&process_failed, &mut token)
            .map_err(|err| platform_err("订阅 ProcessFailed 失败", err))?;
    }

    // 本地资源请求：只允许经 ResourceMapper 白名单校验的路径。
    let view_res = view.clone();
    let env = shared_thread.lock().env.clone();
    if let Some(env) = env {
        let resource_handler =
            WebResourceRequestedEventHandler::create(Box::new(move |_sender, args| {
                let Some(args) = args else {
                    return Ok(());
                };
                let uri = match unsafe { args.Request() } {
                    Ok(request) => unsafe { take_pwstr(|p| request.Uri(p)) }.unwrap_or_default(),
                    Err(_) => String::new(),
                };
                let (scheme, mapper) = {
                    let guard = view_res.lock();
                    (guard.resources.scheme().to_string(), guard.resources.clone())
                };
                let (status, reason, headers, body): (i32, &str, String, Vec<u8>) =
                    match Url::parse(&uri) {
                        Ok(url) if url.scheme() == scheme => match mapper.resolve(&url) {
                            Ok(mut response) => {
                                let mut header_text = String::new();
                                for (name, value) in response.headers() {
                                    header_text.push_str(&format!("{name}: {value}\r\n"));
                                }
                                match response.bytes() {
                                    Ok(bytes) => (200, "OK", header_text, bytes.to_vec()),
                                    Err(err) => {
                                        tracing::warn!("读取本地资源 {uri} 失败：{err}");
                                        (
                                            500,
                                            "Internal Server Error",
                                            "Content-Type: text/plain; charset=utf-8\r\n"
                                                .to_string(),
                                            format!("资源读取失败：{err}").into_bytes(),
                                        )
                                    }
                                }
                            }
                            Err(err) => {
                                tracing::warn!("拒绝本地资源请求 {uri}：{err}");
                                (
                                    403,
                                    "Forbidden",
                                    "Content-Type: text/plain; charset=utf-8\r\n".to_string(),
                                    b"Forbidden".to_vec(),
                                )
                            }
                        },
                        _ => (
                            403,
                            "Forbidden",
                            "Content-Type: text/plain; charset=utf-8\r\n".to_string(),
                            b"Forbidden".to_vec(),
                        ),
                    };
                if let Ok(stream) = stream_from_bytes(&body) {
                    unsafe {
                        match env.CreateWebResourceResponse(
                            &stream,
                            status,
                            &hstr(reason),
                            &hstr(&headers),
                        ) {
                            Ok(response) => {
                                let _ = args.SetResponse(&response);
                            }
                            Err(err) => tracing::warn!("构造本地资源响应失败：{err}"),
                        }
                    }
                }
                Ok(())
            }));
        unsafe {
            webview
                .add_WebResourceRequested(&resource_handler, &mut token)
                .map_err(|err| platform_err("订阅 WebResourceRequested 失败", err))?;
        }
    }

    Ok(())
}

/// 处理页面发来的消息：来源校验 + 大小/嵌套校验。
fn handle_page_message(view: &Arc<Mutex<ViewShared>>, raw: String, source: String) {
    let (id, security, guard) = {
        let guard = view.lock();
        (
            guard.id.clone(),
            guard.security.clone(),
            guard.config.message_guard(),
        )
    };
    let origin = if source.is_empty() || source == "about:blank" {
        "null".to_string()
    } else {
        source
    };
    if let Err(err) = security.check_message_origin(&origin) {
        tracing::warn!(%origin, "丢弃来源非法的页面消息：{err}");
        return;
    }
    match guard.parse(&raw) {
        Ok(value) => emit(
            view,
            WebviewEvent::Message {
                id,
                message: PageMessage::new(value, origin),
            },
        ),
        Err(err) => tracing::warn!("丢弃非法页面消息：{err}"),
    }
}

fn map_permission_kind(kind: COREWEBVIEW2_PERMISSION_KIND) -> PermissionKind {
    if kind == COREWEBVIEW2_PERMISSION_KIND_CAMERA
        || kind == COREWEBVIEW2_PERMISSION_KIND_MICROPHONE
    {
        PermissionKind::Media
    } else if kind == COREWEBVIEW2_PERMISSION_KIND_CLIPBOARD_READ {
        PermissionKind::ClipboardRead
    } else if kind == COREWEBVIEW2_PERMISSION_KIND_GEOLOCATION {
        PermissionKind::Geolocation
    } else if kind == COREWEBVIEW2_PERMISSION_KIND_NOTIFICATIONS {
        PermissionKind::Notifications
    } else {
        PermissionKind::Other(format!("{kind:?}"))
    }
}

fn map_process_failure(kind: COREWEBVIEW2_PROCESS_FAILED_KIND) -> ProcessFailure {
    if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED {
        ProcessFailure::Browser
    } else if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_GPU_PROCESS_EXITED {
        ProcessFailure::Gpu
    } else if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED
        || kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE
        || kind == COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED
    {
        ProcessFailure::Renderer
    } else {
        ProcessFailure::Unknown
    }
}

/// 平台线程入口：处理发给某个实例的命令。
pub(crate) fn handle_command(shared: &Arc<Mutex<Shared>>, id: &WebviewId, envelope: Envelope) {
    let view = shared.lock().views.get(id).map(|entry| entry.shared.clone());
    let Some(view) = view else {
        envelope.fail(WebviewError::NotFound(id.to_string()));
        return;
    };

    let Envelope { command, reply } = envelope;
    match command {
        Command::LoadHtml(payload) => {
            let webview = view.lock().webview.clone();
            let Some(webview) = webview else {
                reply_with(reply, Err(WebviewError::Disposed(id.to_string())));
                return;
            };
            let result = unsafe { webview.NavigateToString(&hstr(&payload.html)) }
                .map(|_| Reply::Done)
                .map_err(|err| platform_err("加载 HTML 失败", err));
            reply_with(reply, result);
        }
        Command::Navigate(url) => {
            let webview = view.lock().webview.clone();
            let Some(webview) = webview else {
                reply_with(reply, Err(WebviewError::Disposed(id.to_string())));
                return;
            };
            let result = unsafe { webview.Navigate(&hstr(&url)) }
                .map(|_| Reply::Done)
                .map_err(|err| platform_err("导航失败", err));
            reply_with(reply, result);
        }
        Command::PostMessage(message) => {
            let webview = view.lock().webview.clone();
            let Some(webview) = webview else {
                reply_with(reply, Err(WebviewError::Disposed(id.to_string())));
                return;
            };
            let text = match message.to_json_string() {
                Ok(text) => text,
                Err(err) => {
                    reply_with(reply, Err(err));
                    return;
                }
            };
            let arg = match serde_json::to_string(&text) {
                Ok(arg) => arg,
                Err(err) => {
                    reply_with(reply, Err(WebviewError::Json(err)));
                    return;
                }
            };
            let script = format!(
                "window.__wencodeReceive && window.__wencodeReceive({arg});"
            );
            let completion = ExecuteScriptCompletedHandler::create(Box::new(|_, _| Ok(())));
            let result = unsafe { webview.ExecuteScript(&hstr(script), &completion) }
                .map(|_| Reply::Done)
                .map_err(|err| platform_err("投递页面消息失败", err));
            reply_with(reply, result);
        }
        Command::SetVisible(visible) => {
            let (controller, window, owns_window) = {
                let mut guard = view.lock();
                guard.visible = visible;
                (guard.controller.clone(), guard.window, guard.owns_window)
            };
            let mut result = Ok(Reply::Done);
            if let Some(controller) = controller {
                if let Err(err) = unsafe { controller.SetIsVisible(visible) } {
                    result = Err(platform_err("切换可见性失败", err));
                }
            }
            if owns_window && window != 0 {
                unsafe {
                    let _ = ShowWindow(
                        HWND(window as *mut c_void),
                        if visible { SW_SHOW } else { SW_HIDE },
                    );
                }
            }
            reply_with(reply, result);
        }
        Command::SetBounds(bounds) => {
            let controller = {
                let mut guard = view.lock();
                guard.bounds = bounds;
                guard.controller.clone()
            };
            let result = match controller {
                Some(controller) => {
                    apply_bounds(&controller, &bounds);
                    Ok(Reply::Done)
                }
                None => Err(WebviewError::Disposed(id.to_string())),
            };
            reply_with(reply, result);
        }
        Command::SetOptions(options) => {
            let options = *options;
            let (controller, webview, allow_devtools) = {
                let mut guard = view.lock();
                guard.options = options.clone();
                (
                    guard.controller.clone(),
                    guard.webview.clone(),
                    guard.config.runtime.allow_devtools,
                )
            };
            let mut result = Ok(Reply::Done);
            if let Some(controller) = controller {
                let _ = unsafe { controller.SetZoomFactor(options.zoom.clamp(0.25, 5.0)) };
                apply_background(&controller, &options);
            }
            if let Some(webview) = webview {
                if let Ok(settings) = unsafe { webview.Settings() } {
                    unsafe {
                        let _ = settings.SetIsScriptEnabled(options.enable_scripts);
                        let _ = settings.SetAreDefaultContextMenusEnabled(options.devtools);
                        let _ = settings
                            .SetAreDevToolsEnabled(options.devtools && allow_devtools);
                    }
                }
            } else {
                result = Err(WebviewError::Disposed(id.to_string()));
            }
            reply_with(reply, result);
        }
        Command::SetZoom(zoom) => {
            let controller = {
                let mut guard = view.lock();
                guard.options.zoom = zoom;
                guard.controller.clone()
            };
            let result = match controller {
                Some(controller) => unsafe { controller.SetZoomFactor(zoom.clamp(0.25, 5.0)) }
                    .map(|_| Reply::Done)
                    .map_err(|err| platform_err("设置缩放失败", err)),
                None => Err(WebviewError::Disposed(id.to_string())),
            };
            reply_with(reply, result);
        }
        Command::Focus => {
            let controller = view.lock().controller.clone();
            let result = match controller {
                Some(controller) => unsafe {
                    controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC)
                }
                .map(|_| Reply::Done)
                .map_err(|err| platform_err("请求焦点失败", err)),
                None => Err(WebviewError::Disposed(id.to_string())),
            };
            reply_with(reply, result);
        }
        Command::Reload { ignore_cache } => {
            let _ = ignore_cache;
            let webview = view.lock().webview.clone();
            let result = match webview {
                Some(webview) => unsafe { webview.Reload() }
                    .map(|_| Reply::Done)
                    .map_err(|err| platform_err("重新加载失败", err)),
                None => Err(WebviewError::Disposed(id.to_string())),
            };
            reply_with(reply, result);
        }
        Command::Evaluate { script } => {
            let webview = view.lock().webview.clone();
            let Some(webview) = webview else {
                reply_with(reply, Err(WebviewError::Disposed(id.to_string())));
                return;
            };
            let reply = Arc::new(Mutex::new(reply));
            let reply_for_cb = reply.clone();
            let completion = ExecuteScriptCompletedHandler::create(Box::new(move |result, json| {
                let outcome = match result {
                    Ok(()) => Ok(Reply::Text(json)),
                    Err(err) => Err(platform_err("执行脚本失败", err)),
                };
                let tx = reply_for_cb.lock().take();
                reply_with(tx, outcome);
                Ok(())
            }));
            if let Err(err) = unsafe { webview.ExecuteScript(&hstr(&script), &completion) } {
                let tx = reply.lock().take();
                reply_with(tx, Err(platform_err("执行脚本失败", err)));
            }
        }
        Command::Suspend => {
            let (controller, webview) = {
                let mut guard = view.lock();
                guard.suspended = true;
                (guard.controller.clone(), guard.webview.clone())
            };
            if let Some(controller) = controller {
                let _ = unsafe { controller.SetIsVisible(false) };
            }
            if let Some(webview) = webview {
                match webview.cast::<ICoreWebView2_3>() {
                    Ok(ext) => {
                        let handler = TrySuspendCompletedHandler::create(Box::new(
                            |result, succeeded| {
                                if let Err(err) = result {
                                    tracing::debug!("WebView2 挂起请求失败：{err}");
                                } else {
                                    tracing::debug!(succeeded, "WebView2 挂起完成");
                                }
                                Ok(())
                            },
                        ));
                        if let Err(err) = unsafe { ext.TrySuspend(&handler) } {
                            tracing::debug!("TrySuspend 调用失败：{err}");
                        }
                    }
                    Err(err) => tracing::debug!("当前 WebView2 版本不支持 TrySuspend：{err}"),
                }
            }
            reply_with(reply, Ok(Reply::Done));
        }
        Command::Resume => {
            let (controller, webview, visible) = {
                let mut guard = view.lock();
                guard.suspended = false;
                (guard.controller.clone(), guard.webview.clone(), guard.visible)
            };
            if let Some(webview) = webview {
                if let Ok(ext) = webview.cast::<ICoreWebView2_3>() {
                    if let Err(err) = unsafe { ext.Resume() } {
                        tracing::debug!("WebView2 恢复失败：{err}");
                    }
                }
            }
            if let Some(controller) = controller {
                let _ = unsafe { controller.SetIsVisible(visible) };
            }
            reply_with(reply, Ok(Reply::Done));
        }
        Command::Close => {
            let view_id = view.lock().id.clone();
            shared.lock().views.remove(&view_id);
            close_view(&view, CloseReason::Host);
            reply_with(reply, Ok(Reply::Done));
        }
    }
}

/// 关闭单个实例的原生资源。
fn close_view(view: &Arc<Mutex<ViewShared>>, reason: CloseReason) {
    let (id, sink, controller, webview, bridge_id, window) = {
        let mut guard = view.lock();
        if guard.closed {
            return;
        }
        guard.closed = true;
        let window = if guard.owns_window && guard.window != 0 {
            Some(guard.window)
        } else {
            None
        };
        (
            guard.id.clone(),
            guard.sink.clone(),
            guard.controller.take(),
            guard.webview.take(),
            guard.bridge_script_id.take(),
            window,
        )
    };

    if let Some(webview) = webview {
        unsafe {
            let _ = webview.Stop();
            if let Some(script_id) = bridge_id {
                let _ = webview.RemoveScriptToExecuteOnDocumentCreated(&hstr(script_id));
            }
        }
    }
    if let Some(controller) = controller {
        unsafe {
            let _ = controller.Close();
        }
    }
    if let Some(window) = window {
        unsafe {
            let _ = DestroyWindow(HWND(window as *mut c_void));
        }
    }
    sink(WebviewEvent::Closed { id, reason });
}

/// 平台线程退出前关闭所有实例并释放复用的环境。
pub(crate) fn shutdown_all(shared: &Arc<Mutex<Shared>>) {
    let views: Vec<(WebviewId, Arc<Mutex<ViewShared>>)> = {
        let mut guard = shared.lock();
        guard
            .views
            .drain()
            .map(|(id, entry)| (id, entry.shared))
            .collect()
    };
    for (_id, view) in views {
        close_view(&view, CloseReason::OwnerShutdown);
    }
    let mut guard = shared.lock();
    guard.env = None;
    guard.pending_creates.clear();
}
