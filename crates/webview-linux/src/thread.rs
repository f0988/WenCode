//! 专用 GTK 平台线程：主循环、共享 `WebContext` 与多 Webview 实例登记。
//!
//! GTK / WebKitGTK 的所有对象都只在平台线程上创建和访问。其他线程通过
//! `crossbeam_channel` 把 [`ThreadMsg`] 交给分发线程，分发线程再用
//! `glib::MainContext::invoke` 把消息投递到 GTK 主循环执行。

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use crossbeam_channel::{Receiver, Sender};
use glib::MainContext;
use tokio::sync::oneshot;

use webview_core::backend::{CloseReason, Webview};
use webview_core::dispatch::{Command, Envelope, Reply};
use webview_core::error::{Result, WebviewError};
use webview_core::types::WebviewId;
use webview_core::NewWebview;

use webkit2gtk::{SecurityManagerExt, WebContext, WebContextExt};

use crate::backend::LinuxWebview;
use crate::view::{self, GtkView};

/// 投递给平台线程的消息。
pub(crate) enum ThreadMsg {
    /// 创建 Webview；`tx` 交给新句柄用于后续命令。
    Create {
        request: NewWebview,
        tx: Sender<ThreadMsg>,
        reply: oneshot::Sender<Result<Arc<dyn Webview>>>,
    },
    /// 向已有 Webview 投递命令。
    Command {
        id: WebviewId,
        envelope: Envelope,
    },
    /// 关闭平台线程并释放所有原生资源。
    Shutdown {
        reply: oneshot::Sender<()>,
    },
}

/// 平台线程句柄。
pub(crate) struct ThreadHandle {
    pub(crate) tx: Sender<ThreadMsg>,
    pub(crate) join: Option<std::thread::JoinHandle<()>>,
}

/// 平台线程上存活的原生对象。
struct Registry {
    context: Option<WebContext>,
    scheme: Option<String>,
    views: HashMap<WebviewId, GtkView>,
}

impl Registry {
    fn new() -> Self {
        Self {
            context: None,
            scheme: None,
            views: HashMap::new(),
        }
    }

    /// 首次调用时创建共享 `WebContext` 并注册自定义协议；后续调用校验协议一致。
    fn ensure_context(&mut self, scheme: &str) -> Result<WebContext> {
        if let Some(context) = self.context.as_ref() {
            if self.scheme.as_deref() == Some(scheme) {
                return Ok(context.clone());
            }
            return Err(WebviewError::InvalidArgument(format!(
                "Linux 后端已注册自定义协议 {}，不能切换为 {scheme}",
                self.scheme.as_deref().unwrap_or("?")
            )));
        }

        let context = WebContext::new();
        if let Some(manager) = context.security_manager() {
            manager.register_uri_scheme_as_secure(scheme);
            manager.register_uri_scheme_as_cors_enabled(scheme);
        }
        context.register_uri_scheme(scheme, view::serve_resource);
        self.scheme = Some(scheme.to_string());
        self.context = Some(context.clone());
        Ok(context)
    }

    fn close_all(&mut self) {
        let views: Vec<GtkView> = self.views.drain().map(|(_, view)| view).collect();
        for mut view in views {
            let _ = view.teardown();
        }
    }
}

thread_local! {
    static REGISTRY: RefCell<Option<Registry>> = RefCell::new(None);
    static MAIN_LOOP: RefCell<Option<glib::MainLoop>> = RefCell::new(None);
}

/// 平台线程入口。
pub(crate) fn run_platform_thread(
    ready: std::sync::mpsc::Sender<std::result::Result<(), String>>,
    rx: Receiver<ThreadMsg>,
) {
    if let Err(err) = gtk::init() {
        let _ = ready.send(Err(format!("初始化 GTK 失败：{err}")));
        return;
    }

    let main_context = MainContext::default();
    let main_loop = glib::MainLoop::new(Some(&main_context), false);
    MAIN_LOOP.with(|cell| *cell.borrow_mut() = Some(main_loop));
    REGISTRY.with(|cell| *cell.borrow_mut() = Some(Registry::new()));

    // 分发线程阻塞在通道上，把消息用 `invoke` 调进 GTK 主循环。
    let dispatch_context = main_context.clone();
    let dispatcher = std::thread::Builder::new()
        .name("wencode-webkitgtk-dispatch".into())
        .spawn(move || {
            let mut saw_shutdown = false;
            while let Ok(message) = rx.recv() {
                let shutdown = matches!(message, ThreadMsg::Shutdown { .. });
                let context = dispatch_context.clone();
                let _ = context.invoke(move || handle_message(message));
                if shutdown {
                    saw_shutdown = true;
                    break;
                }
            }
            if !saw_shutdown {
                // 命令通道已关闭但没有显式 Shutdown：主动退出主循环，避免线程泄漏。
                let context = MainContext::default();
                let _ = context.invoke(|| {
                    MAIN_LOOP.with(|cell| {
                        if let Some(main_loop) = cell.borrow().as_ref() {
                            main_loop.quit();
                        }
                    });
                });
            }
        })
        .ok();

    if ready.send(Ok(())).is_err() {
        // 调用方已经放弃启动：清理并退出（主循环尚未运行）。
        let registry = REGISTRY.with(|cell| cell.borrow_mut().take());
        if let Some(mut registry) = registry {
            registry.close_all();
        }
        return;
    }

    MAIN_LOOP.with(|cell| {
        if let Some(main_loop) = cell.borrow().as_ref() {
            main_loop.run();
        }
    });

    // 正常退出路径通常已在 Shutdown 消息里清理；这里再做一次防御性清理。
    let leftover = REGISTRY.with(|cell| cell.borrow_mut().take());
    if let Some(mut registry) = leftover {
        registry.close_all();
    }
    if let Some(dispatcher) = dispatcher {
        let _ = dispatcher.join();
    }
    MAIN_LOOP.with(|cell| {
        let _ = cell.borrow_mut().take();
    });
}

