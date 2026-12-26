//! 文本文档模型：语言识别、编辑内核适配、光标 / 选区、编辑操作与撤销重做。
//!
//! 文本缓冲、插入 / 删除与基于变更（`cosmic_text::Change`）的撤销重做建立在
//! COSMIC Text 的 [`Editor`] 编辑内核之上；文档对外仍以 `\n` 分行（每行不含
//! 换行符），列号（`col`）以 Unicode 标量（`char`）计数，并与内核的字节索引在
//! 边界处换算，渲染层用 [`prefix_units`] 把字符列换算成显示宽度。
//! 文件按原编码（UTF-8 / 带 BOM 的 UTF-8 / UTF-16 LE / UTF-16 BE）读取，
//! 保存时写回同一编码，并以“同目录临时文件 + 原子重命名”的方式落盘，
//! 避免写入中断留下被截断的目标文件。

use std::path::{Path, PathBuf};

use cosmic_text::{
    Attrs, AttrsList, Buffer, BufferLine, Change, Cursor as TextCursor, Edit, Editor, LineEnding,
    Metrics, Selection as TextSelection, Shaping,
};

use crate::theme::{MAX_FILE_BYTES, TAB_SIZE};

/// 撤销栈最多保留的变更数。
const MAX_UNDO: usize = 300;
/// 撤销栈占用内存上限（字节）。
const MAX_UNDO_BYTES: usize = 48 * 1024 * 1024;

/// 编辑器语言种类。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Language {
    /// 纯文本。
    #[default]
    PlainText,
    /// Rust。
    Rust,
    /// JavaScript（含 JSX）。
    JavaScript,
    /// TypeScript（含 TSX）。
    TypeScript,
    /// JSON / JSONC。
    Json,
    /// HTML。
    Html,
    /// CSS。
    Css,
    /// SCSS。
    Scss,
    /// Markdown。
    Markdown,
    /// TOML。
    Toml,
    /// Python。
    Python,
    /// C。
    C,
    /// C++。
    Cpp,
    /// Shell 脚本。
    Shell,
    /// YAML。
    Yaml,
    /// XML。
    Xml,
}

impl Language {
    /// 根据文件路径推断语言。
    pub fn from_path(path: &Path) -> Self {
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if name == "cargo.toml" || name == "cargo.lock" {
            return Language::Toml;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        Self::from_extension(&ext)
    }

    /// 根据扩展名（不含点）推断语言。
    pub fn from_extension(ext: &str) -> Self {
        match ext.to_ascii_lowercase().as_str() {
            "rs" => Language::Rust,
            "js" | "mjs" | "cjs" | "jsx" => Language::JavaScript,
            "ts" | "tsx" | "mts" | "cts" => Language::TypeScript,
            "json" | "jsonc" => Language::Json,
            "html" | "htm" | "xhtml" => Language::Html,
            "css" => Language::Css,
            "scss" | "sass" => Language::Scss,
            "md" | "markdown" | "mdx" => Language::Markdown,
            "toml" => Language::Toml,
            "py" | "pyi" | "pyw" => Language::Python,
            "c" | "h" => Language::C,
            "cpp" | "cc" | "cxx" | "hpp" | "hh" | "hxx" => Language::Cpp,
            "sh" | "bash" | "zsh" | "fish" => Language::Shell,
            "yaml" | "yml" => Language::Yaml,
            "xml" | "svg" | "plist" | "xaml" => Language::Xml,
            _ => Language::PlainText,
        }
    }

    /// 状态栏中显示的语言名称。
    pub fn display_name(self) -> &'static str {
        match self {
            Language::PlainText => "纯文本",
            Language::Rust => "Rust",
            Language::JavaScript => "JavaScript",
            Language::TypeScript => "TypeScript",
            Language::Json => "JSON",
            Language::Html => "HTML",
            Language::Css => "CSS",
            Language::Scss => "SCSS",
            Language::Markdown => "Markdown",
            Language::Toml => "TOML",
            Language::Python => "Python",
            Language::C => "C",
            Language::Cpp => "C++",
            Language::Shell => "Shell 脚本",
            Language::Yaml => "YAML",
            Language::Xml => "XML",
        }
    }

    /// 传给 syntect 的首选扩展名；`None` 表示不做语法高亮。
    pub fn syntax_extension(self) -> Option<&'static str> {
        match self {
            Language::PlainText => None,
            Language::Rust => Some("rs"),
            Language::JavaScript => Some("js"),
            Language::TypeScript => Some("ts"),
            Language::Json => Some("json"),
            Language::Html => Some("html"),
            Language::Css => Some("css"),
            Language::Scss => Some("scss"),
            Language::Markdown => Some("md"),
            Language::Toml => Some("toml"),
            Language::Python => Some("py"),
            Language::C => Some("c"),
            Language::Cpp => Some("cpp"),
            Language::Shell => Some("sh"),
            Language::Yaml => Some("yaml"),
            Language::Xml => Some("xml"),
        }
    }

    /// 全部语言（“更改语言模式”面板顺序）。
    pub const ALL: [Language; 16] = [
        Language::PlainText,
        Language::Rust,
        Language::JavaScript,
        Language::TypeScript,
        Language::Json,
        Language::Html,
        Language::Css,
        Language::Scss,
        Language::Markdown,
        Language::Toml,
        Language::Python,
        Language::C,
        Language::Cpp,
        Language::Shell,
        Language::Yaml,
        Language::Xml,
    ];

    /// 行注释标记：`(起始标记, 结束标记)`；结束标记为 `None` 表示单行注释。
    fn comment_tokens(self) -> Option<(&'static str, Option<&'static str>)> {
        match self {
            Language::PlainText => None,
            Language::Rust
            | Language::JavaScript
            | Language::TypeScript
            | Language::Json
            | Language::C
            | Language::Cpp
            | Language::Scss => Some(("//", None)),
            Language::Python | Language::Shell | Language::Yaml | Language::Toml => {
                Some(("#", None))
            }
            Language::Html | Language::Xml | Language::Markdown => Some(("<!--", Some("-->"))),
            Language::Css => Some(("/*", Some("*/"))),
        }
    }
}

/// 行首空白（空格与制表符）的字节长度。
fn leading_ws_bytes(line: &str) -> usize {
    line.bytes().take_while(|b| *b == b' ' || *b == b'\t').count()
}

/// 行尾序列。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Eol {
    /// `\n`。
    #[default]
    Lf,
    /// `\r\n`。
    CrLf,
}

impl Eol {
    /// 状态栏显示文本。
    pub fn as_str(self) -> &'static str {
        match self {
            Eol::Lf => "LF",
            Eol::CrLf => "CRLF",
        }
    }

    /// 实际序列。
    pub fn sequence(self) -> &'static str {
        match self {
            Eol::Lf => "\n",
            Eol::CrLf => "\r\n",
        }
    }
}

/// 文件文本编码。保存时按读取到的原编码写回，避免破坏非 UTF-8 文件。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TextEncoding {
    /// UTF-8（无 BOM）。
    #[default]
    Utf8,
    /// UTF-8（带 BOM）。
    Utf8Bom,
    /// UTF-16 小端（带 BOM）。
    Utf16Le,
    /// UTF-16 大端（带 BOM）。
    Utf16Be,
}

impl TextEncoding {
    /// 状态栏 / 提示中显示的名称。
    pub fn label(self) -> &'static str {
        match self {
            TextEncoding::Utf8 => "UTF-8",
            TextEncoding::Utf8Bom => "UTF-8 with BOM",
            TextEncoding::Utf16Le => "UTF-16 LE",
            TextEncoding::Utf16Be => "UTF-16 BE",
        }
    }
}

