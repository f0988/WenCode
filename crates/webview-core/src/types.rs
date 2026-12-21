//! 平台无关的基础数据类型。
//!
//! 这些类型同时出现在核心 API、JSON-RPC 协议与 VS Code 兼容层中，
//! 因此全部实现了 `serde`。

use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::PathBuf;

/// Webview 实例的全局唯一标识。
///
/// 由核心层生成（`wv-<uuid>`），也允许扩展宿主在恢复序列化面板时
/// 复用旧 ID，但必须通过 [`WebviewId::parse`] 校验字符集，
/// 避免 ID 被用作 URL authority 时注入非法字符。
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct WebviewId(String);

impl WebviewId {
    /// 生成一个新的随机 ID。
    pub fn generate() -> Self {
        Self(format!("wv-{}", uuid::Uuid::new_v4().simple()))
    }

    /// 从字符串解析并校验 ID。
    ///
    /// 只允许 ASCII 字母、数字、`-`、`_`，长度 1..=64。
    pub fn parse(raw: impl Into<String>) -> Result<Self, String> {
        let raw = raw.into();
        let legal = !raw.is_empty()
            && raw.len() <= 64
            && raw
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        if legal {
            Ok(Self(raw))
        } else {
            Err(format!("非法的 Webview ID：{raw:?}"))
        }
    }

    /// 以字符串形式返回。
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for WebviewId {
    fn default() -> Self {
        Self::generate()
    }
}

impl fmt::Display for WebviewId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Debug for WebviewId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "WebviewId({})", self.0)
    }
}

/// 扩展标识（`publisher.name` 形式）。
///
/// 用于归属校验：一个扩展只能操作自己创建的 Webview。
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ExtensionId(String);

impl ExtensionId {
    /// 构造扩展 ID，长度与字符集做最小校验。
    pub fn new(raw: impl Into<String>) -> Result<Self, String> {
        let raw = raw.into();
        let legal = !raw.is_empty() && raw.len() <= 256 && !raw.contains('\0');
        if legal {
            Ok(Self(raw))
        } else {
            Err(format!("非法的扩展 ID：{raw:?}"))
        }
    }

    /// 不做校验地构造，仅用于内部测试与已知可信来源。
    pub fn new_unchecked(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }

    /// 以字符串形式返回。
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ExtensionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Debug for ExtensionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ExtensionId({})", self.0)
    }
}

/// Webview 后端种类。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackendKind {
    /// Windows：Microsoft WebView2。
    Windows,
    /// Linux：WebKitGTK。
    Linux,
    /// macOS：WKWebView。
    MacOs,
    /// 可选的 CEF 后端。
    Cef,
    /// 无渲染的测试后端，仅用于单元测试与 CI。
    Mock,
}

impl BackendKind {
    /// 后端选择优先级，数值越小越优先。
    pub fn priority(self) -> u8 {
        match self {
            BackendKind::Windows | BackendKind::Linux | BackendKind::MacOs => 0,
            BackendKind::Cef => 10,
            BackendKind::Mock => 100,
        }
    }

    /// 该后端是否为真实浏览器引擎。
    pub fn is_native(self) -> bool {
        !matches!(self, BackendKind::Mock)
    }

    /// 小写标识，用于日志与配置。
    pub fn as_str(self) -> &'static str {
        match self {
            BackendKind::Windows => "windows",
            BackendKind::Linux => "linux",
            BackendKind::MacOs => "macos",
            BackendKind::Cef => "cef",
            BackendKind::Mock => "mock",
        }
    }
}

impl fmt::Display for BackendKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 像素矩形（相对于宿主窗口客户区）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bounds {
    /// 左边界。
    pub x: i32,
    /// 上边界。
    pub y: i32,
    /// 宽度（像素）。
    pub width: u32,
    /// 高度（像素）。
    pub height: u32,
}

