//! GTK / WebKitGTK 视图：控件创建、命令执行、事件桥接与自定义协议资源服务。

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use gio::prelude::*;
use gtk::gdk;
use gtk::prelude::*;
use javascriptcore::ValueExt as _;
use parking_lot::Mutex as ParkingMutex;
use tokio::sync::oneshot;
use url::Url;

use webkit2gtk::{
    LoadEvent, NavigationPolicyDecision, NavigationPolicyDecisionExt, PermissionRequestExt,
    PolicyDecisionExt, PolicyDecisionType, SettingsExt, URISchemeRequest, URISchemeRequestExt,
    URIRequestExt, UserContentInjectedFrames, UserContentManager, UserContentManagerExt,
    UserScript, UserScriptInjectionTime, WebContext, WebView, WebViewExt, WebViewExtManual,
};

use webview_core::backend::{CloseReason, EventSink, ProcessFailure, WebviewEvent};
use webview_core::config::WebviewConfig;
use webview_core::dispatch::{Command, Reply};
use webview_core::error::{Result, WebviewError};
use webview_core::message::PageMessage;
use webview_core::resource::ResourceMapper;
use webview_core::security::{NavigationDecision, PermissionKind};
use webview_core::types::{HtmlPayload, ParentWindow, WebviewId, WebviewOptions};
use webview_core::{NewWebview, WebviewMessage};

/// 页面脚本消息处理器名称（`window.webkit.messageHandlers.wencode`）。
const HANDLER_NAME: &str = "wencode";

/// 注入页面的原生桥接脚本。
///
/// * 暴露 `window.webview.postMessage(text)`，供 VS Code 兼容脚本回传 JSON 文本；
/// * 定义 `window.__wencodeReceive(json)`，把宿主消息转换为标准 `MessageEvent`。
const BRIDGE_SCRIPT: &str = r#"(function () {
  if (window.__wencodeLinuxBridge) { return; }
  window.__wencodeLinuxBridge = true;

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
enum LoadSource {
    Html(HtmlPayload),
    Url(String),
}

struct ViewState {
    closed: bool,
    suspended: bool,
    pending_evals: HashMap<u64, oneshot::Sender<Result<Reply>>>,
    next_eval_id: u64,
    last_load_error: Option<String>,
    last_source: Option<LoadSource>,
}

/// 单个 Webview 的 GTK/WebKitGTK 原生对象集合。
pub(crate) struct GtkView {
    id: WebviewId,
    webview: WebView,
    container: gtk::Fixed,
    window: Option<gtk::Window>,
    options: WebviewOptions,
    visible: bool,
    mapper: ResourceMapper,
    config: Arc<WebviewConfig>,
    event_sink: EventSink,
    closed: Arc<AtomicBool>,
    state: Rc<RefCell<ViewState>>,
}

impl GtkView {
    pub(crate) fn id(&self) -> &WebviewId {
        &self.id
    }

