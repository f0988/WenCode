//! 编辑器内查找的纯文本算法（从 `app.rs` 拆出的独立模块）：
//! 单字符小写映射、`行:列` 跳转解析与整词 / 大小写敏感的匹配收集。
//!
//! 这些函数不碰 [`crate::app::IdeApp`] 的状态，便于单独测试与复用。

use crate::app::FindMatch;
use crate::document::is_word_char;

/// 单次查找最多收集的匹配数（防止超大文件卡顿）。
pub const MAX_FIND_MATCHES: usize = 10_000;

/// 单字符小写映射（保持字符数不变，便于按字符列对齐匹配）。
fn lower_char(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// 解析“行”或“行:列”（1 起始），返回 `(行, 列)`；非法时返回 `None`。
pub fn parse_goto(query: &str) -> Option<(usize, usize)> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut parts = trimmed.splitn(2, ':');
    let line: usize = parts.next()?.trim().parse().ok()?;
    let col: usize = match parts.next() {
        Some(s) if !s.trim().is_empty() => s.trim().parse().ok()?,
        _ => 1,
    };
    if line == 0 || col == 0 {
        return None;
    }
    Some((line, col))
}

/// 判断 `chars[start..end]` 是否满足全词匹配（两侧均不是单词字符）。
fn word_bounded(chars: &[char], start: usize, end: usize) -> bool {
    let before = start
        .checked_sub(1)
        .map(|i| is_word_char(chars[i]))
        .unwrap_or(false);
    let after = chars.get(end).map(|c| is_word_char(*c)).unwrap_or(false);
    !before && !after
}

/// 在文本行中查找所有匹配（同一行内、不重叠，返回字符列范围）。
pub fn compute_find_matches(
    lines: &[String],
    query: &str,
    case_sensitive: bool,
    whole_word: bool,
) -> Vec<FindMatch> {
    let query: Vec<char> = query.chars().collect();
    if query.is_empty() {
        return Vec::new();
    }
    let needle: Vec<char> = if case_sensitive {
        query.clone()
    } else {
        query.iter().map(|c| lower_char(*c)).collect()
    };
    let mut out = Vec::new();
    for (li, line) in lines.iter().enumerate() {
        let chars: Vec<char> = line.chars().collect();
        let n = chars.len();
        let qn = needle.len();
        if n < qn {
            continue;
        }
        let hay: Vec<char> = if case_sensitive {
            chars.clone()
        } else {
            chars.iter().map(|c| lower_char(*c)).collect()
        };
        let mut i = 0usize;
        while i + qn <= n {
            if hay[i..i + qn] == needle[..] && (!whole_word || word_bounded(&chars, i, i + qn)) {
                out.push(FindMatch {
                    line: li,
                    start: i,
                    end: i + qn,
                });
                if out.len() >= MAX_FIND_MATCHES {
                    return out;
                }
                i += qn;
            } else {
                i += 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 跳转解析_行与列() {
        assert_eq!(parse_goto("12"), Some((12, 1)));
        assert_eq!(parse_goto("3:7"), Some((3, 7)));
        assert_eq!(parse_goto("0"), None);
        assert_eq!(parse_goto("x"), None);
        assert_eq!(parse_goto(""), None);
    }

    #[test]
    fn 匹配收集_大小写与整词() {
        let lines = vec!["let foo = 1;".to_string(), "Foo_bar".to_string()];
        assert_eq!(compute_find_matches(&lines, "foo", true, false).len(), 1);
        assert_eq!(compute_find_matches(&lines, "foo", false, false).len(), 2);
        assert_eq!(compute_find_matches(&lines, "foo", false, true).len(), 1);
        assert_eq!(compute_find_matches(&lines, "", false, false).len(), 0);
    }
}
