//! 安全策略：CSP、导航、权限、来源校验。
//!
//! 设计原则：**默认拒绝**。
//!
//! * 页面运行在独立虚拟源下，`default-src 'none'`，只有显式放行的资源类型可用；
//! * `object-src` / `frame-src` / `frame-ancestors` / `base-uri` 永久禁止，
//!   扩展提供的 CSP 无法放宽这些指令；
//! * `eval` 与 `http:` 一律剔除；
//! * 导航到外部站点默认交给系统浏览器，页面自身不会被替换成任意网站；
//! * 剪贴板读取、摄像头、麦克风、地理位置、通知、下载默认全部拒绝。

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use url::Url;

use crate::config::{SecurityProfile, WebviewConfig};
use crate::error::{Result, WebviewError};
use crate::resource::ResourceMapper;
use crate::types::WebviewOptions;

/// 无论扩展怎么写都不允许放宽的指令。
pub const CRITICAL_DIRECTIVES: [&str; 6] = [
    "default-src",
    "object-src",
    "frame-src",
    "frame-ancestors",
    "base-uri",
    "form-action",
];

/// 内容安全策略。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Csp {
    /// 指令名（小写）到取值列表。
    pub directives: BTreeMap<String, Vec<String>>,
}

impl Csp {
    /// 解析 CSP 文本。
    pub fn parse(input: &str) -> Self {
        let mut directives: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for part in input.split(';') {
            let mut tokens = part.split_whitespace();
            let Some(name) = tokens.next() else { continue };
            let name = name.to_ascii_lowercase();
            let values: Vec<String> = tokens.map(|t| t.to_string()).collect();
            if values.is_empty() {
                continue;
            }
            directives.entry(name).or_default().extend(values);
        }
        Self { directives }
    }

    /// 是否没有任何指令。
    pub fn is_empty(&self) -> bool {
        self.directives.is_empty()
    }

    /// 读取指令取值。
    pub fn get(&self, name: &str) -> &[String] {
        self.directives
            .get(name)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    /// 覆盖写入指令。
    pub fn force<I, S>(&mut self, name: &str, values: I)
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let values: Vec<String> = values.into_iter().map(Into::into).collect();
        if values.is_empty() {
            self.directives.remove(name);
        } else {
            self.directives.insert(name.to_string(), values);
        }
    }

    /// 追加指令取值（去重）。
    pub fn extend<I, S>(&mut self, name: &str, values: I)
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let entry = self.directives.entry(name.to_string()).or_default();
        for value in values {
            let value = value.into();
            if !entry.contains(&value) {
                entry.push(value);
            }
        }
    }

    /// 输出为 `Content-Security-Policy` 头部值。
    pub fn to_header(&self) -> String {
        let mut parts = Vec::with_capacity(self.directives.len());
        for (name, values) in &self.directives {
            if values.is_empty() {
                continue;
            }
            parts.push(format!("{name} {}", values.join(" ")));
        }
        parts.join("; ")
    }
}

impl fmt::Display for Csp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_header())
    }
}

impl FromStr for Csp {
    type Err = std::convert::Infallible;

    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        Ok(Self::parse(s))
    }
}

/// 生成基线 CSP。
pub fn baseline_csp(
    origin: &str,
    options: &WebviewOptions,
    profile: SecurityProfile,
    allow_network: bool,
    nonce: Option<&str>,
) -> Csp {
    let mut csp = Csp::default();
    csp.force("default-src", ["'none'"]);
    csp.force("base-uri", ["'none'"]);
    csp.force("object-src", ["'none'"]);
    csp.force("frame-src", ["'none'"]);
    csp.force("frame-ancestors", ["'none'"]);

    if options.enable_forms {
        csp.force("form-action", [origin]);
    } else {
        csp.force("form-action", ["'none'"]);
    }

    // 脚本
    if !options.enable_scripts {
        csp.force("script-src", ["'none'"]);
        csp.force("script-src-elem", ["'none'"]);
    } else {
        let mut script = vec![origin.to_string()];
        match profile {
            SecurityProfile::Compatible => script.push("'unsafe-inline'".into()),
            SecurityProfile::Strict => {
                if let Some(nonce) = nonce {
                    script.push(format!("'nonce-{nonce}'"));
                }
            }
        }
        csp.force("script-src", script);
        // 禁止内联事件处理器之外的内联脚本升级路径：不使用 wasm 时不放开。
        csp.force("script-src-attr", ["'none'"]);
    }

    // 样式：VS Code 生态大量使用内联样式，必须放行。
    csp.force("style-src", [origin, "'unsafe-inline'"]);
    csp.force("style-src-elem", [origin, "'unsafe-inline'"]);

    // 图片与字体
    csp.force("img-src", [origin, "data:", "blob:"]);
    csp.force("font-src", [origin, "data:"]);
    csp.force("media-src", [origin]);
    csp.force("worker-src", [origin, "blob:"]);

    // 网络
    if allow_network {
        csp.extend("img-src", ["https:"]);
        csp.extend("media-src", ["https:"]);
        csp.force("connect-src", [origin, "https:", "wss:"]);
    } else {
        csp.force("connect-src", [origin]);
    }
    csp
}

