//! macOS 后端入口：运行时探测、主线程调度、创建与关闭。
//!
//! WKWebView 必须运行在进程主线程上，因此本后端不创建专用线程，而是把每条
//! 命令通过 [`crate::main_thread::spawn_main`] 投递到主队列，再用 `oneshot`
//! 异步等待结果。宿主进程需要在主线程调用 [`crate::run_main_loop`]。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;

use webview_core::backend::{
    Availability, BackendCapabilities, BackendDescriptor, Webview, WebviewBackend,
};
use webview_core::error::{Result, WebviewError};
use webview_core::message::WebviewMessage;
use webview_core::types::{BackendKind, Bounds, HtmlPayload, WebviewId, WebviewOptions};
use webview_core::NewWebview;

use crate::ffi;
use crate::main_thread;
use crate::util;
use crate::view::{self, LoadSource, ViewShared};

/// macOS 平台后端（WKWebView）。
///
/// 后端本身不持有浏览器环境：WKWebView 使用系统共享的 WebKit 进程与默认
/// `WKProcessPool`，无需显式初始化。真正的视图在调用 [`WebviewBackend::create`]
/// 时于主线程按需创建。
pub struct MacosBackend {
    shutdown: AtomicBool,
}

impl Default for MacosBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl MacosBackend {
    /// 创建后端实例。
    pub fn new() -> Self {
        Self {
            shutdown: AtomicBool::new(false),
        }
    }
}

#[async_trait]
impl WebviewBackend for MacosBackend {
    fn descriptor(&self) -> BackendDescriptor {
        BackendDescriptor {
            kind: BackendKind::MacOs,
            name: "WKWebView",
            capabilities: BackendCapabilities {
                custom_scheme: true,
                script_message: true,
                suspend: true,
                zoom: true,
                transparent: true,
                devtools: true,
                screenshot: false,
                csp: true,
            },
        }
    }

    async fn probe(&self) -> Availability {
        util::detect_wkwebview()
    }

    async fn create(&self, request: NewWebview) -> Result<Arc<dyn Webview>> {
        if self.shutdown.load(Ordering::Acquire) {
            return Err(WebviewError::Disposed(
                "macOS Webview 后端已关闭".to_string(),
            ));
        }
        if !request.parent.matches(BackendKind::MacOs) {
            return Err(WebviewError::InvalidArgument(format!(
                "macOS 后端不支持该宿主类型：{:?}",
                request.parent
            )));
        }

        let config = request.config.clone();

        // 最低系统版本检查（仅在能获取到版本号时进行）。
        if let Some(min_version) = config.runtime.min_version.as_deref() {
            if let Some(version) = util::runtime_version() {
                if util::version_less(&version, min_version) {
                    return Err(WebviewError::BackendUnavailable(format!(
                        "macOS 版本过低（{version}，需要至少 {min_version}）"
                    )));
                }
            }
        }

        let timeout = config.create_timeout;
        let shared = match tokio::time::timeout(
            timeout,
            main_thread::spawn_main(move || view::create_view(request)),
        )
        .await
        {
            Ok(Ok(Ok(shared))) => shared,
            Ok(Ok(Err(err))) => return Err(err),
            Ok(Err(err)) => return Err(err),
            Err(_) => return Err(WebviewError::Timeout(timeout)),
        };
        Ok(Arc::new(MacWebview { shared }))
    }

    async fn shutdown(&self) -> Result<()> {
        self.shutdown.store(true, Ordering::Release);
        // 视图随管理器销毁；这里只需拒绝后续创建请求。
        Ok(())
    }
}

fn disposed(shared: &ViewShared) -> WebviewError {
    WebviewError::Disposed(format!("Webview {} 已关闭", shared.id))
}

/// 单个 macOS Webview 的异步句柄。
pub(crate) struct MacWebview {
    shared: Arc<ViewShared>,
}

impl MacWebview {
    async fn on_main<T, F>(&self, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(Arc<ViewShared>) -> Result<T> + Send + 'static,
    {
        if self.shared.closed.load(Ordering::Acquire) {
            return Err(disposed(&self.shared));
        }
        let shared = self.shared.clone();
        main_thread::spawn_main(move || f(shared)).await?
    }
}

impl Drop for MacWebview {
    fn drop(&mut self) {
        if self.shared.closed.load(Ordering::Acquire) {
            return;
        }
        let shared = self.shared.clone();
        main_thread::spawn_main_detached(move || {
            if !shared.closed.swap(true, Ordering::AcqRel) {
                view::mark_closed(&shared);
                view::destroy_native_handle(&shared);
            }
        });
    }
}

#[async_trait]
impl Webview for MacWebview {
    fn id(&self) -> &WebviewId {
        &self.shared.id
    }

