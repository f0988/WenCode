//! # webview-cef
//!
//! CEF（Chromium Embedded Framework）后端**预留扩展点**。
//!
//! 本 crate 不直接绑定 libcef（其 ABI 随版本变化且需要 C++ 运行时），而是定义
//! 一个稳定的 Rust 接入面，使未来的功能实现可以独立替换而不影响核心层：
//!
//! * [`CefBackend`]：实现 [`WebviewBackend`]，可像其他平台后端一样注册到
//!   [`webview_core::BackendRegistry`]；无法提供渲染时通过 [`Availability`]
//!   如实报告，注册表会自动跳过并回退到其他平台后端。
//! * [`CefRuntime`]：由真正的 libcef 集成（独立子进程或 FFI 绑定）实现，
//!   通过 [`CefBackend::with_runtime`] 注入即可启用完整能力。
//! * [`detect_runtime`]：在 `WENCODE_CEF_PATH`、`<runtime_dir>` 与 `PATH`
//!   中查找 CEF 动态库，用于给出可操作的错误提示，而不是静默失败。
//!
//! 之所以选择“运行时注入”而不是直接在本 crate 链接 libcef：CEF 的初始化必须
//! 在创建任何线程前调用 `CefInitialize`，并要求静态库/框架随应用一起分发；
//! 隔离在独立 crate 后，核心层与 IDE 都不会被 CEF 的构建约束污染。
//!
//! [`BackendRegistry`]: webview_core::BackendRegistry

#![warn(missing_docs)]
#![warn(rust_2018_idioms)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;

use webview_core::backend::{
    Availability, BackendCapabilities, BackendDescriptor, NewWebview, Webview, WebviewBackend,
};
use webview_core::error::{Result, WebviewError};
use webview_core::types::BackendKind;

/// 用于显式指定 CEF 运行时目录的环境变量。
pub const CEF_PATH_ENV: &str = "WENCODE_CEF_PATH";

/// CEF 后端显示名称。
pub const CEF_NAME: &str = "CEF";

/// CEF 后端配置（与核心层的 `RuntimePolicy` 互补，不重复 URL/权限设置）。
#[derive(Clone, Debug, Default)]
pub struct CefConfig {
    /// 显式指定的 CEF 运行时目录（覆盖环境变量与 `PATH` 搜索）。
    pub runtime_dir: Option<PathBuf>,
    /// 传给 CEF 子进程/初始化的额外参数。
    pub args: Vec<String>,
    /// 是否允许打开 DevTools（仅影响 CEF 集成实现）。
    pub allow_devtools: bool,
}

/// CEF 运行时探测结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CefRuntimeStatus {
    /// 找到了 CEF 动态库。
    Found {
        /// 动态库路径。
        library: PathBuf,
    },
    /// 未找到运行时。
    Missing {
        /// 原因。
        reason: String,
        /// 给用户的修复提示。
        hint: String,
    },
}

impl CefRuntimeStatus {
    /// 是否可用。
    pub fn is_available(&self) -> bool {
        matches!(self, Self::Found { .. })
    }

    /// 人类可读描述。
    pub fn describe(&self) -> String {
        match self {
            Self::Found { library } => format!("检测到 CEF 运行时：{}", library.display()),
            Self::Missing { reason, hint } => format!("{reason}；{hint}"),
        }
    }
}

/// 当前平台 CEF 动态库的候选相对路径（按优先级排列）。
pub fn runtime_library_candidates() -> &'static [&'static str] {
    #[cfg(target_os = "windows")]
    {
        &["libcef.dll"]
    }
    #[cfg(target_os = "macos")]
    {
        &[
            "Chromium Embedded Framework.framework/Chromium Embedded Framework",
            "libcef.dylib",
        ]
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        &["libcef.so"]
    }
}

/// 在若干目录中查找 CEF 运行时。
pub fn detect_runtime_in(dirs: &[PathBuf]) -> CefRuntimeStatus {
    for dir in dirs {
        for candidate in runtime_library_candidates() {
            let library = dir.join(candidate);
            if library.is_file() {
                return CefRuntimeStatus::Found { library };
            }
        }
    }
    let searched: Vec<String> = dirs
        .iter()
        .map(|d| d.display().to_string())
        .collect();
    CefRuntimeStatus::Missing {
        reason: format!(
            "未找到 CEF 运行时{}",
            if searched.is_empty() {
                String::new()
            } else {
                format!("（已搜索：{}）", searched.join("、"))
            }
        ),
        hint: format!(
            "请通过 {CEF_PATH_ENV} 或 CefConfig.runtime_dir 指定包含 {} 的目录",
            runtime_library_candidates().first().copied().unwrap_or("libcef")
        ),
    }
}

/// 按配置、环境变量、`PATH` 的顺序查找 CEF 运行时。
pub fn detect_runtime(config: &CefConfig) -> CefRuntimeStatus {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(dir) = &config.runtime_dir {
        // 用户显式指定时只查它，避免误用系统中的其他版本。
        dirs.push(dir.clone());
        return detect_runtime_in(&dirs);
    }
    if let Some(raw) = std::env::var_os(CEF_PATH_ENV) {
        if !raw.is_empty() {
            dirs.push(PathBuf::from(raw));
        }
    }
    if let Some(path) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path).filter(|p| !p.as_os_str().is_empty()));
    }
    detect_runtime_in(&dirs)
}

/// 真正的 CEF 集成需要实现的运行时接口。
///
/// 实现方负责：在正确线程初始化 CEF、创建/销毁浏览器实例、分发全部
/// [`webview_core::Webview`] 操作，并像平台后端一样通过 `NewWebview::event_sink`
/// 上报事件。注入后 [`CefBackend`] 只做参数转发与生命周期收口。
#[async_trait]
pub trait CefRuntime: Send + Sync {
    /// 运行时版本（如 `"127.3.5+g..."`）。
    fn version(&self) -> Option<String> {
        None
    }

