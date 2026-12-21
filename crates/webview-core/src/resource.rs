//! 本地资源映射。
//!
//! 对应 VS Code 的 `webview.asWebviewUri()` + 自定义协议。每个 Webview 拥有
//! 独立的虚拟源：
//!
//! ```text
//! wencode-webview://<webview-id>/<percent-encoded-absolute-path>
//! ```
//!
//! 规则：
//!
//! * authority 必须是本 Webview 的 ID，其他 Webview 的 URI 一律拒绝；
//! * 解码后的路径必须真实存在，规范化（解析符号链接与 `..`）后仍位于
//!   `localResourceRoots` 白名单内；
//! * 目录、设备文件、长度超过上限的 URI 拒绝；
//! * 响应附带 `X-Content-Type-Options: nosniff`，并给出明确 MIME，
//!   避免浏览器把 `.txt` 当 HTML 执行。

use std::fmt;
use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use percent_encoding::{percent_decode_str, utf8_percent_encode, AsciiSet, CONTROLS};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use url::Url;

use crate::error::{Result, WebviewError};
use crate::types::WebviewId;

/// 默认的自定义协议名。
pub const DEFAULT_SCHEME: &str = "wencode-webview";

/// 路径片段中需要百分号编码的字符集合。
const PATH_ENCODE_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'<')
    .add(b'>')
    .add(b'`')
    .add(b'#')
    .add(b'?')
    .add(b'{')
    .add(b'}')
    .add(b'%')
    .add(b'\\')
    .add(b'^')
    .add(b'|')
    .add(b'[')
    .add(b']');

/// 资源映射器：把本地路径与虚拟 URI 相互转换。
///
/// 克隆代价很低（内部是 `Arc`），可以安全地交给平台后端用于自定义协议回调。
#[derive(Clone)]
pub struct ResourceMapper {
    inner: Arc<MapperInner>,
}

struct MapperInner {
    scheme: String,
    webview_id: WebviewId,
    /// 白名单根目录。使用 `RwLock` 以支持 `webview.options` 热更新：
    /// 平台后端持有的是同一个 `Arc`，更新后立即生效。
    roots: RwLock<Vec<PathBuf>>,
    max_uri_len: usize,
}

impl fmt::Debug for ResourceMapper {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResourceMapper")
            .field("scheme", &self.inner.scheme)
            .field("webview_id", &self.inner.webview_id)
            .field("roots", &self.roots())
            .finish()
    }
}

impl ResourceMapper {
    /// 创建映射器。`roots` 会被规范化；不存在的根目录保留原样，等到真正
    /// 解析资源时再要求其存在。
    pub fn new(
        scheme: impl Into<String>,
        webview_id: WebviewId,
        roots: &[PathBuf],
        max_uri_len: usize,
    ) -> Self {
        let roots = roots.iter().map(|r| normalize_root(r)).collect();
        Self {
            inner: Arc::new(MapperInner {
                scheme: scheme.into(),
                webview_id,
                roots: RwLock::new(roots),
                max_uri_len,
            }),
        }
    }

    /// 虚拟源，例如 `wencode-webview://wv-abc`。
    pub fn origin(&self) -> String {
        format!("{}://{}", self.inner.scheme, self.inner.webview_id)
    }

    /// 协议名。
    pub fn scheme(&self) -> &str {
        &self.inner.scheme
    }

    /// 所属 Webview 的 ID。
    pub fn webview_id(&self) -> &WebviewId {
        &self.inner.webview_id
    }

    /// 已规范化的白名单根目录快照。
    pub fn roots(&self) -> Vec<PathBuf> {
        self.inner.roots.read().clone()
    }

    /// 热更新白名单根目录。已存在的 `ResourceMapper` 克隆（包括平台后端
    /// 持有的那一份）会立即看到新值。
    pub fn set_roots(&self, roots: &[PathBuf]) {
        let normalized = roots.iter().map(|r| normalize_root(r)).collect();
        *self.inner.roots.write() = normalized;
    }

