//! 专用 STA 平台线程：Win32 消息泵 + WebView2 环境复用。
//!
//! 线程间通过一个 `crossbeam_channel` 接收 [`ThreadMsg`]，发送方在投递后调用
//! `PostMessageW(WM_APP_WAKE)` 唤醒阻塞在 `GetMessageW` 上的消息循环。

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use crossbeam_channel::{Receiver, Sender};
use parking_lot::Mutex;
use tokio::sync::oneshot;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetWindowLongPtrW, PostMessageW, PostQuitMessage, RegisterClassW, SetWindowLongPtrW,
    TranslateMessage, GWLP_USERDATA, HWND_MESSAGE, MSG, WINDOW_EX_STYLE, WINDOW_STYLE,
    WM_APP, WM_CLOSE, WNDCLASSW,
};

use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    CoreWebView2CustomSchemeRegistration, CoreWebView2EnvironmentOptions,
    CreateCoreWebView2EnvironmentCompletedHandler,
};
use webview_core::dispatch::Envelope;
use webview_core::{NewWebview, Webview, WebviewError, WebviewId};

use crate::util::hstr;
use crate::view::{self, ViewEntry};

/// 唤醒平台线程的消息号。
pub(crate) const WM_APP_WAKE: u32 = WM_APP + 1;

/// 投递给平台线程的消息。
pub(crate) enum ThreadMsg {
    /// 创建 Webview。
    Create {
        /// 创建请求。
        request: NewWebview,
        /// 完成通知。
        reply: oneshot::Sender<webview_core::Result<Arc<dyn Webview>>>,
    },
    /// 向已有 Webview 发送命令。
    Command {
        /// 目标实例。
        id: WebviewId,
        /// 命令与完成通知。
        envelope: Envelope,
    },
    /// 关闭线程。
    Shutdown {
        /// 完成通知。
        reply: oneshot::Sender<()>,
    },
}

/// 待环境就绪后创建的请求。
pub(crate) struct PendingCreate {
    pub request: NewWebview,
    pub reply: oneshot::Sender<webview_core::Result<Arc<dyn Webview>>>,
}

/// 平台线程与其他线程共享的状态。
///
/// 所有字段只在平台线程上读写（闭包回调也在平台线程执行），
/// 用 `Mutex` 是为了让 COM 回调闭包满足 `Send + Sync` 约束，并不存在真实竞争。
pub(crate) struct Shared {
    /// 复用唯一的 WebView2 环境。
    pub env: Option<ICoreWebView2Environment>,
    /// 环境是否正在初始化。
    pub env_initializing: bool,
    /// 等待环境就绪的创建请求。
    pub pending_creates: Vec<PendingCreate>,
    /// 存活的 Webview。
    pub views: HashMap<WebviewId, ViewEntry>,
    /// 发送线程消息的通道（交给各 `WindowsWebview` 句柄）。
    pub tx: Sender<ThreadMsg>,
    /// 唤醒窗口句柄（`HWND` 整数值）。
    pub wake: isize,
}

impl Shared {
    pub(crate) fn new(tx: Sender<ThreadMsg>) -> Self {
        Self {
            env: None,
            env_initializing: false,
            pending_creates: Vec::new(),
            views: HashMap::new(),
            tx,
            wake: 0,
        }
    }
}

// SAFETY: `Shared` 中的 WebView2 COM 对象只在专用 STA 平台线程上访问；`Mutex` 只是
// 为了在回调闭包之间共享引用。唤醒消息可以安全地从任意线程通过 `PostMessageW` 发送。
unsafe impl Send for Shared {}

/// 唤醒平台线程处理排队的消息。
pub(crate) fn wake_thread(wake: isize) {
    if wake == 0 {
        return;
    }
    unsafe {
        let _ = PostMessageW(Some(HWND(wake as *mut std::ffi::c_void)), WM_APP_WAKE, WPARAM(0), LPARAM(0));
    }
}