    /// 执行一条来自核心层的命令；`reply` 由需要异步完成的命令（如 `evaluate`）保留。
    pub(crate) fn handle_command(
        &mut self,
        command: Command,
        reply: Option<oneshot::Sender<Result<Reply>>>,
    ) {
        match command {
            Command::LoadHtml(payload) => {
                self.state.borrow_mut().last_source = Some(LoadSource::Html(payload.clone()));
                self.webview.load_html(&payload.html, payload.base.as_deref());
                respond(reply, Ok(Reply::Done));
            }
            Command::Navigate(url) => {
                self.state.borrow_mut().last_source = Some(LoadSource::Url(url.clone()));
                self.webview.load_uri(&url);
                respond(reply, Ok(Reply::Done));
            }
            Command::PostMessage(message) => {
                let result = self.post_message(message);
                respond(reply, result.map(|_| Reply::Done));
            }
            Command::SetVisible(visible) => {
                self.set_visible(visible);
                respond(reply, Ok(Reply::Done));
            }
            Command::SetBounds(bounds) => {
                self.apply_bounds(bounds);
                respond(reply, Ok(Reply::Done));
            }
            Command::SetOptions(options) => {
                self.apply_options(*options);
                respond(reply, Ok(Reply::Done));
            }
            Command::SetZoom(zoom) => {
                self.options.zoom = zoom;
                self.webview.set_zoom_level(zoom);
                respond(reply, Ok(Reply::Done));
            }
            Command::Focus => {
                self.webview.grab_focus();
                respond(reply, Ok(Reply::Done));
            }
            Command::Reload { ignore_cache } => {
                if ignore_cache {
                    self.webview.reload_bypass_cache();
                } else {
                    self.webview.reload();
                }
                respond(reply, Ok(Reply::Done));
            }
            Command::Evaluate { script } => self.evaluate(script, reply),
            Command::Suspend => {
                let terminate = {
                    let mut state = self.state.borrow_mut();
                    if state.suspended {
                        false
                    } else {
                        state.suspended = true;
                        true
                    }
                };
                if terminate {
                    self.webview.terminate_web_process();
                }
                respond(reply, Ok(Reply::Done));
            }
            Command::Resume => {
                let was_suspended = {
                    let mut state = self.state.borrow_mut();
                    let was = state.suspended;
                    state.suspended = false;
                    was
                };
                if was_suspended {
                    let source = self.state.borrow().last_source.clone();
                    match source {
                        Some(LoadSource::Html(payload)) => {
                            self.webview.load_html(&payload.html, payload.base.as_deref());
                        }
                        Some(LoadSource::Url(url)) => {
                            self.webview.load_uri(&url);
                        }
                        None => {}
                    }
                }
                respond(reply, Ok(Reply::Done));
            }
            Command::Close => {
                // Close 由 thread 层在移除视图前直接处理，这里只做兜底。
                respond(reply, Ok(Reply::Done));
            }
        }
    }

    fn post_message(&self, message: WebviewMessage) -> Result<()> {
        let json = message.to_json_string()?;
        // 作为 JS 字符串字面量传入，避免内容被解释为代码。
        let arg = serde_json::to_string(&json).map_err(WebviewError::Json)?;
        let script = format!("window.__wencodeReceive && window.__wencodeReceive({arg});");
        let _ = self.webview.evaluate_javascript(
            &script,
            None,
            None,
            None::<&gio::Cancellable>,
            |_result| {},
        );
        Ok(())
    }

    fn evaluate(&self, script: String, reply: Option<oneshot::Sender<Result<Reply>>>) {
        let Some(responder) = reply else {
            let _ = self.webview.evaluate_javascript(
                &script,
                None,
                None,
                None::<&gio::Cancellable>,
                |_result| {},
            );
            return;
        };

        let eval_id = {
            let mut state = self.state.borrow_mut();
            state.next_eval_id += 1;
            let id = state.next_eval_id;
            state.pending_evals.insert(id, responder);
            id
        };
        let state = self.state.clone();
        let _ = self.webview.evaluate_javascript(
            &script,
            None,
            None,
            None::<&gio::Cancellable>,
            move |result| {
                let responder = state.borrow_mut().pending_evals.remove(&eval_id);
                let Some(responder) = responder else { return; };
                let outcome = match result {
                    Ok(value) => reply_from_js_value(&value),
                    Err(err) => Err(WebviewError::Platform(format!("执行脚本失败：{err}"))),
                };
                let _ = responder.send(outcome);
            },
        );
    }

    fn apply_settings(&self) {
        let Some(settings) = self.webview.settings() else { return; };
        settings.set_enable_javascript(self.options.enable_scripts);
        settings.set_enable_developer_extras(
            self.options.devtools && self.config.runtime.allow_devtools,
        );
        settings.set_javascript_can_open_windows_automatically(false);
        settings.set_javascript_can_access_clipboard(false);
        settings.set_allow_universal_access_from_file_urls(false);
        if let Some(user_agent) = self.config.runtime.user_agent.as_deref() {
            settings.set_user_agent(Some(user_agent));
        }
    }

    fn apply_background(&self) {
        let rgba = if self.options.transparent {
            webview_core::Rgba::TRANSPARENT
        } else {
            self.options.background
        };
        let color = gdk::RGBA::new(
            rgba.r as f64 / 255.0,
            rgba.g as f64 / 255.0,
            rgba.b as f64 / 255.0,
            rgba.a as f64 / 255.0,
        );
        self.webview.set_background_color(&color);
        if let Some(window) = &self.window {
            if let Some(screen) = gtk::prelude::GtkWindowExt::screen(window) {
                if let Some(visual) = gdk::prelude::ScreenExt::rgba_visual(&screen) {
                    window.set_visual(Some(&visual));
                }
            }
            window.set_app_paintable(self.options.transparent);
        }
    }

