//! 后端选择：平台后端 + 可选 CEF 预留后端 + 测试用 Mock。
//!
//! `--backend auto` 只探测真实平台后端与 CEF，**不会**回退到 Mock——
//! 测试后端在 IDE 中静默出现会造成“页面是空白的但扩展认为成功”的假象。
//! Mock 只能通过 `--backend mock` 显式指定。

use std::sync::Arc;

use webview_core::backend::{BackendPreference, BackendRegistry, WebviewBackend};
use webview_core::error::{Result, WebviewError};
use webview_core::mock::MockBackend;
use webview_core::BackendKind;

/// 解析 `--backend` 参数或 `WENCODE_WEBVIEW_BACKEND` 环境变量。
pub fn parse_preference(spec: &str) -> Result<BackendPreference> {
    match spec.trim().to_ascii_lowercase().as_str() {
        "" | "auto" => Ok(BackendPreference::Auto),
        "mock" => Ok(BackendPreference::Only(BackendKind::Mock)),
        "windows" | "webview2" => Ok(BackendPreference::Only(BackendKind::Windows)),
        "linux" | "webkitgtk" | "webkit" => Ok(BackendPreference::Only(BackendKind::Linux)),
        "macos" | "wkwebview" => Ok(BackendPreference::Only(BackendKind::MacOs)),
        "cef" => Ok(BackendPreference::Only(BackendKind::Cef)),
        other => Err(WebviewError::InvalidArgument(format!(
            "未知的 Webview 后端 {other:?}（可选：auto、windows、linux、macos、cef、mock）"
        ))),
    }
}

/// 实际可用的平台后端（当前目标平台）。
fn register_platform(registry: &mut BackendRegistry) {
    #[cfg(target_os = "windows")]
    {
        registry.register(Arc::new(webview_windows::WindowsBackend::new()));
    }
    #[cfg(target_os = "linux")]
    {
        registry.register(Arc::new(webview_linux::LinuxBackend::new()));
    }
    #[cfg(target_os = "macos")]
    {
        registry.register(Arc::new(webview_macos::MacosBackend::new()));
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    {
        // 其他（例如 BSD）平台没有原生后端，注册表保持为空，
        // `resolve` 会给出清晰的 BackendUnavailable 错误。
        let _ = registry;
    }
}

/// 根据偏好构造注册表并选出可用后端。
pub async fn select_backend(preference: BackendPreference) -> Result<Arc<dyn WebviewBackend>> {
    let mut registry = BackendRegistry::new();
    match preference {
        BackendPreference::Only(BackendKind::Mock) => {
            registry.register(Arc::new(MockBackend::new()));
        }
        BackendPreference::Only(BackendKind::Cef) => {
            registry.register(Arc::new(webview_cef::CefBackend::new()));
        }
        _ => {
            register_platform(&mut registry);
            // CEF 是可选后端：未注入运行时实现时 `probe` 报告不可用，会被跳过。
            registry.register(Arc::new(webview_cef::CefBackend::new()));
        }
    }
    registry.resolve(preference).await
}

/// `--help` 中展示的后端选项。
pub const BACKEND_HELP: &str = "auto | windows | linux | macos | cef | mock";
