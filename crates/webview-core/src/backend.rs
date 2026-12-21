//! 统一后端契约。
//!
//! 三个平台后端都实现 [`WebviewBackend`]（工厂 + 环境）与 [`Webview`]（实例）。
//! 平台专属类型不会出现在这里：句柄统一用 [`ParentWindow`] 的整数形式表达，
//! 原生事件统一转换为 [`WebviewEvent`]。

use std::sync::Arc;

use async_trait::async_trait;

use crate::config::WebviewConfig;
use crate::error::{Result, WebviewError};
use crate::message::{PageMessage, WebviewMessage};
use crate::resource::ResourceMapper;
use crate::security::SecurityPolicy;
use crate::types::{BackendKind, Bounds, HtmlPayload, ParentWindow, WebviewId, WebviewOptions};

/// 事件回调。必须线程安全，因为平台线程与浏览器回调线程都可能触发它。
pub type EventSink = Arc<dyn Fn(WebviewEvent) + Send + Sync>;

/// 后端上报的事件。
#[derive(Clone, Debug)]
pub enum WebviewEvent {
    /// 实例创建完成。
    Created {
        /// 实例 ID。
        id: WebviewId,
    },
    /// 开始加载文档。
    LoadStarted {
        /// 实例 ID。
        id: WebviewId,
        /// 正在加载的 URL（`load_html` 时为 `None`）。
        url: Option<String>,
    },
    /// 加载结束。
    LoadFinished {
        /// 实例 ID。
        id: WebviewId,
        /// 最终 URL。
        url: String,
        /// 是否成功。
        ok: bool,
        /// 失败原因。
        error: Option<String>,
    },
    /// 页面通过 `postMessage` 发来的消息。
    Message {
        /// 实例 ID。
        id: WebviewId,
        /// 消息与来源。
        message: PageMessage,
    },
    /// 文档标题变化。
    DocumentTitle {
        /// 实例 ID。
        id: WebviewId,
        /// 新标题。
        title: String,
    },
    /// 可见性变化（由宿主操作或页面请求触发）。
    VisibilityChanged {
        /// 实例 ID。
        id: WebviewId,
        /// 当前是否可见。
        visible: bool,
    },
    /// 焦点变化。
    FocusChanged {
        /// 实例 ID。
        id: WebviewId,
        /// 是否获得焦点。
        focused: bool,
    },
    /// 导航被安全策略拦截。
    NavigationBlocked {
        /// 实例 ID。
        id: WebviewId,
        /// 目标 URL。
        url: String,
        /// 拒绝原因。
        reason: String,
    },
    /// 页面请求打开外部链接，应由宿主交给系统默认浏览器。
    OpenExternal {
        /// 实例 ID。
        id: WebviewId,
        /// 目标 URL。
        url: String,
    },
    /// 渲染进程/浏览器进程异常。
    ProcessFailed {
        /// 实例 ID。
        id: WebviewId,
        /// 失败类型。
        kind: ProcessFailure,
        /// 详情。
        detail: String,
    },
    /// 实例已关闭（宿主销毁或后端崩溃）。
    Closed {
        /// 实例 ID。
        id: WebviewId,
        /// 关闭原因。
        reason: CloseReason,
    },
}

impl WebviewEvent {
    /// 事件所属的 Webview ID。
    pub fn id(&self) -> &WebviewId {
        match self {
            WebviewEvent::Created { id }
            | WebviewEvent::LoadStarted { id, .. }
            | WebviewEvent::LoadFinished { id, .. }
            | WebviewEvent::Message { id, .. }
            | WebviewEvent::DocumentTitle { id, .. }
            | WebviewEvent::VisibilityChanged { id, .. }
            | WebviewEvent::FocusChanged { id, .. }
            | WebviewEvent::NavigationBlocked { id, .. }
            | WebviewEvent::OpenExternal { id, .. }
            | WebviewEvent::ProcessFailed { id, .. }
            | WebviewEvent::Closed { id, .. } => id,
        }
    }

