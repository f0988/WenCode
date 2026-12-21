//! `WebviewPanel`：VS Code P0/P1 兼容的 Webview 面板句柄。
//!
//! 一个 `WebviewPanel` 对应管理器中的一个 Webview 实例，方法语义对齐 VS Code：
//!
//! * `webview.html = ...` ↔ [`WebviewPanel::set_html`] / [`WebviewPanel::html`]；
//! * `webview.postMessage(...)` ↔ [`WebviewPanel::post_message`]；
//! * `webview.asWebviewUri(path)` ↔ [`WebviewPanel::as_webview_uri`]；
//! * `webview.onDidReceiveMessage(...)` ↔ [`WebviewPanel::on_did_receive_message`]；
//! * `onDidChangeViewState` / `onDidDispose` ↔
//!   [`WebviewPanel::on_did_change_view_state`] / [`WebviewPanel::on_did_dispose`]；
//! * `webview.options` ↔ [`WebviewPanel::options`]；
//! * `retainContextWhenHidden` ↔ [`WebviewPanel::retain_context_when_hidden`]。
//!
//! 所有对管理器的调用都带 `owner`（扩展 ID），因此即使扩展持有其他扩展的
//! 面板 ID 也无法越权操作（管理器会返回 [`WebviewError::Denied`]）。

use std::path::Path;
use std::sync::Arc;

use parking_lot::Mutex;

use webview_core::backend::WebviewEvent;
use webview_core::error::{Result, WebviewError};
use webview_core::manager::{CreateWebview, NavigationOutcome, WebviewInfo, WebviewManager};
use webview_core::message::{PageMessage, WebviewMessage};
use webview_core::types::{
    Bounds, ExtensionId, HtmlPayload, ParentWindow, WebviewId, WebviewOptions,
};

use crate::serializer::SerializedPanel;

/// 页面 → 宿主消息回调。
pub type MessageCallback = Arc<dyn Fn(&PageMessage) + Send + Sync>;
/// 视图状态变化回调。
pub type StateChangeCallback = Arc<dyn Fn(&WebviewInfo) + Send + Sync>;
/// 销毁回调。
pub type DisposeCallback = Arc<dyn Fn() + Send + Sync>;

struct PanelCallbacks {
    on_message: Vec<MessageCallback>,
    on_state_change: Vec<StateChangeCallback>,
    on_dispose: Vec<DisposeCallback>,
}

impl PanelCallbacks {
    fn new() -> Self {
        Self {
            on_message: Vec::new(),
            on_state_change: Vec::new(),
            on_dispose: Vec::new(),
        }
    }
}

struct PanelInner {
    manager: Arc<WebviewManager>,
    owner: ExtensionId,
    id: WebviewId,
    view_type: String,
    title: Mutex<Option<String>>,
    options: Mutex<WebviewOptions>,
    bounds: Mutex<Bounds>,
    state: Mutex<Option<String>>,
    callbacks: Mutex<PanelCallbacks>,
    disposed: Mutex<bool>,
}

/// VS Code 兼容的 Webview 面板句柄（可克隆，克隆共享同一实例）。
#[derive(Clone)]
pub struct WebviewPanel {
    inner: Arc<PanelInner>,
}

impl WebviewPanel {
    /// 在管理器中创建新实例并返回面板。
    pub async fn create(
        manager: Arc<WebviewManager>,
        owner: ExtensionId,
        view_type: impl Into<String>,
        parent: ParentWindow,
        bounds: Bounds,
        options: WebviewOptions,
        visible: bool,
    ) -> Result<Self> {
        Self::create_with_optional_title(
            manager,
            owner,
            view_type.into(),
            None,
            parent,
            bounds,
            options,
            visible,
        )
        .await
    }

    /// 创建带标题的面板（对应 `window.createWebviewPanel(viewType, title, ...)`）。
    pub async fn create_with_title(
        manager: Arc<WebviewManager>,
        owner: ExtensionId,
        view_type: impl Into<String>,
        title: impl Into<String>,
        parent: ParentWindow,
        bounds: Bounds,
        options: WebviewOptions,
        visible: bool,
    ) -> Result<Self> {
        Self::create_with_optional_title(
            manager,
            owner,
            view_type.into(),
            Some(title.into()),
            parent,
            bounds,
            options,
            visible,
        )
        .await
    }

