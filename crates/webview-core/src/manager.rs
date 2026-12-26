//! Webview 实例管理器。
//!
//! 职责：
//!
//! * 实例注册表：ID 分配、归属（扩展）校验、生命周期；
//! * 配额：全局与单扩展实例数上限，创建前预占、失败回滚；
//! * 生命周期策略：`retainContextWhenHidden` 语义、隐藏后延迟挂起；
//! * HTML 组装：配额检查 + 安全策略注入（CSP / base / 兼容脚本）；
//! * 事件汇聚：把后端事件更新到记录状态并广播给订阅者；
//! * 扩展生命周期关联：扩展宿主退出时一次性销毁其全部 Webview。

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use parking_lot::{Mutex, RwLock};
use serde::Serialize;
use tokio::sync::broadcast;
use url::Url;

use crate::backend::{
    BackendDescriptor, CloseReason, EventSink, NewWebview, Webview, WebviewBackend, WebviewEvent,
};
use crate::config::WebviewConfig;
use crate::dispatch::Command;
use crate::error::{Result, WebviewError};
use crate::message::WebviewMessage;
use crate::resource::ResourceMapper;
use crate::security::{NavigationDecision, SecurityPolicy};
use crate::types::{
    BackendKind, Bounds, ExtensionId, HtmlPayload, ParentWindow, WebviewId, WebviewOptions,
};

/// 页面加载状态。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum LoadState {
    /// 尚未加载或已挂起。
    #[default]
    Idle,
    /// 正在加载。
    Loading,
    /// 加载成功。
    Loaded,
    /// 加载失败。
    Failed {
        /// 失败原因。
        error: String,
    },
}

/// 创建请求。
#[derive(Clone, Debug)]
pub struct CreateWebview {
    /// 所属扩展。
    pub owner: ExtensionId,
    /// 标签（日志/调试用，通常为 `viewType` 或视图 ID）。
    pub label: String,
    /// 宿主窗口。
    pub parent: ParentWindow,
    /// 初始矩形。
    pub bounds: Bounds,
    /// 选项。
    pub options: WebviewOptions,
    /// 初始 HTML（原始文档，由管理器组装后交给后端）。
    pub html: Option<HtmlPayload>,
    /// 初始是否可见。
    pub visible: bool,
    /// 复用已有 ID（用于序列化面板恢复）。
    pub id: Option<WebviewId>,
}

impl CreateWebview {
    /// 构造最小创建请求。
    pub fn new(owner: ExtensionId, label: impl Into<String>) -> Self {
        Self {
            owner,
            label: label.into(),
            parent: ParentWindow::Detached,
            bounds: Bounds::size(800, 600),
            options: WebviewOptions::default(),
            html: None,
            visible: true,
            id: None,
        }
    }
}

/// 导航请求的处理结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NavigationOutcome {
    /// 已在 Webview 内导航。
    Allowed,
    /// 应交给系统浏览器打开。
    OpenExternal(String),
    /// 应作为 `command:` 交给扩展宿主执行。
    Command(String),
}

/// 实例信息快照。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebviewInfo {
    /// 实例 ID。
    pub id: WebviewId,
    /// 所属扩展。
    pub owner: ExtensionId,
    /// 标签。
    pub label: String,
    /// 后端种类。
    pub backend: BackendKind,
    /// 虚拟源。
    pub origin: String,
    /// 是否可见。
    pub visible: bool,
    /// 是否处于激活状态（可见即激活）。
    pub active: bool,
    /// 是否已挂起。
    pub suspended: bool,
    /// 加载状态。
    pub load_state: LoadState,
    /// 文档标题。
    pub document_title: Option<String>,
    /// 最近一次错误。
    pub last_error: Option<String>,
    /// 创建时间（Unix 毫秒）。
    pub created_at_ms: u64,
}

/// 管理器统计信息。
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagerStats {
    /// 实例总数。
    pub total: usize,
    /// 可见实例数。
    pub visible: usize,
    /// 已挂起实例数。
    pub suspended: usize,
    /// 每个扩展的实例数。
    pub per_extension: HashMap<String, usize>,
    /// 历史峰值。
    pub peak_total: usize,
}

/// 每个实例的内部可变状态。
struct RecordState {
    options: WebviewOptions,
    visible: bool,
    active: bool,
    suspended: bool,
    /// 最近一次组装的文档（用于挂起后恢复）。
    html: Option<HtmlPayload>,
    /// 隐藏期间设置过 HTML、尚未真正加载到页面。
    pending_load: bool,
    load: LoadState,
    document_title: Option<String>,
    last_error: Option<String>,
    /// 每次可见性变化递增，用于取消过期的延迟挂起任务。
    generation: u64,
    /// 当前生效的安全策略（`set_options` 可能重建它）。
    policy: Arc<SecurityPolicy>,
}

/// 一个 Webview 实例的完整记录。
pub struct WebviewRecord {
    id: WebviewId,
    owner: ExtensionId,
    label: String,
    created_at: SystemTime,
    handle: Arc<dyn Webview>,
    state: Mutex<RecordState>,
    resources: Arc<ResourceMapper>,
}

impl WebviewRecord {
    /// 实例 ID。
    pub fn id(&self) -> &WebviewId {
        &self.id
    }

    /// 所属扩展。
    pub fn owner(&self) -> &ExtensionId {
        &self.owner
    }

    /// 标签。
    pub fn label(&self) -> &str {
        &self.label
    }

    /// 创建时间。
    pub fn created_at(&self) -> SystemTime {
        self.created_at
    }

