//! 语法高亮：基于 `syntect`（Sublime Text 语法定义 + 自带的 VS Code Dark+ 配色主题）。
//!
//! 按行缓存高亮结果与行末解析状态：
//!
//! * 编辑某一行时只重算该行及其后若干行，直到行末状态与旧状态重新一致；
//! * 行数变化（回车 / 删除行 / 粘贴多行）时整体重建；
//! * 纯文本与未识别语言不做高亮，渲染层使用默认前景色。

use std::io::Cursor;
use std::sync::OnceLock;

use syntect::highlighting::{
    FontStyle, HighlightIterator, HighlightState, Highlighter, Style, Theme, ThemeSet,
};
use syntect::parsing::{ParseState, ScopeStack, SyntaxReference, SyntaxSet};

use crate::document::Language;

/// 一个高亮片段（字符列范围）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token {
    /// 起始字符列（0 起始，按 `char` 计）。
    pub start: usize,
    /// 字符数。
    pub len: usize,
    /// 前景色 `0xAARRGGBB`。
    pub color: u32,
    /// 是否加粗。
    pub bold: bool,
    /// 是否斜体。
    pub italic: bool,
}

#[derive(Clone, PartialEq, Eq)]
struct LineState {
    parse: ParseState,
    highlight: HighlightState,
}

struct LineHighlight {
    tokens: Vec<Token>,
    end: Option<LineState>,
}

struct Engine {
    syntax_set: SyntaxSet,
    theme: Theme,
}

fn engine() -> &'static Engine {
    static ENGINE: OnceLock<Engine> = OnceLock::new();
    ENGINE.get_or_init(|| {
        let syntax_set = SyntaxSet::load_defaults_newlines();
        let theme = load_theme();
        Engine { syntax_set, theme }
    })
}

fn load_theme() -> Theme {
    let mut cursor = Cursor::new(DARK_PLUS_THEME.as_bytes());
    match ThemeSet::load_from_reader(&mut cursor) {
        Ok(theme) => theme,
        Err(err) => {
            eprintln!("[wencode] 无法解析内置主题，回退到默认主题：{err}");
            let set = ThemeSet::load_defaults();
            set.themes
                .get("base16-ocean.dark")
                .cloned()
                .or_else(|| set.themes.values().next().cloned())
                .expect("syntect 默认主题为空")
        }
    }
}

/// 找到语言对应的语法定义；找不到时退回纯文本语法。
fn find_syntax<'a>(ss: &'a SyntaxSet, language: Language) -> &'a SyntaxReference {
    if let Some(ext) = language.syntax_extension() {
        if let Some(syntax) = ss.find_syntax_by_extension(ext) {
            return syntax;
        }
        let fallback = match language {
            Language::TypeScript => Some("js"),
            Language::Scss => Some("css"),
            Language::Json => Some("js"),
            _ => None,
        };
        if let Some(ext) = fallback {
            if let Some(syntax) = ss.find_syntax_by_extension(ext) {
                return syntax;
            }
        }
    }
    ss.find_syntax_plain_text()
}

fn color_from_style(style: &Style) -> u32 {
    let c = style.foreground;
    (0xFFu32 << 24) | ((c.r as u32) << 16) | ((c.g as u32) << 8) | (c.b as u32)
}