    async fn create_with_optional_title(
        manager: Arc<WebviewManager>,
        owner: ExtensionId,
        view_type: String,
        title: Option<String>,
        parent: ParentWindow,
        bounds: Bounds,
        options: WebviewOptions,
        visible: bool,
    ) -> Result<Self> {
        let label = title.clone().unwrap_or_else(|| view_type.clone());
        let mut request = CreateWebview::new(owner.clone(), label);
        request.parent = parent;
        request.bounds = bounds;
        request.options = options.clone();
        request.visible = visible;
        let id = manager.create(request).await?;
        Ok(Self::from_parts(
            manager, owner, id, view_type, title, options, bounds, None,
        ))
    }

    /// 从序列化描述恢复面板（复用原 Webview ID，若仍合法）。
    pub async fn create_from_serialized(
        manager: Arc<WebviewManager>,
        owner: ExtensionId,
        parent: ParentWindow,
        data: &SerializedPanel,
    ) -> Result<Self> {
        let mut request = CreateWebview::new(
            owner.clone(),
            data.title
                .clone()
                .unwrap_or_else(|| data.view_type.clone()),
        );
        request.parent = parent;
        request.bounds = data.bounds;
        request.options = data.options.clone();
        request.visible = data.visible;
        request.id = data.webview_id.clone();
        let id = manager.create(request).await?;
        Ok(Self::from_parts(
            manager,
            owner,
            id,
            data.view_type.clone(),
            data.title.clone(),
            data.options.clone(),
            data.bounds,
            data.state.clone(),
        ))
    }

    fn from_parts(
        manager: Arc<WebviewManager>,
        owner: ExtensionId,
        id: WebviewId,
        view_type: String,
        title: Option<String>,
        options: WebviewOptions,
        bounds: Bounds,
        state: Option<String>,
    ) -> Self {
        let inner = Arc::new(PanelInner {
            manager,
            owner,
            id,
            view_type,
            title: Mutex::new(title),
            options: Mutex::new(options),
            bounds: Mutex::new(bounds),
            state: Mutex::new(state),
            callbacks: Mutex::new(PanelCallbacks::new()),
            disposed: Mutex::new(false),
        });
        spawn_listener(inner.clone());
        Self { inner }
    }

    // ---------------------------------------------------------------- 身份

    /// 实例 ID。
    pub fn id(&self) -> &WebviewId {
        &self.inner.id
    }

    /// 所属扩展。
    pub fn owner(&self) -> &ExtensionId {
        &self.inner.owner
    }

    /// 视图类型。
    pub fn view_type(&self) -> &str {
        &self.inner.view_type
    }

    /// 面板标题（对应 VS Code 的 `panel.title`）。
    pub fn title(&self) -> Option<String> {
        self.inner.title.lock().clone()
    }

    /// 更新面板标题。核心管理器中的标签在创建时确定，这里保存兼容层视图。
    pub fn set_title(&self, title: impl Into<String>) {
        *self.inner.title.lock() = Some(title.into());
    }

    /// 扩展保存的不透明状态文本（用于面板恢复）。
    pub fn state(&self) -> Option<String> {
        self.inner.state.lock().clone()
    }

    /// 保存扩展的不透明状态文本。
    pub fn set_state(&self, state: Option<String>) {
        *self.inner.state.lock() = state;
    }

    /// 虚拟源：`wencode-webview://<webview-id>`。
    pub fn origin(&self) -> Result<String> {
        let rec = self
            .inner
            .manager
            .record(&self.inner.owner, &self.inner.id)?;
        Ok(rec.origin())
    }

    /// 当前 Webview 选项。
    pub fn options(&self) -> WebviewOptions {
        self.inner.options.lock().clone()
    }

    /// 实例信息快照。
    pub fn info(&self) -> Result<WebviewInfo> {
        self.inner.manager.info(&self.inner.owner, &self.inner.id)
    }

    // ---------------------------------------------------------------- 内容

    /// 替换页面 HTML（对应 VS Code 的 `webview.html = ...`）。
    pub async fn set_html(&self, html: impl Into<String>) -> Result<()> {
        self.ensure_alive()?;
        self.inner
            .manager
            .set_html(
                &self.inner.owner,
                &self.inner.id,
                HtmlPayload::new(html.into()),
            )
            .await
    }

