//! 工作区：文件夹树懒加载、Git 分支读取、快速打开文件列表与全文搜索。

use std::path::{Path, PathBuf};

/// 文件树中隐藏的名称（与 VS Code 默认 `files.exclude` 的 `.git` 类似）。
const TREE_HIDDEN: &[&str] = &[".git"];
/// 搜索与快速打开时跳过的目录。
const SEARCH_SKIP_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    "dist",
    "build",
    ".workbuddy-ai",
    ".idea",
    ".vs",
    "__pycache__",
];
/// 单个目录最多读取的条目数。
const MAX_DIR_ENTRIES: usize = 2000;
/// 搜索时单文件大小上限。
const MAX_SEARCH_FILE_BYTES: u64 = 1024 * 1024;
/// 搜索时最多扫描的文件数。
const MAX_SEARCH_FILES: usize = 4000;
/// 单个文件最多记录的匹配数。
const MAX_MATCHES_PER_FILE: usize = 24;

/// 去掉 Windows 扩展长度路径前缀（`\\?\`）。
pub fn strip_verbatim(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    path.to_path_buf()
}

/// 规范化外部传入的路径，使其与文件树中保存的规范路径一致；路径不存在时保留原样。
fn normalize_target_path(path: &Path) -> PathBuf {
    let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    strip_verbatim(&canonical)
}

/// 文件树节点。
#[derive(Clone, Debug)]
pub struct FileNode {
    /// 文件 / 文件夹名。
    pub name: String,
    /// 绝对路径。
    pub path: PathBuf,
    /// 是否文件夹。
    pub is_dir: bool,
    /// 子节点；`None` 表示尚未加载。
    pub children: Option<Vec<FileNode>>,
    /// 文件夹是否展开。
    pub expanded: bool,
}

/// 扁平化后的可见树行。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeRow {
    /// 绝对路径。
    pub path: PathBuf,
    /// 名称。
    pub name: String,
    /// 缩进层级（根目录的直接子项为 0）。
    pub depth: usize,
    /// 是否文件夹。
    pub is_dir: bool,
    /// 是否展开。
    pub expanded: bool,
}

/// 已打开的工作区文件夹。
#[derive(Clone, Debug)]
pub struct Workspace {
    /// 规范化后的根目录。
    pub root: PathBuf,
    /// 根目录名称。
    pub name: String,
    /// 根节点（`children` 始终已加载）。
    pub root_node: FileNode,
    /// 当前 Git 分支（若非 Git 仓库为 `None`）。
    pub git_branch: Option<String>,
}

impl Workspace {
    /// 打开一个文件夹作为工作区。
    pub fn open(root: &Path) -> Result<Self, String> {
        let canonical = std::fs::canonicalize(root).map_err(|e| format!("无法打开文件夹：{e}"))?;
        let root = strip_verbatim(&canonical);
        if !root.is_dir() {
            return Err("所选路径不是文件夹".into());
        }
        let name = root
            .file_name()
            .and_then(|s| s.to_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| root.display().to_string());
        let children = read_dir_sorted(&root);
        let git_branch = read_git_branch(&root);
        Ok(Self {
            root: root.clone(),
            name: name.clone(),
            root_node: FileNode {
                name,
                path: root,
                is_dir: true,
                children: Some(children),
                expanded: true,
            },
            git_branch,
        })
    }

    /// 扁平化当前展开的树行（不包含根节点自身）。
    pub fn visible_rows(&self) -> Vec<TreeRow> {
        let mut out = Vec::new();
        if let Some(children) = &self.root_node.children {
            for child in children {
                collect_rows(child, 0, &mut out);
            }
        }
        out
    }

    /// 展开 / 折叠文件夹；首次展开时懒加载子项。返回是否找到并切换。
    pub fn toggle_dir(&mut self, path: &Path) -> bool {
        let path = normalize_target_path(path);
        toggle_in(&mut self.root_node, &path)
    }

    /// 折叠所有文件夹。
    pub fn collapse_all(&mut self) {
        fn collapse(node: &mut FileNode) {
            node.expanded = false;
            if let Some(children) = node.children.as_mut() {
                for child in children {
                    collapse(child);
                }
            }
        }
        if let Some(children) = self.root_node.children.as_mut() {
            for child in children {
                collapse(child);
            }
        }
    }

    /// 重新读取根目录并刷新 Git 分支（折叠状态会重置）。
    pub fn reload(&mut self) {
        self.root_node.children = Some(read_dir_sorted(&self.root));
        self.root_node.expanded = true;
        self.git_branch = read_git_branch(&self.root);
    }