    /// 平台句柄。
    pub fn handle(&self) -> &Arc<dyn Webview> {
        &self.handle
    }

    /// 资源映射器。
    pub fn resources(&self) -> &Arc<ResourceMapper> {
        &self.resources
    }

    /// 当前安全策略。
    pub fn policy(&self) -> Arc<SecurityPolicy> {
        self.state.lock().policy.clone()
    }

    /// 当前选项。
    pub fn options(&self) -> WebviewOptions {
        self.state.lock().options.clone()
    }

    /// 最近一次组装的文档。
    pub fn html(&self) -> Option<HtmlPayload> {
        self.state.lock().html.clone()
    }

    /// 加载状态。
    pub fn load_state(&self) -> LoadState {
        self.state.lock().load.clone()
    }

    /// 文档标题。
    pub fn document_title(&self) -> Option<String> {
        self.state.lock().document_title.clone()
    }

    /// 最近一次错误。
    pub fn last_error(&self) -> Option<String> {
        self.state.lock().last_error.clone()
    }

    /// 是否可见。
    pub fn is_visible(&self) -> bool {
        self.state.lock().visible
    }

    /// 是否激活。
    pub fn is_active(&self) -> bool {
        self.state.lock().active
    }

    /// 是否已挂起。
    pub fn is_suspended(&self) -> bool {
        self.state.lock().suspended
    }

    /// 虚拟源。
    pub fn origin(&self) -> String {
        self.resources.origin()
    }

    fn snapshot(&self, backend: BackendKind) -> WebviewInfo {
        let st = self.state.lock();
        WebviewInfo {
            id: self.id.clone(),
            owner: self.owner.clone(),
            label: self.label.clone(),
            backend,
            origin: self.resources.origin(),
            visible: st.visible,
            active: st.active,
            suspended: st.suspended,
            load_state: st.load.clone(),
            document_title: st.document_title.clone(),
            last_error: st.last_error.clone(),
            created_at_ms: self
                .created_at
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0),
        }
    }
}

/// 配额预占凭据；创建失败时自动回滚。
struct QuotaGuard {
    inner: Arc<ManagerInner>,
    owner: ExtensionId,
    committed: bool,
}

impl QuotaGuard {
    fn commit(mut self) {
        self.committed = true;
    }
}

impl Drop for QuotaGuard {
    fn drop(&mut self) {
        if !self.committed {
            self.inner.release_quota(&self.owner);
        }
    }
}

/// 注入到每个页面 `<head>` 的脚本片段生成器。
///
/// VS Code 兼容层通过它注入 `acquireVsCodeApi` 等脚本；核心层自身不依赖兼容层。
pub type ScriptInjector = Arc<dyn Fn(&SecurityPolicy) -> Vec<String> + Send + Sync>;

struct QuotaState {
    total: usize,
    per_extension: HashMap<ExtensionId, usize>,
    peak_total: usize,
}

struct ManagerInner {
    backend: Arc<dyn WebviewBackend>,
    config: WebviewConfig,
    records: RwLock<HashMap<WebviewId, Arc<WebviewRecord>>>,
    events: broadcast::Sender<WebviewEvent>,
    quotas: Mutex<QuotaState>,
    script_injector: RwLock<ScriptInjector>,
    closed: AtomicBool,
}

impl ManagerInner {
    fn release_quota(&self, owner: &ExtensionId) {
        let mut q = self.quotas.lock();
        q.total = q.total.saturating_sub(1);
        if let Some(count) = q.per_extension.get_mut(owner) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                q.per_extension.remove(owner);
            }
        }
    }

    fn send(&self, event: WebviewEvent) {
        // 没有订阅者时 send 返回 Err，这属于正常情况。
        let _ = self.events.send(event);
    }
}

/// Webview 管理器。克隆代价很低，可在多个任务间共享。
#[derive(Clone)]
pub struct WebviewManager {
    inner: Arc<ManagerInner>,
}

impl WebviewManager {
    /// 创建管理器。
    pub fn new(backend: Arc<dyn WebviewBackend>, config: WebviewConfig) -> Result<Self> {
        config.validate()?;
        let (events, _) = broadcast::channel(4096);
        let inner = Arc::new(ManagerInner {
            backend,
            config,
            records: RwLock::new(HashMap::new()),
            events,
            quotas: Mutex::new(QuotaState {
                total: 0,
                per_extension: HashMap::new(),
                peak_total: 0,
            }),
            script_injector: RwLock::new(Arc::new(|_| Vec::new())),
            closed: AtomicBool::new(false),
        });
        Ok(Self { inner })
    }

    /// 设置 `<head>` 脚本注入器（由 VS Code 兼容层调用）。
    pub fn set_script_injector(&self, injector: ScriptInjector) {
        *self.inner.script_injector.write() = injector;
    }

    /// 后端描述。
    pub fn descriptor(&self) -> BackendDescriptor {
        self.inner.backend.descriptor()
    }

    /// 全局配置。
    pub fn config(&self) -> &WebviewConfig {
        &self.inner.config
    }

    /// 订阅事件流。
    pub fn subscribe(&self) -> broadcast::Receiver<WebviewEvent> {
        self.inner.events.subscribe()
    }

