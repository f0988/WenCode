//! 无渲染的测试后端。
//!
//! 它完整实现了 [`WebviewBackend`] / [`Webview`] 契约，内部使用真实的
//! [`crate::dispatch::PlatformLink`] 与独立线程，因此可以在没有浏览器运行时
//! 的 CI 环境里验证管理器、协议与 VS Code 兼容层的全部状态机逻辑。
//!
//! 它不会被自动选中：优先级最低（100），只有在显式指定 `BackendKind::Mock`
//! 或没有注册任何真实后端时才会被使用。

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;

use async_trait::async_trait;
use parking_lot::Mutex;
use serde_json::Value;

use crate::backend::{
    Availability, BackendCapabilities, BackendDescriptor, CloseReason, EventSink, NewWebview,
    Webview, WebviewBackend, WebviewEvent,
};
use crate::dispatch::{Command, PlatformLink, PlatformPort};
use crate::error::{Result, WebviewError};
use crate::message::{PageMessage, WebviewMessage};
use crate::types::{BackendKind, Bounds, HtmlPayload, WebviewId, WebviewOptions};

/// 单个模拟 Webview 的可观测状态。
#[derive(Clone, Debug)]
pub struct MockState {
    /// 最近一次加载的 HTML（已由管理器组装）。
    pub html: Option<HtmlPayload>,
    /// 发给页面的消息。
    pub messages_to_page: Vec<Value>,
    /// 是否可见。
    pub visible: bool,
    /// 当前矩形。
    pub bounds: Bounds,
    /// 当前选项。
    pub options: WebviewOptions,
    /// 是否处于挂起状态。
    pub suspended: bool,
    /// 是否已关闭。
    pub closed: bool,
    /// 导航记录。
    pub navigations: Vec<String>,
    /// 执行过的脚本。
    pub evaluated: Vec<String>,
    /// 最近一次缩放。
    pub zoom: f64,
}

impl MockState {
    fn new(options: WebviewOptions, bounds: Bounds, visible: bool) -> Self {
        Self {
            html: None,
            messages_to_page: Vec::new(),
            visible,
            bounds,
            zoom: options.zoom,
            options,
            suspended: false,
            closed: false,
            navigations: Vec::new(),
            evaluated: Vec::new(),
        }
    }
}

type SharedState = Arc<Mutex<MockState>>;

/// 测试后端。
pub struct MockBackend {
    states: Mutex<HashMap<WebviewId, SharedState>>,
    sinks: Mutex<HashMap<WebviewId, EventSink>>,
    threads: Mutex<Vec<JoinHandle<()>>>,
    availability: Mutex<Option<Availability>>,
    created: AtomicUsize,
}

impl Default for MockBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl MockBackend {
    /// 创建测试后端。
    pub fn new() -> Self {
        Self {
            states: Mutex::new(HashMap::new()),
            sinks: Mutex::new(HashMap::new()),
            threads: Mutex::new(Vec::new()),
            availability: Mutex::new(None),
            created: AtomicUsize::new(0),
        }
    }

    /// 覆盖探测结果，用于测试后端选择逻辑。
    pub fn with_availability(self, availability: Availability) -> Self {
        *self.availability.lock() = Some(availability);
        self
    }

    /// 读取某个实例的状态快照。
    pub fn state(&self, id: &WebviewId) -> Option<MockState> {
        self.states.lock().get(id).map(|s| s.lock().clone())
    }

    /// 模拟页面向宿主发送消息（触发 `Message` 事件）。
    pub fn emit_message(&self, id: &WebviewId, data: Value) -> Result<()> {
        let sink = self
            .sinks
            .lock()
            .get(id)
            .cloned()
            .ok_or_else(|| WebviewError::NotFound(id.to_string()))?;
        let origin = format!("{DEFAULT_ORIGIN_SCHEME}://{id}");
        sink(WebviewEvent::Message {
            id: id.clone(),
            message: PageMessage::new(data, origin),
        });
        Ok(())
    }

    /// 模拟渲染进程崩溃。
    pub fn emit_crash(&self, id: &WebviewId, detail: &str) -> Result<()> {
        let sink = self
            .sinks
            .lock()
            .get(id)
            .cloned()
            .ok_or_else(|| WebviewError::NotFound(id.to_string()))?;
        sink(WebviewEvent::ProcessFailed {
            id: id.clone(),
            kind: crate::backend::ProcessFailure::Renderer,
            detail: detail.to_string(),
        });
        Ok(())
    }