    /// 刷新工作区：重新读取目录内容，同时尽量保留已展开的文件夹状态。
    pub fn refresh(&mut self) {
        let mut expanded: Vec<PathBuf> = Vec::new();
        collect_expanded(&self.root_node, &mut expanded);
        self.root_node.children = Some(read_dir_sorted(&self.root));
        self.root_node.expanded = true;
        self.git_branch = read_git_branch(&self.root);
        for path in expanded {
            expand_path(&mut self.root_node, &path);
        }
    }

    /// 展开指定文件夹（不切换状态），用于恢复展开状态。
    pub fn expand_dir(&mut self, path: &Path) -> bool {
        let path = normalize_target_path(path);
        expand_path(&mut self.root_node, &path)
    }

    /// 收集工作区内的文件列表（跳过构建产物与隐藏目录），按路径排序。
    pub fn list_files(&self, limit: usize) -> Vec<PathBuf> {
        let mut files = Vec::new();
        let mut stack = vec![self.root.clone()];
        while let Some(dir) = stack.pop() {
            if files.len() >= limit {
                break;
            }
            let mut entries: Vec<PathBuf> = Vec::new();
            let Ok(rd) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in rd.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if name.starts_with('.') && name != ".gitignore" {
                    continue;
                }
                if SEARCH_SKIP_DIRS.contains(&name.as_str()) {
                    continue;
                }
                entries.push(entry.path());
            }
            entries.sort();
            // 逆序入栈，保证按字典序深度优先遍历
            for path in entries.into_iter().rev() {
                let is_dir = path.is_dir();
                if is_dir {
                    stack.push(path);
                } else {
                    files.push(path);
                }
            }
        }
        files.sort();
        files.truncate(limit);
        files
    }

    /// 相对路径（使用 `/` 分隔，用于面包屑与快速打开）。
    pub fn relative(&self, path: &Path) -> String {
        let rel = path.strip_prefix(&self.root).unwrap_or(path);
        rel.to_string_lossy().replace('\\', "/")
    }
}

fn collect_rows(node: &FileNode, depth: usize, out: &mut Vec<TreeRow>) {
    out.push(TreeRow {
        path: node.path.clone(),
        name: node.name.clone(),
        depth,
        is_dir: node.is_dir,
        expanded: node.expanded,
    });
    if node.is_dir && node.expanded {
        if let Some(children) = &node.children {
            for child in children {
                collect_rows(child, depth + 1, out);
            }
        }
    }
}

/// 收集已展开的文件夹路径。
pub(crate) fn collect_expanded(node: &FileNode, out: &mut Vec<PathBuf>) {
    if let Some(children) = &node.children {
        for child in children {
            if child.is_dir && child.expanded {
                out.push(child.path.clone());
                collect_expanded(child, out);
            }
        }
    }
}

/// 展开指定路径（若存在）。
pub(crate) fn expand_path(node: &mut FileNode, path: &Path) -> bool {
    if node.path == path && node.is_dir {
        node.expanded = true;
        if node.children.is_none() {
            node.children = Some(read_dir_sorted(&node.path));
        }
        return true;
    }
    if let Some(children) = node.children.as_mut() {
        for child in children {
            if expand_path(child, path) {
                return true;
            }
        }
    }
    false
}

fn toggle_in(node: &mut FileNode, path: &Path) -> bool {
    if node.path == path && node.is_dir {
        node.expanded = !node.expanded;
        if node.expanded && node.children.is_none() {
            node.children = Some(read_dir_sorted(&node.path));
        }
        return true;
    }
    if let Some(children) = node.children.as_mut() {
        for child in children {
            if toggle_in(child, path) {
                return true;
            }
        }
    }
    false
}

/// 读取目录并按“文件夹优先、名称不区分大小写”排序。
fn read_dir_sorted(dir: &Path) -> Vec<FileNode> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut entries: Vec<(bool, String, PathBuf)> = Vec::new();
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if TREE_HIDDEN.contains(&name.as_str()) {
            continue;
        }
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        entries.push((is_dir, name, entry.path()));
    }
    entries.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase()))
            .then_with(|| a.1.cmp(&b.1))
    });
    entries.truncate(MAX_DIR_ENTRIES);
    entries
        .into_iter()
        .map(|(is_dir, name, path)| FileNode {
            name,
            path,
            is_dir,
            children: None,
            expanded: false,
        })
        .collect()
}