    fn kind(&self) -> BackendKind {
        BackendKind::MacOs
    }

    fn is_closed(&self) -> bool {
        self.shared.closed.load(Ordering::Acquire)
    }

    async fn load_html(&self, payload: HtmlPayload) -> Result<()> {
        self.on_main(move |shared| {
            {
                let mut state = shared.state.lock();
                if state.closed {
                    return Err(disposed(&shared));
                }
                state.last_source = Some(LoadSource::Html(payload.clone()));
                if state.suspended {
                    return Ok(());
                }
            }
            let handle = shared.current_handle();
            if handle.is_null() {
                return Ok(());
            }
            view::load_html_now(&shared, handle, &payload)
        })
        .await
    }

    async fn navigate(&self, url: &str) -> Result<()> {
        let url = url.to_string();
        self.on_main(move |shared| {
            {
                let mut state = shared.state.lock();
                if state.closed {
                    return Err(disposed(&shared));
                }
                state.last_source = Some(LoadSource::Url(url.clone()));
                if state.suspended {
                    return Ok(());
                }
            }
            let handle = shared.current_handle();
            if handle.is_null() {
                return Ok(());
            }
            view::load_url_now(handle, &url)
        })
        .await
    }

    async fn post_message(&self, message: WebviewMessage) -> Result<()> {
        let json = message.to_json_string()?;
        self.on_main(move |shared| {
            let handle = {
                let state = shared.state.lock();
                if state.closed {
                    return Err(disposed(&shared));
                }
                if state.suspended {
                    return Ok(());
                }
                shared.current_handle()
            };
            if handle.is_null() {
                return Ok(());
            }
            unsafe {
                ffi::wencode_wk_post_message(handle, json.as_ptr() as *const _, json.len());
            }
            Ok(())
        })
        .await
    }

    async fn set_visible(&self, visible: bool) -> Result<()> {
        self.on_main(move |shared| {
            {
                let mut state = shared.state.lock();
                if state.closed {
                    return Err(disposed(&shared));
                }
                state.visible = visible;
            }
            let handle = shared.current_handle();
            if !handle.is_null() {
                unsafe { ffi::wencode_wk_set_visible(handle, if visible { 1 } else { 0 }) };
            }
            (shared.event_sink)(webview_core::backend::WebviewEvent::VisibilityChanged {
                id: shared.id.clone(),
                visible,
            });
            Ok(())
        })
        .await
    }

    async fn set_bounds(&self, bounds: Bounds) -> Result<()> {
        self.on_main(move |shared| {
            {
                let mut state = shared.state.lock();
                if state.closed {
                    return Err(disposed(&shared));
                }
                state.bounds = bounds;
            }
            let handle = shared.current_handle();
            if !handle.is_null() {
                unsafe {
                    ffi::wencode_wk_set_bounds(
                        handle,
                        bounds.x as f64,
                        bounds.y as f64,
                        bounds.width as f64,
                        bounds.height as f64,
                    )
                };
            }
            Ok(())
        })
        .await
    }

    async fn set_options(&self, options: WebviewOptions) -> Result<()> {
        self.on_main(move |shared| {
            {
                let mut state = shared.state.lock();
                if state.closed {
                    return Err(disposed(&shared));
                }
                shared.mapper.set_roots(&options.local_resource_roots);
                state.options = options;
            }
            let handle = shared.current_handle();
            if !handle.is_null() {
                // 在锁外应用原生选项，避免回调重入时死锁。
                let options = shared.state.lock().options.clone();
                let rgba = if options.transparent {
                    webview_core::types::Rgba::TRANSPARENT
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
                    ffi::wencode_wk_set_scripts_enabled(
                        handle,
                        if options.enable_scripts { 1 } else { 0 },
                    );
                }
            }
            Ok(())
        })
        .await
    }

    async fn set_zoom(&self, zoom: f64) -> Result<()> {
        self.on_main(move |shared| {
            {
                let mut state = shared.state.lock();
                if state.closed {
                    return Err(disposed(&shared));
                }
                state.options.zoom = zoom;
            }
            let handle = shared.current_handle();
            if !handle.is_null() {
                unsafe { ffi::wencode_wk_set_zoom(handle, zoom) };
            }
            Ok(())
        })
        .await
    }