/// 按 BOM 与 UTF-8 合法性解码字节。
///
/// 返回 `None` 表示不是受支持的编码（非法 UTF-8、UTF-16 未配对的代理项等），
/// 调用方应避免以原编码写回，防止数据损坏。
fn decode_bytes(bytes: &[u8]) -> Option<(String, TextEncoding)> {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        let text = std::str::from_utf8(rest).ok()?.to_string();
        return Some((text, TextEncoding::Utf8Bom));
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return decode_utf16(rest, true).map(|text| (text, TextEncoding::Utf16Le));
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return decode_utf16(rest, false).map(|text| (text, TextEncoding::Utf16Be));
    }
    std::str::from_utf8(bytes)
        .ok()
        .map(|text| (text.to_string(), TextEncoding::Utf8))
}

fn decode_utf16(bytes: &[u8], little_endian: bool) -> Option<String> {
    if bytes.len() % 2 != 0 {
        return None;
    }
    let mut units = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks_exact(2) {
        let unit = if little_endian {
            u16::from_le_bytes([pair[0], pair[1]])
        } else {
            u16::from_be_bytes([pair[0], pair[1]])
        };
        units.push(unit);
    }
    String::from_utf16(&units).ok()
}

/// 按指定编码把文本编码为字节（UTF-16 总是写入 BOM）。
pub fn encode_text(text: &str, encoding: TextEncoding) -> Vec<u8> {
    match encoding {
        TextEncoding::Utf8 => text.as_bytes().to_vec(),
        TextEncoding::Utf8Bom => {
            let mut out = Vec::with_capacity(text.len() + 3);
            out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
            out.extend_from_slice(text.as_bytes());
            out
        }
        TextEncoding::Utf16Le => {
            let mut out = Vec::with_capacity(text.len() * 2 + 2);
            out.extend_from_slice(&[0xFF, 0xFE]);
            for unit in text.encode_utf16() {
                out.extend_from_slice(&unit.to_le_bytes());
            }
            out
        }
        TextEncoding::Utf16Be => {
            let mut out = Vec::with_capacity(text.len() * 2 + 2);
            out.extend_from_slice(&[0xFE, 0xFF]);
            for unit in text.encode_utf16() {
                out.extend_from_slice(&unit.to_be_bytes());
            }
            out
        }
    }
}

/// 先写入同目录临时文件并落盘，再原子重命名到目标路径。
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;

    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("wencode");
    let tmp = dir.join(format!(".{name}.wencode-tmp-{}", std::process::id()));
    let result = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result.map_err(|e| format!("保存失败：{e}"))
}

/// 文本位置（0 起始的行号与字符列号）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Cursor {
    /// 行号。
    pub line: usize,
    /// 字符列号。
    pub col: usize,
}

impl Cursor {
    /// 构造位置。
    pub fn new(line: usize, col: usize) -> Self {
        Self { line, col }
    }
}

/// 选区：`anchor` 是拖选起点，`head` 是活动端（光标位置）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    /// 选区锚点。
    pub anchor: Cursor,
    /// 选区活动端。
    pub head: Cursor,
}

impl Selection {
    /// 构造选区。
    pub fn new(anchor: Cursor, head: Cursor) -> Self {
        Self { anchor, head }
    }

    /// 规范化后的 `(起点, 终点)`，保证起点不大于终点。
    pub fn normalized(&self) -> (Cursor, Cursor) {
        if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }

    /// 是否为空选区。
    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }
}

/// 字符在等宽字体中的显示宽度单位（宽字符 2，其余 1）。
pub fn char_units(c: char) -> f32 {
    let cp = c as u32;
    let wide = (0x1100..=0x115F).contains(&cp)
        || (0x2E80..=0xA4CF).contains(&cp)
        || (0xAC00..=0xD7A3).contains(&cp)
        || (0xF900..=0xFAFF).contains(&cp)
        || (0xFE30..=0xFE4F).contains(&cp)
        || (0xFF00..=0xFF60).contains(&cp)
        || (0xFFE0..=0xFFE6).contains(&cp)
        || (0x1F300..=0x1FAFF).contains(&cp)
        || (0x20000..=0x3FFFD).contains(&cp);
    if wide {
        2.0
    } else {
        1.0
    }
}

/// 一行的“字符列 → 显示宽度”前缀表，长度 = 字符数 + 1。
///
/// 制表符按 `tab_size` 对齐展开；`prefix[i]` 表示第 `i` 个字符之前的显示宽度。
pub fn prefix_units(line: &str, tab_size: usize) -> Vec<f32> {
    let mut out = Vec::with_capacity(line.chars().count() + 1);
    let mut units = 0.0f32;
    out.push(0.0);
    let ts = tab_size.max(1) as f32;
    for c in line.chars() {
        if c == '\t' {
            units = ((units / ts).floor() + 1.0) * ts;
        } else {
            units += char_units(c);
        }
        out.push(units);
    }
    out
}

/// 一行的显示宽度（单位数）。
pub fn line_units(line: &str, tab_size: usize) -> f32 {
    let mut units = 0.0f32;
    let ts = tab_size.max(1) as f32;
    for c in line.chars() {
        if c == '\t' {
            units = ((units / ts).floor() + 1.0) * ts;
        } else {
            units += char_units(c);
        }
    }
    units
}

/// 把显示宽度换算为最接近的字符列（用于鼠标点击定位光标）。
pub fn col_at_units(prefix: &[f32], units: f32) -> usize {
    if prefix.len() <= 1 {
        return 0;
    }
    let units = units.max(0.0);
    for i in 0..prefix.len() - 1 {
        let mid = (prefix[i] + prefix[i + 1]) / 2.0;
        if units < mid {
            return i;
        }
    }
    prefix.len() - 1
}

/// 字符列 → 字节偏移。
pub fn char_to_byte(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(i, _)| i)
        .unwrap_or(s.len())
}

/// 字节偏移 → 字符列。
pub fn byte_to_char(s: &str, byte_idx: usize) -> usize {
    s[..byte_idx.min(s.len())].chars().count()
}

/// 是否为单词字符（用于 Ctrl+←/→ 与双击选词）。
pub fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// 编辑内核默认字号（仅用于内核的行/字形度量）。
const KERNEL_FONT_SIZE: f32 = 14.0;
/// 编辑内核默认行高。
const KERNEL_LINE_HEIGHT: f32 = 20.0;

/// 用规范化后的文本构造 COSMIC Text 编辑内核。
///
/// `Editor<'static>` 以自有 `Buffer` 形式持有文本缓冲（每行一个 `BufferLine`，
/// 非末行以 `LineEnding::Lf` 结尾，末行为 `LineEnding::None`），从而可以在文档
/// 克隆时一并复制。
fn build_editor(text: &str) -> Editor<'static> {
    let metrics = Metrics::new(KERNEL_FONT_SIZE, KERNEL_LINE_HEIGHT);
    let mut buffer = Buffer::new_empty(metrics);
    let attrs = Attrs::new();
    let parts: Vec<&str> = text.split('\n').collect();
    let last = parts.len().saturating_sub(1);
    buffer.lines = parts
        .iter()
        .enumerate()
        .map(|(index, line)| {
            let ending = if index < last {
                LineEnding::Lf
            } else {
                LineEnding::None
            };
            BufferLine::new(*line, ending, AttrsList::new(&attrs), Shaping::Advanced)
        })
        .collect();
    buffer.set_tab_width(TAB_SIZE as u16);
    let mut editor: Editor<'static> = Editor::new(buffer);
    editor.set_redraw(true);
    editor
}