/// 从 `.git/HEAD` 读取当前分支名（向上查找最多 6 层父目录）。
pub fn read_git_branch(root: &Path) -> Option<String> {
    for dir in root.ancestors().take(6) {
        let git = dir.join(".git");
        if !git.exists() {
            continue;
        }
        let git_dir = if git.is_dir() {
            git
        } else {
            // worktree / submodule：`.git` 是文本文件 `gitdir: <path>`
            let text = std::fs::read_to_string(&git).ok()?;
            let line = text.lines().next()?.trim();
            let rest = line.strip_prefix("gitdir:")?.trim();
            let p = PathBuf::from(rest);
            if p.is_absolute() {
                p
            } else {
                dir.join(p)
            }
        };
        let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
        let head = head.trim();
        if let Some(reference) = head.strip_prefix("ref:") {
            let reference = reference.trim();
            let name = reference.strip_prefix("refs/heads/").unwrap_or(reference);
            return Some(name.to_string());
        }
        if head.len() >= 7 {
            return Some(head.chars().take(7).collect());
        }
        return None;
    }
    None
}

// ------------------------------------------------------------------ 全文搜索

/// 单个匹配（列号按 `char` 计）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchMatch {
    /// 行号（0 起始）。
    pub line: usize,
    /// 匹配在该行中的字符列。
    pub col: usize,
    /// 匹配长度（字符数）。
    pub len: usize,
    /// 用于侧边栏展示的行预览（已去除首尾空白并限制长度）。
    pub preview: String,
    /// 匹配在 `preview` 中的字符列。
    pub preview_col: usize,
}

/// 单个文件的匹配集合。
#[derive(Clone, Debug)]
pub struct SearchFileResult {
    /// 文件绝对路径。
    pub path: PathBuf,
    /// 文件名。
    pub name: String,
    /// 相对目录（用于展示）。
    pub rel_dir: String,
    /// 匹配列表。
    pub matches: Vec<SearchMatch>,
}

/// 一次搜索的结果。
#[derive(Clone, Debug, Default)]
pub struct SearchOutcome {
    /// 命中的文件。
    pub results: Vec<SearchFileResult>,
    /// 是否因为达到上限而截断。
    pub truncated: bool,
    /// 实际扫描的文件数。
    pub files_scanned: usize,
}

/// 在工作区中搜索文本（不区分 / 区分大小写，按行匹配）。
pub fn search_workspace(
    root: &Path,
    query: &str,
    case_sensitive: bool,
    max_matches: usize,
) -> SearchOutcome {
    let mut outcome = SearchOutcome::default();
    if query.is_empty() || max_matches == 0 {
        return outcome;
    }
    let needle = if case_sensitive {
        query.to_string()
    } else {
        query.to_lowercase()
    };
    let needle_chars = query.chars().count();
    let mut total = 0usize;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if total >= max_matches || outcome.files_scanned >= MAX_SEARCH_FILES {
            outcome.truncated = true;
            break;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<(bool, PathBuf)> = Vec::new();
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') && name != ".gitignore" {
                continue;
            }
            if SEARCH_SKIP_DIRS.contains(&name.as_str()) {
                continue;
            }
            let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            entries.push((is_dir, entry.path()));
        }
        entries.sort_by(|a, b| a.1.cmp(&b.1));
        for (is_dir, path) in entries.into_iter().rev() {
            if is_dir {
                stack.push(path);
            } else {
                if outcome.files_scanned >= MAX_SEARCH_FILES {
                    outcome.truncated = true;
                    break;
                }
                outcome.files_scanned += 1;
                let remaining = max_matches.saturating_sub(total);
                if remaining == 0 {
                    outcome.truncated = true;
                    break;
                }
                if let Some(file_result) =
                    search_file(&path, root, &needle, case_sensitive, needle_chars, remaining)
                {
                    total += file_result.matches.len();
                    outcome.results.push(file_result);
                }
                if total >= max_matches {
                    outcome.truncated = true;
                    break;
                }
            }
        }
    }
    outcome
}