struct ThreadCtx {
    shared: Arc<Mutex<Shared>>,
    rx: Receiver<ThreadMsg>,
}

thread_local! {
    /// 记录本线程当前是否正在执行 `pump`，防止重入。
    static IN_PUMP: RefCell<bool> = const { RefCell::new(false) };
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_APP_WAKE {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const ThreadCtx;
        if !ptr.is_null() {
            let ctx = &*ptr;
            // 防止处理命令时触发的嵌套消息泵再次进入。
            let already = IN_PUMP.with(|flag| flag.replace(true));
            if !already {
                pump(ctx);
                IN_PUMP.with(|flag| *flag.borrow_mut() = false);
            }
        }
        return LRESULT(0);
    }
    if msg == WM_CLOSE {
        // 仅用于 `Detached` 模式自建的顶层窗口；销毁窗口不退出平台线程。
        let _ = DestroyWindow(hwnd);
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn pump(ctx: &ThreadCtx) {
    loop {
        let Ok(message) = ctx.rx.try_recv() else {
            break;
        };
        match message {
            ThreadMsg::Create { request, reply } => handle_create(&ctx.shared, request, reply),
            ThreadMsg::Command { id, envelope } => view::handle_command(&ctx.shared, &id, envelope),
            ThreadMsg::Shutdown { reply } => {
                view::shutdown_all(&ctx.shared);
                let _ = reply.send(());
                unsafe { PostQuitMessage(0) };
                return;
            }
        }
    }
}

/// 平台线程入口。
pub(crate) fn run_platform_thread(
    ready: std::sync::mpsc::Sender<Result<isize, String>>,
    rx: Receiver<ThreadMsg>,
    _tx: Sender<ThreadMsg>,
    shared: Arc<Mutex<Shared>>,
) {
    unsafe {
        // WebView2 要求 STA；若线程已被初始化为其他模式则继续（COM 调用仍可工作）。
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);

        let module = match GetModuleHandleW(None) {
            Ok(module) => module,
            Err(err) => {
                let _ = ready.send(Err(format!("GetModuleHandleW 失败：{err}")));
                CoUninitialize();
                return;
            }
        };
        let class_name = w!("WenCodeWebviewThread");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: module.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&wc);
        let hwnd = match CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class_name,
            w!("WenCode Webview Thread"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(module.into()),
            None,
        ) {
            Ok(hwnd) => hwnd,
            Err(err) => {
                let _ = ready.send(Err(format!("创建消息窗口失败：{err}")));
                CoUninitialize();
                return;
            }
        };

        shared.lock().wake = hwnd.0 as isize;
        let ctx = Box::new(ThreadCtx { shared, rx });
        let ctx_ptr = Box::into_raw(ctx);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, ctx_ptr as isize);

        // 启动前可能已有排队的创建请求。
        pump(&*ctx_ptr);

        if ready.send(Ok(hwnd.0 as isize)).is_err() {
            // 调用方已放弃，直接退出。
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut ThreadCtx;
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        if !ptr.is_null() {
            drop(Box::from_raw(ptr));
        }
        CoUninitialize();
    }
}

/// 处理创建请求：环境未就绪时排队并触发一次环境初始化。
fn handle_create(
    shared: &Arc<Mutex<Shared>>,
    request: NewWebview,
    reply: oneshot::Sender<webview_core::Result<Arc<dyn Webview>>>,
) {
    let (has_env, initializing) = {
        let guard = shared.lock();
        (guard.env.is_some(), guard.env_initializing)
    };
    if has_env {
        view::start_controller(shared, request, reply);
        return;
    }
    shared.lock().pending_creates.push(PendingCreate { request, reply });
    if !initializing {
        begin_env_creation(shared);
    }
}

/// 默认用户数据目录：`%LOCALAPPDATA%\WenCode\WebView2`。
fn default_data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("WenCode").join("WebView2")
}