/// 合并扩展声明的 CSP：关键指令以基线为准，其余取并集。
pub fn merge_user_csp(user: &Csp, baseline: &Csp, profile: SecurityProfile) -> Csp {
    let allow_inline_script = baseline
        .get("script-src")
        .iter()
        .any(|v| v == "'unsafe-inline'");
    let mut out = baseline.clone();
    for (name, values) in &user.directives {
        if CRITICAL_DIRECTIVES.contains(&name.as_str()) {
            // 关键指令不可被扩展放宽。
            continue;
        }
        let values = sanitize_values(name, values, allow_inline_script);
        if values.is_empty() {
            continue;
        }
        match out.directives.get_mut(name) {
            None => {
                out.directives.insert(name.clone(), values);
            }
            Some(existing) => {
                if existing.len() == 1 && existing[0] == "'none'" {
                    *existing = values;
                } else {
                    for value in values {
                        if !existing.contains(&value) {
                            existing.push(value);
                        }
                    }
                }
            }
        }
    }
    let _ = profile;
    out
}

/// 剔除危险取值。
fn sanitize_values(name: &str, values: &[String], allow_inline_script: bool) -> Vec<String> {
    let allows_data = matches!(name, "img-src" | "font-src" | "media-src");
    let allows_blob = matches!(name, "img-src" | "media-src" | "worker-src");
    let mut out = Vec::with_capacity(values.len());
    for value in values {
        let lower = value.to_ascii_lowercase();
        let keep = match lower.as_str() {
            "*" | "http:" | "http://*" | "https://*" => false,
            "'unsafe-eval'" => false,
            "'unsafe-inline'" => {
                if name == "script-src" || name == "script-src-elem" {
                    allow_inline_script
                } else {
                    true
                }
            }
            "data:" => allows_data,
            "blob:" => allows_blob,
            "filesystem:" | "file:" => false,
            _ => true,
        };
        if keep && !out.contains(value) {
            out.push(value.clone());
        }
    }
    out
}

/// 页面头部注入项。
#[derive(Clone, Debug, Default)]
pub struct HeadInjection {
    /// CSP 头部值（会生成 `<meta http-equiv="Content-Security-Policy">`）。
    pub csp: Option<String>,
    /// `<base href>`。
    pub base: Option<String>,
    /// 需要注入到 `<head>` 开头的原始 HTML 片段（例如兼容层脚本）。
    pub scripts: Vec<String>,
}

/// 组装最终 HTML：清理旧的 CSP meta、注入基线与兼容脚本。
pub fn compose_html(html: &str, injection: &HeadInjection) -> String {
    let cleaned = strip_csp_meta(html);
    let mut fragment = String::new();
    if let Some(csp) = &injection.csp {
        fragment.push_str("<meta http-equiv=\"Content-Security-Policy\" content=\"");
        fragment.push_str(&escape_attr(csp));
        fragment.push_str("\">");
    }
    if let Some(base) = &injection.base {
        fragment.push_str("<base href=\"");
        fragment.push_str(&escape_attr(base));
        fragment.push_str("\">");
    }
    for script in &injection.scripts {
        fragment.push_str(script);
    }
    if fragment.is_empty() {
        return cleaned;
    }
    insert_into_head(&cleaned, &fragment)
}