    /// 事件名（日志与协议通知使用）。
    pub fn name(&self) -> &'static str {
        match self {
            WebviewEvent::Created { .. } => "created",
            WebviewEvent::LoadStarted { .. } => "loadStarted",
            WebviewEvent::LoadFinished { .. } => "loadFinished",
            WebviewEvent::Message { .. } => "message",
            WebviewEvent::DocumentTitle { .. } => "documentTitle",
            WebviewEvent::VisibilityChanged { .. } => "visibilityChanged",
            WebviewEvent::FocusChanged { .. } => "focusChanged",
            WebviewEvent::NavigationBlocked { .. } => "navigationBlocked",
            WebviewEvent::OpenExternal { .. } => "openExternal",
            WebviewEvent::ProcessFailed { .. } => "processFailed",
            WebviewEvent::Closed { .. } => "closed",
        }
    }
}

/// 关闭原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseReason {
    /// 宿主主动销毁。
    Host,
    /// 后端内部关闭。
    Backend,
    /// 渲染进程崩溃导致关闭。
    Crash,
    /// 所属扩展宿主退出。
    OwnerShutdown,
}

impl CloseReason {
    /// 字符串形式。
    pub fn as_str(self) -> &'static str {
        match self {
            CloseReason::Host => "host",
            CloseReason::Backend => "backend",
            CloseReason::Crash => "crash",
            CloseReason::OwnerShutdown => "ownerShutdown",
        }
    }
}

/// 进程失败类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessFailure {
    /// 渲染进程。
    Renderer,
    /// 浏览器主进程。
    Browser,
    /// GPU 进程。
    Gpu,
    /// 未知。
    Unknown,
}

/// 后端能力声明，核心层据此决定是否启用某些优化或返回 `Unsupported`。
#[derive(Clone, Copy, Debug)]
pub struct BackendCapabilities {
    /// 支持自定义协议（本地资源映射）。
    pub custom_scheme: bool,
    /// 支持页面 → 宿主消息。
    pub script_message: bool,
    /// 支持挂起/恢复。
    pub suspend: bool,
    /// 支持缩放。
    pub zoom: bool,
    /// 支持透明背景。
    pub transparent: bool,
    /// 支持开发者工具。
    pub devtools: bool,
    /// 支持截图。
    pub screenshot: bool,
    /// 支持文档级 CSP。
    pub csp: bool,
}

impl Default for BackendCapabilities {
    fn default() -> Self {
        Self {
            custom_scheme: true,
            script_message: true,
            suspend: true,
            zoom: true,
            transparent: true,
            devtools: true,
            screenshot: false,
            csp: true,
        }
    }
}

/// 后端描述。
#[derive(Clone, Debug)]
pub struct BackendDescriptor {
    /// 种类。
    pub kind: BackendKind,
    /// 展示名称。
    pub name: &'static str,
    /// 能力。
    pub capabilities: BackendCapabilities,
}

/// 运行时探测结果。
#[derive(Clone, Debug)]
pub enum Availability {
    /// 可用。
    Available {
        /// 运行时版本（若可获取）。
        version: Option<String>,
        /// 说明。
        detail: String,
    },
    /// 运行时缺失（例如未安装 WebView2 Runtime、缺少 WebKitGTK 动态库）。
    MissingRuntime {
        /// 原因。
        reason: String,
        /// 修复建议。
        hint: String,
    },
    /// 当前平台不支持该后端。
    Unsupported {
        /// 原因。
        reason: String,
    },
}

impl Availability {
    /// 是否可用。
    pub fn is_available(&self) -> bool {
        matches!(self, Availability::Available { .. })
    }

    /// 供日志/错误提示使用的描述。
    pub fn describe(&self) -> String {
        match self {
            Availability::Available { version, detail } => match version {
                Some(v) => format!("可用（版本 {v}）：{detail}"),
                None => format!("可用：{detail}"),
            },
            Availability::MissingRuntime { reason, hint } => {
                format!("运行时缺失：{reason}；建议：{hint}")
            }
            Availability::Unsupported { reason } => format!("不支持：{reason}"),
        }
    }
}