    /// 统计信息。
    pub fn stats(&self) -> ManagerStats {
        let q = self.inner.quotas.lock();
        let records = self.inner.records.read();
        let mut visible = 0;
        let mut suspended = 0;
        for rec in records.values() {
            let st = rec.state.lock();
            if st.visible {
                visible += 1;
            }
            if st.suspended {
                suspended += 1;
            }
        }
        ManagerStats {
            total: records.len(),
            visible,
            suspended,
            per_extension: q
                .per_extension
                .iter()
                .map(|(k, v)| (k.to_string(), *v))
                .collect(),
            peak_total: q.peak_total,
        }
    }

    // ---------------------------------------------------------------- 创建

    /// 创建一个 Webview。
    pub async fn create(&self, request: CreateWebview) -> Result<WebviewId> {
        if self.inner.closed.load(Ordering::Acquire) {
            return Err(WebviewError::Disposed("管理器已关闭".into()));
        }
        let config = &self.inner.config;
        request
            .options
            .validate()
            .map_err(WebviewError::InvalidArgument)?;
        if request.options.local_resource_roots.len() > config.limits.max_resource_roots {
            return Err(WebviewError::QuotaExceeded(format!(
                "localResourceRoots 数量 {} 超过上限 {}",
                request.options.local_resource_roots.len(),
                config.limits.max_resource_roots
            )));
        }

        let id = match &request.id {
            Some(id) => {
                if self.inner.records.read().contains_key(id) {
                    return Err(WebviewError::InvalidArgument(format!(
                        "Webview ID 已存在：{id}"
                    )));
                }
                id.clone()
            }
            None => loop {
                let candidate = WebviewId::generate();
                if !self.inner.records.read().contains_key(&candidate) {
                    break candidate;
                }
            },
        };

        // 先预占配额，后续任何失败都会通过 Drop 自动回滚。
        let quota = self.reserve(&request.owner)?;

        let resources = Arc::new(ResourceMapper::new(
            config.scheme.clone(),
            id.clone(),
            &request.options.local_resource_roots,
            config.limits.max_uri_len,
        ));
        let policy = Arc::new(SecurityPolicy::build(
            &resources,
            &request.options,
            config,
        )?);
        let initial_html = match request.html {
            Some(payload) => Some(self.prepare_html(&policy, payload)?),
            None => None,
        };

        let sink = self.make_sink();
        let options = request.options.clone();
        let bounds = request.bounds;
        let visible = request.visible;
        let new = NewWebview {
            id: id.clone(),
            parent: request.parent,
            bounds,
            options: options.clone(),
            initial_html: initial_html.clone(),
            visible,
            event_sink: sink,
            resources: (*resources).clone(),
            security: policy.clone(),
            config: Arc::new(config.clone()),
        };

        let handle = match tokio::time::timeout(config.create_timeout, self.inner.backend.create(new))
            .await
        {
            Ok(Ok(handle)) => handle,
            Ok(Err(err)) => return Err(err),
            Err(_) => return Err(WebviewError::Timeout(config.create_timeout)),
        };

        let load = if initial_html.is_some() {
            LoadState::Loaded
        } else {
            LoadState::Idle
        };
        let record = Arc::new(WebviewRecord {
            id: id.clone(),
            owner: request.owner,
            label: request.label,
            created_at: SystemTime::now(),
            handle,
            state: Mutex::new(RecordState {
                options,
                visible,
                active: visible,
                suspended: false,
                html: initial_html,
                pending_load: false,
                load,
                document_title: None,
                last_error: None,
                generation: 0,
                policy,
            }),
            resources,
        });
        self.inner.records.write().insert(id.clone(), record);
        quota.commit();
        self.inner.send(WebviewEvent::Created { id: id.clone() });
        tracing::debug!(webview = %id, backend = %self.inner.backend.descriptor().kind, "Webview 已创建");
        Ok(id)
    }

    fn reserve(&self, owner: &ExtensionId) -> Result<QuotaGuard> {
        let limits = &self.inner.config.limits;
        let mut q = self.inner.quotas.lock();
        if q.total >= limits.max_total {
            return Err(WebviewError::QuotaExceeded(format!(
                "全局 Webview 数量已达上限 {}",
                limits.max_total
            )));
        }
        let per = *q.per_extension.get(owner).unwrap_or(&0);
        if per >= limits.max_per_extension {
            return Err(WebviewError::QuotaExceeded(format!(
                "扩展 {owner} 的 Webview 数量已达上限 {}",
                limits.max_per_extension
            )));
        }
        q.total += 1;
        if q.total > q.peak_total {
            q.peak_total = q.total;
        }
        *q.per_extension.entry(owner.clone()).or_insert(0) += 1;
        Ok(QuotaGuard {
            inner: self.inner.clone(),
            owner: owner.clone(),
            committed: false,
        })
    }

    fn prepare_html(&self, policy: &SecurityPolicy, payload: HtmlPayload) -> Result<HtmlPayload> {
        let max = self.inner.config.limits.max_html_bytes;
        if payload.byte_len() > max {
            return Err(WebviewError::QuotaExceeded(format!(
                "HTML 体积 {} 字节超过上限 {max}",
                payload.byte_len()
            )));
        }
        let scripts = (self.inner.script_injector.read())(policy);
        let composed = policy.compose(&payload.html, &scripts);
        if composed.len() > max.saturating_add(64 * 1024) {
            return Err(WebviewError::QuotaExceeded(
                "HTML 注入后体积超过上限".into(),
            ));
        }
        Ok(HtmlPayload {
            html: composed,
            base: payload.base,
        })
    }

    // ---------------------------------------------------------------- 查询