fn highlight_one(
    line: &str,
    state: &LineState,
    highlighter: &Highlighter<'_>,
    syntax_set: &SyntaxSet,
) -> (Vec<Token>, LineState) {
    let mut parse = state.parse.clone();
    let mut highlight = state.highlight.clone();
    // syntect 的 newlines 语法集要求每行以 '\n' 结尾，行注释等规则才能正确结束。
    let mut text = String::with_capacity(line.len() + 1);
    text.push_str(line);
    text.push('\n');
    let ops = match parse.parse_line(&text, syntax_set) {
        Ok(ops) => ops,
        Err(_) => {
            return (
                Vec::new(),
                LineState { parse, highlight },
            );
        }
    };
    let line_chars = line.chars().count();
    let mut tokens: Vec<Token> = Vec::new();
    let mut pos = 0usize;
    for (style, chunk) in HighlightIterator::new(&mut highlight, &ops[..], &text, highlighter) {
        if pos >= line_chars {
            break;
        }
        let chunk_chars = chunk.chars().count();
        let len = chunk_chars.min(line_chars - pos);
        if len == 0 {
            continue;
        }
        let color = color_from_style(&style);
        let bold = style.font_style.contains(FontStyle::BOLD);
        let italic = style.font_style.contains(FontStyle::ITALIC);
        match tokens.last_mut() {
            Some(last)
                if last.start + last.len == pos
                    && last.color == color
                    && last.bold == bold
                    && last.italic == italic =>
            {
                last.len += len;
            }
            _ => tokens.push(Token {
                start: pos,
                len,
                color,
                bold,
                italic,
            }),
        }
        pos += len;
    }
    (tokens, LineState { parse, highlight })
}

/// 逐行高亮缓存。
pub struct HighlightCache {
    /// 语言。
    pub language: Language,
    lines: Vec<LineHighlight>,
}

impl HighlightCache {
    /// 为整个文档建立高亮缓存。
    pub fn new(language: Language, lines: &[String]) -> Self {
        let mut cache = Self {
            language,
            lines: Vec::with_capacity(lines.len()),
        };
        cache.rebuild(lines);
        cache
    }

    /// 从第一行开始整体重算。
    pub fn rebuild(&mut self, lines: &[String]) {
        let eng = engine();
        let syntax = find_syntax(&eng.syntax_set, self.language);
        if syntax.name == "Plain Text" {
            self.lines = lines
                .iter()
                .map(|_| LineHighlight {
                    tokens: Vec::new(),
                    end: None,
                })
                .collect();
            return;
        }
        let highlighter = Highlighter::new(&eng.theme);
        let mut state = LineState {
            parse: ParseState::new(syntax),
            highlight: HighlightState::new(&highlighter, ScopeStack::new()),
        };
        let mut out = Vec::with_capacity(lines.len());
        for line in lines {
            let (tokens, next) = highlight_one(line, &state, &highlighter, &eng.syntax_set);
            out.push(LineHighlight {
                tokens,
                end: Some(next.clone()),
            });
            state = next;
        }
        self.lines = out;
    }

    /// 增量更新：从 `from_line` 开始重算，直到行末状态与旧缓存重新一致。
    pub fn update(&mut self, lines: &[String], from_line: usize) {
        if self.language == Language::PlainText {
            if self.lines.len() != lines.len() {
                self.lines = lines
                    .iter()
                    .map(|_| LineHighlight {
                        tokens: Vec::new(),
                        end: None,
                    })
                    .collect();
            }
            return;
        }
        if self.lines.len() != lines.len() || from_line == 0 {
            self.rebuild(lines);
            return;
        }
        let eng = engine();
        let syntax = find_syntax(&eng.syntax_set, self.language);
        if syntax.name == "Plain Text" {
            self.rebuild(lines);
            return;
        }
        let highlighter = Highlighter::new(&eng.theme);
        let start = from_line.min(lines.len().saturating_sub(1));
        let mut state = if start == 0 {
            LineState {
                parse: ParseState::new(syntax),
                highlight: HighlightState::new(&highlighter, ScopeStack::new()),
            }
        } else {
            match self.lines[start - 1].end.clone() {
                Some(state) => state,
                None => {
                    self.rebuild(lines);
                    return;
                }
            }
        };
        for i in start..lines.len() {
            let old_end = self.lines[i].end.clone();
            let (tokens, next) = highlight_one(&lines[i], &state, &highlighter, &eng.syntax_set);
            let converged = i + 1 < lines.len() && old_end.as_ref() == Some(&next);
            self.lines[i] = LineHighlight {
                tokens,
                end: Some(next.clone()),
            };
            state = next;
            if converged {
                break;
            }
        }
    }