    /// [`WebviewPanel::set_html`] 的别名，对齐 VS Code 的属性名。
    pub async fn html(&self, html: impl Into<String>) -> Result<()> {
        self.set_html(html).await
    }

    /// 带 base URI 的 HTML 更新。
    pub async fn set_html_with_base(
        &self,
        html: impl Into<String>,
        base: impl Into<String>,
    ) -> Result<()> {
        self.ensure_alive()?;
        self.inner
            .manager
            .set_html(
                &self.inner.owner,
                &self.inner.id,
                HtmlPayload::new(html.into()).with_base(base.into()),
            )
            .await
    }

    /// 向页面发送消息。返回 `false` 表示页面隐藏且不保留上下文，消息被丢弃。
    pub async fn post_message(&self, message: WebviewMessage) -> Result<bool> {
        self.ensure_alive()?;
        self.inner
            .manager
            .post_message(&self.inner.owner, &self.inner.id, message)
            .await
    }

    /// 以 `JSON` 值发送消息。
    pub async fn post_message_value(&self, value: serde_json::Value) -> Result<bool> {
        self.post_message(WebviewMessage::new(value)).await
    }

    // ---------------------------------------------------------------- 资源

    /// 本地文件路径 → 可加载的 Webview URI（对应 `asWebviewUri`）。
    ///
    /// 只有位于 `localResourceRoots` 白名单内的文件才允许映射。
    pub fn as_webview_uri(&self, local: &Path) -> Result<String> {
        let rec = self
            .inner
            .manager
            .record(&self.inner.owner, &self.inner.id)?;
        let url = rec.resources().as_uri(local)?;
        Ok(url.as_str().to_string())
    }

    /// 更新 `localResourceRoots` 并热更新到资源映射器。
    pub async fn set_local_resource_roots(&self, roots: Vec<std::path::PathBuf>) -> Result<()> {
        let mut options = self.options();
        options.local_resource_roots = roots;
        self.set_options(options).await
    }

    // ---------------------------------------------------------------- 显示

    /// 显示 / 隐藏。
    pub async fn set_visible(&self, visible: bool) -> Result<()> {
        self.ensure_alive()?;
        self.inner
            .manager
            .set_visible(&self.inner.owner, &self.inner.id, visible)
            .await
    }

    /// 修改矩形。
    pub async fn set_bounds(&self, bounds: Bounds) -> Result<()> {
        self.ensure_alive()?;
        *self.inner.bounds.lock() = bounds;
        self.inner
            .manager
            .set_bounds(&self.inner.owner, &self.inner.id, bounds)
            .await
    }

    /// 显示并请求焦点（P1 `reveal`）。
    pub async fn reveal(&self) -> Result<()> {
        self.set_visible(true).await?;
        self.focus().await
    }

    /// 更新全部选项。
    pub async fn set_options(&self, options: WebviewOptions) -> Result<()> {
        self.ensure_alive()?;
        self.inner
            .manager
            .set_options(&self.inner.owner, &self.inner.id, options.clone())
            .await?;
        *self.inner.options.lock() = options;
        Ok(())
    }

    /// 隐藏时是否保留页面上下文（P1 `retainContextWhenHidden`）。
    pub async fn retain_context_when_hidden(&self, retain: bool) -> Result<()> {
        let mut options = self.options();
        options.retain_context_when_hidden = retain;
        self.set_options(options).await
    }

    /// 读取 `retainContextWhenHidden`。
    pub fn is_retain_context_when_hidden(&self) -> bool {
        self.inner.options.lock().retain_context_when_hidden
    }

    /// 设置缩放。
    pub async fn set_zoom(&self, zoom: f64) -> Result<()> {
        self.ensure_alive()?;
        self.inner.options.lock().zoom = zoom;
        self.inner
            .manager
            .set_zoom(&self.inner.owner, &self.inner.id, zoom)
            .await
    }

    /// 请求焦点。
    pub async fn focus(&self) -> Result<()> {
        self.ensure_alive()?;
        self.inner.manager.focus(&self.inner.owner, &self.inner.id).await
    }

    /// 重新加载。
    pub async fn reload(&self, ignore_cache: bool) -> Result<()> {
        self.ensure_alive()?;
        self.inner
            .manager
            .reload(&self.inner.owner, &self.inner.id, ignore_cache)
            .await
    }