/// 文本文档。
///
/// 文本缓冲与编辑操作（插入、删除、变更记录）由 COSMIC Text 的 [`Editor`]
/// 内核承担；对外列号仍以 Unicode 标量计数，在调用内核时按行换算为字节索引。
#[derive(Clone)]
pub struct Document {
    /// 文件路径；`None` 表示未保存的新建文件。
    pub path: Option<PathBuf>,
    /// 标签页与窗口标题显示的名称。
    pub title: String,
    /// 语言。
    pub language: Language,
    /// 行尾序列。
    pub eol: Eol,
    /// 文件文本编码（保存时按原编码写回）。
    pub encoding: TextEncoding,
    /// 是否有未保存修改。
    pub modified: bool,
    /// 是否只读（二进制 / 超大文件占位）。
    pub read_only: bool,
    /// 占位提示（二进制或超大文件时非空）。
    pub message: Option<String>,
    /// 光标位置。
    pub cursor: Cursor,
    /// 当前选区。
    pub selection: Option<Selection>,
    /// COSMIC Text 编辑内核（文本缓冲、变更记录与布局缓存）。
    editor: Editor<'static>,
    undo_stack: Vec<Change>,
    redo_stack: Vec<Change>,
    undo_bytes: usize,
}

impl Document {
    /// 创建空白未命名文档。
    pub fn empty(title: impl Into<String>, language: Language) -> Self {
        Self {
            path: None,
            title: title.into(),
            language,
            eol: Eol::Lf,
            encoding: TextEncoding::Utf8,
            modified: false,
            read_only: false,
            message: None,
            cursor: Cursor::default(),
            selection: None,
            editor: build_editor(""),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            undo_bytes: 0,
        }
    }

    /// 从原始文本构建文档（自动识别 CRLF、去除 BOM、规范化换行）。
    pub fn from_text(
        path: Option<PathBuf>,
        title: impl Into<String>,
        language: Language,
        raw: &str,
    ) -> Self {
        let raw = raw.strip_prefix('\u{feff}').unwrap_or(raw);
        let eol = if raw.contains("\r\n") { Eol::CrLf } else { Eol::Lf };
        let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
        let editor = build_editor(&normalized);
        Self {
            path,
            title: title.into(),
            language,
            eol,
            encoding: TextEncoding::Utf8,
            modified: false,
            read_only: false,
            message: None,
            cursor: Cursor::default(),
            selection: None,
            editor,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            undo_bytes: 0,
        }
    }