    /// 按归属获取实例记录。
    pub fn record(&self, actor: &ExtensionId, id: &WebviewId) -> Result<Arc<WebviewRecord>> {
        let rec = self
            .inner
            .records
            .read()
            .get(id)
            .cloned()
            .ok_or_else(|| WebviewError::NotFound(id.to_string()))?;
        if &rec.owner != actor {
            return Err(WebviewError::Denied(format!(
                "扩展 {actor} 无权访问属于 {} 的 Webview {id}",
                rec.owner
            )));
        }
        if rec.handle.is_closed() {
            return Err(WebviewError::Disposed(id.to_string()));
        }
        Ok(rec)
    }

    /// 获取实例信息。
    pub fn info(&self, actor: &ExtensionId, id: &WebviewId) -> Result<WebviewInfo> {
        let rec = self.record(actor, id)?;
        Ok(rec.snapshot(self.inner.backend.descriptor().kind))
    }

    /// 列出实例。`owner` 为 `None` 时返回全部（宿主管理用途）。
    pub fn list(&self, owner: Option<&ExtensionId>) -> Vec<WebviewInfo> {
        let kind = self.inner.backend.descriptor().kind;
        let mut out: Vec<WebviewInfo> = self
            .inner
            .records
            .read()
            .values()
            .filter(|rec| owner.map(|o| &rec.owner == o).unwrap_or(true))
            .map(|rec| rec.snapshot(kind))
            .collect();
        out.sort_by(|a, b| a.created_at_ms.cmp(&b.created_at_ms).then(a.id.cmp(&b.id)));
        out
    }

    // ---------------------------------------------------------------- 内容

    /// 替换页面 HTML。内容会经过配额检查与安全策略组装。
    pub async fn set_html(
        &self,
        actor: &ExtensionId,
        id: &WebviewId,
        payload: HtmlPayload,
    ) -> Result<()> {
        let rec = self.record(actor, id)?;
        let (composed, should_load) = {
            let st = rec.state.lock();
            let policy = st.policy.clone();
            drop(st);
            let composed = self.prepare_html(&policy, payload)?;
            let st = rec.state.lock();
            let load_now = st.visible || st.options.retain_context_when_hidden;
            (composed, load_now)
        };
        {
            let mut st = rec.state.lock();
            st.html = Some(composed.clone());
            if should_load {
                st.load = LoadState::Loading;
                st.last_error = None;
                st.pending_load = false;
            } else {
                // 页面隐藏且不保留上下文：只记录文档，等重新显示时再加载。
                st.pending_load = true;
            }
        }
        if should_load {
            self.run(rec.handle.load_html(composed)).await?;
        }
        Ok(())
    }

    /// 向页面发送消息。返回 `false` 表示页面当前不存活、消息被丢弃。
    pub async fn post_message(
        &self,
        actor: &ExtensionId,
        id: &WebviewId,
        message: WebviewMessage,
    ) -> Result<bool> {
        let rec = self.record(actor, id)?;
        let deliver = {
            let st = rec.state.lock();
            st.visible || st.options.retain_context_when_hidden
        };
        if !deliver {
            tracing::debug!(webview = %id, "页面隐藏且未保留上下文，消息被丢弃");
            return Ok(false);
        }
        self.run(rec.handle.post_message(message)).await?;
        Ok(true)
    }

    /// 导航。受导航策略约束。
    pub async fn navigate(
        &self,
        actor: &ExtensionId,
        id: &WebviewId,
        url: &str,
    ) -> Result<NavigationOutcome> {
        let rec = self.record(actor, id)?;
        let parsed = Url::parse(url)
            .map_err(|e| WebviewError::InvalidArgument(format!("非法 URL：{e}")))?;
        let policy = rec.policy();
        match policy.decide_navigation(&parsed) {
            NavigationDecision::Allow => {
                self.run(rec.handle.navigate(url)).await?;
                Ok(NavigationOutcome::Allowed)
            }
            NavigationDecision::OpenExternal { url } => {
                self.inner.send(WebviewEvent::OpenExternal {
                    id: id.clone(),
                    url: url.clone(),
                });
                Ok(NavigationOutcome::OpenExternal(url))
            }
            NavigationDecision::Command { id: command } => Ok(NavigationOutcome::Command(command)),
            NavigationDecision::Block { reason } => {
                self.inner.send(WebviewEvent::NavigationBlocked {
                    id: id.clone(),
                    url: url.to_string(),
                    reason: reason.clone(),
                });
                Err(WebviewError::Denied(reason))
            }
        }
    }

    // ---------------------------------------------------------------- 显示

    /// 显示或隐藏。
    pub async fn set_visible(
        &self,
        actor: &ExtensionId,
        id: &WebviewId,
        visible: bool,
    ) -> Result<()> {
        let rec = self.record(actor, id)?;
        let (retained, generation, suspended) = {
            let mut st = rec.state.lock();
            if st.visible == visible {
                return Ok(());
            }
            st.generation = st.generation.wrapping_add(1);
            (
                st.options.retain_context_when_hidden,
                st.generation,
                st.suspended,
            )
        };

        // 不要直接在 `if` 条件里创建守卫：该临时值的生命周期会覆盖整个分支，
        // 包括其中的 `.await`，从而使 `set_visible` 的 Future 失去 `Send`。
        let pending_load = rec.state.lock().pending_load;
        if visible && (suspended || pending_load) {
            // 从未保留上下文的挂起/待加载状态恢复：先恢复渲染器，再重新加载文档。
            if suspended {
                self.run(rec.handle.resume()).await?;
                rec.state.lock().suspended = false;
            }
            let html = rec.state.lock().html.clone();
            if let Some(html) = html {
                {
                    let mut st = rec.state.lock();
                    st.load = LoadState::Loading;
                    st.pending_load = false;
                }
                self.run(rec.handle.load_html(html)).await?;
            }
        }
        self.run(rec.handle.set_visible(visible)).await?;
        {
            let mut st = rec.state.lock();
            st.visible = visible;
            st.active = visible;
        }
        self.inner.send(WebviewEvent::VisibilityChanged {
            id: id.clone(),
            visible,
        });

        if !visible && !retained {
            if let Some(delay) = self.inner.config.suspend_hidden_after {
                self.spawn_suspend(rec, generation, delay);
            }
        }
        Ok(())
    }