impl Bounds {
    /// 构造矩形。
    pub fn new(x: i32, y: i32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// 位于原点的矩形。
    pub fn size(width: u32, height: u32) -> Self {
        Self::new(0, 0, width, height)
    }

    /// 面积是否为零。
    pub fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// 向内收缩（用于给圆角/边框留白），不会产生负数。
    pub fn inset(&self, px: i32) -> Self {
        let dx = px.min(self.width as i32 / 2).max(0);
        let dy = px.min(self.height as i32 / 2).max(0);
        Self {
            x: self.x + dx,
            y: self.y + dy,
            width: self.width - (dx as u32) * 2,
            height: self.height - (dy as u32) * 2,
        }
    }
}

/// 颜色（RGBA，非预乘）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rgba {
    /// 红。
    pub r: u8,
    /// 绿。
    pub g: u8,
    /// 蓝。
    pub b: u8,
    /// Alpha，255 表示不透明。
    pub a: u8,
}

impl Rgba {
    /// 不透明白色。
    pub const WHITE: Self = Self {
        r: 255,
        g: 255,
        b: 255,
        a: 255,
    };
    /// 完全透明。
    pub const TRANSPARENT: Self = Self {
        r: 0,
        g: 0,
        b: 0,
        a: 0,
    };

    /// 构造颜色。
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// `#RRGGBB` 形式（忽略 alpha）。
    pub fn to_hex(&self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }

    /// 平台后端需要的 `0xAARRGGBB` 打包值（Win32 `COLORREF` 为 `0x00BBGGRR`，
    /// 由各后端自行换算，这里给出 WebView2 常用的 ARGB）。
    pub fn to_argb(&self) -> u32 {
        ((self.a as u32) << 24) | ((self.r as u32) << 16) | ((self.g as u32) << 8) | self.b as u32
    }
}

impl Default for Rgba {
    fn default() -> Self {
        Self::WHITE
    }
}

/// Webview 的宿主窗口句柄。
///
/// 核心层不依赖 `raw-window-handle`，因为三种平台需要的嵌入对象并不相同：
/// Windows 需要 `HWND`，Linux 需要 GTK 容器（`*mut GtkContainer`），
/// macOS 需要 `NSView` 指针。用整数句柄表达可以让核心层保持 `Send + Sync`
/// 且不引入平台依赖，具体的解引用只发生在对应后端内部。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ParentWindow {
    /// 无宿主：后端自行创建一个不可见的顶层窗口（用于独立宿主进程/测试）。
    Detached,
    /// Win32 父窗口句柄（`HWND`）。
    Windows {
        /// `HWND` 的整数值。
        hwnd: isize,
    },
    /// GTK 容器指针（`*mut GtkContainer`），由 IDE 在 GTK 主线程创建。
    Linux {
        /// 容器指针地址。
        container: usize,
    },
    /// AppKit 视图指针（`NSView *`），必须在主线程上使用。
    MacOs {
        /// `NSView` 指针地址。
        ns_view: usize,
    },
}

impl ParentWindow {
    /// 是否为独立（无宿主）模式。
    pub fn is_detached(&self) -> bool {
        matches!(self, ParentWindow::Detached)
    }

    /// 判断句柄类型是否与后端匹配。
    pub fn matches(&self, kind: BackendKind) -> bool {
        matches!(
            (self, kind),
            (ParentWindow::Detached, _)
                | (ParentWindow::Windows { .. }, BackendKind::Windows)
                | (ParentWindow::Linux { .. }, BackendKind::Linux)
                | (ParentWindow::MacOs { .. }, BackendKind::MacOs)
        )
    }
}

/// `localhost` 端口映射（对应 VS Code `WebviewOptions.portMapping`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortMapping {
    /// 扩展宿主一侧的真实端口。
    pub extension_host_port: u16,
    /// Webview 页面中使用的端口。
    pub webview_port: u16,
}

/// 加载到 Webview 的 HTML 负载。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HtmlPayload {
    /// 完整的 HTML 文档。
    pub html: String,
    /// 可选的 `<base href>`，通常是 `wencode-webview://<id>/`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
}

impl HtmlPayload {
    /// 构造负载。
    pub fn new(html: impl Into<String>) -> Self {
        Self {
            html: html.into(),
            base: None,
        }
    }

    /// 设置 base URI。
    pub fn with_base(mut self, base: impl Into<String>) -> Self {
        self.base = Some(base.into());
        self
    }

