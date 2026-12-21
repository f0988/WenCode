//! `WebviewPanelSerializer`：Webview 面板的序列化与恢复。
//!
//! 对应 VS Code P1 的 `WebviewPanelSerializer`。序列化结果只包含**声明性**
//! 信息（视图类型、标题、不透明状态、实例 ID、选项、矩形、可见性），
//! 不包含 HTML 或任何页面对象；恢复时通过 [`crate::panel::WebviewPanel`]
//! 重新创建实例并复用原 ID（若仍合法）。

use serde::{Deserialize, Serialize};
use serde_json::Value;

use webview_core::error::{Result, WebviewError};
use webview_core::types::{Bounds, WebviewId, WebviewOptions};

use crate::panel::WebviewPanel;

/// 扩展注册的面板恢复器（对应 `window.registerWebviewPanelSerializer`）。
///
/// 与 VS Code 的 `WebviewPanelSerializer` 语义一致：恢复面板时，宿主先用序列化
/// 描述创建面板，再调用 [`PanelReviver::revive`] 让扩展恢复页面内容。
pub trait PanelReviver: Send + Sync {
    /// 该恢复器负责的视图类型。
    fn view_type(&self) -> &str;

    /// 用不透明状态恢复面板。
    fn revive(&self, panel: &WebviewPanel, state: Value) -> Result<()>;
}

/// 序列化后的面板描述。
///
/// `state` 是扩展自定义的不透明 JSON 文本（通常为 `getState()` 返回的视图状态），
/// 核心层不解释它，只原样保存/恢复。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SerializedPanel {
    /// 视图类型（由 `WebviewViewProvider::view_type` 注册）。
    pub view_type: String,
    /// 面板标题。
    pub title: Option<String>,
    /// 扩展自定义状态（不透明 JSON 文本）。
    pub state: Option<String>,
    /// 复用原 Webview ID（恢复时可选）。
    pub webview_id: Option<WebviewId>,
    /// Webview 选项（含 `retainContextWhenHidden`、资源白名单等）。
    pub options: WebviewOptions,
    /// 矩形。
    pub bounds: Bounds,
    /// 是否可见。
    pub visible: bool,
}

/// 面板序列化器。
pub struct WebviewPanelSerializer {
    _priv: (),
}

impl WebviewPanelSerializer {
    /// 创建序列化器。
    pub fn new() -> Self {
        Self { _priv: () }
    }

    /// 序列化一个面板为 JSON 文本。
    pub fn serialize(&self, panel: &WebviewPanel) -> Result<String> {
        let data = panel.serialize()?;
        Ok(serde_json::to_string(&data)?)
    }

    /// 从 JSON 文本恢复面板描述。
    ///
    /// 注意：返回值只是**描述**；要真正恢复 Webview，调用方还需要通过
    /// `WebviewViewRegistry::create_panel` 或 `WebviewPanel::create_from_serialized`
    /// 在管理器中创建实例。
    pub fn deserialize(&self, raw: &str) -> Result<SerializedPanel> {
        let panel: SerializedPanel = serde_json::from_str(raw)?;
        if panel.view_type.is_empty() {
            return Err(WebviewError::InvalidArgument(
                "序列化面板缺少 viewType".into(),
            ));
        }
        panel
            .options
            .validate()
            .map_err(WebviewError::InvalidArgument)?;
        Ok(panel)
    }

    /// 解析不透明状态为 JSON 值。
    pub fn parse_state(&self, panel: &SerializedPanel) -> Result<Option<Value>> {
        match &panel.state {
            Some(raw) => {
                let value: Value = serde_json::from_str(raw)?;
                Ok(Some(value))
            }
            None => Ok(None),
        }
    }
}

impl Default for WebviewPanelSerializer {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 序列化往返() {
        let ser = WebviewPanelSerializer::new();
        let data = SerializedPanel {
            view_type: "webview.browser".into(),
            title: Some("文档".into()),
            state: Some("{\"scroll\":42}".into()),
            webview_id: Some(WebviewId::parse("wv-test-1").unwrap()),
            options: WebviewOptions::default(),
            bounds: Bounds::size(1024, 768),
            visible: true,
        };
        let raw = serde_json::to_string(&data).unwrap();
        let restored = ser.deserialize(&raw).unwrap();
        assert_eq!(restored.view_type, "webview.browser".to_string());
        assert_eq!(restored.title.clone().unwrap_or_default(), "文档".to_string());
        assert_eq!(restored.bounds.width, 1024);
        assert_eq!(restored.webview_id.clone().unwrap_or_default().as_str(), "wv-test-1");
        assert_eq!(
            restored.state.clone().unwrap_or_default(),
            "{\"scroll\":42}".to_string()
        );
        assert!(ser.parse_state(&restored).unwrap().is_some());
    }

    #[test]
    fn 拒绝空视图类型() {
        let ser = WebviewPanelSerializer::new();
        let raw = "{\"viewType\":\"\",\"bounds\":{\"width\":10,\"height\":10},\"visible\":true,\"options\":{}}";
        assert!(ser.deserialize(raw).is_err());
    }
}