/// 开始创建 WebView2 环境（整个后端只执行一次）。
fn begin_env_creation(shared: &Arc<Mutex<Shared>>) {
    // 从第一个待创建请求中读取配置。
    let (scheme, data_dir, runtime_path, args, user_agent) = {
        let mut guard = shared.lock();
        let Some(first) = guard.pending_creates.first() else {
            return;
        };
        let config = &first.request.config;
        let values = (
            config.scheme.clone(),
            config
                .runtime
                .data_dir
                .clone()
                .unwrap_or_else(default_data_dir),
            config.runtime.runtime_path.clone(),
            config.runtime.additional_args.join(" "),
            config.runtime.user_agent.clone(),
        );
        guard.env_initializing = true;
        values
    };
    let _ = user_agent;

    if let Err(err) = std::fs::create_dir_all(&data_dir) {
        fail_pending(
            shared,
            format!("无法创建 WebView2 用户数据目录 {}：{err}", data_dir.display()),
        );
        return;
    }

    let options = CoreWebView2EnvironmentOptions::default();
    unsafe {
        if !args.is_empty() {
            options.set_additional_browser_arguments(args);
        }
        // 把自定义协议注册为安全协议，并声明带 authority 组件（host 即 Webview ID）。
        let registration = CoreWebView2CustomSchemeRegistration::new(scheme);
        registration.set_treat_as_secure(true);
        registration.set_has_authority_component(true);
        options.set_scheme_registrations(vec![Some(registration.into())]);
    }

    let shared_for_handler = shared.clone();
    let handler = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
        move |result, env| {
            let pending: Vec<PendingCreate> = {
                let mut guard = shared_for_handler.lock();
                guard.env_initializing = false;
                std::mem::take(&mut guard.pending_creates)
            };
            match (result, env) {
                (Ok(()), Some(env)) => {
                    tracing::info!("WebView2 环境已创建（复用浏览器进程）");
                    shared_for_handler.lock().env = Some(env);
                    for item in pending {
                        view::start_controller(&shared_for_handler, item.request, item.reply);
                    }
                }
                (Err(err), _) => {
                    let message = format!("创建 WebView2 环境失败：{err}");
                    tracing::error!("{message}");
                    for item in pending {
                        let _ = item.reply.send(Err(WebviewError::BackendUnavailable(
                            message.clone(),
                        )));
                    }
                }
                (Ok(()), None) => {
                    let message = "创建 WebView2 环境失败：未返回环境对象".to_string();
                    tracing::error!("{message}");
                    for item in pending {
                        let _ = item.reply.send(Err(WebviewError::BackendUnavailable(
                            message.clone(),
                        )));
                    }
                }
            }
            Ok(())
        },
    ));

    let folder_h: Option<HSTRING> = runtime_path.map(|p| hstr(p.to_string_lossy()));
    let folder_ptr = folder_h
        .as_ref()
        .map(|h| PCWSTR(h.as_ptr()))
        .unwrap_or(PCWSTR::null());
    let dir_h = hstr(data_dir.to_string_lossy());

    let call = unsafe {
        let opts: ICoreWebView2EnvironmentOptions = options.into();
        CreateCoreWebView2EnvironmentWithOptions(folder_ptr, PCWSTR(dir_h.as_ptr()), &opts, &handler)
    };
    if let Err(err) = call {
        fail_pending(shared, format!("启动 WebView2 环境创建失败：{err}"));
    }
}

fn fail_pending(shared: &Arc<Mutex<Shared>>, message: String) {
    let pending: Vec<PendingCreate> = {
        let mut guard = shared.lock();
        guard.env_initializing = false;
        std::mem::take(&mut guard.pending_creates)
    };
    for item in pending {
        let _ = item
            .reply
            .send(Err(WebviewError::BackendUnavailable(message.clone())));
    }
}