    /// 已创建的实例数量。
    pub fn created_count(&self) -> usize {
        self.created.load(Ordering::Acquire)
    }
}

const DEFAULT_ORIGIN_SCHEME: &str = "wencode-webview";

/// 模拟 Webview 句柄。
struct MockWebview {
    id: WebviewId,
    link: PlatformLink,
    state: SharedState,
}

impl MockWebview {
    async fn call(&self, command: Command) -> Result<()> {
        self.link.call(command).await.map(|_| ())
    }
}

#[async_trait]
impl Webview for MockWebview {
    fn id(&self) -> &WebviewId {
        &self.id
    }

    fn kind(&self) -> BackendKind {
        BackendKind::Mock
    }

    fn is_closed(&self) -> bool {
        self.link.is_closed() || self.state.lock().closed
    }

    async fn load_html(&self, payload: HtmlPayload) -> Result<()> {
        self.call(Command::LoadHtml(payload)).await
    }

    async fn navigate(&self, url: &str) -> Result<()> {
        self.call(Command::Navigate(url.to_string())).await
    }

    async fn post_message(&self, message: WebviewMessage) -> Result<()> {
        self.call(Command::PostMessage(message)).await
    }

    async fn set_visible(&self, visible: bool) -> Result<()> {
        self.call(Command::SetVisible(visible)).await
    }

    async fn set_bounds(&self, bounds: Bounds) -> Result<()> {
        self.call(Command::SetBounds(bounds)).await
    }

    async fn set_options(&self, options: WebviewOptions) -> Result<()> {
        self.call(Command::SetOptions(Box::new(options))).await
    }

    async fn set_zoom(&self, zoom: f64) -> Result<()> {
        self.call(Command::SetZoom(zoom)).await
    }

    async fn focus(&self) -> Result<()> {
        self.call(Command::Focus).await
    }

    async fn reload(&self, ignore_cache: bool) -> Result<()> {
        self.call(Command::Reload { ignore_cache }).await
    }

    async fn evaluate(&self, script: &str) -> Result<Option<String>> {
        match self
            .link
            .call(Command::Evaluate {
                script: script.to_string(),
            })
            .await?
        {
            crate::dispatch::Reply::Text(text) => Ok(Some(text)),
            crate::dispatch::Reply::Value(value) => Ok(Some(value.to_string())),
            crate::dispatch::Reply::Done => Ok(None),
        }
    }

    async fn suspend(&self) -> Result<()> {
        self.call(Command::Suspend).await
    }

    async fn resume(&self) -> Result<()> {
        self.call(Command::Resume).await
    }

    async fn close(&self) -> Result<()> {
        let result = self.call(Command::Close).await;
        self.link.close();
        result
    }
}

fn spawn_mock_thread(
    id: WebviewId,
    port: PlatformPort,
    state: SharedState,
    sink: EventSink,
) -> JoinHandle<()> {
    std::thread::Builder::new()
        .name(format!("mock-webview-{id}"))
        .spawn(move || {
            while let Some(envelope) = port.recv() {
                let crate::dispatch::Envelope { command, reply } = envelope;
                let is_close = matches!(command, Command::Close);
                let result = handle_command(&id, &state, &sink, command);
                if let Some(tx) = reply {
                    // 调用方可能已经超时放弃，忽略发送失败。
                    let _ = tx.send(result);
                }
                if is_close {
                    state.lock().closed = true;
                    port.close();
                    sink(WebviewEvent::Closed {
                        id: id.clone(),
                        reason: CloseReason::Host,
                    });
                    break;
                }
            }
        })
        .expect("创建 mock 线程失败")
}