    /// 把本地文件路径转换为 Webview 可加载的 URI。
    ///
    /// 路径必须位于 `localResourceRoots` 内，否则返回 [`WebviewError::Denied`]。
    pub fn as_uri(&self, local: &Path) -> Result<Url> {
        if !local.is_absolute() {
            return Err(WebviewError::InvalidArgument(format!(
                "asWebviewUri 需要绝对路径：{}",
                local.display()
            )));
        }
        let resolved = resolve_existing(local)?;
        if self.matching_root(&resolved).is_none() {
            return Err(WebviewError::Denied(format!(
                "路径不在 localResourceRoots 内：{}",
                local.display()
            )));
        }

        let text = path_to_url_path(&resolved);
        let encoded = utf8_percent_encode(&text, PATH_ENCODE_SET).to_string();
        let raw = format!(
            "{}://{}{}",
            self.inner.scheme, self.inner.webview_id, encoded
        );
        if raw.len() > self.inner.max_uri_len {
            return Err(WebviewError::QuotaExceeded(format!(
                "URI 长度 {} 超过上限 {}",
                raw.len(),
                self.inner.max_uri_len
            )));
        }
        Url::parse(&raw).map_err(|e| WebviewError::Platform(format!("生成 URI 失败：{e}")))
    }

    /// 解析并读取虚拟 URI 指向的资源。
    pub fn resolve(&self, url: &Url) -> Result<ResourceResponse> {
        let path = self.resolve_path(url)?;
        let meta = std::fs::metadata(&path)?;
        if !meta.is_file() {
            return Err(WebviewError::Denied(format!(
                "只允许访问普通文件：{}",
                path.display()
            )));
        }
        let file = File::open(&path)?;
        let mime = mime_for_path(&path);
        Ok(ResourceResponse {
            path,
            mime: mime.to_string(),
            len: meta.len(),
            body: ResourceBody::File(file),
        })
    }

    /// 解析 URI 并一次性读入内存。
    pub fn resolve_bytes(&self, url: &Url) -> Result<ResourceResponse> {
        let mut resp = self.resolve(url)?;
        resp.load_memory()?;
        Ok(resp)
    }

    /// 便捷方法：从字符串解析 URI。
    pub fn resolve_str(&self, raw: &str) -> Result<ResourceResponse> {
        let url = Url::parse(raw).map_err(|e| WebviewError::InvalidArgument(format!("非法 URI：{e}")))?;
        self.resolve(&url)
    }

    /// 只做路径解析与安全校验，不打开文件。
    pub fn resolve_path(&self, url: &Url) -> Result<PathBuf> {
        if url.scheme() != self.inner.scheme {
            return Err(WebviewError::Denied(format!(
                "协议不匹配：{}",
                url.scheme()
            )));
        }
        let host = url.host_str().unwrap_or_default();
        if host != self.inner.webview_id.as_str() {
            return Err(WebviewError::Denied(format!(
                "URI 的 Webview 归属不匹配：{host}"
            )));
        }
        let raw_path = url.path();
        let decoded = percent_decode_str(raw_path)
            .decode_utf8()
            .map_err(|_| WebviewError::Denied("URI 路径不是合法 UTF-8".into()))?;
        if decoded.contains('\0') {
            return Err(WebviewError::Denied("URI 路径包含 NUL".into()));
        }
        let local = url_path_to_path(&decoded)?;
        let resolved = resolve_existing(&local)?;
        if self.matching_root(&resolved).is_none() {
            return Err(WebviewError::Denied(format!(
                "路径不在 localResourceRoots 内：{}",
                local.display()
            )));
        }
        Ok(resolved)
    }

    fn matching_root(&self, resolved: &Path) -> Option<PathBuf> {
        self.inner
            .roots
            .read()
            .iter()
            .find(|root| is_under(root, resolved))
            .cloned()
    }
}

/// 资源响应体。
pub enum ResourceBody {
    /// 已读入内存的字节。
    Memory(Vec<u8>),
    /// 以文件形式流式读取。
    File(File),
}

impl fmt::Debug for ResourceBody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ResourceBody::Memory(b) => write!(f, "Memory({} bytes)", b.len()),
            ResourceBody::File(_) => f.write_str("File(..)"),
        }
    }
}

/// 自定义协议返回的资源。
#[derive(Debug)]
pub struct ResourceResponse {
    /// 规范化后的真实文件路径。
    pub path: PathBuf,
    /// MIME 类型（含 `charset=utf-8` 的文本类型）。
    pub mime: String,
    /// 文件长度。
    pub len: u64,
    /// 响应体。
    pub body: ResourceBody,
}

impl ResourceResponse {
    /// 把文件内容全部读入内存。
    pub fn load_memory(&mut self) -> Result<()> {
        let bytes = match &mut self.body {
            ResourceBody::Memory(_) => return Ok(()),
            ResourceBody::File(file) => {
                let mut buf = Vec::with_capacity(self.len.min(8 * 1024 * 1024) as usize);
                file.read_to_end(&mut buf)?;
                buf
            }
        };
        self.len = bytes.len() as u64;
        self.body = ResourceBody::Memory(bytes);
        Ok(())
    }