    /// 读取本地文件。二进制或超过大小上限时返回带提示的只读占位文档。
    pub fn load(path: &Path) -> Result<Self, String> {
        let meta = std::fs::metadata(path).map_err(|e| format!("无法读取文件信息：{e}"))?;
        if meta.is_dir() {
            return Err("目标是文件夹，无法作为文本文件打开".into());
        }
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("untitled")
            .to_string();
        let language = Language::from_path(path);
        if meta.len() > MAX_FILE_BYTES {
            let mb = meta.len() as f64 / (1024.0 * 1024.0);
            return Ok(Self::placeholder(
                path,
                name,
                language,
                format!("该文件较大（{mb:.1} MB），超过 2 MB 的文本编辑器上限，无法显示。"),
            ));
        }
        let bytes = std::fs::read(path).map_err(|e| format!("无法读取文件：{e}"))?;
        // UTF-16 文本的 ASCII 字符天然包含 NUL 字节，带 BOM 的文件应交给解码器判断。
        let has_utf16_bom = bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]);
        if !has_utf16_bom && bytes.iter().take(8192).any(|b| *b == 0) {
            return Ok(Self::placeholder(
                path,
                name,
                language,
                "该文件是二进制文件，无法在文本编辑器中显示。".into(),
            ));
        }
        match decode_bytes(&bytes) {
            Some((text, encoding)) => {
                let mut doc = Self::from_text(Some(path.to_path_buf()), name, language, &text);
                doc.encoding = encoding;
                doc.modified = false;
                Ok(doc)
            }
            None => {
                // 无法识别编码时不按 UTF-8 写回，避免用替换字符覆盖原文件。
                let text = String::from_utf8_lossy(&bytes);
                let mut doc = Self::from_text(Some(path.to_path_buf()), name, language, &text);
                doc.read_only = true;
                doc.message = Some(
                    "该文件的文本编码不受支持（非 UTF-8 / UTF-16），已以只读方式打开以避免损坏原文件。"
                        .to_string(),
                );
                Ok(doc)
            }
        }
    }

    fn placeholder(
        path: &Path,
        title: String,
        language: Language,
        message: String,
    ) -> Self {
        let mut doc = Self::empty(title, language);
        doc.path = Some(path.to_path_buf());
        doc.read_only = true;
        doc.message = Some(message);
        doc
    }

    /// 拼接为完整文本（使用文档的行尾序列）。
    pub fn to_text(&self) -> String {
        let separator = self.eol.sequence();
        let mut out = String::new();
        self.editor.with_buffer(|buffer| {
            for (index, line) in buffer.lines.iter().enumerate() {
                if index > 0 {
                    out.push_str(separator);
                }
                out.push_str(line.text());
            }
        });
        out
    }

    /// 按文档编码编码为写入磁盘的字节。
    pub fn to_bytes(&self) -> Vec<u8> {
        encode_text(&self.to_text(), self.encoding)
    }

    /// 行数（至少为 1）。
    pub fn line_count(&self) -> usize {
        self.editor.with_buffer(|buffer| buffer.lines.len().max(1))
    }

    /// 全部行的文本快照（供语法高亮缓存、整体替换等只读场景使用）。
    pub fn lines(&self) -> Vec<String> {
        let mut lines = self.editor.with_buffer(|buffer| {
            buffer
                .lines
                .iter()
                .map(|line| line.text().to_string())
                .collect::<Vec<String>>()
        });
        if lines.is_empty() {
            lines.push(String::new());
        }
        lines
    }

    /// 取某行文本（拷贝为独立 `String`，超出范围返回空串）。
    pub fn line(&self, line: usize) -> String {
        self.editor.with_buffer(|buffer| {
            buffer
                .lines
                .get(line)
                .map(|entry| entry.text().to_string())
                .unwrap_or_default()
        })
    }

    /// 某行的字符数。
    pub fn line_len(&self, line: usize) -> usize {
        self.line(line).chars().count()
    }

    /// 全文最大显示宽度（单位数）。
    pub fn max_line_units(&self) -> f32 {
        self.editor.with_buffer(|buffer| {
            buffer
                .lines
                .iter()
                .map(|l| line_units(l.text(), TAB_SIZE))
                .fold(0.0, f32::max)
        })
    }

    /// 文档末尾位置。
    pub fn end_pos(&self) -> Cursor {
        let line = self.line_count().saturating_sub(1);
        Cursor::new(line, self.line_len(line))
    }

    /// 把任意位置限制在文档范围内。
    pub fn clamp_pos(&self, pos: Cursor) -> Cursor {
        let line = pos.line.min(self.line_count().saturating_sub(1));
        let col = pos.col.min(self.line_len(line));
        Cursor::new(line, col)
    }

    // ------------------------------------------------------------ 内核适配

    /// 文档位置（字符列）→ COSMIC Text 光标（字节索引）。
    fn to_kernel_cursor(&self, pos: Cursor) -> TextCursor {
        let line = pos.line.min(self.line_count().saturating_sub(1));
        let text = self.line(line);
        let col = pos.col.min(text.chars().count());
        TextCursor::new(line, char_to_byte(&text, col))
    }

    /// COSMIC Text 光标（字节索引）→ 文档位置（字符列）。
    fn from_kernel_cursor(&self, pos: TextCursor) -> Cursor {
        let text = self.line(pos.line);
        let byte = pos.index.min(text.len());
        Cursor::new(pos.line, byte_to_char(&text, byte))
    }

    /// 估算一条变更占用的内存（字节），用于撤销栈上限。
    fn change_bytes(change: &Change) -> usize {
        change
            .items
            .iter()
            .map(|item| item.text.len() + 64)
            .sum()
    }

    /// 开启一次撤销事务；期间所有内核编辑合并为一条变更。
    fn begin_change(&mut self) {
        self.editor.start_change();
    }

    /// 结束撤销事务并把变更压入撤销栈（清空重做栈、按上限裁剪）。
    fn commit_change(&mut self) {
        let Some(change) = self.editor.finish_change() else {
            return;
        };
        if change.items.is_empty() {
            return;
        }
        self.undo_bytes = self.undo_bytes.saturating_add(Self::change_bytes(&change));
        self.undo_stack.push(change);
        while self.undo_stack.len() > MAX_UNDO || self.undo_bytes > MAX_UNDO_BYTES {
            if self.undo_stack.is_empty() {
                break;
            }
            let old = self.undo_stack.remove(0);
            self.undo_bytes = self.undo_bytes.saturating_sub(Self::change_bytes(&old));
        }
        self.redo_stack.clear();
    }

    /// 通过内核把 `[start, end)` 替换为 `text`，返回替换后文本末尾的位置。
    ///
    /// 不自行开启 / 提交撤销事务，由调用方组合批量编辑后统一提交。
    fn kernel_replace(&mut self, start: Cursor, end: Cursor, text: &str) -> Cursor {
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        let k_start = self.to_kernel_cursor(start);
        let k_end = self.to_kernel_cursor(end);
        if k_start != k_end {
            self.editor.delete_range(k_start, k_end);
        }
        let new_cursor = if normalized.is_empty() {
            k_start
        } else {
            self.editor.insert_at(k_start, &normalized, None)
        };
        self.editor.set_cursor(new_cursor);
        self.editor.set_selection(TextSelection::None);
        self.from_kernel_cursor(new_cursor)
    }

    /// 规范化后的选区范围；无选区时返回 `None`。
    pub fn selection_range(&self) -> Option<(Cursor, Cursor)> {
        self.selection
            .filter(|s| !s.is_empty())
            .map(|s| s.normalized())
    }

    /// 选区文本（无选区返回 `None`）。
    pub fn selected_text(&self) -> Option<String> {
        let (start, end) = self.selection_range()?;
        if start.line == end.line {
            let line = self.line(start.line);
            let a = char_to_byte(&line, start.col);
            let b = char_to_byte(&line, end.col);
            return Some(line[a..b].to_string());
        }
        let mut out = String::new();
        let first = self.line(start.line);
        out.push_str(&first[char_to_byte(&first, start.col)..]);
        for line in start.line + 1..end.line {
            out.push('\n');
            out.push_str(&self.line(line));
        }
        out.push('\n');
        let last = self.line(end.line);
        out.push_str(&last[..char_to_byte(&last, end.col)]);
        Some(out)
    }

    // ------------------------------------------------------------ 撤销 / 重做

    /// 是否可撤销。
    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    /// 是否可重做。
    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    /// 撤销一步。
    pub fn undo(&mut self) -> bool {
        if self.read_only {
            return false;
        }
        let Some(change) = self.undo_stack.pop() else {
            return false;
        };
        self.undo_bytes = self
            .undo_bytes
            .saturating_sub(Self::change_bytes(&change));
        let mut reversed = change.clone();
        reversed.reverse();
        if !self.editor.apply_change(&reversed) {
            self.undo_bytes = self.undo_bytes.saturating_add(Self::change_bytes(&change));
            self.undo_stack.push(change);
            return false;
        }
        self.redo_stack.push(change);
        let cursor = self.editor.cursor();
        self.cursor = self.clamp_pos(self.from_kernel_cursor(cursor));
        self.selection = None;
        self.modified = true;
        true
    }

    /// 重做一步。
    pub fn redo(&mut self) -> bool {
        if self.read_only {
            return false;
        }
        let Some(change) = self.redo_stack.pop() else {
            return false;
        };
        if !self.editor.apply_change(&change) {
            self.redo_stack.push(change);
            return false;
        }
        self.undo_bytes = self
            .undo_bytes
            .saturating_add(Self::change_bytes(&change));
        self.undo_stack.push(change);
        let cursor = self.editor.cursor();
        self.cursor = self.clamp_pos(self.from_kernel_cursor(cursor));
        self.selection = None;
        self.modified = true;
        true
    }

    // ------------------------------------------------------------ 编辑

    /// 删除当前选区（不记录撤销，内部使用）；返回是否删除了内容。
    fn delete_selection_inner(&mut self) -> bool {
        let Some((start, end)) = self.selection_range() else {
            return false;
        };
        self.kernel_replace(start, end, "");
        self.cursor = start;
        self.selection = None;
        true
    }

    /// 插入文本（可包含换行），替换当前选区。
    pub fn insert_text(&mut self, text: &str) {
        if self.read_only || text.is_empty() {
            return;
        }
        self.begin_change();
        self.insert_text_inner(text);
        self.commit_change();
    }

    /// 在已开启撤销事务的前提下插入文本并替换当前选区。
    fn insert_text_inner(&mut self, text: &str) {
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        let (start, end) = match self.selection_range() {
            Some((start, end)) => (start, end),
            None => (self.cursor, self.cursor),
        };
        let new_cursor = self.kernel_replace(start, end, &normalized);
        self.cursor = new_cursor;
        self.selection = None;
        self.modified = true;
    }

    /// 用 `text` 替换指定范围（单次撤销变更），`text` 可以为空（等价于删除）。
    /// 返回是否修改了文档。
    pub fn replace_range(&mut self, start: Cursor, end: Cursor, text: &str) -> bool {
        if self.read_only {
            return false;
        }
        let start = self.clamp_pos(start);
        let end = self.clamp_pos(end);
        if start > end || (start == end && text.is_empty()) {
            return false;
        }
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        self.begin_change();
        let new_cursor = self.kernel_replace(start, end, &normalized);
        self.commit_change();
        self.cursor = self.clamp_pos(new_cursor);
        self.selection = None;
        self.modified = true;
        true
    }

    /// 整体替换文本行（单次撤销变更），用于“全部替换”等批量编辑。
    /// 返回是否修改了文档。
    pub fn replace_lines(
        &mut self,
        new_lines: Vec<String>,
        cursor: Cursor,
        selection: Option<Selection>,
    ) -> bool {
        if self.read_only || new_lines.is_empty() || self.lines() == new_lines {
            return false;
        }
        let text = new_lines.join("\n");
        let start = Cursor::new(0, 0);
        let end = self.end_pos();
        self.begin_change();
        self.kernel_replace(start, end, &text);
        self.commit_change();
        self.cursor = self.clamp_pos(cursor);
        self.selection = selection;
        self.modified = true;
        true
    }

    /// 回车换行，带基础自动缩进（`{`、`[`、`(` 后多缩进一级，支持闭合括号对齐）。
    pub fn insert_newline(&mut self) {
        if self.read_only {
            return;
        }
        let line_text = self.line(self.cursor.line);
        let chars: Vec<char> = line_text.chars().collect();
        let col = self.cursor.col.min(chars.len());
        let before: String = chars[..col].iter().collect();
        let after_first = chars.get(col).copied();
        let leading: String = chars
            .iter()
            .take_while(|c| **c == ' ' || **c == '\t')
            .collect();
        let trimmed = before.trim_end();
        let last_char = trimmed.chars().last();
        let extra = match last_char {
            Some('{') | Some('[') | Some('(') => !matches!(self.language, Language::Markdown),
            Some(':') => matches!(self.language, Language::Json | Language::Python),
            _ => false,
        };
        let closing = after_first
            .map(|c| matches!(c, '}' | ']' | ')'))
            .unwrap_or(false);
        if extra && closing {
            let indent = format!("{leading}    ");
            let text = format!("\n{indent}\n{leading}");
            self.insert_text(&text);
            // 光标移到闭合括号上一行的缩进末尾
            let line = self.cursor.line.saturating_sub(1);
            self.cursor = Cursor::new(line, indent.chars().count());
            self.selection = None;
        } else if extra {
            let text = format!("\n{leading}    ");
            self.insert_text(&text);
        } else {
            let text = format!("\n{leading}");
            self.insert_text(&text);
        }
    }

    /// Tab 键：多行选区时缩进所选行，否则插入空格到下一个制表位。
    pub fn insert_tab(&mut self) {
        if self.read_only {
            return;
        }
        if let Some((start, end)) = self.selection_range() {
            if start.line != end.line {
                self.begin_change();
                for line in start.line..=end.line {
                    self.kernel_replace(Cursor::new(line, 0), Cursor::new(line, 0), "    ");
                }
                self.commit_change();
                self.cursor = Cursor::new(end.line, end.col + 4);
                self.selection = Some(Selection::new(
                    Cursor::new(start.line, start.col + 4),
                    self.cursor,
                ));
                self.modified = true;
                return;
            }
        }
        let line_text = self.line(self.cursor.line);
        let prefix = prefix_units(&line_text, TAB_SIZE);
        let col = self.cursor.col.min(prefix.len() - 1);
        let units = prefix[col];
        let spaces = (TAB_SIZE as f32 - (units % TAB_SIZE as f32)) as usize;
        let spaces = if spaces == 0 { TAB_SIZE } else { spaces };
        self.insert_text(&" ".repeat(spaces));
    }

    /// Shift+Tab：对当前行或所选多行减少一级缩进（最多 4 个空格或一个制表符）。
    pub fn outdent(&mut self) {
        if self.read_only {
            return;
        }
        let (first, last) = match self.selection_range() {
            Some((start, end)) if start.line != end.line => (start.line, end.line),
            _ => (self.cursor.line, self.cursor.line),
        };
        let last = last.min(self.line_count().saturating_sub(1));
        self.begin_change();
        let mut removed_at_cursor = 0usize;
        for line in first..=last {
            let text = self.line(line);
            let chars: Vec<char> = text.chars().collect();
            let mut remove = 0usize;
            if chars.first() == Some(&'\t') {
                remove = 1;
            } else {
                while remove < TAB_SIZE && chars.get(remove) == Some(&' ') {
                    remove += 1;
                }
            }
            if remove > 0 {
                self.kernel_replace(Cursor::new(line, 0), Cursor::new(line, remove), "");
            }
            if line == self.cursor.line {
                removed_at_cursor = remove;
            }
        }
        self.commit_change();
        self.cursor.col = self.cursor.col.saturating_sub(removed_at_cursor);
        self.selection = None;
        self.modified = true;
    }

    /// 退格。返回是否修改了文档。
    pub fn backspace(&mut self) -> bool {
        if self.read_only {
            return false;
        }
        if self.selection_range().is_some() {
            self.begin_change();
            self.delete_selection_inner();
            self.commit_change();
            self.modified = true;
            return true;
        }
        let (line, col) = (self.cursor.line, self.cursor.col);
        if col > 0 {
            self.begin_change();
            self.kernel_replace(
                Cursor::new(line, col - 1),
                Cursor::new(line, col),
                "",
            );
            self.commit_change();
            self.cursor.col = col - 1;
            self.modified = true;
            true
        } else if line > 0 {
            let prev_len = self.line_len(line - 1);
            self.begin_change();
            self.kernel_replace(
                Cursor::new(line - 1, prev_len),
                Cursor::new(line, 0),
                "",
            );
            self.commit_change();
            self.cursor = Cursor::new(line - 1, prev_len);
            self.modified = true;
            true
        } else {
            false
        }
    }

    /// Delete 键（向后删除）。返回是否修改了文档。
    pub fn delete(&mut self) -> bool {
        if self.read_only {
            return false;
        }
        if self.selection_range().is_some() {
            self.begin_change();
            self.delete_selection_inner();
            self.commit_change();
            self.modified = true;
            return true;
        }
        let (line, col) = (self.cursor.line, self.cursor.col);
        let len = self.line_len(line);
        if col < len {
            self.begin_change();
            self.kernel_replace(self.cursor, Cursor::new(line, col + 1), "");
            self.commit_change();
            self.modified = true;
            true
        } else if line + 1 < self.line_count() {
            self.begin_change();
            self.kernel_replace(Cursor::new(line, len), Cursor::new(line + 1, 0), "");
            self.commit_change();
            self.modified = true;
            true
        } else {
            false
        }
    }

    /// 删除当前行（或所选多行）。
    pub fn delete_line(&mut self) {
        if self.read_only {
            return;
        }
        let (first, last) = match self.selection_range() {
            Some((start, end)) if start.line != end.line => (start.line, end.line),
            _ => (self.cursor.line, self.cursor.line),
        };
        let total = self.line_count();
        let first = first.min(total.saturating_sub(1));
        let last = last.min(total.saturating_sub(1));
        let count = last - first + 1;
        self.begin_change();
        if count >= total {
            let end = self.end_pos();
            self.kernel_replace(Cursor::new(0, 0), end, "");
            self.cursor = Cursor::default();
        } else if last + 1 < total {
            self.kernel_replace(
                Cursor::new(first, 0),
                Cursor::new(last + 1, 0),
                "",
            );
            self.cursor = Cursor::new(first, self.cursor.col);
        } else {
            let prev_len = self.line_len(first - 1);
            let end = self.end_pos();
            self.kernel_replace(Cursor::new(first - 1, prev_len), end, "");
            self.cursor = Cursor::new(first - 1, self.cursor.col);
        }
        self.commit_change();
        if count >= total {
            self.cursor = Cursor::default();
        } else {
            self.cursor = self.clamp_pos(self.cursor);
        }
        self.selection = None;
        self.modified = true;
    }

    /// 行操作涉及的行范围（选区或光标所在行；选区结束于下一行行首时不包含该行）。
    fn target_line_range(&self) -> (usize, usize) {
        match self.selection_range() {
            Some((start, end)) => {
                let mut last = end.line;
                if end.col == 0 && end.line > start.line {
                    last -= 1;
                }
                let last = last.min(self.line_count().saturating_sub(1));
                (start.line.min(last), last)
            }
            None => (self.cursor.line, self.cursor.line),
        }
    }

    /// 切换行注释（支持 `//`、`#` 行注释与 `<!-- -->`、`/* */` 块注释）。
    /// 返回是否修改了文档。
    pub fn toggle_line_comment(&mut self) -> bool {
        if self.read_only {
            return false;
        }
        let Some((start_token, end_token)) = self.language.comment_tokens() else {
            return false;
        };
        let (first, last) = self.target_line_range();
        let total = self.line_count();
        if first > last || last >= total {
            return false;
        }
        let snapshot = self.lines();
        let non_empty: Vec<usize> = (first..=last)
            .filter(|&i| !snapshot[i].trim().is_empty())
            .collect();
        // 计算需要改写的行（行号, 新文本）。
        let mut updates: Vec<(usize, String)> = Vec::new();
        match end_token {
            None => {
                let all_commented = !non_empty.is_empty()
                    && non_empty.iter().all(|&i| {
                        let ws = leading_ws_bytes(&snapshot[i]);
                        snapshot[i][ws..].starts_with(start_token)
                    });
                for i in first..=last {
                    if snapshot[i].trim().is_empty() {
                        continue;
                    }
                    let ws = leading_ws_bytes(&snapshot[i]);
                    let new_line = if all_commented {
                        let rest = &snapshot[i][ws..];
                        let after = &rest[start_token.len()..];
                        let skip = usize::from(after.starts_with(' '));
                        format!("{}{}", &snapshot[i][..ws], &after[skip..])
                    } else {
                        format!(
                            "{}{} {}",
                            &snapshot[i][..ws],
                            start_token,
                            &snapshot[i][ws..]
                        )
                    };
                    updates.push((i, new_line));
                }
            }
            Some(end_token) => {
                if non_empty.is_empty() {
                    return false;
                }
                let first_line = non_empty[0];
                // `non_empty` 刚校验过非空：缺失时回退到首行，不恐慌。
                let last_line = *non_empty.last().unwrap_or(&first_line);
                let fws = leading_ws_bytes(&snapshot[first_line]);
                let lend = snapshot[last_line].trim_end().len();
                let all_wrapped = snapshot[first_line][fws..].starts_with(start_token)
                    && snapshot[last_line][..lend].ends_with(end_token);
                if all_wrapped {
                    let line = &snapshot[first_line];
                    let ws = leading_ws_bytes(line);
                    let after = &line[ws + start_token.len()..];
                    let skip = usize::from(after.starts_with(' '));
                    let first_new = format!("{}{}", &line[..ws], &after[skip..]);
                    if first_line == last_line {
                        // 同一行同时去掉首尾标记，基于去掉首标记后的文本继续处理。
                        let line = &first_new;
                        let end_byte = line.trim_end().len();
                        let before = &line[..end_byte];
                        let body = before.strip_suffix(end_token).unwrap_or(before);
                        let body = body.strip_suffix(' ').unwrap_or(body);
                        updates.push((first_line, format!("{}{}", body, &line[end_byte..])));
                    } else {
                        updates.push((first_line, first_new));
                        let line = &snapshot[last_line];
                        let end_byte = line.trim_end().len();
                        let before = &line[..end_byte];
                        let body = before.strip_suffix(end_token).unwrap_or(before);
                        let body = body.strip_suffix(' ').unwrap_or(body);
                        updates.push((last_line, format!("{}{}", body, &line[end_byte..])));
                    }
                } else {
                    let line = &snapshot[first_line];
                    let ws = leading_ws_bytes(line);
                    if first_line == last_line {
                        let with_start = format!("{}{} {}", &line[..ws], start_token, &line[ws..]);
                        let end_byte = with_start.trim_end().len();
                        updates.push((
                            first_line,
                            format!(
                                "{} {}{}",
                                &with_start[..end_byte],
                                end_token,
                                &with_start[end_byte..]
                            ),
                        ));
                    } else {
                        updates.push((
                            first_line,
                            format!("{}{} {}", &line[..ws], start_token, &line[ws..]),
                        ));
                        let line = &snapshot[last_line];
                        let end_byte = line.trim_end().len();
                        updates.push((
                            last_line,
                            format!("{} {}{}", &line[..end_byte], end_token, &line[end_byte..]),
                        ));
                    }
                }
            }
        }
        self.begin_change();
        for (line, new_text) in updates {
            let old_len = snapshot[line].chars().count();
            self.kernel_replace(Cursor::new(line, 0), Cursor::new(line, old_len), &new_text);
        }
        self.commit_change();
        self.cursor = self.clamp_pos(self.cursor);
        if let Some(sel) = self.selection {
            let anchor = self.clamp_pos(sel.anchor);
            let head = self.clamp_pos(sel.head);
            self.selection = if anchor == head {
                None
            } else {
                Some(Selection::new(anchor, head))
            };
        }
        self.modified = true;
        true
    }

    /// 向下复制当前行或所选多行，光标跟随到复制出的内容。
    /// 返回是否修改了文档。
    pub fn duplicate_lines(&mut self) -> bool {
        if self.read_only {
            return false;
        }
        let (first, last) = self.target_line_range();
        let total = self.line_count();
        if first > last || last >= total {
            return false;
        }
        let snapshot = self.lines();
        let block = snapshot[first..=last].join("\n");
        let count = last - first + 1;
        self.begin_change();
        if last + 1 < total {
            let pos = Cursor::new(last + 1, 0);
            self.kernel_replace(pos, pos, &format!("{block}\n"));
        } else {
            let pos = self.end_pos();
            self.kernel_replace(pos, pos, &format!("\n{block}"));
        }
        self.commit_change();
        if let Some(sel) = self.selection {
            let anchor = Cursor::new(sel.anchor.line + count, sel.anchor.col);
            let head = Cursor::new(sel.head.line + count, sel.head.col);
            self.selection = Some(Selection::new(anchor, head));
        }
        self.cursor = Cursor::new(self.cursor.line + count, self.cursor.col);
        self.cursor = self.clamp_pos(self.cursor);
        self.modified = true;
        true
    }

    /// 上移（`dir < 0`）或下移（`dir > 0`）当前行或所选多行。
    /// 返回是否修改了文档。
    pub fn move_lines(&mut self, dir: i32) -> bool {
        if self.read_only || dir == 0 {
            return false;
        }
        let (first, last) = self.target_line_range();
        let total = self.line_count();
        if first > last || last >= total {
            return false;
        }
        if dir < 0 {
            if first == 0 {
                return false;
            }
            let snapshot = self.lines();
            let block = snapshot[first..=last].join("\n");
            let prev = snapshot[first - 1].clone();
            let start = Cursor::new(first - 1, 0);
            let end = if last + 1 < total {
                Cursor::new(last + 1, 0)
            } else {
                self.end_pos()
            };
            let replacement = if last + 1 < total {
                format!("{block}\n{prev}\n")
            } else {
                format!("{block}\n{prev}")
            };
            self.begin_change();
            self.kernel_replace(start, end, &replacement);
            self.commit_change();
            self.shift_lines(first, last, -1);
        } else {
            if last + 1 >= total {
                return false;
            }
            let snapshot = self.lines();
            let block = snapshot[first..=last].join("\n");
            let next = snapshot[last + 1].clone();
            let start = Cursor::new(first, 0);
            let end = if last + 2 < total {
                Cursor::new(last + 2, 0)
            } else {
                self.end_pos()
            };
            let replacement = if last + 2 < total {
                format!("{next}\n{block}\n")
            } else {
                format!("{next}\n{block}")
            };
            self.begin_change();
            self.kernel_replace(start, end, &replacement);
            self.commit_change();
            self.shift_lines(first, last, 1);
        }
        self.cursor = self.clamp_pos(self.cursor);
        if let Some(sel) = self.selection {
            let anchor = self.clamp_pos(sel.anchor);
            let head = self.clamp_pos(sel.head);
            self.selection = if anchor == head {
                None
            } else {
                Some(Selection::new(anchor, head))
            };
        }
        self.modified = true;
        true
    }

    fn shift_lines(&mut self, first: usize, last: usize, dir: i32) {
        let shift = |line: usize| -> usize {
            if dir < 0 {
                if line >= first && line <= last {
                    line - 1
                } else if line == first - 1 {
                    last
                } else {
                    line
                }
            } else if line >= first && line <= last {
                line + 1
            } else if line == last + 1 {
                first
            } else {
                line
            }
        };
        self.cursor.line = shift(self.cursor.line);
        if let Some(sel) = self.selection.as_mut() {
            sel.anchor.line = shift(sel.anchor.line);
            sel.head.line = shift(sel.head.line);
        }
    }

    /// 剪切选区并返回被剪切的文本。
    pub fn cut(&mut self) -> Option<String> {
        let text = self.selected_text()?;
        if self.read_only {
            return None;
        }
        self.begin_change();
        self.delete_selection_inner();
        self.commit_change();
        self.modified = true;
        Some(text)
    }

    /// 保存到当前路径。未指定路径时返回错误（由上层触发“另存为”）。
    pub fn save(&mut self) -> Result<(), String> {
        let Some(path) = self.path.clone() else {
            return Err("尚未指定保存路径".into());
        };
        if self.read_only {
            return Err("只读文档无法保存".into());
        }
        write_atomic(&path, &self.to_bytes())?;
        self.modified = false;
        Ok(())
    }

    // ------------------------------------------------------------ 光标与选区

    /// 把光标移到指定位置；`extend` 为真时扩展选区。
    pub fn set_cursor(&mut self, pos: Cursor, extend: bool) {
        let pos = self.clamp_pos(pos);
        if extend {
            let anchor = self.selection.map(|s| s.anchor).unwrap_or(self.cursor);
            self.cursor = pos;
            self.selection = if anchor == pos {
                None
            } else {
                Some(Selection::new(anchor, pos))
            };
        } else {
            self.cursor = pos;
            self.selection = None;
        }
    }

    /// 拖拽选择：固定锚点，移动活动端。
    pub fn drag_select(&mut self, anchor: Cursor, head: Cursor) {
        let anchor = self.clamp_pos(anchor);
        let head = self.clamp_pos(head);
        self.cursor = head;
        self.selection = if anchor == head {
            None
        } else {
            Some(Selection::new(anchor, head))
        };
    }

    /// 全选。
    pub fn select_all(&mut self) {
        let start = Cursor::new(0, 0);
        let end = self.end_pos();
        if start == end {
            self.selection = None;
            self.cursor = start;
        } else {
            self.cursor = end;
            self.selection = Some(Selection::new(start, end));
        }
    }

    /// 双击选中单词。
    pub fn select_word_at(&mut self, pos: Cursor) {
        let pos = self.clamp_pos(pos);
        let line = self.line(pos.line);
        let chars: Vec<char> = line.chars().collect();
        if chars.is_empty() {
            self.cursor = pos;
            self.selection = None;
            return;
        }
        // 点击位置在字符右侧时视为该字符
        let idx = if pos.col >= chars.len() {
            chars.len() - 1
        } else {
            pos.col
        };
        if !is_word_char(chars[idx]) {
            let start = Cursor::new(pos.line, idx);
            let end = Cursor::new(pos.line, idx + 1);
            self.selection = Some(Selection::new(start, end));
            self.cursor = end;
            return;
        }
        let mut start = idx;
        while start > 0 && is_word_char(chars[start - 1]) {
            start -= 1;
        }
        let mut end = idx + 1;
        while end < chars.len() && is_word_char(chars[end]) {
            end += 1;
        }
        self.selection = Some(Selection::new(
            Cursor::new(pos.line, start),
            Cursor::new(pos.line, end),
        ));
        self.cursor = Cursor::new(pos.line, end);
    }

    /// 三击选中整行。
    pub fn select_line_at(&mut self, line: usize) {
        let line = line.min(self.line_count().saturating_sub(1));
        let len = self.line_len(line);
        self.selection = Some(Selection::new(Cursor::new(line, 0), Cursor::new(line, len)));
        self.cursor = Cursor::new(line, len);
    }

    fn word_left_col(line: &str, col: usize) -> usize {
        let chars: Vec<char> = line.chars().collect();
        let mut i = col.min(chars.len());
        while i > 0 && chars[i - 1].is_whitespace() {
            i -= 1;
        }
        while i > 0 && is_word_char(chars[i - 1]) {
            i -= 1;
        }
        i
    }

    fn word_right_col(line: &str, col: usize) -> usize {
        let chars: Vec<char> = line.chars().collect();
        let len = chars.len();
        let mut i = col.min(len);
        while i < len && chars[i].is_whitespace() {
            i += 1;
        }
        if i < len && is_word_char(chars[i]) {
            while i < len && is_word_char(chars[i]) {
                i += 1;
            }
        } else if i < len {
            i += 1;
        }
        i
    }

    /// 左移光标。
    pub fn move_left(&mut self, extend: bool, by_word: bool) {
        if !extend {
            if let Some((start, _)) = self.selection_range() {
                self.cursor = start;
                self.selection = None;
                return;
            }
        }
        let (line, col) = (self.cursor.line, self.cursor.col);
        let pos = if by_word && col > 0 {
            let col = Self::word_left_col(&self.line(line), col);
            Cursor::new(line, col)
        } else if col > 0 {
            Cursor::new(line, col - 1)
        } else if line > 0 {
            Cursor::new(line - 1, self.line_len(line - 1))
        } else {
            Cursor::new(0, 0)
        };
        self.set_cursor(pos, extend);
    }

    /// 右移光标。
    pub fn move_right(&mut self, extend: bool, by_word: bool) {
        if !extend {
            if let Some((_, end)) = self.selection_range() {
                self.cursor = end;
                self.selection = None;
                return;
            }
        }
        let (line, col) = (self.cursor.line, self.cursor.col);
        let len = self.line_len(line);
        let pos = if by_word && col < len {
            let col = Self::word_right_col(&self.line(line), col);
            Cursor::new(line, col)
        } else if col < len {
            Cursor::new(line, col + 1)
        } else if line + 1 < self.line_count() {
            Cursor::new(line + 1, 0)
        } else {
            Cursor::new(line, len)
        };
        self.set_cursor(pos, extend);
    }

    /// 上移一行。
    pub fn move_up(&mut self, extend: bool) {
        let line = self.cursor.line.saturating_sub(1);
        let col = self.cursor.col.min(self.line_len(line));
        self.set_cursor(Cursor::new(line, col), extend);
    }

    /// 下移一行。
    pub fn move_down(&mut self, extend: bool) {
        let line = (self.cursor.line + 1).min(self.line_count().saturating_sub(1));
        let col = self.cursor.col.min(self.line_len(line));
        self.set_cursor(Cursor::new(line, col), extend);
    }

    /// Home：智能跳到行首第一个非空白字符，已在则跳到第 0 列；`ctrl` 跳到文档开头。
    pub fn move_home(&mut self, extend: bool, ctrl: bool) {
        let pos = if ctrl {
            Cursor::new(0, 0)
        } else {
            let line = self.cursor.line;
            let text = self.line(line);
            let first_non_ws = text
                .chars()
                .take_while(|c| *c == ' ' || *c == '\t')
                .count();
            let col = if self.cursor.col == first_non_ws && first_non_ws != 0 {
                0
            } else {
                first_non_ws
            };
            Cursor::new(line, col)
        };
        self.set_cursor(pos, extend);
    }

    /// End：跳到行尾；`ctrl` 跳到文档末尾。
    pub fn move_end(&mut self, extend: bool, ctrl: bool) {
        let pos = if ctrl {
            self.end_pos()
        } else {
            Cursor::new(self.cursor.line, self.line_len(self.cursor.line))
        };
        self.set_cursor(pos, extend);
    }

    /// 翻页。`dir` 为 -1 向上、1 向下。
    pub fn move_page(&mut self, extend: bool, dir: i32, rows: usize) {
        let rows = rows.max(1);
        let last = self.line_count().saturating_sub(1);
        let line = if dir < 0 {
            self.cursor.line.saturating_sub(rows)
        } else {
            (self.cursor.line + rows).min(last)
        };
        let col = self.cursor.col.min(self.line_len(line));
        self.set_cursor(Cursor::new(line, col), extend);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(text: &str) -> Document {
        Document::from_text(None, "test.rs", Language::Rust, text)
    }

    #[test]
    fn 换行与_eol_规范化() {
        let d = doc("a\r\nb\r\n");
        assert_eq!(d.eol, Eol::CrLf);
        assert_eq!(d.lines(), vec!["a", "b", ""]);
        assert_eq!(d.to_text(), "a\r\nb\r\n");
        let d = doc("a\nb");
        assert_eq!(d.eol, Eol::Lf);
        assert_eq!(d.to_text(), "a\nb");
    }

    #[test]
    fn 插入文本与撤销重做() {
        let mut d = doc("hello");
        d.set_cursor(Cursor::new(0, 5), false);
        d.insert_text(" world");
        assert_eq!(d.line(0), "hello world");
        assert!(d.modified);
        assert!(d.undo());
        assert_eq!(d.line(0), "hello");
        assert!(d.redo());
        assert_eq!(d.line(0), "hello world");
    }

    #[test]
    fn 多行插入与删除选区() {
        let mut d = doc("abcd\nefgh");
        d.set_cursor(Cursor::new(0, 2), false);
        d.insert_text("X\nY");
        assert_eq!(d.lines(), vec!["abX", "Ycd", "efgh"]);
        assert_eq!(d.cursor, Cursor::new(1, 1));
        // 选中 "bX\nYc" 并删除
        d.selection = Some(Selection::new(Cursor::new(0, 1), Cursor::new(1, 2)));
        assert_eq!(d.selected_text().unwrap(), "bX\nYc");
        assert!(d.backspace());
        assert_eq!(d.lines(), vec!["ad", "efgh"]);
        assert_eq!(d.cursor, Cursor::new(0, 1));
    }

    #[test]
    fn 自动缩进与闭合括号() {
        let mut d = doc("fn main() {");
        d.set_cursor(Cursor::new(0, 11), false);
        d.insert_newline();
        assert_eq!(d.lines(), vec!["fn main() {", "    "]);
        assert_eq!(d.cursor, Cursor::new(1, 4));

        let mut d = doc("fn main() {}");
        d.set_cursor(Cursor::new(0, 11), false);
        d.insert_newline();
        assert_eq!(d.lines(), vec!["fn main() {", "    ", "}"]);
        assert_eq!(d.cursor, Cursor::new(1, 4));
    }

    #[test]
    fn 制表符与反缩进() {
        let mut d = doc("ab");
        d.set_cursor(Cursor::new(0, 2), false);
        d.insert_tab();
        assert_eq!(d.line(0), "ab  ");
        assert_eq!(d.cursor, Cursor::new(0, 4));

        let mut d = doc("    ab");
        d.set_cursor(Cursor::new(0, 6), false);
        d.outdent();
        assert_eq!(d.line(0), "ab");
        assert_eq!(d.cursor, Cursor::new(0, 2));
    }

    #[test]
    fn 光标移动与选词() {
        let mut d = doc("foo bar_baz");
        d.set_cursor(Cursor::new(0, 0), false);
        d.move_right(false, true);
        assert_eq!(d.cursor, Cursor::new(0, 3));
        d.move_right(false, true);
        assert_eq!(d.cursor, Cursor::new(0, 11));
        d.move_left(false, true);
        assert_eq!(d.cursor, Cursor::new(0, 4));
        d.select_word_at(Cursor::new(0, 5));
        assert_eq!(d.selected_text().unwrap(), "bar_baz");
        d.select_all();
        assert_eq!(d.selected_text().unwrap(), "foo bar_baz");
        d.move_home(false, false);
        assert_eq!(d.cursor, Cursor::new(0, 0));
    }

    #[test]
    fn 宽字符显示宽度与列换算() {
        let line = "a中b\tc";
        let p = prefix_units(line, 4);
        // a=1, 中=2 → 3, b=1 → 4, tab → 8, c → 9
        assert_eq!(p, vec![0.0, 1.0, 3.0, 4.0, 8.0, 9.0]);
        assert_eq!(col_at_units(&p, 0.2), 0);
        assert_eq!(col_at_units(&p, 1.9), 1);
        assert_eq!(col_at_units(&p, 5.9), 3);
        assert_eq!(col_at_units(&p, 8.4), 4);
    }

    #[test]
    fn 删除行与剪切() {
        let mut d = doc("one\ntwo\nthree");
        d.set_cursor(Cursor::new(1, 1), false);
        d.delete_line();
        assert_eq!(d.lines(), vec!["one", "three"]);
        assert_eq!(d.cursor, Cursor::new(1, 1));
        d.select_all();
        let cut = d.cut().unwrap();
        assert_eq!(cut, "one\nthree");
        assert_eq!(d.lines(), vec![""]);
        assert_eq!(d.cursor, Cursor::new(0, 0));
    }

    #[test]
    fn 范围替换与整体替换行() {
        let mut d = doc("hello world\nsecond line\n");
        // 空替换文本等价于删除
        assert!(d.replace_range(Cursor::new(0, 5), Cursor::new(0, 11), ""));
        assert_eq!(d.line(0), "hello");
        assert!(d.undo());
        assert_eq!(d.line(0), "hello world");
        // 普通替换
        assert!(d.replace_range(Cursor::new(0, 6), Cursor::new(0, 11), "WenCode"));
        assert_eq!(d.line(0), "hello WenCode");
        assert_eq!(d.cursor, Cursor::new(0, 13));
        assert!(d.modified);
        // 空范围 + 空文本不产生修改
        assert!(!d.replace_range(Cursor::new(0, 2), Cursor::new(0, 2), ""));
        // 整体替换行只记一次撤销
        let new_lines = vec!["a".to_string(), "b".to_string()];
        assert!(d.replace_lines(new_lines.clone(), Cursor::new(0, 1), None));
        assert_eq!(d.lines(), new_lines);
        assert!(d.undo());
        assert_eq!(d.line(0), "hello WenCode");
    }

    #[test]
    fn 行注释与块注释切换() {
        let mut d = doc("fn main() {\n    let x = 1;\n}");
        d.select_all();
        assert!(d.toggle_line_comment());
        assert_eq!(d.line(0), "// fn main() {");
        assert_eq!(d.line(1), "    // let x = 1;");
        assert_eq!(d.line(2), "// }");
        assert!(d.toggle_line_comment());
        assert_eq!(d.line(0), "fn main() {");
        assert_eq!(d.line(1), "    let x = 1;");
        assert!(d.undo());
        assert_eq!(d.line(0), "// fn main() {");

        let mut d = Document::from_text(None, "a.html", Language::Html, "<div>hi</div>");
        d.set_cursor(Cursor::new(0, 3), false);
        assert!(d.toggle_line_comment());
        assert_eq!(d.line(0), "<!-- <div>hi</div> -->");
        assert!(d.toggle_line_comment());
        assert_eq!(d.line(0), "<div>hi</div>");
    }

    #[test]
    fn 复制与移动行() {
        let mut d = doc("a\nb\nc");
        d.set_cursor(Cursor::new(0, 0), false);
        assert!(d.duplicate_lines());
        assert_eq!(d.lines(), vec!["a", "a", "b", "c"]);
        assert_eq!(d.cursor, Cursor::new(1, 0));
        assert!(d.move_lines(1));
        assert_eq!(d.lines(), vec!["a", "b", "a", "c"]);
        assert_eq!(d.cursor, Cursor::new(2, 0));
        assert!(d.move_lines(-1));
        assert_eq!(d.lines(), vec!["a", "a", "b", "c"]);
        assert_eq!(d.cursor, Cursor::new(1, 0));
        d.set_cursor(Cursor::new(0, 0), false);
        assert!(!d.move_lines(-1));
    }

    #[test]
    fn 编码探测与按原编码原子写回() {
        let dir = tempfile::tempdir().unwrap();
        let utf16_le = dir.path().join("le.txt");
        let bytes = encode_text("你好\r\nabc", TextEncoding::Utf16Le);
        std::fs::write(&utf16_le, &bytes).unwrap();
        let mut d = Document::load(&utf16_le).unwrap();
        assert_eq!(d.encoding, TextEncoding::Utf16Le);
        assert_eq!(d.eol, Eol::CrLf);
        assert_eq!(d.to_text(), "你好\r\nabc");
        d.save().unwrap();
        let saved = std::fs::read(&utf16_le).unwrap();
        assert_eq!(&saved[..2], &[0xFF, 0xFE]);
        let reloaded = Document::load(&utf16_le).unwrap();
        assert!(!reloaded.read_only);
        assert_eq!(reloaded.to_text(), "你好\r\nabc");
        // 保存不应残留临时文件
        let leftovers: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|name| name.contains("wencode-tmp"))
            .collect();
        assert!(leftovers.is_empty());

        // 非法 UTF-8 文件以只读方式打开，拒绝保存以免损坏原文件
        let bad = dir.path().join("bad.txt");
        std::fs::write(&bad, [0xFF, 0x41, 0x42]).unwrap();
        let mut bad_doc = Document::load(&bad).unwrap();
        assert!(bad_doc.read_only);
        assert!(bad_doc.message.is_some());
        assert!(bad_doc.save().is_err());
    }
}