    fn apply_options(&mut self, options: WebviewOptions) {
        self.mapper.set_roots(&options.local_resource_roots);
        self.options = options;
        self.apply_settings();
        let zoom = self.options.zoom;
        self.webview.set_zoom_level(zoom);
        self.apply_background();
    }

    fn apply_bounds(&mut self, bounds: webview_core::types::Bounds) {
        self.container.move_(&self.webview, bounds.x, bounds.y);
        let width = bounds.width.max(1) as i32;
        let height = bounds.height.max(1) as i32;
        self.webview.set_size_request(width, height);
        if let Some(window) = &self.window {
            window.resize(width, height);
        }
    }

    fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
        self.apply_visibility();
        (self.event_sink)(WebviewEvent::VisibilityChanged {
            id: self.id.clone(),
            visible,
        });
    }

    fn apply_visibility(&self) {
        if let Some(window) = &self.window {
            if self.visible {
                window.show_all();
                self.webview.set_visible(true);
            } else {
                self.webview.set_visible(false);
                window.hide();
            }
        } else if self.visible {
            self.container.show_all();
        } else {
            self.container.hide();
        }
    }

    /// 释放原生资源并取消所有等待中的异步操作；返回本次调用是否真正执行了关闭。
    pub(crate) fn teardown(&mut self) -> bool {
        if self.state.borrow().closed {
            return false;
        }
        self.state.borrow_mut().closed = true;
        self.closed.store(true, Ordering::Release);
        unregister_resources(&self.id);

        let pending: Vec<_> = self
            .state
            .borrow_mut()
            .pending_evals
            .drain()
            .map(|(_, responder)| responder)
            .collect();
        for responder in pending {
            let _ = responder.send(Err(WebviewError::Disposed(format!(
                "Webview {} 已关闭",
                self.id
            ))));
        }

        if let Some(window) = &self.window {
            // SAFETY: 平台线程独占访问该窗口，且此处正在执行 teardown，不会再有其他代码使用它。
            unsafe {
                window.destroy();
            }
        } else {
            if let Some(parent) = self.container.parent() {
                if let Some(host) = parent.downcast_ref::<gtk::Container>() {
                    host.remove(&self.container);
                }
            }
            // SAFETY: 平台线程独占访问该容器，且已将其从宿主移除。
            unsafe {
                self.container.destroy();
            }
        }
        true
    }

    /// 后端主动关闭（如用户关闭独立窗口）时释放资源并上报 `Closed`。
    pub(crate) fn close_with_event(&mut self, reason: CloseReason) {
        if self.teardown() {
            (self.event_sink)(WebviewEvent::Closed {
                id: self.id.clone(),
                reason,
            });
        }
    }
}