    /// 在页面中执行脚本。
    pub async fn evaluate(&self, script: &str) -> Result<Option<String>> {
        self.ensure_alive()?;
        self.inner
            .manager
            .evaluate(&self.inner.owner, &self.inner.id, script)
            .await
    }

    /// 导航（受导航策略约束）。
    pub async fn navigate(&self, url: &str) -> Result<NavigationOutcome> {
        self.ensure_alive()?;
        self.inner
            .manager
            .navigate(&self.inner.owner, &self.inner.id, url)
            .await
    }

    // ---------------------------------------------------------------- 回调

    /// 注册页面 → 宿主消息回调（对应 `onDidReceiveMessage`）。
    pub fn on_did_receive_message(&self, callback: MessageCallback) {
        self.inner.callbacks.lock().on_message.push(callback);
    }

    /// 注册视图状态变化回调（对应 P1 `onDidChangeViewState`）。
    pub fn on_did_change_view_state(&self, callback: StateChangeCallback) {
        self.inner.callbacks.lock().on_state_change.push(callback);
    }

    /// 注册销毁回调（对应 P1 `onDidDispose`）。
    pub fn on_did_dispose(&self, callback: DisposeCallback) {
        self.inner.callbacks.lock().on_dispose.push(callback);
    }

    // ---------------------------------------------------------------- 序列化

    /// 生成序列化描述。
    pub fn serialize(&self) -> Result<SerializedPanel> {
        let info = self.info()?;
        Ok(SerializedPanel {
            view_type: self.inner.view_type.clone(),
            title: self
                .inner
                .title
                .lock()
                .clone()
                .or_else(|| info.document_title.clone()),
            state: self.inner.state.lock().clone(),
            webview_id: Some(self.inner.id.clone()),
            options: self.options(),
            bounds: *self.inner.bounds.lock(),
            visible: info.visible,
        })
    }

    // ---------------------------------------------------------------- 销毁

    /// 销毁实例。
    pub async fn dispose(&self) -> Result<()> {
        if *self.inner.disposed.lock() {
            return Ok(());
        }
        let result = self
            .inner
            .manager
            .dispose(&self.inner.owner, &self.inner.id)
            .await;
        handle_dispose(self.inner.clone());
        result
    }

    fn ensure_alive(&self) -> Result<()> {
        if *self.inner.disposed.lock() {
            return Err(WebviewError::Disposed(self.inner.id.to_string()));
        }
        Ok(())
    }
}

/// 订阅管理器事件，过滤本面板实例并分发给回调。
fn spawn_listener(inner: Arc<PanelInner>) {
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        // 没有 tokio 运行时（例如纯序列化/测试场景）：调用方仍可通过
        // `WebviewPanel::info` 轮询状态。
        return;
    };
    runtime.spawn(async move {
        let mut rx = inner.manager.subscribe();
        loop {
            let ev = match rx.recv().await {
                Ok(ev) => ev,
                Err(_) => break,
            };
            if ev.id() != &inner.id {
                continue;
            }
            let keep_running = handle_event(&inner, ev);
            if !keep_running {
                break;
            }
        }
    });
}

fn handle_event(inner: &Arc<PanelInner>, ev: WebviewEvent) -> bool {
    match ev {
        WebviewEvent::Message { message, .. } => {
            let list = inner.callbacks.lock().on_message.clone();
            for callback in &list {
                callback(&message);
            }
            true
        }
        WebviewEvent::Closed { .. } => {
            handle_dispose(inner.clone());
            false
        }
        _ => {
            if let Ok(info) = inner.manager.info(&inner.owner, &inner.id) {
                let list = inner.callbacks.lock().on_state_change.clone();
                for callback in &list {
                    callback(&info);
                }
            }
            true
        }
    }
}

fn handle_dispose(inner: Arc<PanelInner>) {
    let should = {
        let mut guard = inner.disposed.lock();
        if *guard {
            false
        } else {
            *guard = true;
            true
        }
    };
    if !should {
        return;
    }
    let list = inner.callbacks.lock().on_dispose.clone();
    for callback in &list {
        callback();
    }
}

// 保留类型锚点，避免 `as_webview_uri` 参数类型在重构中被误删。
#[allow(dead_code)]
fn _path_anchor(_: &Path) {}