    fn spawn_suspend(&self, rec: Arc<WebviewRecord>, generation: u64, delay: Duration) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            tracing::warn!("没有 tokio 运行时，跳过隐藏挂起任务");
            return;
        };
        runtime.spawn(async move {
            tokio::time::sleep(delay).await;
            let should = {
                let st = rec.state.lock();
                !st.visible
                    && !st.options.retain_context_when_hidden
                    && st.generation == generation
                    && !st.suspended
            };
            if !should {
                return;
            }
            match rec.handle.suspend().await {
                Ok(()) => {
                    let mut st = rec.state.lock();
                    if st.generation == generation && !st.visible {
                        st.suspended = true;
                        st.load = LoadState::Idle;
                    }
                    tracing::debug!(webview = %rec.id, "已挂起隐藏的 Webview 渲染器");
                }
                Err(err) => {
                    tracing::warn!(webview = %rec.id, error = %err, "挂起 Webview 失败");
                }
            }
        });
    }

    /// 修改位置与尺寸。
    pub async fn set_bounds(
        &self,
        actor: &ExtensionId,
        id: &WebviewId,
        bounds: Bounds,
    ) -> Result<()> {
        let rec = self.record(actor, id)?;
        rec.handle.set_bounds(bounds).await?;
        Ok(())
    }

    /// 更新选项。
    ///
    /// `localResourceRoots` 与 CSP 会立即重建策略并热更新到资源映射器；
    /// 导航与权限策略在创建时锁存，修改后仅影响后续创建/加载的页面。
    pub async fn set_options(
        &self,
        actor: &ExtensionId,
        id: &WebviewId,
        options: WebviewOptions,
    ) -> Result<()> {
        let rec = self.record(actor, id)?;
        options.validate().map_err(WebviewError::InvalidArgument)?;
        let limits = &self.inner.config.limits;
        if options.local_resource_roots.len() > limits.max_resource_roots {
            return Err(WebviewError::QuotaExceeded(format!(
                "localResourceRoots 数量超过上限 {}",
                limits.max_resource_roots
            )));
        }
        let (zoom_changed, zoom) = {
            let mut st = rec.state.lock();
            let old = st.options.clone();
            let zoom_changed = (old.zoom - options.zoom).abs() > f64::EPSILON;
            if old.local_resource_roots != options.local_resource_roots {
                rec.resources.set_roots(&options.local_resource_roots);
            }
            let policy = Arc::new(SecurityPolicy::build(
                &rec.resources,
                &options,
                &self.inner.config,
            )?);
            st.policy = policy;
            st.options = options.clone();
            (zoom_changed, options.zoom)
        };
        self.run(rec.handle.set_options(options)).await?;
        if zoom_changed {
            self.run(rec.handle.set_zoom(zoom)).await?;
        }
        Ok(())
    }

    /// 设置缩放。
    pub async fn set_zoom(&self, actor: &ExtensionId, id: &WebviewId, zoom: f64) -> Result<()> {
        if !(0.25..=5.0).contains(&zoom) {
            return Err(WebviewError::InvalidArgument(format!(
                "zoom 超出范围 0.25..=5.0：{zoom}"
            )));
        }
        let rec = self.record(actor, id)?;
        rec.state.lock().options.zoom = zoom;
        self.run(rec.handle.set_zoom(zoom)).await?;
        Ok(())
    }

    /// 请求焦点。
    pub async fn focus(&self, actor: &ExtensionId, id: &WebviewId) -> Result<()> {
        let rec = self.record(actor, id)?;
        self.run(rec.handle.focus()).await?;
        Ok(())
    }

    /// 重新加载。
    pub async fn reload(
        &self,
        actor: &ExtensionId,
        id: &WebviewId,
        ignore_cache: bool,
    ) -> Result<()> {
        let rec = self.record(actor, id)?;
        let suspended = rec.state.lock().suspended;
        if suspended {
            // 挂起状态下没有页面可重载，走恢复流程。
            return self.set_visible(actor, id, true).await;
        }
        self.run(rec.handle.reload(ignore_cache)).await?;
        Ok(())
    }

    /// 在页面中执行脚本。
    pub async fn evaluate(
        &self,
        actor: &ExtensionId,
        id: &WebviewId,
        script: &str,
    ) -> Result<Option<String>> {
        let rec = self.record(actor, id)?;
        if !rec.options().enable_scripts {
            return Err(WebviewError::Denied("该 Webview 未启用脚本".into()));
        }
        self.run(rec.handle.evaluate(script)).await
    }

    // ---------------------------------------------------------------- 销毁

    /// 销毁单个实例。
    pub async fn dispose(&self, actor: &ExtensionId, id: &WebviewId) -> Result<()> {
        let rec = {
            let rec = self
                .inner
                .records
                .read()
                .get(id)
                .cloned()
                .ok_or_else(|| WebviewError::NotFound(id.to_string()))?;
            if &rec.owner != actor {
                return Err(WebviewError::Denied(format!(
                    "扩展 {actor} 无权销毁属于 {} 的 Webview {id}",
                    rec.owner
                )));
            }
            rec
        };
        let removed = self.inner.records.write().remove(id);
        if removed.is_none() {
            return Ok(());
        }
        self.inner.release_quota(&rec.owner);
        if let Err(err) =
            tokio::time::timeout(self.inner.config.command_timeout, rec.handle.close()).await
        {
            tracing::warn!(webview = %id, error = %err, "关闭 Webview 超时");
        }
        self.inner.send(WebviewEvent::Closed {
            id: id.clone(),
            reason: CloseReason::Host,
        });
        Ok(())
    }

    /// 销毁某个扩展的全部实例（扩展停用/宿主退出时调用）。
    pub async fn dispose_owner(&self, owner: &ExtensionId, reason: CloseReason) {
        self.close_records(Some(owner), reason).await;
    }

    async fn close_records(&self, filter: Option<&ExtensionId>, reason: CloseReason) {
        let ids: Vec<WebviewId> = self
            .inner
            .records
            .read()
            .iter()
            .filter(|(_, rec)| filter.map(|o| &rec.owner == o).unwrap_or(true))
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            let Some(rec) = self.inner.records.write().remove(&id) else {
                continue;
            };
            self.inner.release_quota(&rec.owner);
            if tokio::time::timeout(self.inner.config.command_timeout, rec.handle.close())
                .await
                .is_err()
            {
                tracing::warn!(webview = %id, "关闭 Webview 超时");
            }
            self.inner.send(WebviewEvent::Closed {
                id: id.clone(),
                reason,
            });
        }
    }

    /// 关闭管理器：销毁全部实例并关闭后端。
    pub async fn shutdown(&self) {
        if self.inner.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        self.close_records(None, CloseReason::OwnerShutdown).await;
        if let Err(err) = self.inner.backend.shutdown().await {
            tracing::warn!(error = %err, "关闭 Webview 后端失败");
        }
    }

    // ---------------------------------------------------------------- 内部

    async fn run<T>(&self, fut: impl Future<Output = Result<T>>) -> Result<T> {
        match tokio::time::timeout(self.inner.config.command_timeout, fut).await {
            Ok(result) => result,
            Err(_) => Err(WebviewError::Timeout(self.inner.config.command_timeout)),
        }
    }

    fn make_sink(&self) -> EventSink {
        let weak: Weak<ManagerInner> = Arc::downgrade(&self.inner);
        Arc::new(move |event| {
            if let Some(inner) = weak.upgrade() {
                on_backend_event(&inner, event);
            }
        })
    }
}

