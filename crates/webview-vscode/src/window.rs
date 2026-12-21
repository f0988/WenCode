//! `window` 命名空间兼容接口（P0 / P1）。
//!
//! VS Code 扩展通过 `vscode.window` 使用的 Webview 入口在这里都有对应方法：
//!
//! * `createWebviewPanel(viewType, title, ...)` → [`Window::create_webview_panel`]；
//! * `registerWebviewViewProvider(viewId, provider)` →
//!   [`Window::register_webview_view_provider`]；
//! * `registerWebviewPanelSerializer(viewType, serializer)` →
//!   [`Window::register_webview_panel_serializer`]；
//! * 按视图类型解析 `WebviewView` → [`Window::create_webview_view`]；
//! * 恢复序列化面板 → [`Window::restore_webview_panel`]。
//!
//! 与 VS Code 的差异：核心层创建 Webview 需要等待平台浏览器实例就绪，因此创建与
//! 恢复操作是异步的（VS Code 的 `createWebviewPanel` 同步返回句柄）。

use std::collections::HashMap;
use std::sync::Arc;

use parking_lot::RwLock;
use serde_json::Value;

use webview_core::error::{Result, WebviewError};
use webview_core::manager::WebviewManager;
use webview_core::types::{Bounds, ExtensionId, ParentWindow, WebviewOptions};

use crate::panel::WebviewPanel;
use crate::serializer::{PanelReviver, SerializedPanel, WebviewPanelSerializer};
use crate::view::{WebviewViewProvider, WebviewViewRegistry};

/// 一个扩展的 `vscode.window` Webview 视图。
#[derive(Clone)]
pub struct Window {
    manager: Arc<WebviewManager>,
    owner: ExtensionId,
    views: Arc<WebviewViewRegistry>,
    revivers: Arc<RwLock<HashMap<String, Arc<dyn PanelReviver>>>>,
}

impl Window {
    /// 创建绑定到指定扩展的 `window` 视图。
    pub fn new(manager: Arc<WebviewManager>, owner: ExtensionId) -> Self {
        Self {
            manager,
            owner,
            views: Arc::new(WebviewViewRegistry::new()),
            revivers: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// 所属扩展。
    pub fn owner(&self) -> &ExtensionId {
        &self.owner
    }

    /// 管理器引用。
    pub fn manager(&self) -> &Arc<WebviewManager> {
        &self.manager
    }

    /// 视图提供者注册表。
    pub fn views(&self) -> &Arc<WebviewViewRegistry> {
        &self.views
    }

    /// 对应 `window.createWebviewPanel(viewType, title, showOptions, options)`。
    ///
    /// `showOptions` 中的停靠位置、是否保留焦点由原生 IDE 管理；这里通过
    /// `parent`、`bounds` 与 `visible` 传入当前布局信息。
    #[allow(clippy::too_many_arguments)]
    pub async fn create_webview_panel(
        &self,
        view_type: impl Into<String>,
        title: impl Into<String>,
        parent: ParentWindow,
        bounds: Bounds,
        options: WebviewOptions,
        visible: bool,
    ) -> Result<WebviewPanel> {
        WebviewPanel::create_with_title(
            self.manager.clone(),
            self.owner.clone(),
            view_type,
            title,
            parent,
            bounds,
            options,
            visible,
        )
        .await
    }

    /// 对应 `window.registerWebviewViewProvider(viewId, provider)`。
    pub fn register_webview_view_provider(&self, provider: Arc<dyn WebviewViewProvider>) {
        self.views.register(provider);
    }

    /// 通过已注册的 provider 创建 `WebviewView`。
    #[allow(clippy::too_many_arguments)]
    pub async fn create_webview_view(
        &self,
        view_type: &str,
        parent: ParentWindow,
        bounds: Bounds,
        options: WebviewOptions,
        visible: bool,
    ) -> Result<WebviewPanel> {
        self.views
            .create_panel(
                self.manager.clone(),
                self.owner.clone(),
                view_type,
                parent,
                bounds,
                options,
                visible,
            )
            .await
    }

    /// 对应 `window.registerWebviewPanelSerializer(viewType, serializer)`。
    pub fn register_webview_panel_serializer(&self, reviver: Arc<dyn PanelReviver>) {
        self.revivers
            .write()
            .insert(reviver.view_type().to_string(), reviver);
    }

    /// 恢复一个序列化面板。
    pub async fn restore_webview_panel(
        &self,
        parent: ParentWindow,
        data: &SerializedPanel,
    ) -> Result<WebviewPanel> {
        if let Some(reviver) = self.revivers.read().get(&data.view_type).cloned() {
            let panel = WebviewPanel::create_from_serialized(
                self.manager.clone(),
                self.owner.clone(),
                parent,
                data,
            )
            .await?;
            let state = WebviewPanelSerializer::new()
                .parse_state(data)?
                .unwrap_or(Value::Null);
            if let Err(err) = reviver.revive(&panel, state) {
                let _ = panel.dispose().await;
                return Err(err);
            }
            return Ok(panel);
        }
        if self.views.provider(&data.view_type).is_none() {
            return Err(WebviewError::NotFound(format!(
                "没有为视图类型 {} 注册 WebviewViewProvider 或 WebviewPanelSerializer",
                data.view_type
            )));
        }
        self.views
            .revive_panel(
                self.manager.clone(),
                self.owner.clone(),
                parent,
                data,
                &WebviewPanelSerializer::new(),
            )
            .await
    }
}