    /// 读取为字节切片；若当前是文件句柄会先读入内存。
    pub fn bytes(&mut self) -> Result<&[u8]> {
        self.load_memory()?;
        match &self.body {
            ResourceBody::Memory(bytes) => Ok(bytes),
            ResourceBody::File(_) => unreachable!("load_memory 之后必定是 Memory"),
        }
    }

    /// 需要附加到 HTTP 风格响应上的头部。
    pub fn headers(&self) -> Vec<(&'static str, String)> {
        vec![
            ("Content-Type", self.mime.clone()),
            ("Content-Length", self.len.to_string()),
            ("X-Content-Type-Options", "nosniff".to_string()),
            ("Cache-Control", "no-cache".to_string()),
            ("Cross-Origin-Resource-Policy", "same-origin".to_string()),
        ]
    }
}

/// 把根目录规范化为可比较的绝对路径。
fn normalize_root(root: &Path) -> PathBuf {
    match std::fs::canonicalize(root) {
        Ok(p) => strip_verbatim(&p),
        Err(_) => root.to_path_buf(),
    }
}

/// 解析一个必须存在的路径：规范化并去掉 Windows 的 `\\?\` 前缀。
fn resolve_existing(path: &Path) -> Result<PathBuf> {
    if let Ok(canonical) = std::fs::canonicalize(path) {
        return Ok(strip_verbatim(&canonical));
    }
    // 文件尚不存在时，尝试规范化父目录再拼接文件名（asWebviewUri 的常见场景：
    // 扩展先构造 URI，稍后才写入文件）。
    if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
        if let Ok(canonical_parent) = std::fs::canonicalize(parent) {
            let joined = strip_verbatim(&canonical_parent).join(name);
            // 父目录已解析，此时仍需做一次词法检查，拒绝 `..` 逃逸。
            return Ok(lexical_clean(&joined));
        }
    }
    Err(WebviewError::NotFound(format!(
        "资源不存在：{}",
        path.display()
    )))
}

/// 去掉 Windows 扩展长度路径前缀。
fn strip_verbatim(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    path.to_path_buf()
}

/// 纯词法清理 `.` 与 `..`（不访问文件系统）。
fn lexical_clean(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn components_eq(a: Component<'_>, b: Component<'_>) -> bool {
    match (a, b) {
        (Component::Prefix(pa), Component::Prefix(pb)) => {
            if cfg!(windows) {
                pa.as_os_str()
                    .to_string_lossy()
                    .eq_ignore_ascii_case(&pb.as_os_str().to_string_lossy())
            } else {
                pa == pb
            }
        }
        (Component::RootDir, Component::RootDir) => true,
        (Component::CurDir, Component::CurDir) => true,
        (Component::ParentDir, Component::ParentDir) => true,
        (Component::Normal(x), Component::Normal(y)) => {
            if cfg!(windows) {
                x.to_string_lossy()
                    .eq_ignore_ascii_case(&y.to_string_lossy())
            } else {
                x == y
            }
        }
        _ => false,
    }
}

/// `target` 是否等于 `root` 或位于 `root` 之下。
pub fn is_under(root: &Path, target: &Path) -> bool {
    let mut r = root.components();
    let mut t = target.components();
    loop {
        match (r.next(), t.next()) {
            (Some(rc), Some(tc)) => {
                if !components_eq(rc, tc) {
                    return false;
                }
            }
            (Some(_), None) => return false,
            (None, _) => return true,
        }
    }
}

/// 把绝对路径转换为 URL 路径部分（以 `/` 开头，使用 `/` 分隔符）。
fn path_to_url_path(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    if text.starts_with('/') {
        text
    } else {
        format!("/{text}")
    }
}

/// 把 URL 路径部分还原为本地路径。
fn url_path_to_path(decoded: &str) -> Result<PathBuf> {
    if cfg!(windows) {
        // Windows：`/C:/dir/file` → `C:/dir/file`。
        let trimmed = decoded.strip_prefix('/').unwrap_or(decoded);
        let bytes = trimmed.as_bytes();
        let has_drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
        if !has_drive {
            return Err(WebviewError::Denied(format!(
                "Windows 资源 URI 必须包含盘符：{decoded}"
            )));
        }
        Ok(PathBuf::from(trimmed.replace('/', "\\")))
    } else {
        if !decoded.starts_with('/') {
            return Err(WebviewError::Denied("资源 URI 必须是绝对路径".into()));
        }
        Ok(PathBuf::from(decoded))
    }
}

/// 根据扩展名推断 MIME。
pub fn mime_for_path(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "html" | "htm" | "xhtml" => "text/html; charset=utf-8",
        "js" | "mjs" | "cjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "eot" => "application/vnd.ms-fontobject",
        "wasm" => "application/wasm",
        "txt" | "log" | "md" | "markdown" => "text/plain; charset=utf-8",
        "xml" => "application/xml; charset=utf-8",
        "pdf" => "application/pdf",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        _ => "application/octet-stream",
    }
}