/// 创建 Webview 视图并连接所有事件。返回视图与共享的关闭标志。
pub(crate) fn create_view(
    request: NewWebview,
    context: &WebContext,
) -> Result<(GtkView, Arc<AtomicBool>)> {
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

    // 1. 容器与宿主窗口
    let container = gtk::Fixed::new();
    let window = match parent {
        ParentWindow::Detached => {
            let window = gtk::Window::new(gtk::WindowType::Toplevel);
            window.set_title(&format!("WenCode Webview ({})", id.as_str()));
            window.set_default_size(bounds.width.max(1) as i32, bounds.height.max(1) as i32);
            window.add(&container);
            Some(window)
        }
        ParentWindow::Linux { container: raw } => {
            if raw == 0 {
                return Err(WebviewError::InvalidArgument(
                    "Linux 宿主容器指针为空".into(),
                ));
            }
            let host: gtk::Container = unsafe {
                glib::translate::from_glib_none(raw as *mut gtk::ffi::GtkContainer)
            };
            host.add(&container);
            None
        }
        other => {
            return Err(WebviewError::InvalidArgument(format!(
                "Linux 后端不支持该宿主类型：{other:?}"
            )));
        }
    };
    container.set_hexpand(true);
    container.set_vexpand(true);

    // 2. 资源注册（创建失败时前面的分支已返回，此处之后无失败路径）
    register_resources(&id, resources.clone());

    let closed = Arc::new(AtomicBool::new(false));
    let state = Rc::new(RefCell::new(ViewState {
        closed: false,
        suspended: false,
        pending_evals: HashMap::new(),
        next_eval_id: 0,
        last_load_error: None,
        last_source: None,
    }));
    let message_guard = config.message_guard();

    // 3. 每个视图独立的内容管理器与桥接脚本
    let manager = UserContentManager::new();
    let _ = manager.register_script_message_handler(HANDLER_NAME);
    let script = UserScript::new(
        BRIDGE_SCRIPT,
        UserContentInjectedFrames::AllFrames,
        UserScriptInjectionTime::DocumentStart,
        &[],
        &[],
    );
    manager.add_script(&script);

    // 4. 复用共享 WebContext，创建 WebView
    let webview =
        <WebView as WebViewExtManual>::new_with_context_and_user_content_manager(context, &manager);
    webview.set_size_request(bounds.width.max(1) as i32, bounds.height.max(1) as i32);
    container.put(&webview, bounds.x, bounds.y);

    let view = GtkView {
        id: id.clone(),
        webview: webview.clone(),
        container: container.clone(),
        window: window.clone(),
        options,
        visible,
        mapper: resources,
        config,
        event_sink: event_sink.clone(),
        closed: closed.clone(),
        state: state.clone(),
    };

    view.apply_settings();
    view.apply_background();
    let zoom = view.options.zoom;
    view.webview.set_zoom_level(zoom);

    // 5. 页面 → 宿主：脚本消息处理器（JSON 校验 + 来源校验）
    {
        let state = view.state.clone();
        let event_sink = view.event_sink.clone();
        let id = view.id.clone();
        let security = security.clone();
        let closed = view.closed.clone();
        let webview = view.webview.clone();
        manager.connect_script_message_received(Some(HANDLER_NAME), move |_manager, result| {
            if closed.load(Ordering::Acquire) || state.borrow().closed {
                return;
            }
            let Some(value) = result.js_value() else { return; };
            if !value.is_string() {
                return;
            }
            let text = value.to_str();
            match message_guard.parse(text.as_str()) {
                Ok(data) => {
                    let uri = webview.uri().map(|u| u.to_string()).unwrap_or_default();
                    let origin = origin_of(&uri);
                    if let Err(err) = security.check_message_origin(&origin) {
                        tracing::warn!(webview = %id, error = %err, "拒绝来源不匹配的页面消息");
                        return;
                    }
                    event_sink(WebviewEvent::Message {
                        id: id.clone(),
                        message: PageMessage::new(data, origin),
                    });
                }
                Err(err) => {
                    tracing::warn!(webview = %id, error = %err, "丢弃格式非法的页面消息");
                }
            }
        });
    }

    // 标题变化
    {
        let event_sink = view.event_sink.clone();
        let id = view.id.clone();
        view.webview.connect_title_notify(move |wv| {
            let title = wv.title().map(|t| t.to_string()).unwrap_or_default();
            event_sink(WebviewEvent::DocumentTitle {
                id: id.clone(),
                title,
            });
        });
    }

    // 焦点变化
    {
        let event_sink = view.event_sink.clone();
        let id = view.id.clone();
        let _ = view
            .webview
            .connect_notify(Some("has-focus"), move |wv, _pspec| {
                event_sink(WebviewEvent::FocusChanged {
                    id: id.clone(),
                    focused: wv.has_focus(),
                });
            });
    }

    // 加载状态
    {
        let event_sink = view.event_sink.clone();
        let id = view.id.clone();
        let state = view.state.clone();
        view.webview.connect_load_changed(move |wv, event| match event {
            LoadEvent::Started => {
                state.borrow_mut().last_load_error = None;
                let url = wv.uri().map(|u| u.to_string());
                event_sink(WebviewEvent::LoadStarted {
                    id: id.clone(),
                    url,
                });
            }
            LoadEvent::Finished => {
                let failed = state.borrow_mut().last_load_error.take();
                if failed.is_none() {
                    let url = wv
                        .uri()
                        .map(|u| u.to_string())
                        .unwrap_or_else(|| "about:blank".to_string());
                    event_sink(WebviewEvent::LoadFinished {
                        id: id.clone(),
                        url,
                        ok: true,
                        error: None,
                    });
                }
            }
            _ => {}
        });
    }
    {
        let event_sink = view.event_sink.clone();
        let id = view.id.clone();
        let state = view.state.clone();
        view.webview
            .connect_load_failed(move |_wv, _event, failing_uri, error| {
                let detail = error.to_string();
                state.borrow_mut().last_load_error = Some(detail.clone());
                event_sink(WebviewEvent::LoadFinished {
                    id: id.clone(),
                    url: failing_uri.to_string(),
                    ok: false,
                    error: Some(detail),
                });
                // 返回 false：已上报失败，不再让 WebKit 显示默认错误页。
                false
            });
    }

    // 导航拦截
    {
        let event_sink = view.event_sink.clone();
        let id = view.id.clone();
        let security = security.clone();
        view.webview
            .connect_decide_policy(move |_wv, decision, decision_type| {
                if !matches!(
                    decision_type,
                    PolicyDecisionType::NavigationAction | PolicyDecisionType::NewWindowAction
                ) {
                    return false;
                }
                let Some(nav) = decision.downcast_ref::<NavigationPolicyDecision>() else {
                    return false;
                };
                let Some(uri) = nav
                    .request()
                    .and_then(|request| request.uri())
                    .map(|value| value.to_string())
                else {
                    return false;
                };
                let new_window = matches!(decision_type, PolicyDecisionType::NewWindowAction);
                let url = match Url::parse(&uri) {
                    Ok(url) => url,
                    Err(_) => {
                        decision.ignore();
                        event_sink(WebviewEvent::NavigationBlocked {
                            id: id.clone(),
                            url: uri.clone(),
                            reason: "无法解析导航 URL".to_string(),
                        });
                        return true;
                    }
                };
                match security.decide_navigation(&url) {
                    NavigationDecision::Allow => {
                        if new_window {
                            decision.ignore();
                            event_sink(WebviewEvent::NavigationBlocked {
                                id: id.clone(),
                                url: uri.clone(),
                                reason: "禁止在 WebView 中打开新窗口".to_string(),
                            });
                            return true;
                        }
                        false
                    }
                    NavigationDecision::OpenExternal { url } => {
                        decision.ignore();
                        event_sink(WebviewEvent::OpenExternal {
                            id: id.clone(),
                            url: url.to_string(),
                        });
                        true
                    }
                    NavigationDecision::Command { id: command_id } => {
                        decision.ignore();
                        event_sink(WebviewEvent::NavigationBlocked {
                            id: id.clone(),
                            url: uri.clone(),
                            reason: format!("command:{command_id}"),
                        });
                        true
                    }
                    NavigationDecision::Block { reason } => {
                        decision.ignore();
                        event_sink(WebviewEvent::NavigationBlocked {
                            id: id.clone(),
                            url: uri.clone(),
                            reason,
                        });
                        true
                    }
                }
            });
    }

    // 权限请求：默认拒绝，仅在策略明确放行时允许。
    {
        let security = security.clone();
        view.webview
            .connect_permission_request(move |_wv, request| {
                let kind = permission_kind_for_request(request);
                if security.allows_permission(&kind) {
                    request.allow();
                } else {
                    request.deny();
                }
                true
            });
    }

    // 渲染进程终止
    {
        let event_sink = view.event_sink.clone();
        let id = view.id.clone();
        let state = view.state.clone();
        view.webview
            .connect_web_process_terminated(move |_wv, reason| {
                let ignore = {
                    let state = state.borrow();
                    state.closed || state.suspended
                };
                if ignore {
                    return;
                }
                event_sink(WebviewEvent::ProcessFailed {
                    id: id.clone(),
                    kind: ProcessFailure::Renderer,
                    detail: format!("Web 进程终止：{reason:?}"),
                });
            });
    }

    // 独立窗口被用户关闭
    if let Some(window) = &view.window {
        let id = view.id.clone();
        window.connect_delete_event(move |_window, _event| {
            crate::thread::close_view(&id, CloseReason::Backend);
            glib::Propagation::Stop
        });
    }

    // 6. 初始可见性与内容
    view.apply_visibility();
    if let Some(payload) = initial_html {
        view.state.borrow_mut().last_source = Some(LoadSource::Html(payload.clone()));
        view.webview.load_html(&payload.html, payload.base.as_deref());
    }

    (view.event_sink)(WebviewEvent::Created {
        id: view.id.clone(),
    });
    Ok((view, closed))
}