fn escape_attr(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

fn find_ci(haystack: &str, needle_lower: &str) -> Option<usize> {
    let hay = haystack.as_bytes();
    let needle = needle_lower.as_bytes();
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    let mut i = 0;
    while i + needle.len() <= hay.len() {
        let mut matched = true;
        for (j, &nb) in needle.iter().enumerate() {
            if hay[i + j].to_ascii_lowercase() != nb {
                matched = false;
                break;
            }
        }
        if matched {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// 返回从 `s` 开头到标签 `>`（含）的字节长度，忽略引号内的 `>`。
fn tag_end(s: &str) -> Option<usize> {
    let mut quote: Option<u8> = None;
    for (i, &b) in s.as_bytes().iter().enumerate() {
        match quote {
            Some(q) => {
                if b == q {
                    quote = None;
                }
            }
            None => match b {
                b'"' | b'\'' => quote = Some(b),
                b'>' => return Some(i + 1),
                _ => {}
            },
        }
    }
    None
}

/// 删除 HTML 中所有 CSP `<meta>` 标签。
fn strip_csp_meta(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(start) = find_ci(rest, "<meta") {
        let after = &rest[start..];
        let Some(end) = tag_end(after) else { break };
        let tag = after[..end].to_ascii_lowercase();
        out.push_str(&rest[..start]);
        if !(tag.contains("http-equiv") && tag.contains("content-security-policy")) {
            out.push_str(&after[..end]);
        }
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

fn insert_into_head(html: &str, fragment: &str) -> String {
    let mut insert_at = None;
    let mut wrap_head = false;
    if let Some(pos) = find_ci(html, "<head") {
        if let Some(end) = tag_end(&html[pos..]) {
            insert_at = Some(pos + end);
        }
    }
    if insert_at.is_none() {
        if let Some(pos) = find_ci(html, "<html") {
            if let Some(end) = tag_end(&html[pos..]) {
                insert_at = Some(pos + end);
                wrap_head = true;
            }
        }
    }
    if insert_at.is_none() {
        if let Some(pos) = find_ci(html, "<!doctype") {
            if let Some(end) = tag_end(&html[pos..]) {
                insert_at = Some(pos + end);
                wrap_head = true;
            }
        }
    }
    match insert_at {
        Some(at) => {
            let mut out = String::with_capacity(html.len() + fragment.len() + 16);
            out.push_str(&html[..at]);
            if wrap_head {
                out.push_str("<head>");
                out.push_str(fragment);
                out.push_str("</head>");
            } else {
                out.push_str(fragment);
            }
            out.push_str(&html[at..]);
            out
        }
        None => {
            let mut out = String::with_capacity(html.len() + fragment.len() + 16);
            out.push_str("<head>");
            out.push_str(fragment);
            out.push_str("</head>");
            out.push_str(html);
            out
        }
    }
}

/// 导航决策。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum NavigationDecision {
    /// 允许在 Webview 内导航（自身虚拟源或 `about:blank`）。
    Allow,
    /// 交给系统默认浏览器打开，Webview 保持不变。
    OpenExternal {
        /// 目标地址。
        url: String,
    },
    /// 作为 `command:` 交给扩展宿主执行。
    Command {
        /// 命令 ID（含参数）。
        id: String,
    },
    /// 拒绝。
    Block {
        /// 拒绝原因。
        reason: String,
    },
}

/// 导航策略。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NavigationPolicy {
    /// 是否允许把外部链接交给系统浏览器。
    pub allow_external: bool,
    /// 允许在 Webview 内导航的额外 host（为空表示只允许自身虚拟源）。
    pub allowed_hosts: Vec<String>,
    /// 禁止的协议。
    pub blocked_schemes: Vec<String>,
}

impl Default for NavigationPolicy {
    fn default() -> Self {
        Self {
            allow_external: true,
            allowed_hosts: Vec::new(),
            blocked_schemes: vec![
                "file".into(),
                "data".into(),
                "javascript".into(),
                "vbscript".into(),
                "blob".into(),
                "about".into(),
            ],
        }
    }
}

impl NavigationPolicy {
    /// 决策一次导航请求。
    pub fn decide(&self, url: &Url, scheme: &str, webview_id: &str) -> NavigationDecision {
        // 自身虚拟源（含初始 about:blank）。
        if url.scheme() == scheme {
            if url.host_str() == Some(webview_id) {
                return NavigationDecision::Allow;
            }
            return NavigationDecision::Block {
                reason: format!("禁止跨 Webview 资源访问：{url}"),
            };
        }
        if url.as_str() == "about:blank" {
            return NavigationDecision::Allow;
        }
        if url.scheme() == "command" {
            return NavigationDecision::Command {
                id: url.path().trim_start_matches('/').to_string(),
            };
        }
        let scheme_lower = url.scheme().to_ascii_lowercase();
        if self.blocked_schemes.iter().any(|s| s == &scheme_lower) {
            return NavigationDecision::Block {
                reason: format!("禁止的协议：{scheme_lower}"),
            };
        }
        match scheme_lower.as_str() {
            "http" | "https" => {
                let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
                if self
                    .allowed_hosts
                    .iter()
                    .any(|h| h.eq_ignore_ascii_case(&host))
                {
                    NavigationDecision::Allow
                } else if self.allow_external {
                    NavigationDecision::OpenExternal {
                        url: url.to_string(),
                    }
                } else {
                    NavigationDecision::Block {
                        reason: format!("禁止导航到外部站点：{url}"),
                    }
                }
            }
            _ => NavigationDecision::Block {
                reason: format!("未知协议：{scheme_lower}"),
            },
        }
    }
}

/// 权限种类。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PermissionKind {
    /// 读取剪贴板。
    ClipboardRead,
    /// 写入剪贴板。
    ClipboardWrite,
    /// 摄像头/麦克风。
    Media,
    /// 地理位置。
    Geolocation,
    /// 系统通知。
    Notifications,
    /// 全屏。
    Fullscreen,
    /// 指针锁定。
    PointerLock,
    /// 下载文件。
    Downloads,
    /// 其他（原样保留浏览器给出的名称）。
    Other(String),
}

impl PermissionKind {
    /// 从浏览器给出的权限名解析。
    pub fn parse(raw: &str) -> Self {
        match raw.to_ascii_lowercase().as_str() {
            "clipboard-read" => Self::ClipboardRead,
            "clipboard-write" => Self::ClipboardWrite,
            "media" | "camera" | "microphone" => Self::Media,
            "geolocation" => Self::Geolocation,
            "notifications" => Self::Notifications,
            "fullscreen" => Self::Fullscreen,
            "pointerlock" => Self::PointerLock,
            "downloads" => Self::Downloads,
            other => Self::Other(other.to_string()),
        }
    }
}

/// 权限策略。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PermissionPolicy {
    /// 读取剪贴板。
    pub clipboard_read: bool,
    /// 写入剪贴板。
    pub clipboard_write: bool,
    /// 摄像头/麦克风。
    pub media: bool,
    /// 地理位置。
    pub geolocation: bool,
    /// 系统通知。
    pub notifications: bool,
    /// 全屏。
    pub fullscreen: bool,
    /// 指针锁定。
    pub pointer_lock: bool,
    /// 下载。
    pub downloads: bool,
}

impl Default for PermissionPolicy {
    fn default() -> Self {
        Self {
            clipboard_read: false,
            clipboard_write: true,
            media: false,
            geolocation: false,
            notifications: false,
            fullscreen: true,
            pointer_lock: true,
            downloads: false,
        }
    }
}

impl PermissionPolicy {
    /// 判断权限是否放行。
    pub fn allows(&self, kind: &PermissionKind) -> bool {
        match kind {
            PermissionKind::ClipboardRead => self.clipboard_read,
            PermissionKind::ClipboardWrite => self.clipboard_write,
            PermissionKind::Media => self.media,
            PermissionKind::Geolocation => self.geolocation,
            PermissionKind::Notifications => self.notifications,
            PermissionKind::Fullscreen => self.fullscreen,
            PermissionKind::PointerLock => self.pointer_lock,
            PermissionKind::Downloads => self.downloads,
            PermissionKind::Other(_) => false,
        }
    }
}

/// 单个 Webview 的完整安全策略。
#[derive(Clone, Debug)]
pub struct SecurityPolicy {
    /// 虚拟源，例如 `wencode-webview://wv-1`。
    pub origin: String,
    /// 安全档位。
    pub profile: SecurityProfile,
    /// 生效的 CSP。
    pub csp: Csp,
    /// CSP 头部值。
    pub csp_header: String,
    /// 导航策略。
    pub navigation: NavigationPolicy,
    /// 权限策略。
    pub permissions: PermissionPolicy,
    /// 是否允许脚本。
    pub enable_scripts: bool,
    /// 是否允许表单。
    pub enable_forms: bool,
    /// 是否允许网络。
    pub allow_network: bool,
    /// 严格模式下的 nonce。
    pub nonce: Option<String>,
}

impl SecurityPolicy {
    /// 根据 Webview 选项与全局配置构建策略。
    pub fn build(
        mapper: &ResourceMapper,
        options: &WebviewOptions,
        config: &WebviewConfig,
    ) -> Result<Self> {
        options.validate().map_err(WebviewError::InvalidArgument)?;
        let origin = mapper.origin();
        let allow_network = config.allow_network && options.allow_network;
        let nonce = match config.security {
            SecurityProfile::Strict => Some(generate_nonce()),
            SecurityProfile::Compatible => None,
        };

        let mut csp = baseline_csp(
            &origin,
            options,
            config.security,
            allow_network,
            nonce.as_deref(),
        );
        if let Some(raw) = &options.csp {
            let user = Csp::parse(raw);
            if user.is_empty() {
                return Err(WebviewError::InvalidArgument(
                    "扩展提供的 CSP 无法解析".into(),
                ));
            }
            csp = merge_user_csp(&user, &csp, config.security);
        }
        let csp_header = csp.to_header();

        let mut navigation = config.navigation.clone();
        // 单个 Webview 不允许放宽全局导航策略，只允许更严格。
        if !options.allow_network {
            navigation.allow_external = false;
        }

        Ok(Self {
            origin,
            profile: config.security,
            csp,
            csp_header,
            navigation,
            permissions: config.permissions.clone(),
            enable_scripts: options.enable_scripts,
            enable_forms: options.enable_forms,
            allow_network,
            nonce,
        })
    }

    /// 组装最终 HTML（注入 CSP、base 与兼容脚本）。
    pub fn compose(&self, html: &str, extra_scripts: &[String]) -> String {
        let injection = HeadInjection {
            csp: Some(self.csp_header.clone()),
            base: Some(format!("{}/", self.origin)),
            scripts: extra_scripts.to_vec(),
        };
        compose_html(html, &injection)
    }

    /// 校验消息来源。
    pub fn check_message_origin(&self, origin: &str) -> Result<()> {
        let normalized = origin.trim().trim_end_matches('/');
        if normalized == self.origin.trim_end_matches('/') || normalized == "null" {
            Ok(())
        } else {
            Err(WebviewError::Denied(format!(
                "消息来源 {origin:?} 与 Webview 源 {:?} 不匹配",
                self.origin
            )))
        }
    }

    /// 决策导航。
    pub fn decide_navigation(&self, url: &Url) -> NavigationDecision {
        let id = url_authority_id(&self.origin);
        self.navigation.decide(url, scheme_of(&self.origin), id.as_deref().unwrap_or_default())
    }

    /// 是否放行某个权限。
    pub fn allows_permission(&self, kind: &PermissionKind) -> bool {
        self.permissions.allows(kind)
    }
}

fn scheme_of(origin: &str) -> &str {
    origin.split("://").next().unwrap_or(origin)
}

fn url_authority_id(origin: &str) -> Option<String> {
    origin
        .split("://")
        .nth(1)
        .map(|rest| rest.split('/').next().unwrap_or(rest).to_string())
}

fn generate_nonce() -> String {
    // uuid v4 来自操作系统 CSPRNG，32 位十六进制足够作为 CSP nonce。
    uuid::Uuid::new_v4().simple().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Limits;
    use crate::resource::DEFAULT_SCHEME;
    use crate::types::WebviewId;

    fn policy(options: &WebviewOptions) -> SecurityPolicy {
        let id = WebviewId::parse("wv-1").unwrap();
        let mapper = ResourceMapper::new(DEFAULT_SCHEME, id, &[], 4096);
        SecurityPolicy::build(&mapper, options, &WebviewConfig::default()).unwrap()
    }

    #[test]
    fn 基线_csp_默认拒绝() {
        let p = policy(&WebviewOptions::default());
        assert_eq!(p.csp.get("default-src"), ["'none'"]);
        assert_eq!(p.csp.get("object-src"), ["'none'"]);
        assert_eq!(p.csp.get("frame-src"), ["'none'"]);
        assert_eq!(p.csp.get("base-uri"), ["'none'"]);
        assert!(p.csp_header.contains("script-src wencode-webview://wv-1 'unsafe-inline'"));
        assert!(!p.csp_header.contains("unsafe-eval"));
    }

    #[test]
    fn 禁用脚本时_script_src_为_none() {
        let mut opts = WebviewOptions::default();
        opts.enable_scripts = false;
        let p = policy(&opts);
        assert_eq!(p.csp.get("script-src"), ["'none'"]);
    }

    #[test]
    fn 扩展_csp_不能放宽关键指令() {
        let mut opts = WebviewOptions::default();
        opts.csp = Some(
            "default-src *; object-src *; frame-src https://evil.example; script-src 'unsafe-eval' https://cdn.example"
                .into(),
        );
        let p = policy(&opts);
        assert_eq!(p.csp.get("default-src"), ["'none'"]);
        assert_eq!(p.csp.get("object-src"), ["'none'"]);
        assert_eq!(p.csp.get("frame-src"), ["'none'"]);
        assert!(!p.csp_header.contains("unsafe-eval"));
        assert!(p.csp_header.contains("https://cdn.example"));
    }

    #[test]
    fn 严格模式使用_nonce() {
        let mut cfg = WebviewConfig::default();
        cfg.security = SecurityProfile::Strict;
        let id = WebviewId::parse("wv-1").unwrap();
        let mapper = ResourceMapper::new(DEFAULT_SCHEME, id, &[], 4096);
        let p = SecurityPolicy::build(&mapper, &WebviewOptions::default(), &cfg).unwrap();
        let nonce = p.nonce.clone().unwrap();
        assert!(p.csp_header.contains(&format!("'nonce-{nonce}'")));
        assert!(!p
            .csp
            .get("script-src")
            .iter()
            .any(|v| v == "'unsafe-inline'"));
    }

    #[test]
    fn html_注入到_head() {
        let p = policy(&WebviewOptions::default());
        let out = p.compose("<!DOCTYPE html><html><head><title>t</title></head><body></body></html>", &["<script>1</script>".into()]);
        assert!(out.contains("Content-Security-Policy"));
        assert!(out.contains("<base href=\"wencode-webview://wv-1/\">"));
        assert!(out.contains("<script>1</script>"));
        let head_pos = out.find("<head>").unwrap();
        let meta_pos = out.find("Content-Security-Policy").unwrap();
        assert!(meta_pos > head_pos);
    }

    #[test]
    fn 替换扩展自带的_csp_meta() {
        let p = policy(&WebviewOptions::default());
        let html = r#"<html><head><meta http-equiv="Content-Security-Policy" content="default-src *"><title>x</title></head></html>"#;
        let out = p.compose(html, &[]);
        assert_eq!(out.matches("Content-Security-Policy").count(), 1);
        assert!(!out.contains("default-src *"));
    }

    #[test]
    fn 无_head_的片段也能注入() {
        let p = policy(&WebviewOptions::default());
        let out = p.compose("<div>hi</div>", &[]);
        assert!(out.starts_with("<head>"));
        assert!(out.ends_with("<div>hi</div>"));
    }

    #[test]
    fn 导航决策() {
        let policy = NavigationPolicy::default();
        let allow = Url::parse("wencode-webview://wv-1/media/a.png").unwrap();
        assert_eq!(
            policy.decide(&allow, DEFAULT_SCHEME, "wv-1"),
            NavigationDecision::Allow
        );
        let other = Url::parse("wencode-webview://wv-2/x").unwrap();
        assert!(matches!(
            policy.decide(&other, DEFAULT_SCHEME, "wv-1"),
            NavigationDecision::Block { .. }
        ));
        let external = Url::parse("https://example.com").unwrap();
        assert!(matches!(
            policy.decide(&external, DEFAULT_SCHEME, "wv-1"),
            NavigationDecision::OpenExternal { .. }
        ));
        let file = Url::parse("file:///etc/passwd").unwrap();
        assert!(matches!(
            policy.decide(&file, DEFAULT_SCHEME, "wv-1"),
            NavigationDecision::Block { .. }
        ));
        let command = Url::parse("command:workbench.action.reloadWindow").unwrap();
        assert!(matches!(
            policy.decide(&command, DEFAULT_SCHEME, "wv-1"),
            NavigationDecision::Command { .. }
        ));
    }

    #[test]
    fn 来源校验() {
        let p = policy(&WebviewOptions::default());
        assert!(p.check_message_origin("wencode-webview://wv-1").is_ok());
        assert!(p.check_message_origin("wencode-webview://wv-2").is_err());
    }

    #[test]
    fn 配额_limits_可序列化() {
        let cfg = WebviewConfig {
            limits: Limits {
                max_total: 8,
                ..Default::default()
            },
            ..Default::default()
        };
        let json = serde_json::to_string(&cfg).unwrap();
        let back: WebviewConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(back.limits.max_total, 8);
    }
}