    /// 某行的高亮片段；越界或纯文本返回空切片。
    pub fn tokens(&self, line: usize) -> &[Token] {
        self.lines
            .get(line)
            .map(|l| l.tokens.as_slice())
            .unwrap_or(&[])
    }

    /// 缓存的行数。
    pub fn len(&self) -> usize {
        self.lines.len()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }
}

/// VS Code Dark+ 风格的 TextMate 主题。
const DARK_PLUS_THEME: &str = r##"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>name</key><string>WenCode Dark+</string>
  <key>settings</key>
  <array>
    <dict>
      <key>settings</key>
      <dict>
        <key>background</key><string>#1E1E1E</string>
        <key>foreground</key><string>#D4D4D4</string>
        <key>caret</key><string>#AEAFAD</string>
        <key>selection</key><string>#264F78</string>
        <key>lineHighlight</key><string>#2A2D2E</string>
        <key>invisibles</key><string>#404040</string>
        <key>guide</key><string>#404040</string>
      </dict>
    </dict>
    <dict>
      <key>name</key><string>Comment</string>
      <key>scope</key><string>comment, punctuation.definition.comment</string>
      <key>settings</key><dict><key>foreground</key><string>#6A9955</string></dict>
    </dict>
    <dict>
      <key>name</key><string>String</string>
      <key>scope</key><string>string, punctuation.definition.string, string.quoted, string.unquoted</string>
      <key>settings</key><dict><key>foreground</key><string>#CE9178</string></dict>
    </dict>
    <dict>
      <key>name</key><string>Regular Expression</string>
      <key>scope</key><string>string.regexp</string>
      <key>settings</key><dict><key>foreground</key><string>#D16969</string></dict>
    </dict>
    <dict>
      <key>name</key><string>Escape Character</string>
      <key>scope</key><string>constant.character.escape, constant.other.placeholder</string>
      <key>settings</key><dict><key>foreground</key><string>#D7BA7D</string></dict>
    </dict>
    <dict>
      <key>name</key><string>Number</string>
      <key>scope</key><string>constant.numeric</string>
      <key>settings</key><dict><key>foreground</key><string>#B5CEA8</string></dict>
    </dict>
    <dict>
      <key>name</key><string>Language Constant</string>
      <key>scope</key><string>constant.language</string>
      <key>settings</key><dict><key>foreground</key><string>#569CD6</string></dict>
    </dict>
    <dict>
      <key>name</key><string>Constant</string>
      <key>scope</key><string>constant.other, variable.other.constant, variable.other.enummember</string>
      <key>settings</key><dict><key>foreground</key><string>#4FC1FF</string></dict>
    </dict>
    <dict>
      <key>name</key><string>Keyword Operator</string>
      <key>scope</key><string>keyword.operator</string>
      <key>settings</key><dict><key>foreground</key><string>#D4D4D4</string></dict>
    </dict>
    <dict>
      <key>name</key><string>Control Keyword</string>
      <key>scope</key><string>keyword.control, keyword.other.await, keyword.other.try</string>
      <key>settings</key><dict><key>foreground</key><string>#C586C0</string></dict>
    </dict>
    <dict>
      <key>name</key><string>Keyword</string>
      <key>scope</key><string>keyword, storage.type, storage.modifier, storage, keyword.declaration</string>
      <key>settings</key><dict><key>foreground</key><string>#569CD6</string></dict>
    </dict>
    <dict>
      <key>name</key><string>Primitive Type</string>
      <key>scope</key><string>storage.type.primitive, storage.type.built-in, support.type.primitive</string>
      <key>settings</key><dict><key>foreground</key><string>#4EC9B0</string></dict>
    </dict>
    <dict>
      <key>name</key><string>Function</string>
      <key>scope</key><string>entity.name.function, support.function, variable.function, meta.function-call, entity.name.function.macro, support.function.macro, entity.name.macro, support.macro</string>
      <key>settings</key><dict><key>foreground</key><string>#DCDCAA</string></dict>
    </dict>
    <dict>
      <key>name</key><string>Type</string>
      <key>scope</key><string>entity.name.type, entity.name.class, entity.name.struct, entity.name.enum, entity.name.trait, entity.name.interface, entity.name.impl, entity.name.namespace, entity.name.module, entity.other.inherited-class, support.type, support.class, entity.name.type.parameter</string>
      <key>settings</key><dict><key>foreground</key><string>#4EC9B0</string></dict>
    </dict>
    <dict>
      <key>name</key><string>Variable</string>
      <key>scope</key><string>variable, variable.other, variable.parameter, meta.definition.variable, entity.name.variable</string>
      <key>settings</key><dict><key>foreground</key><string>#9CDCFE</string></dict>
    </dict>
    <dict>
      <key>name</key><string>Language Variable</string>
      <key>scope</key><string>variable.language</string>
      <key>settings</key><dict><key>foreground</key><string>#569CD6</string></dict>
    </dict>
    <dict>
      <key>name</key><string>Decorator</string>
      <key>scope</key><string>meta.decorator, entity.name.function.decorator, punctuation.decorator, entity.name.function.attribute</string>
      <key>settings</key><dict><key>foreground</key><string>#DCDCAA</string></dict>
    </dict>
    <dict>
      <key>name</key><string>Attribute</string>
      <key>scope</key><string>entity.other.attribute-name</string>
      <key>settings</key><dict><key>foreground</key><string>#9CDCFE</string></dict>
    </dict>
    <dict>
      <key>name</key><string>Tag</string>
      <key>scope</key><string>entity.name.tag, punctuation.definition.tag, meta.tag</string>
      <key>settings</key><dict><key>foreground</key><string>#569CD6</string></dict>
    </dict>
    <dict>
      <key>name</key><string>CSS Selector</string>
      <key>scope</key><string>entity.other.attribute-name.class.css, entity.other.attribute-name.id.css, entity.other.attribute-name.pseudo-class.css, entity.name.tag.css, entity.name.tag.scss, entity.other.attribute-name.parent-selector</string>
      <key>settings</key><dict><key>foreground</key><string>#D7BA7D</string></dict>
    </dict>
    <dict>
      <key>name</key><string>CSS Property</string>
      <key>scope</key><string>support.type.property-name, meta.property-name, support.type.vendored.property-name</string>
      <key>settings</key><dict><key>foreground</key><string>#9CDCFE</string></dict>
    </dict>
    <dict>
      <key>name</key><string>CSS Value</string>
      <key>scope</key><string>support.constant.property-value, meta.property-value</string>
      <key>settings</key><dict><key>foreground</key><string>#CE9178</string></dict>
    </dict>
    <dict>
      <key>name</key><string>JSON Key</string>
      <key>scope</key><string>support.type.property-name.json</string>
      <key>settings</key><dict><key>foreground</key><string>#9CDCFE</string></dict>
    </dict>
    <dict>
      <key>name</key><string>Preprocessor</string>
      <key>scope</key><string>meta.preprocessor, keyword.control.directive, keyword.control.import, keyword.control.include</string>
      <key>settings</key><dict><key>foreground</key><string>#C586C0</string></dict>
    </dict>
    <dict>
      <key>name</key><string>Markdown Heading</string>
      <key>scope</key><string>markup.heading, entity.name.section</string>
      <key>settings</key><dict><key>foreground</key><string>#569CD6</string></dict>
    </dict>
    <dict>
      <key>name</key><string>Markdown Bold</string>
      <key>scope</key><string>markup.bold</string>
      <key>settings</key><dict><key>fontStyle</key><string>bold</string></dict>
    </dict>
    <dict>
      <key>name</key><string>Markdown Italic</string>
      <key>scope</key><string>markup.italic</string>
      <key>settings</key><dict><key>fontStyle</key><string>italic</string></dict>
    </dict>
    <dict>
      <key>name</key><string>Markdown Link</string>
      <key>scope</key><string>markup.underline.link, string.other.link</string>
      <key>settings</key><dict><key>foreground</key><string>#3794FF</string></dict>
    </dict>
    <dict>
      <key>name</key><string>Markdown Raw</string>
      <key>scope</key><string>markup.inline.raw, markup.raw</string>
      <key>settings</key><dict><key>foreground</key><string>#CE9178</string></dict>
    </dict>
    <dict>
      <key>name</key><string>Markdown Quote</string>
      <key>scope</key><string>markup.quote</string>
      <key>settings</key><dict><key>foreground</key><string>#6A9955</string></dict>
    </dict>
    <dict>
      <key>name</key><string>Markdown List</string>
      <key>scope</key><string>markup.list</string>
      <key>settings</key><dict><key>foreground</key><string>#6796E6</string></dict>
    </dict>
    <dict>
      <key>name</key><string>Invalid</string>
      <key>scope</key><string>invalid</string>
      <key>settings</key><dict><key>foreground</key><string>#F44747</string></dict>
    </dict>
  </array>