fn search_file(
    path: &Path,
    root: &Path,
    needle: &str,
    case_sensitive: bool,
    needle_chars: usize,
    limit: usize,
) -> Option<SearchFileResult> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_SEARCH_FILE_BYTES {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    if bytes.iter().take(4096).any(|b| *b == 0) {
        return None;
    }
    let text = String::from_utf8_lossy(&bytes);
    let cap = limit.min(MAX_MATCHES_PER_FILE);
    let mut matches = Vec::new();
    for (line_idx, line) in text.split('\n').enumerate() {
        if matches.len() >= cap {
            break;
        }
        let line = line.strip_suffix('\r').unwrap_or(line);
        let haystack = if case_sensitive {
            line.to_string()
        } else {
            line.to_lowercase()
        };
        let mut search_from = 0usize;
        while matches.len() < cap {
            let Some(byte_idx) = haystack[search_from..].find(needle) else {
                break;
            };
            let abs_byte = search_from + byte_idx;
            let col = haystack[..abs_byte].chars().count();
            let chars: Vec<char> = line.chars().collect();
            if col + needle_chars <= chars.len() || !case_sensitive {
                // 预览窗口：从匹配位置前最多 120 字符开始，总长最多 240 字符
                let total = chars.len();
                let start = col.saturating_sub(120);
                let end = (start + 240).min(total);
                let preview: String = chars[start..end].iter().collect();
                matches.push(SearchMatch {
                    line: line_idx,
                    col,
                    len: needle_chars,
                    preview,
                    preview_col: col - start,
                });
            }
            search_from = abs_byte + needle.len().max(1);
            if search_from >= haystack.len() {
                break;
            }
        }
    }
    if matches.is_empty() {
        return None;
    }
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_string();
    let rel = path.strip_prefix(root).unwrap_or(path);
    let rel_dir = rel
        .parent()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default();
    Some(SearchFileResult {
        path: path.to_path_buf(),
        name,
        rel_dir,
        matches,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn 文件树懒加载与展开折叠() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(&root.join("README.md"), "hello");
        write(&root.join("src").join("main.rs"), "fn main() {}");
        write(&root.join(".git").join("HEAD"), "ref: refs/heads/main\n");
        write(&root.join("target").join("debug").join("x.txt"), "build");

        let mut ws = Workspace::open(root).unwrap();
        assert_eq!(ws.git_branch.as_deref(), Some("main"));
        // 根目录子项：src（文件夹）排在 README.md 前，.git 被隐藏
        let rows = ws.visible_rows();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].name, "src");
        assert!(rows[0].is_dir);
        assert_eq!(rows[1].name, "target");
        assert_eq!(rows[2].name, "README.md");

        // 展开 src 懒加载子项
        assert!(ws.toggle_dir(&root.join("src")));
        let rows = ws.visible_rows();
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[1].name, "main.rs");
        assert_eq!(rows[1].depth, 1);
        // 再次切换折叠
        assert!(ws.toggle_dir(&root.join("src")));
        assert_eq!(ws.visible_rows().len(), 3);
        ws.collapse_all();
        assert!(ws.visible_rows().iter().all(|r| !r.expanded));
    }

    #[test]
    fn 全文搜索_大小写与目录跳过() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(&root.join("src").join("a.rs"), "let Foo = 1;\nlet foo = 2;\nlet foo_bar = 3;");
        write(&root.join("target").join("skip.rs"), "foo foo foo");
        write(&root.join("note.txt"), "nothing here");

        let out = search_workspace(root, "foo", false, 100);
        assert_eq!(out.results.len(), 1);
        let file = &out.results[0];
        assert_eq!(file.name, "a.rs");
        assert_eq!(file.matches.len(), 3);
        assert_eq!(file.matches[0].line, 0);
        assert_eq!(file.matches[0].col, 4);
        assert_eq!(file.matches[0].preview, "let Foo = 1;");
        assert_eq!(file.matches[0].preview_col, 4);

        let out = search_workspace(root, "Foo", true, 100);
        assert_eq!(out.results.len(), 1);
        assert_eq!(out.results[0].matches.len(), 1);
        assert_eq!(out.results[0].matches[0].line, 0);

        let out = search_workspace(root, "foo", false, 2);
        assert!(out.truncated);
        assert_eq!(out.results[0].matches.len(), 2);
    }

    #[test]
    fn 列出文件跳过构建目录() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(&root.join("a.txt"), "a");
        write(&root.join("sub").join("b.rs"), "b");
        write(&root.join("target").join("c.rs"), "c");
        write(&root.join("node_modules").join("d.js"), "d");
        let ws = Workspace::open(root).unwrap();
        let files = ws.list_files(100);
        let names: Vec<String> = files
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        assert_eq!(names, vec!["a.txt", "b.rs"]);
    }
}