/// 反序列化辅助：把字符串解析为 `Url`。
pub fn parse_url(raw: &str) -> Result<Url> {
    Url::parse(raw).map_err(|e| WebviewError::InvalidArgument(format!("非法 URL：{e}")))
}

/// 供协议层使用的序列化形式。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ResourceDescriptor {
    /// 原始 URI。
    pub uri: String,
    /// MIME。
    pub mime: String,
    /// 长度。
    pub len: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mapper(roots: &[&Path], id: &str) -> ResourceMapper {
        let roots: Vec<PathBuf> = roots.iter().map(|p| p.to_path_buf()).collect();
        ResourceMapper::new(
            DEFAULT_SCHEME,
            WebviewId::parse(id).unwrap(),
            &roots,
            4096,
        )
    }

    #[test]
    fn uri_往返与白名单() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("ext");
        std::fs::create_dir_all(root.join("media")).unwrap();
        let file = root.join("media").join("hello world.js");
        std::fs::write(&file, "console.log(1)").unwrap();
        let outside = dir.path().join("secret.txt");
        std::fs::write(&outside, "secret").unwrap();

        let m = mapper(&[&root], "wv-1");
        let uri = m.as_uri(&file).unwrap();
        assert_eq!(uri.scheme(), DEFAULT_SCHEME);
        assert_eq!(uri.host_str(), Some("wv-1"));
        assert!(uri.as_str().contains("hello%20world.js"));

        let mut resp = m.resolve(&uri).unwrap();
        assert_eq!(resp.mime, "text/javascript; charset=utf-8");
        assert_eq!(resp.bytes().unwrap(), b"console.log(1)");
        assert_eq!(resp.path, strip_verbatim(&std::fs::canonicalize(&file).unwrap()));

        // 白名单之外
        assert!(matches!(m.as_uri(&outside), Err(WebviewError::Denied(_))));
    }

    #[test]
    fn 拒绝路径穿越与其他_webview() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("ext");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(dir.path().join("secret.txt"), "secret").unwrap();
        let m = mapper(&[&root], "wv-1");

        // 手工构造带 `..` 的 URI
        let evil = format!(
            "{}://wv-1{}",
            DEFAULT_SCHEME,
            utf8_percent_encode(
                &(path_to_url_path(&dir.path().join("ext")) + "/../secret.txt"),
                PATH_ENCODE_SET
            )
        );
        let url = Url::parse(&evil).unwrap();
        let err = m.resolve_path(&url);
        assert!(matches!(err, Err(WebviewError::Denied(_))), "{err:?}");

        // 其他 Webview 的 ID
        let file = root.join("a.txt");
        std::fs::write(&file, "a").unwrap();
        let uri = m.as_uri(&file).unwrap();
        let other = Url::parse(&uri.as_str().replace("wv-1", "wv-2")).unwrap();
        assert!(matches!(m.resolve_path(&other), Err(WebviewError::Denied(_))));
    }

    #[test]
    fn 拒绝目录与非本协议() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let m = mapper(&[&root], "wv-1");
        let uri = m.as_uri(&root).unwrap();
        assert!(matches!(m.resolve(&uri), Err(WebviewError::Denied(_))));
        assert!(matches!(
            m.resolve_str("file:///etc/passwd"),
            Err(WebviewError::Denied(_))
        ));
    }

    #[test]
    fn mime_推断() {
        assert_eq!(mime_for_path(Path::new("a/b.HTML")), "text/html; charset=utf-8");
        assert_eq!(mime_for_path(Path::new("a/b.woff2")), "font/woff2");
        assert_eq!(mime_for_path(Path::new("a/b.unknown")), "application/octet-stream");
    }

    #[test]
    fn 包含关系判断() {
        let root = Path::new("/tmp/ext");
        assert!(is_under(root, Path::new("/tmp/ext/a/b.js")));
        assert!(is_under(root, Path::new("/tmp/ext")));
        assert!(!is_under(root, Path::new("/tmp/ext2/a.js")));
        assert!(!is_under(root, Path::new("/tmp")));
    }
}