/// 创建 Webview 所需的全部信息。
///
/// 由 [`crate::manager::WebviewManager`] 组装，平台后端只读。
pub struct NewWebview {
    /// 实例 ID。
    pub id: WebviewId,
    /// 宿主窗口。
    pub parent: ParentWindow,
    /// 初始位置与尺寸。
    pub bounds: Bounds,
    /// 选项。
    pub options: WebviewOptions,
    /// 初始 HTML。
    pub initial_html: Option<HtmlPayload>,
    /// 初始是否可见。
    pub visible: bool,
    /// 事件回调。
    pub event_sink: EventSink,
    /// 资源映射器（自定义协议使用）。
    pub resources: ResourceMapper,
    /// 安全策略（导航拦截、权限决策、CSP 使用）。
    pub security: Arc<SecurityPolicy>,
    /// 全局配置。
    pub config: Arc<WebviewConfig>,
}

/// 平台后端工厂。
#[async_trait]
pub trait WebviewBackend: Send + Sync {
    /// 描述自身。
    fn descriptor(&self) -> BackendDescriptor;

    /// 探测运行时是否可用。必须快速返回，不应创建窗口或启动浏览器进程。
    async fn probe(&self) -> Availability;

    /// 创建一个 Webview 实例。
    ///
    /// 实现必须：
    /// * 在正确的原生线程上完成所有窗口操作；
    /// * 注册事件回调并通过 `request.event_sink` 上报；
    /// * 在返回前完成环境初始化（环境应被复用，而不是每次重建）。
    async fn create(&self, request: NewWebview) -> Result<Arc<dyn Webview>>;

    /// 关闭后端，释放环境、浏览器进程与线程。
    async fn shutdown(&self) -> Result<()>;
}

/// 单个 Webview 实例。
///
/// 所有方法都是异步的：平台后端把它们转成 [`crate::dispatch::Command`] 投递到
/// 自己的事件循环线程，因此调用方不会被原生 API 阻塞。
#[async_trait]
pub trait Webview: Send + Sync {
    /// 实例 ID。
    fn id(&self) -> &WebviewId;

    /// 后端种类。
    fn kind(&self) -> BackendKind;

    /// 是否已关闭。
    fn is_closed(&self) -> bool;

    /// 用完整 HTML 文档替换页面内容。
    async fn load_html(&self, payload: HtmlPayload) -> Result<()>;

    /// 导航到指定 URL。核心层已保证该 URL 通过导航策略。
    async fn navigate(&self, url: &str) -> Result<()>;

    /// 向页面投递消息。
    async fn post_message(&self, message: WebviewMessage) -> Result<()>;

    /// 显示或隐藏。
    async fn set_visible(&self, visible: bool) -> Result<()>;

    /// 设置位置与尺寸。
    async fn set_bounds(&self, bounds: Bounds) -> Result<()>;

    /// 更新选项。
    async fn set_options(&self, options: WebviewOptions) -> Result<()>;

    /// 设置缩放比例。
    async fn set_zoom(&self, zoom: f64) -> Result<()>;

    /// 请求焦点。
    async fn focus(&self) -> Result<()>;

    /// 重新加载。
    async fn reload(&self, ignore_cache: bool) -> Result<()>;

    /// 在页面中执行脚本；`Ok(None)` 表示后端不返回结果。
    async fn evaluate(&self, script: &str) -> Result<Option<String>>;

    /// 挂起渲染器（释放内存）。
    async fn suspend(&self) -> Result<()>;

    /// 从挂起状态恢复。
    async fn resume(&self) -> Result<()>;

    /// 关闭并销毁。
    async fn close(&self) -> Result<()>;
}

