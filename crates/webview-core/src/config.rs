//! 全局配置与配额。
//!
//! 配置只在宿主进程启动时构建一次，之后以 `Arc` 共享给管理器与各平台后端。

use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::{Result, WebviewError};
use crate::message::MessageGuard;
use crate::resource::DEFAULT_SCHEME;
use crate::security::{NavigationPolicy, PermissionPolicy};
use crate::types::Rgba;

/// 安全档位。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecurityProfile {
    /// 兼容模式：允许内联脚本与内联样式，但仍禁止 `eval`、外部对象嵌入，
    /// 并把网络访问限制在 CSP 允许的范围内。VS Code 扩展的绝大多数写法
    /// 都能直接运行。
    #[default]
    Compatible,
    /// 严格模式：脚本必须带 nonce，禁止内联事件处理器。扩展需要从
    /// `webview.nonce` 读取 nonce 并写入自己的 `<script>` 与 CSP。
    Strict,
}

/// 配额限制。
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Limits {
    /// 全局最大 Webview 实例数。
    pub max_total: usize,
    /// 单个扩展最大 Webview 实例数。
    pub max_per_extension: usize,
    /// 单条消息最大字节数。
    pub max_message_bytes: usize,
    /// 消息最大嵌套深度。
    pub max_json_depth: usize,
    /// 单次 HTML 最大字节数。
    pub max_html_bytes: usize,
    /// 资源 URI 最大长度。
    pub max_uri_len: usize,
    /// `localResourceRoots` 最大条目数。
    pub max_resource_roots: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_total: 64,
            max_per_extension: 16,
            max_message_bytes: 8 * 1024 * 1024,
            max_json_depth: 64,
            max_html_bytes: 16 * 1024 * 1024,
            max_uri_len: 8192,
            max_resource_roots: 64,
        }
    }
}

/// 浏览器运行时策略。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RuntimePolicy {
    /// 运行时缺失时是否视为致命错误（否则回退到其他后端/无渲染模式）。
    pub require_runtime: bool,
    /// 最低运行时版本，例如 WebView2 的 `"120.0.0.0"`。
    pub min_version: Option<String>,
    /// 固定版本运行时的安装目录（对应 WebView2 Fixed Version）。
    pub runtime_path: Option<PathBuf>,
    /// 用户数据目录（WebView2 UserDataFolder / WebKit 数据目录）。
    pub data_dir: Option<PathBuf>,
    /// 自定义 User-Agent。
    pub user_agent: Option<String>,
    /// 是否允许打开开发者工具。
    pub allow_devtools: bool,
    /// 传给浏览器引擎的额外启动参数。
    pub additional_args: Vec<String>,
}

/// Webview 子系统全局配置。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WebviewConfig {
    /// 自定义协议名，默认 `wencode-webview`。
    pub scheme: String,
    /// 配额。
    pub limits: Limits,
    /// 安全档位。
    pub security: SecurityProfile,
    /// 运行时策略。
    pub runtime: RuntimePolicy,
    /// 导航策略默认值。
    pub navigation: NavigationPolicy,
    /// 权限策略默认值。
    pub permissions: PermissionPolicy,
    /// 全局是否允许网络访问（单个 Webview 可覆盖为更严格）。
    pub allow_network: bool,
    /// 隐藏后延迟多久挂起渲染器（`None` 表示永不主动挂起）。
    pub suspend_hidden_after: Option<Duration>,
    /// 单条命令超时。
    pub command_timeout: Duration,
    /// 创建 Webview 超时（WebView2 首次初始化可能较慢）。
    pub create_timeout: Duration,
    /// 默认背景色。
    pub background: Rgba,
    /// 是否向页面注入 `acquireVsCodeApi` 兼容脚本。
    pub inject_vscode_shim: bool,
}

impl Default for WebviewConfig {
    fn default() -> Self {
        Self {
            scheme: DEFAULT_SCHEME.to_string(),
            limits: Limits::default(),
            security: SecurityProfile::default(),
            runtime: RuntimePolicy::default(),
            navigation: NavigationPolicy::default(),
            permissions: PermissionPolicy::default(),
            allow_network: true,
            suspend_hidden_after: Some(Duration::from_secs(30)),
            command_timeout: Duration::from_secs(5),
            create_timeout: Duration::from_secs(20),
            background: Rgba::WHITE,
            inject_vscode_shim: true,
        }
    }
}

impl WebviewConfig {
    /// 校验配置合法性。
    pub fn validate(&self) -> Result<()> {
        let scheme = &self.scheme;
        let legal = !scheme.is_empty()
            && scheme.len() <= 32
            && scheme
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'+')
            && scheme.as_bytes()[0].is_ascii_lowercase();
        if !legal {
            return Err(WebviewError::InvalidArgument(format!(
                "非法协议名：{scheme:?}（需小写字母开头，仅含小写字母、数字、-、+）"
            )));
        }
        if self.limits.max_total == 0 || self.limits.max_per_extension == 0 {
            return Err(WebviewError::InvalidArgument("实例配额不能为 0".into()));
        }
        if self.limits.max_per_extension > self.limits.max_total {
            return Err(WebviewError::InvalidArgument(
                "单扩展配额不能大于全局配额".into(),
            ));
        }
        if self.limits.max_message_bytes == 0
            || self.limits.max_html_bytes == 0
            || self.limits.max_uri_len == 0
        {
            return Err(WebviewError::InvalidArgument("体积配额不能为 0".into()));
        }
        if self.command_timeout.is_zero() || self.create_timeout.is_zero() {
            return Err(WebviewError::InvalidArgument("超时时间不能为 0".into()));
        }
        Ok(())
    }

    /// 构造消息校验器。
    pub fn message_guard(&self) -> MessageGuard {
        MessageGuard::new(self.limits.max_message_bytes, self.limits.max_json_depth)
    }

    /// 便捷构建器：设置安全档位。
    pub fn with_security(mut self, profile: SecurityProfile) -> Self {
        self.security = profile;
        self
    }

    /// 便捷构建器：设置全局配额。
    pub fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 默认配置合法() {
        assert!(WebviewConfig::default().validate().is_ok());
    }

    #[test]
    fn 非法协议名被拒绝() {
        let mut cfg = WebviewConfig::default();
        cfg.scheme = "HTTP".into();
        assert!(cfg.validate().is_err());
        cfg.scheme = "a b".into();
        assert!(cfg.validate().is_err());
        cfg.scheme = "wencode-webview".into();
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn 配额关系校验() {
        let mut cfg = WebviewConfig::default();
        cfg.limits.max_per_extension = cfg.limits.max_total + 1;
        assert!(cfg.validate().is_err());
    }
}