fn handle_message(message: ThreadMsg) {
    match message {
        ThreadMsg::Create {
            request,
            tx,
            reply,
        } => {
            let result = create_inner(request, tx);
            let _ = reply.send(result);
        }
        ThreadMsg::Command { id, envelope } => dispatch_command(id, envelope),
        ThreadMsg::Shutdown { reply } => {
            let registry = REGISTRY.with(|cell| cell.borrow_mut().take());
            if let Some(mut registry) = registry {
                registry.close_all();
            }
            let _ = reply.send(());
            MAIN_LOOP.with(|cell| {
                if let Some(main_loop) = cell.borrow().as_ref() {
                    main_loop.quit();
                }
            });
        }
    }
}

fn create_inner(request: NewWebview, tx: Sender<ThreadMsg>) -> Result<Arc<dyn Webview>> {
    let scheme = request.config.scheme.clone();
    let context = REGISTRY.with(|cell| {
        let mut guard = cell.borrow_mut();
        let registry = guard
            .as_mut()
            .ok_or_else(|| WebviewError::Disposed("GTK 平台线程未初始化".into()))?;
        registry.ensure_context(&scheme)
    })?;

    let (view, closed) = view::create_view(request, &context)?;
    let id = view.id().clone();
    let mut slot = Some(view);
    let mut handle: Option<Arc<dyn Webview>> = None;

    REGISTRY.with(|cell| {
        if let Some(registry) = cell.borrow_mut().as_mut() {
            if let Some(view) = slot.take() {
                registry.views.insert(id.clone(), view);
                handle = Some(Arc::new(LinuxWebview::new(id.clone(), tx, closed)));
            }
        }
    });

    if let Some(mut view) = slot {
        // 注册表在创建期间被关闭：清理刚创建的原生资源。
        let _ = view.teardown();
        return Err(WebviewError::Disposed("GTK 平台线程已关闭".into()));
    }
    handle.ok_or_else(|| WebviewError::ChannelClosed)
}

fn dispatch_command(id: WebviewId, envelope: Envelope) {
    let Envelope { command, reply } = envelope;

    if matches!(command, Command::Close) {
        let removed = REGISTRY.with(|cell| {
            cell.borrow_mut()
                .as_mut()
                .and_then(|registry| registry.views.remove(&id))
        });
        match removed {
            Some(mut view) => {
                let _ = view.teardown();
                respond(reply, Ok(Reply::Done));
            }
            None => respond(reply, Err(WebviewError::NotFound(id.to_string()))),
        }
        return;
    }

    let exists = REGISTRY.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|registry| registry.views.contains_key(&id))
            .unwrap_or(false)
    });
    if !exists {
        respond(reply, Err(WebviewError::NotFound(id.to_string())));
        return;
    }

    REGISTRY.with(|cell| {
        let mut guard = cell.borrow_mut();
        let registry = guard
            .as_mut()
            .expect("GTK 平台线程注册表已初始化");
        let view = registry
            .views
            .get_mut(&id)
            .expect("视图存在性已检查");
        view.handle_command(command, reply);
    });
}

/// 由后端自身触发关闭（例如用户关闭独立窗口）。
pub(crate) fn close_view(id: &WebviewId, reason: CloseReason) {
    let removed = REGISTRY.with(|cell| {
        cell.borrow_mut()
            .as_mut()
            .and_then(|registry| registry.views.remove(id))
    });
    if let Some(mut view) = removed {
        view.close_with_event(reason);
    }
}

fn respond(reply: Option<oneshot::Sender<Result<Reply>>>, result: Result<Reply>) {
    if let Some(tx) = reply {
        let _ = tx.send(result);
    }
}