fn handle_command(
    id: &WebviewId,
    state: &SharedState,
    sink: &EventSink,
    command: Command,
) -> Result<crate::dispatch::Reply> {
    use crate::dispatch::Reply;
    match command {
        Command::LoadHtml(payload) => {
            sink(WebviewEvent::LoadStarted {
                id: id.clone(),
                url: None,
            });
            state.lock().html = Some(payload);
            sink(WebviewEvent::LoadFinished {
                id: id.clone(),
                url: "about:blank".into(),
                ok: true,
                error: None,
            });
            Ok(Reply::Done)
        }
        Command::Navigate(url) => {
            state.lock().navigations.push(url.clone());
            sink(WebviewEvent::LoadStarted {
                id: id.clone(),
                url: Some(url.clone()),
            });
            sink(WebviewEvent::LoadFinished {
                id: id.clone(),
                url,
                ok: true,
                error: None,
            });
            Ok(Reply::Done)
        }
        Command::PostMessage(message) => {
            state.lock().messages_to_page.push(message.into_value());
            Ok(Reply::Done)
        }
        Command::SetVisible(visible) => {
            state.lock().visible = visible;
            sink(WebviewEvent::VisibilityChanged {
                id: id.clone(),
                visible,
            });
            Ok(Reply::Done)
        }
        Command::SetBounds(bounds) => {
            state.lock().bounds = bounds;
            Ok(Reply::Done)
        }
        Command::SetOptions(options) => {
            let mut guard = state.lock();
            guard.zoom = options.zoom;
            guard.options = *options;
            Ok(Reply::Done)
        }
        Command::SetZoom(zoom) => {
            state.lock().zoom = zoom;
            Ok(Reply::Done)
        }
        Command::Focus => {
            sink(WebviewEvent::FocusChanged {
                id: id.clone(),
                focused: true,
            });
            Ok(Reply::Done)
        }
        Command::Reload { .. } => {
            let html = state.lock().html.clone();
            sink(WebviewEvent::LoadStarted {
                id: id.clone(),
                url: None,
            });
            let ok = html.is_some();
            sink(WebviewEvent::LoadFinished {
                id: id.clone(),
                url: "about:blank".into(),
                ok,
                error: if ok {
                    None
                } else {
                    Some("没有可重新加载的文档".into())
                },
            });
            Ok(Reply::Done)
        }
        Command::Evaluate { script } => {
            state.lock().evaluated.push(script.clone());
            Ok(Reply::Text(format!("mock:{script}")))
        }
        Command::Suspend => {
            let mut guard = state.lock();
            guard.suspended = true;
            guard.html = None;
            Ok(Reply::Done)
        }
        Command::Resume => {
            state.lock().suspended = false;
            Ok(Reply::Done)
        }
        Command::Close => Ok(Reply::Done),
    }
}

#[async_trait]
impl WebviewBackend for MockBackend {
    fn descriptor(&self) -> BackendDescriptor {
        BackendDescriptor {
            kind: BackendKind::Mock,
            name: "Mock（无渲染测试后端）",
            capabilities: BackendCapabilities::default(),
        }
    }

    async fn probe(&self) -> Availability {
        if let Some(custom) = self.availability.lock().clone() {
            return custom;
        }
        Availability::Available {
            version: Some(env!("CARGO_PKG_VERSION").to_string()),
            detail: "测试后端".into(),
        }
    }

    async fn create(&self, request: NewWebview) -> Result<Arc<dyn Webview>> {
        let NewWebview {
            id,
            bounds,
            options,
            initial_html,
            visible,
            event_sink,
            resources,
            security,
            ..
        } = request;
        let _ = (&resources, &security);
        let state: SharedState = Arc::new(Mutex::new(MockState::new(options, bounds, visible)));
        self.states.lock().insert(id.clone(), state.clone());
        self.sinks.lock().insert(id.clone(), event_sink.clone());
        self.created.fetch_add(1, Ordering::AcqRel);

        let (link, port) = PlatformLink::pair();
        let thread = spawn_mock_thread(id.clone(), port, state.clone(), event_sink.clone());
        self.threads.lock().push(thread);

        event_sink(WebviewEvent::Created { id: id.clone() });

        if let Some(html) = initial_html {
            state.lock().html = Some(html);
            event_sink(WebviewEvent::LoadFinished {
                id: id.clone(),
                url: "about:blank".into(),
                ok: true,
                error: None,
            });
        }

        Ok(Arc::new(MockWebview { id, link, state }))
    }

    async fn shutdown(&self) -> Result<()> {
        // 线程在对应句柄被关闭、命令通道断开后自行退出；这里只清理登记信息，
        // 不 join，避免调用方忘记 dispose 时卡死。
        self.sinks.lock().clear();
        self.states.lock().clear();
        self.threads.lock().clear();
        Ok(())
    }
}