fn on_backend_event(inner: &Arc<ManagerInner>, event: WebviewEvent) {
    let id = event.id().clone();
    let record = inner.records.read().get(&id).cloned();

    if let Some(rec) = &record {
        let mut st = rec.state.lock();
        match &event {
            WebviewEvent::LoadStarted { .. } => {
                st.load = LoadState::Loading;
                st.last_error = None;
            }
            WebviewEvent::LoadFinished { ok, error, .. } => {
                if *ok {
                    st.load = LoadState::Loaded;
                    st.last_error = None;
                } else {
                    let message = error.clone().unwrap_or_else(|| "加载失败".into());
                    st.load = LoadState::Failed {
                        error: message.clone(),
                    };
                    st.last_error = Some(message);
                }
            }
            WebviewEvent::DocumentTitle { title, .. } => {
                st.document_title = Some(title.clone());
            }
            WebviewEvent::VisibilityChanged { visible, .. } => {
                st.visible = *visible;
                st.active = *visible;
            }
            _ => {}
        }
    }

    if let WebviewEvent::Closed { .. } = &event {
        let removed = inner.records.write().remove(&id);
        match removed {
            Some(rec) => {
                inner.release_quota(&rec.owner);
            }
            None => {
                // 记录已由 `dispose` 移除并发出过 Closed，这里不再重复广播。
                return;
            }
        }
    }

    // Created / VisibilityChanged 由管理器统一发出，避免重复通知。
    if !matches!(
        event,
        WebviewEvent::Created { .. } | WebviewEvent::VisibilityChanged { .. }
    ) {
        inner.send(event);
    }
}