fn origin_of(uri: &str) -> String {
    if uri.is_empty() || uri == "about:blank" {
        return "null".to_string();
    }
    match Url::parse(uri) {
        Ok(url) => match url.host_str() {
            Some(host) => format!("{}://{}", url.scheme(), host),
            None => "null".to_string(),
        },
        Err(_) => "null".to_string(),
    }
}

fn permission_kind_for_request(request: &webkit2gtk::PermissionRequest) -> PermissionKind {
    let type_name = request.type_().name().to_string();
    match type_name.as_str() {
        "WebKitUserMediaPermissionRequest" => PermissionKind::Media,
        "WebKitGeolocationPermissionRequest" => PermissionKind::Geolocation,
        "WebKitNotificationPermissionRequest" => PermissionKind::Notifications,
        "WebKitPointerLockPermissionRequest" => PermissionKind::PointerLock,
        "WebKitWebsiteDataAccessPermissionRequest" => {
            PermissionKind::Other("website-data-access".to_string())
        }
        "WebKitMediaKeySystemPermissionRequest" => {
            PermissionKind::Other("media-key-system".to_string())
        }
        other => PermissionKind::Other(format!("webkit:{other}")),
    }
}

fn reply_from_js_value(value: &javascriptcore::Value) -> Result<Reply> {
    if value.is_undefined() || value.is_null() {
        return Ok(Reply::Done);
    }
    if value.is_string() {
        return Ok(Reply::Text(value.to_str().to_string()));
    }
    if let Some(json) = value.to_json(0) {
        if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&json) {
            return Ok(Reply::Value(parsed));
        }
        return Ok(Reply::Text(json.to_string()));
    }
    Ok(Reply::Done)
}