    async fn focus(&self) -> Result<()> {
        self.on_main(move |shared| {
            let handle = shared.current_handle();
            if !handle.is_null() {
                unsafe { ffi::wencode_wk_focus(handle) };
            }
            Ok(())
        })
        .await
    }

    async fn reload(&self, ignore_cache: bool) -> Result<()> {
        self.on_main(move |shared| {
            let state = shared.state.lock();
            if state.closed {
                return Err(disposed(&shared));
            }
            if state.suspended {
                return Err(WebviewError::Disposed(format!(
                    "Webview {} 已挂起，无法重新加载",
                    shared.id
                )));
            }
            drop(state);
            let handle = shared.current_handle();
            if !handle.is_null() {
                unsafe { ffi::wencode_wk_reload(handle, if ignore_cache { 1 } else { 0 }) };
            }
            Ok(())
        })
        .await
    }

    async fn evaluate(&self, script: &str) -> Result<Option<String>> {
        let script = script.to_string();
        let receiver = self
            .on_main(move |shared| {
                let handle = shared.current_handle();
                if handle.is_null() {
                    let state = shared.state.lock();
                    if state.closed {
                        return Err(disposed(&shared));
                    }
                    return Err(WebviewError::Disposed(format!(
                        "Webview {} 已挂起，无法执行脚本",
                        shared.id
                    )));
                }
                view::start_evaluate(&shared, handle, &script)
            })
            .await?;

        let reply = match tokio::time::timeout(Duration::from_secs(30), receiver).await {
            Ok(Ok(result)) => result?,
            Ok(Err(_)) => return Err(WebviewError::ChannelClosed),
            Err(_) => {
                return Err(WebviewError::Timeout(Duration::from_secs(30)));
            }
        };
        match reply {
            webview_core::dispatch::Reply::Text(text) => Ok(Some(text)),
            webview_core::dispatch::Reply::Value(value) => Ok(Some(value.to_string())),
            webview_core::dispatch::Reply::Done => Ok(None),
        }
    }

    async fn suspend(&self) -> Result<()> {
        self.on_main(move |shared| {
            {
                let mut state = shared.state.lock();
                if state.closed {
                    return Err(disposed(&shared));
                }
                if state.suspended {
                    return Ok(());
                }
                state.suspended = true;
            }
            // 挂起会销毁 WKWebView，所有等待中的脚本执行都不会再有回调。
            view::fail_pending(&shared, &format!("Webview {} 已挂起", shared.id));
            view::destroy_native_handle(&shared);
            tracing::debug!(webview = %shared.id, "macOS Webview 已挂起并释放原生视图");
            Ok(())
        })
        .await
    }

    async fn resume(&self) -> Result<()> {
        self.on_main(move |shared| {
            let (bounds, visible, source) = {
                let mut state = shared.state.lock();
                if state.closed {
                    return Err(disposed(&shared));
                }
                if !state.suspended && !shared.current_handle().is_null() {
                    return Ok(());
                }
                state.suspended = false;
                (state.bounds, state.visible, state.last_source.clone())
            };

            let handle = match view::create_native(&shared, bounds) {
                Ok(handle) => handle,
                Err(err) => {
                    shared.state.lock().suspended = true;
                    return Err(err);
                }
            };
            shared
                .handle
                .store(handle as usize, std::sync::atomic::Ordering::Release);
            view::apply_native_options(&shared, handle);
            if !visible {
                unsafe { ffi::wencode_wk_set_visible(handle, 0) };
            }
            if let Some(source) = source {
                if let Err(err) = view::load_source_now(&shared, handle, &source) {
                    // 加载失败时保留视图，调用方会收到错误；下次 resume 可重试。
                    return Err(err);
                }
            }
            tracing::debug!(webview = %shared.id, "macOS Webview 已从挂起状态恢复");
            Ok(())
        })
        .await
    }

    async fn close(&self) -> Result<()> {
        self.on_main(move |shared| {
            if shared.closed.swap(true, Ordering::AcqRel) {
                return Ok(());
            }
            view::mark_closed(&shared);
            view::destroy_native_handle(&shared);
            (shared.event_sink)(webview_core::backend::WebviewEvent::Closed {
                id: shared.id.clone(),
                reason: webview_core::backend::CloseReason::Host,
            });
            Ok(())
        })
        .await
    }
}