/// 供测试使用的辅助函数：等待某个 Webview 进入指定加载状态。
pub async fn wait_for_load(
    manager: &WebviewManager,
    actor: &ExtensionId,
    id: &WebviewId,
    timeout: Duration,
) -> Result<LoadState> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let state = manager.record(actor, id)?.load_state();
        if matches!(state, LoadState::Loaded | LoadState::Failed { .. }) {
            return Ok(state);
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(WebviewError::Timeout(timeout));
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// 占位：确保 [`Command`] 在公开 API 中被引用，方便平台后端复用。
pub fn command_name(command: &Command) -> &'static str {
    command.name()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::MockBackend;
    use serde_json::json;
    use std::path::PathBuf;

    fn manager() -> (WebviewManager, Arc<MockBackend>) {
        let backend = Arc::new(MockBackend::new());
        let config = WebviewConfig {
            suspend_hidden_after: Some(Duration::from_millis(20)),
            ..Default::default()
        };
        let mgr = WebviewManager::new(backend.clone(), config).unwrap();
        (mgr, backend)
    }

    fn owner() -> ExtensionId {
        ExtensionId::new_unchecked("acme.demo")
    }

    #[tokio::test]
    async fn 创建_发送消息_销毁() {
        let (mgr, backend) = manager();
        let id = mgr
            .create(CreateWebview {
                html: Some(HtmlPayload::new("<html><body>hi</body></html>")),
                ..CreateWebview::new(owner(), "panel")
            })
            .await
            .unwrap();

        let rec = mgr.record(&owner(), &id).unwrap();
        let html = rec.html().unwrap().html;
        assert!(html.contains("Content-Security-Policy"));
        assert!(html.contains(&format!("wencode-webview://{id}")));

        let delivered = mgr
            .post_message(&owner(), &id, WebviewMessage::new(json!({"type":"ping"})))
            .await
            .unwrap();
        assert!(delivered);
        let state = backend.state(&id).unwrap();
        assert_eq!(state.messages_to_page, vec![json!({"type":"ping"})]);

        mgr.dispose(&owner(), &id).await.unwrap();
        assert!(matches!(
            mgr.info(&owner(), &id),
            Err(WebviewError::NotFound(_))
        ));
        assert_eq!(mgr.stats().total, 0);
    }

    #[tokio::test]
    async fn 归属校验防止越权() {
        let (mgr, _backend) = manager();
        let id = mgr
            .create(CreateWebview::new(owner(), "panel"))
            .await
            .unwrap();
        let other = ExtensionId::new_unchecked("evil.ext");
        assert!(matches!(
            mgr.post_message(&other, &id, WebviewMessage::new(json!(1)))
                .await,
            Err(WebviewError::Denied(_))
        ));
        assert!(matches!(
            mgr.set_html(&other, &id, HtmlPayload::new("x")).await,
            Err(WebviewError::Denied(_))
        ));
        assert!(matches!(
            mgr.dispose(&other, &id).await,
            Err(WebviewError::Denied(_))
        ));
        // 原所有者仍可正常操作
        assert!(mgr.set_visible(&owner(), &id, false).await.is_ok());
    }

    #[tokio::test]
    async fn 配额限制与回滚() {
        let backend = Arc::new(MockBackend::new());
        let config = WebviewConfig {
            limits: crate::config::Limits {
                max_total: 4,
                max_per_extension: 2,
                ..Default::default()
            },
            ..Default::default()
        };
        let mgr = WebviewManager::new(backend, config).unwrap();
        let a = mgr.create(CreateWebview::new(owner(), "1")).await.unwrap();
        let _b = mgr.create(CreateWebview::new(owner(), "2")).await.unwrap();
        let err = mgr
            .create(CreateWebview::new(owner(), "3"))
            .await
            .err()
            .unwrap();
        assert!(matches!(err, WebviewError::QuotaExceeded(_)));

        // 其他扩展仍有额度
        let other = ExtensionId::new_unchecked("other.ext");
        let c = mgr.create(CreateWebview::new(other.clone(), "c")).await.unwrap();

        // 销毁后额度释放
        mgr.dispose(&owner(), &a).await.unwrap();
        assert!(mgr.create(CreateWebview::new(owner(), "4")).await.is_ok());
        mgr.dispose(&other, &c).await.unwrap();
    }

    #[tokio::test]
    async fn 不保留上下文时隐藏会挂起并丢弃消息() {
        let (mgr, backend) = manager();
        let id = mgr
            .create(CreateWebview {
                html: Some(HtmlPayload::new("<p>hello</p>")),
                ..CreateWebview::new(owner(), "panel")
            })
            .await
            .unwrap();

        mgr.set_visible(&owner(), &id, false).await.unwrap();
        // 隐藏期间消息不投递
        let delivered = mgr
            .post_message(&owner(), &id, WebviewMessage::new(json!("x")))
            .await
            .unwrap();
        assert!(!delivered);

        // 等待延迟挂起
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert!(mgr.record(&owner(), &id).unwrap().is_suspended());
        assert!(backend.state(&id).unwrap().suspended);

        // 重新显示：恢复并重新加载文档
        mgr.set_visible(&owner(), &id, true).await.unwrap();
        let rec = mgr.record(&owner(), &id).unwrap();
        assert!(!rec.is_suspended());
        assert_eq!(rec.load_state(), LoadState::Loaded);
        let state = backend.state(&id).unwrap();
        assert!(state.html.is_some(), "恢复后应重新加载文档");
        assert!(!state.suspended);
    }

    #[tokio::test]
    async fn 保留上下文时隐藏不挂起且消息可投递() {
        let (mgr, backend) = manager();
        let mut opts = WebviewOptions::default();
        opts.retain_context_when_hidden = true;
        let id = mgr
            .create(CreateWebview {
                options: opts,
                html: Some(HtmlPayload::new("<p>hello</p>")),
                ..CreateWebview::new(owner(), "panel")
            })
            .await
            .unwrap();
        mgr.set_visible(&owner(), &id, false).await.unwrap();
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert!(!mgr.record(&owner(), &id).unwrap().is_suspended());
        assert!(!backend.state(&id).unwrap().suspended);
        let delivered = mgr
            .post_message(&owner(), &id, WebviewMessage::new(json!("still")))
            .await
            .unwrap();
        assert!(delivered);
    }

    #[tokio::test]
    async fn 隐藏时设置_html_只保存不加载() {
        let (mgr, backend) = manager();
        let id = mgr
            .create(CreateWebview::new(owner(), "panel"))
            .await
            .unwrap();
        mgr.set_visible(&owner(), &id, false).await.unwrap();
        // 立即取消挂起计时，避免 20ms 后挂起干扰
        mgr.set_visible(&owner(), &id, true).await.unwrap();
        mgr.set_visible(&owner(), &id, false).await.unwrap();

        mgr.set_html(&owner(), &id, HtmlPayload::new("<p>later</p>"))
            .await
            .unwrap();
        assert!(backend.state(&id).unwrap().html.is_none());
        assert!(mgr.record(&owner(), &id).unwrap().html().is_some());

        mgr.set_visible(&owner(), &id, true).await.unwrap();
        let state = backend.state(&id).unwrap();
        assert!(state.html.unwrap().html.contains("later"));
    }

    #[tokio::test]
    async fn 导航策略与事件() {
        let (mgr, _backend) = manager();
        let id = mgr
            .create(CreateWebview::new(owner(), "panel"))
            .await
            .unwrap();
        let mut rx = mgr.subscribe();

        let outcome = mgr
            .navigate(&owner(), &id, "https://example.com/docs")
            .await
            .unwrap();
        assert_eq!(
            outcome,
            NavigationOutcome::OpenExternal("https://example.com/docs".into())
        );
        let ev = rx.recv().await.unwrap();
        assert!(matches!(ev, WebviewEvent::OpenExternal { .. }));

        let err = mgr
            .navigate(&owner(), &id, "file:///etc/passwd")
            .await
            .unwrap_err();
        assert!(matches!(err, WebviewError::Denied(_)));
        let ev = rx.recv().await.unwrap();
        assert!(matches!(ev, WebviewEvent::NavigationBlocked { .. }));

        let internal = format!("wencode-webview://{id}/media/a.js");
        let outcome = mgr.navigate(&owner(), &id, &internal).await.unwrap();
        assert_eq!(outcome, NavigationOutcome::Allowed);
    }

    #[tokio::test]
    async fn 页面消息与加载事件广播() {
        let (mgr, backend) = manager();
        let id = mgr
            .create(CreateWebview::new(owner(), "panel"))
            .await
            .unwrap();
        let mut rx = mgr.subscribe();
        backend.emit_message(&id, json!({"hello":"world"})).unwrap();
        let ev = rx.recv().await.unwrap();
        match ev {
            WebviewEvent::Message { id: got, message } => {
                assert_eq!(got, id);
                assert_eq!(message.data, json!({"hello":"world"}));
                assert_eq!(message.origin, format!("wencode-webview://{id}"));
            }
            other => panic!("意外事件：{other:?}"),
        }

        mgr.set_html(&owner(), &id, HtmlPayload::new("<p>x</p>"))
            .await
            .unwrap();
        let state = mgr.record(&owner(), &id).unwrap().load_state();
        assert_eq!(state, LoadState::Loaded);
    }

    #[tokio::test]
    async fn 热更新资源根与选项() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("a.txt"), "a").unwrap();
        let (mgr, _backend) = manager();
        let id = mgr
            .create(CreateWebview::new(owner(), "panel"))
            .await
            .unwrap();
        let rec = mgr.record(&owner(), &id).unwrap();
        // 初始没有根目录，不可映射
        assert!(rec.resources().as_uri(&root.join("a.txt")).is_err());

        let mut opts = WebviewOptions::default();
        opts.local_resource_roots = vec![PathBuf::from(root)];
        opts.zoom = 1.5;
        mgr.set_options(&owner(), &id, opts).await.unwrap();
        assert!(rec.resources().as_uri(&root.join("a.txt")).is_ok());
        assert!((rec.options().zoom - 1.5).abs() < f64::EPSILON);
    }

    #[tokio::test]
    async fn 扩展退出时销毁全部实例() {
        let (mgr, _backend) = manager();
        for i in 0..3 {
            mgr.create(CreateWebview::new(owner(), format!("p{i}")))
                .await
                .unwrap();
        }
        let other = ExtensionId::new_unchecked("other.ext");
        mgr.create(CreateWebview::new(other.clone(), "keep"))
            .await
            .unwrap();
        mgr.dispose_owner(&owner(), CloseReason::OwnerShutdown).await;
        assert_eq!(mgr.list(Some(&owner())).len(), 0);
        assert_eq!(mgr.list(Some(&other)).len(), 1);
        assert_eq!(mgr.stats().total, 1);
    }

    #[tokio::test]
    async fn 自定义_脚本注入器() {
        let backend = Arc::new(MockBackend::new());
        let mgr = WebviewManager::new(backend, WebviewConfig::default()).unwrap();
        mgr.set_script_injector(Arc::new(|_| vec!["<script>/*shim*/</script>".into()]));
        let id = mgr
            .create(CreateWebview {
                html: Some(HtmlPayload::new("<html><head></head><body></body></html>")),
                ..CreateWebview::new(owner(), "panel")
            })
            .await
            .unwrap();
        let html = mgr.record(&owner(), &id).unwrap().html().unwrap().html;
        assert!(html.contains("/*shim*/"));
    }

    #[tokio::test]
    async fn 关闭管理器后拒绝创建() {
        let (mgr, _backend) = manager();
        let id = mgr
            .create(CreateWebview::new(owner(), "panel"))
            .await
            .unwrap();
        let mut rx = mgr.subscribe();
        mgr.shutdown().await;
        let ev = rx.recv().await.unwrap();
        assert!(matches!(
            ev,
            WebviewEvent::Closed {
                reason: CloseReason::OwnerShutdown,
                ..
            }
        ));
        assert!(matches!(
            mgr.create(CreateWebview::new(owner(), "x")).await,
            Err(WebviewError::Disposed(_))
        ));
        let _ = id;
    }
}