fn respond(reply: Option<oneshot::Sender<Result<Reply>>>, result: Result<Reply>) {
    if let Some(tx) = reply {
        let _ = tx.send(result);
    }
}

// ---------------------------------------------------------------------------
// 自定义协议资源服务
// ---------------------------------------------------------------------------

static RESOURCE_REGISTRY: OnceLock<ParkingMutex<HashMap<String, ResourceMapper>>> = OnceLock::new();

fn resource_registry() -> &'static ParkingMutex<HashMap<String, ResourceMapper>> {
    RESOURCE_REGISTRY.get_or_init(|| ParkingMutex::new(HashMap::new()))
}

fn register_resources(id: &WebviewId, mapper: ResourceMapper) {
    resource_registry()
        .lock()
        .insert(id.as_str().to_string(), mapper);
}

fn unregister_resources(id: &WebviewId) {
    if let Some(registry) = RESOURCE_REGISTRY.get() {
        registry.lock().remove(id.as_str());
    }
}

/// 自定义协议处理器：`wencode-webview://<webview-id>/<path>`。
pub(crate) fn serve_resource(request: &URISchemeRequest) {
    fn fail(request: &URISchemeRequest, message: &str) {
        let mut error = glib::Error::new(gio::IOErrorEnum::NotFound, message);
        request.finish_error(&mut error);
    }

    let Some(raw_uri) = request.uri() else {
        fail(request, "缺少请求 URI");
        return;
    };
    let Ok(url) = Url::parse(&raw_uri) else {
        fail(request, "非法资源 URI");
        return;
    };
    let Some(host) = url.host_str() else {
        fail(request, "资源 URI 缺少 Webview ID");
        return;
    };
    let mapper = resource_registry().lock().get(host).cloned();
    let Some(mapper) = mapper else {
        fail(request, "未知 Webview 实例");
        return;
    };

    match mapper.resolve_bytes(&url) {
        Ok(mut response) => {
            let mime = response.mime.clone();
            match response.bytes() {
                Ok(bytes) => {
                    let length = bytes.len() as i64;
                    let data = glib::Bytes::from(bytes);
                    let stream = gio::MemoryInputStream::from_bytes(&data);
                    request.finish(&stream, length, Some(&mime));
                }
                Err(err) => fail(request, &format!("读取资源失败：{err}")),
            }
        }
        Err(err) => fail(request, &format!("资源不可用：{err}")),
    }
}