    /// 字节长度（用于配额检查）。
    pub fn byte_len(&self) -> usize {
        self.html.len()
    }

    /// 是否为空文档。
    pub fn is_empty(&self) -> bool {
        self.html.trim().is_empty()
    }
}

/// Webview 创建/更新选项。
///
/// 字段语义尽量贴近 VS Code `vscode.WebviewOptions`，额外增加了 WenCode
/// 自己的安全与性能开关。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WebviewOptions {
    /// 是否允许执行脚本（对应 `enableScripts`）。
    pub enable_scripts: bool,
    /// 是否允许表单提交（对应 `enableForms`）。
    pub enable_forms: bool,
    /// 是否允许 `command:` URI（对应 `enableCommandUris`）。
    pub enable_command_uris: bool,
    /// 隐藏时是否保留页面上下文（对应 `retainContextWhenHidden`）。
    pub retain_context_when_hidden: bool,
    /// 允许被 `asWebviewUri` 引用的本地目录白名单。
    pub local_resource_roots: Vec<PathBuf>,
    /// 端口映射。
    pub port_mapping: Vec<PortMapping>,
    /// 扩展显式提供的 CSP；为空时使用核心默认策略。
    pub csp: Option<String>,
    /// 是否允许页面发起网络请求（仍受 CSP 限制）。
    pub allow_network: bool,
    /// 是否启用开发者工具。
    pub devtools: bool,
    /// 缩放比例，1.0 为 100%。
    pub zoom: f64,
    /// 背景色，透明 Webview 时生效。
    pub background: Rgba,
    /// 是否使用透明背景。
    pub transparent: bool,
}

impl Default for WebviewOptions {
    fn default() -> Self {
        Self {
            enable_scripts: true,
            enable_forms: false,
            enable_command_uris: false,
            retain_context_when_hidden: false,
            local_resource_roots: Vec::new(),
            port_mapping: Vec::new(),
            csp: None,
            allow_network: true,
            devtools: false,
            zoom: 1.0,
            background: Rgba::WHITE,
            transparent: false,
        }
    }
}

impl WebviewOptions {
    /// 校验取值范围，防止后端收到非法参数。
    pub fn validate(&self) -> Result<(), String> {
        if !(0.25..=5.0).contains(&self.zoom) {
            return Err(format!("zoom 超出范围 0.25..=5.0：{}", self.zoom));
        }
        if self.local_resource_roots.len() > 64 {
            return Err("localResourceRoots 数量超过 64".into());
        }
        for root in &self.local_resource_roots {
            if !root.is_absolute() {
                return Err(format!("localResourceRoots 必须是绝对路径：{}", root.display()));
            }
        }
        if let Some(csp) = &self.csp {
            if csp.len() > 8192 {
                return Err("CSP 长度超过 8192 字节".into());
            }
            if csp.contains('\0') || csp.contains('\n') || csp.contains('\r') {
                return Err("CSP 中不允许出现控制字符".into());
            }
        }
        Ok(())
    }

    /// 是否允许内联脚本（安全策略据此选择 CSP 模板）。
    pub fn allows_inline_scripts(&self) -> bool {
        self.csp.is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_校验() {
        assert!(WebviewId::parse("wv-abc_123").is_ok());
        assert!(WebviewId::parse("").is_err());
        assert!(WebviewId::parse("wv/../etc").is_err());
        assert!(WebviewId::parse("x".repeat(65)).is_err());
    }

    #[test]
    fn 选项校验() {
        let mut opts = WebviewOptions::default();
        assert!(opts.validate().is_ok());
        opts.zoom = 0.0;
        assert!(opts.validate().is_err());
        opts.zoom = 1.0;
        opts.local_resource_roots = vec![PathBuf::from("relative/path")];
        assert!(opts.validate().is_err());
    }

    #[test]
    fn 矩形收缩不为负() {
        let b = Bounds::size(10, 10).inset(2);
        assert_eq!(b.width, 6);
        assert_eq!(b.height, 6);
        let clamped = Bounds::size(10, 10).inset(8);
        assert_eq!(clamped.width, 0);
    }
}