    /// 创建一个浏览器实例。
    async fn create_view(&self, request: NewWebview) -> Result<Arc<dyn Webview>>;

    /// 释放运行时的全部资源（幂等）。
    async fn shutdown(&self) -> Result<()>;
}

/// Webview 后端的 CEF 实现（预留）。
pub struct CefBackend {
    config: CefConfig,
    runtime: Option<Arc<dyn CefRuntime>>,
    status: CefRuntimeStatus,
}

impl std::fmt::Debug for CefBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CefBackend")
            .field("config", &self.config)
            .field("has_runtime", &self.runtime.is_some())
            .field("status", &self.status)
            .finish()
    }
}

impl Default for CefBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl CefBackend {
    /// 使用默认配置构造，仅探测运行时（此时 `probe` 会如实报告不可用）。
    pub fn new() -> Self {
        Self::with_config(CefConfig::default())
    }

    /// 使用指定配置构造，仅探测运行时。
    pub fn with_config(config: CefConfig) -> Self {
        let status = detect_runtime(&config);
        Self {
            config,
            runtime: None,
            status,
        }
    }

    /// 注入 [`CefRuntime`] 实现，构造可用的 CEF 后端。
    pub fn with_runtime(runtime: Arc<dyn CefRuntime>) -> Self {
        Self {
            config: CefConfig::default(),
            runtime: Some(runtime),
            status: CefRuntimeStatus::Found {
                library: PathBuf::from("<injected>"),
            },
        }
    }

    /// 注入 [`CefRuntime`] 并携带配置。
    pub fn with_runtime_and_config(runtime: Arc<dyn CefRuntime>, config: CefConfig) -> Self {
        Self {
            config,
            runtime: Some(runtime),
            status: CefRuntimeStatus::Found {
                library: PathBuf::from("<injected>"),
            },
        }
    }

    /// 构造时的运行时探测结果。
    pub fn runtime_status(&self) -> &CefRuntimeStatus {
        &self.status
    }

    /// 当前配置。
    pub fn config(&self) -> &CefConfig {
        &self.config
    }

    /// 是否已注入运行时实现。
    pub fn has_runtime(&self) -> bool {
        self.runtime.is_some()
    }

    fn capability_profile() -> BackendCapabilities {
        BackendCapabilities {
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

#[async_trait]
impl WebviewBackend for CefBackend {
    fn descriptor(&self) -> BackendDescriptor {
        BackendDescriptor {
            kind: BackendKind::Cef,
            name: CEF_NAME,
            capabilities: Self::capability_profile(),
        }
    }

    async fn probe(&self) -> Availability {
        if let Some(runtime) = &self.runtime {
            return Availability::Available {
                version: runtime.version(),
                detail: "已注入 CEF 运行时实现".to_string(),
            };
        }
        match &self.status {
            CefRuntimeStatus::Found { library } => Availability::Unsupported {
                reason: format!(
                    "检测到 CEF 运行时 {}，但当前构建未注入 CefRuntime 实现（请调用 CefBackend::with_runtime）",
                    library.display()
                ),
            },
            CefRuntimeStatus::Missing { reason, hint } => Availability::MissingRuntime {
                reason: reason.clone(),
                hint: hint.clone(),
            },
        }
    }

    async fn create(&self, request: NewWebview) -> Result<Arc<dyn Webview>> {
        if let Some(runtime) = &self.runtime {
            return runtime.create_view(request).await;
        }
        match &self.status {
            CefRuntimeStatus::Found { library } => Err(WebviewError::Unsupported(format!(
                "CEF 后端尚未接入：已找到 {}，但需要先注入 CefRuntime 实现",
                library.display()
            ))),
            CefRuntimeStatus::Missing { reason, hint } => Err(WebviewError::BackendUnavailable(
                format!("{reason}；{hint}"),
            )),
        }
    }

    async fn shutdown(&self) -> Result<()> {
        match &self.runtime {
            Some(runtime) => runtime.shutdown().await,
            None => Ok(()),
        }
    }
}

/// 判断给定目录是否像一个 CEF 运行时目录（至少包含当前平台的动态库）。
pub fn looks_like_runtime_dir(dir: &Path) -> bool {
    runtime_library_candidates()
        .iter()
        .any(|candidate| dir.join(candidate).is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 默认配置探测不panic() {
        let backend = CefBackend::new();
        assert!(matches!(
            backend.runtime_status(),
            CefRuntimeStatus::Found { .. } | CefRuntimeStatus::Missing { .. }
        ));
        assert!(!backend.has_runtime());
    }

    #[test]
    fn 显式目录只搜索该目录() {
        let config = CefConfig {
            runtime_dir: Some(PathBuf::from("__wencode_cef_missing_dir__")),
            ..CefConfig::default()
        };
        let status = detect_runtime(&config);
        assert!(matches!(status, CefRuntimeStatus::Missing { .. }));
    }

    #[test]
    fn 存在候选库的目录会被识别() {
        let dir = std::env::temp_dir().join(format!("wencode-cef-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let candidate = dir.join(runtime_library_candidates()[0]);
        if let Some(parent) = candidate.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&candidate, b"stub").unwrap();
        assert!(looks_like_runtime_dir(&dir));
        let status = detect_runtime(&CefConfig {
            runtime_dir: Some(dir.clone()),
            ..CefConfig::default()
        });
        assert_eq!(
            status,
            CefRuntimeStatus::Found {
                library: candidate
            }
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