</dict>
</plist>
"##;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::syntax_colors;

    fn lines(text: &str) -> Vec<String> {
        text.split('\n').map(|s| s.to_string()).collect()
    }

    #[test]
    fn 主题可解析且语法集齐全() {
        let eng = engine();
        assert_eq!(eng.theme.name.as_deref(), Some("WenCode Dark+"));
        for (lang, ext) in [
            (Language::Rust, "rs"),
            (Language::JavaScript, "js"),
            (Language::TypeScript, "ts"),
            (Language::Json, "json"),
            (Language::Html, "html"),
            (Language::Css, "css"),
            (Language::Markdown, "md"),
            (Language::Python, "py"),
            (Language::C, "c"),
            (Language::Cpp, "cpp"),
            (Language::Shell, "sh"),
            (Language::Yaml, "yaml"),
            (Language::Xml, "xml"),
        ] {
            let syntax = find_syntax(&eng.syntax_set, lang);
            assert_ne!(syntax.name, "Plain Text", "{lang:?} ({ext}) 没有匹配到语法");
        }
    }

    #[test]
    fn rust_高亮包含关键字与注释颜色() {
        let src = lines("// 注释\nfn main() {\n    let x = 42;\n    println!(\"hi\");\n}");
        let cache = HighlightCache::new(Language::Rust, &src);
        let comment = cache.tokens(0);
        assert!(!comment.is_empty());
        assert_eq!(comment[0].color, syntax_colors::COMMENT);
        let mut all_colors: Vec<u32> = Vec::new();
        for i in 1..src.len() {
            all_colors.extend(cache.tokens(i).iter().map(|t| t.color));
        }
        assert!(all_colors.contains(&syntax_colors::KEYWORD), "缺少关键字颜色");
        assert!(all_colors.contains(&syntax_colors::STRING), "缺少字符串颜色");
        assert!(all_colors.contains(&syntax_colors::NUMBER), "缺少数字颜色");
    }

    #[test]
    fn 块注释跨行状态与增量更新() {
        let mut src = lines("/* start\nstill comment\nend */ let x = 1;");
        let mut cache = HighlightCache::new(Language::Rust, &src);
        let second = cache.tokens(1);
        assert_eq!(second[0].color, syntax_colors::COMMENT);
        // 在中间插入一行普通代码后，后续块注释状态应被重算
        src[1] = "let y = 2;".into();
        cache.update(&src, 1);
        let third = cache.tokens(2);
        // 第 3 行现在以注释结尾符开始：`end */` 之前仍在注释中，`let` 恢复正常
        assert!(third.len() >= 2);
        assert_eq!(third[0].color, syntax_colors::COMMENT);
        assert!(third.iter().any(|t| t.color == syntax_colors::KEYWORD));
    }

    #[test]
    fn 行数变化时整体重建与纯文本无片段() {
        let mut cache = HighlightCache::new(Language::Rust, &lines("fn a() {}"));
        let src = lines("fn a() {}\nfn b() {}");
        cache.update(&src, 1);
        assert_eq!(cache.len(), 2);
        assert!(!cache.tokens(1).is_empty());

        let plain = HighlightCache::new(Language::PlainText, &lines("hello world"));
        assert!(plain.tokens(0).is_empty());
    }
}