/// 后端选择偏好。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackendPreference {
    /// 自动：按优先级探测所有已注册后端。
    Auto,
    /// 只使用指定后端。
    Only(BackendKind),
}

/// 已注册后端的集合。
#[derive(Default)]
pub struct BackendRegistry {
    entries: Vec<Arc<dyn WebviewBackend>>,
}

impl BackendRegistry {
    /// 创建空注册表。
    pub fn new() -> Self {
        Self::default()
    }

    /// 注册后端。
    pub fn register(&mut self, backend: Arc<dyn WebviewBackend>) -> &mut Self {
        self.entries.push(backend);
        self
    }

    /// 已注册后端的描述。
    pub fn registered(&self) -> Vec<BackendDescriptor> {
        self.entries.iter().map(|b| b.descriptor()).collect()
    }

    /// 按偏好与优先级挑选可用后端。
    ///
    /// 探测失败的后端会被跳过，所有诊断信息汇总到错误中，
    /// 这样“WebView2 未安装”能直接反馈给用户。
    pub async fn resolve(&self, preference: BackendPreference) -> Result<Arc<dyn WebviewBackend>> {
        let mut candidates: Vec<Arc<dyn WebviewBackend>> = self
            .entries
            .iter()
            .filter(|backend| match preference {
                BackendPreference::Auto => true,
                BackendPreference::Only(kind) => backend.descriptor().kind == kind,
            })
            .cloned()
            .collect();
        candidates.sort_by_key(|b| b.descriptor().kind.priority());

        if candidates.is_empty() {
            return Err(WebviewError::BackendUnavailable(match preference {
                BackendPreference::Auto => "没有注册任何 Webview 后端".into(),
                BackendPreference::Only(kind) => format!("未注册后端 {kind}"),
            }));
        }

        let mut notes = Vec::new();
        for backend in candidates {
            let descriptor = backend.descriptor();
            let availability = backend.probe().await;
            match availability {
                Availability::Available { version, detail } => {
                    tracing::info!(
                        backend = descriptor.kind.as_str(),
                        name = descriptor.name,
                        version = version.as_deref().unwrap_or("-"),
                        detail,
                        "已选择 Webview 后端"
                    );
                    return Ok(backend);
                }
                other => {
                    tracing::warn!(
                        backend = descriptor.kind.as_str(),
                        availability = other.describe(),
                        "Webview 后端不可用"
                    );
                    notes.push(format!("{}：{}", descriptor.kind, other.describe()));
                }
            }
        }
        Err(WebviewError::BackendUnavailable(notes.join("；")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::MockBackend;

    struct NeverBackend;

    #[async_trait]
    impl WebviewBackend for NeverBackend {
        fn descriptor(&self) -> BackendDescriptor {
            BackendDescriptor {
                kind: BackendKind::Cef,
                name: "CEF",
                capabilities: BackendCapabilities::default(),
            }
        }

        async fn probe(&self) -> Availability {
            Availability::MissingRuntime {
                reason: "未找到 libcef.so".into(),
                hint: "安装 CEF 运行时".into(),
            }
        }

        async fn create(&self, _request: NewWebview) -> Result<Arc<dyn Webview>> {
            Err(WebviewError::BackendUnavailable("CEF".into()))
        }

        async fn shutdown(&self) -> Result<()> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn 自动选择跳过不可用后端() {
        let mut registry = BackendRegistry::new();
        registry.register(Arc::new(NeverBackend));
        registry.register(Arc::new(MockBackend::new()));
        let chosen = registry.resolve(BackendPreference::Auto).await.unwrap();
        assert_eq!(chosen.descriptor().kind, BackendKind::Mock);
    }

    #[tokio::test]
    async fn 指定后端不可用时汇总诊断() {
        let mut registry = BackendRegistry::new();
        registry.register(Arc::new(NeverBackend));
        let err = registry
            .resolve(BackendPreference::Only(BackendKind::Cef))
            .await
            .err()
            .unwrap();
        assert!(err.to_string().contains("libcef.so"));
    }
}
