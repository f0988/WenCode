//! P1 兼容层：`WebviewView` / `WebviewViewProvider` 与视图注册表。
//!
//! VS Code 的扩展通过 `WebviewViewProvider` 注册自己的视图类型（`viewType`），
//! 每个类型由一个 `WebviewView` 实现描述：
//!
//! * `describe`：创建后初始化面板（设置 HTML 等）；
//! * `on_did_receive_message`：收到页面消息；
//! * `on_did_change_view_state`：Webview 状态变化（可见性/加载/标题等）；
//! * `on_did_dispose`：Webview 被销毁。
//!
//! 注册表按字符串 `viewType` 查表，未注册的类型返回 [`WebviewError::NotFound`]。

use std::collections::HashMap;
use std::sync::Arc;

use parking_lot::RwLock;

use webview_core::error::{Result, WebviewError};
use webview_core::manager::{WebviewInfo, WebviewManager};
use webview_core::message::PageMessage;
use webview_core::types::{
    Bounds, ExtensionId, ParentWindow, WebviewOptions,
};

use crate::panel::{
    DisposeCallback, MessageCallback, StateChangeCallback, WebviewPanel,
};
use crate::serializer::{SerializedPanel, WebviewPanelSerializer};

/// 一个 Webview 视图（P1 `WebviewView`）。
///
/// 实现者通常持有扩展侧的状态；核心层不要求它 `Clone`。
pub trait WebviewView: Send + Sync {
    /// 视图类型（与注册时的 `viewType` 一致）。
    fn view_type(&self) -> &str;

    /// 面板创建完成后初始化（例如设置初始 HTML）。
    fn describe(&self, _panel: &WebviewPanel) -> Result<()> {
        Ok(())
    }

    /// 收到页面发来的消息。
    fn on_did_receive_message(&self, _panel: &WebviewPanel, _message: &PageMessage) {}

    /// Webview 状态变化（可见性、加载状态、标题等）。
    fn on_did_change_view_state(&self, _panel: &WebviewPanel, _info: &WebviewInfo) {}

    /// Webview 被销毁。
    fn on_did_dispose(&self, _panel: &WebviewPanel) {}
}

/// 视图提供者（P1 `WebviewViewProvider`）。
pub trait WebviewViewProvider: Send + Sync {
    /// 该提供者负责的视图类型。
    fn view_type(&self) -> &str;

    /// 为指定视图类型构造 `WebviewView`。
    fn describe_webview(
        &self,
        view_type: &str,
        options: &WebviewOptions,
    ) -> Result<Arc<dyn WebviewView>>;

    /// 序列化扩展状态（可选）。返回的 JSON 文本会存入 `SerializedPanel.state`。
    fn serialize_panel_state(&self, _panel: &WebviewPanel) -> Option<String> {
        None
    }

    /// 恢复时返回需要写入面板的初始 HTML/状态脚本（可选）。
    fn revives_webview(&self) -> Option<String> {
        None
    }
}

/// 把 `WebviewView` 的回调挂接到面板上。
pub fn attach_view(panel: &WebviewPanel, view: Arc<dyn WebviewView>) {
    let panel_for_msg = panel.clone();
    let view_for_msg = view.clone();
    let on_message: MessageCallback = Arc::new(move |message: &PageMessage| {
        view_for_msg.on_did_receive_message(&panel_for_msg, message);
    });
    panel.on_did_receive_message(on_message);

    let panel_for_state = panel.clone();
    let view_for_state = view.clone();
    let on_state: StateChangeCallback = Arc::new(move |info: &WebviewInfo| {
        view_for_state.on_did_change_view_state(&panel_for_state, info);
    });
    panel.on_did_change_view_state(on_state);

    let panel_for_dispose = panel.clone();
    let view_for_dispose = view.clone();
    let on_dispose: DisposeCallback = Arc::new(move || {
        view_for_dispose.on_did_dispose(&panel_for_dispose);
    });
    panel.on_did_dispose(on_dispose);
}

/// 视图提供者注册表。
pub struct WebviewViewRegistry {
    providers: RwLock<HashMap<String, Arc<dyn WebviewViewProvider>>>,
}

impl WebviewViewRegistry {
    /// 创建空注册表。
    pub fn new() -> Self {
        Self {
            providers: RwLock::new(HashMap::new()),
        }
    }

    /// 注册一个提供者。
    pub fn register(&self, provider: Arc<dyn WebviewViewProvider>) {
        let view_type = provider.view_type().to_string();
        self.providers.write().insert(view_type, provider);
    }

    /// 查找提供者。
    pub fn provider(&self, view_type: &str) -> Option<Arc<dyn WebviewViewProvider>> {
        self.providers.read().get(view_type).cloned()
    }

    /// 已注册的视图类型列表。
    pub fn registered_view_types(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        {
            let providers = self.providers.read();
            for (view_type, _) in providers.iter() {
                out.push(view_type.clone());
            }
        }
        out.sort_by(|a, b| a.cmp(b));
        out
    }

    /// 创建面板并完成视图初始化。
    pub async fn create_panel(
        &self,
        manager: Arc<WebviewManager>,
        owner: ExtensionId,
        view_type: &str,
        parent: ParentWindow,
        bounds: Bounds,
        options: WebviewOptions,
        visible: bool,
    ) -> Result<WebviewPanel> {
        let provider = match self.provider(view_type) {
            Some(provider) => provider,
            None => {
                return Err(WebviewError::NotFound(format!(
                    "未注册的 Webview 视图类型：{view_type}"
                )));
            }
        };
        let panel = WebviewPanel::create(
            manager,
            owner,
            view_type,
            parent,
            bounds,
            options.clone(),
            visible,
        )
        .await?;
        let view = provider.describe_webview(view_type, &options)?;
        attach_view(&panel, view.clone());
        if let Err(err) = view.describe(&panel) {
            let _ = panel.dispose().await;
            return Err(err);
        }
        Ok(panel)
    }

    /// 从序列化描述恢复面板。
    pub async fn revive_panel(
        &self,
        manager: Arc<WebviewManager>,
        owner: ExtensionId,
        parent: ParentWindow,
        data: &SerializedPanel,
        serializer: &WebviewPanelSerializer,
    ) -> Result<WebviewPanel> {
        let panel =
            WebviewPanel::create_from_serialized(manager, owner, parent, data).await?;
        if let Some(provider) = self.provider(&data.view_type) {
            let view = provider.describe_webview(&data.view_type, &data.options)?;
            attach_view(&panel, view.clone());
            if let Some(state) = &data.state {
                let script = format!(
                    "window.__wencodeState = {state};"
                );
                let _ = panel.evaluate(&script).await;
            }
            if let Some(html) = provider.revives_webview() {
                let _ = panel.set_html(html).await;
            }
            let _ = serializer;
        }
        Ok(panel)
    }
}

impl Default for WebviewViewRegistry {
    fn default() -> Self {
        Self::new()
    }
}
