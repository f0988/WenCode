//! 工作区：文件夹树懒加载、Git 分支读取、快速打开文件列表与全文搜索。

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use fancy_regex::RegexBuilder;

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
/// 搜索时单文件大小上限（大文件通常为压缩产物、数据库或日志，跳过高成本且价值低）。
const MAX_SEARCH_FILE_BYTES: u64 = 2 * 1024 * 1024;
/// 正则搜索时的回溯步数上限，避免灾难性正则卡住后台线程。
const REGEX_BACKTRACK_LIMIT: usize = 200_000;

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
pub(crate) fn normalize_target_path(path: &Path) -> PathBuf {
    let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    strip_verbatim(&canonical)
}

/// 校验新建 / 重命名时输入的单级名称。
pub fn validate_entry_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("名称不能为空".into());
    }
    if name == "." || name == ".." {
        return Err("名称不能是 . 或 ..".into());
    }
    if name.contains('/') || name.contains('\\') || name.contains('\0') {
        return Err("名称不能包含路径分隔符".into());
    }
    Ok(name.to_string())
}

/// 在指定目录下新建空文件（不覆盖已有文件）。
pub fn create_file(parent: &Path, name: &str) -> Result<PathBuf, String> {
    let name = validate_entry_name(name)?;
    let path = parent.join(&name);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|e| format!("新建文件失败：{e}"))?;
    use std::io::Write;
    file.flush().map_err(|e| format!("新建文件失败：{e}"))?;
    Ok(normalize_target_path(&path))
}

/// 在指定目录下新建文件夹（不覆盖已有项）。
pub fn create_directory(parent: &Path, name: &str) -> Result<PathBuf, String> {
    let name = validate_entry_name(name)?;
    let path = parent.join(name);
    std::fs::create_dir(&path).map_err(|e| format!("新建文件夹失败：{e}"))?;
    Ok(normalize_target_path(&path))
}

/// 重命名文件或文件夹（只修改同一目录下的名称）。
pub fn rename_entry(path: &Path, new_name: &str) -> Result<PathBuf, String> {
    let new_name = validate_entry_name(new_name)?;
    let source = normalize_target_path(path);
    let parent = source
        .parent()
        .ok_or_else(|| "无法重命名根目录".to_string())?;
    let target = parent.join(new_name);
    if normalize_target_path(&target) == source {
        return Ok(source);
    }
    if target.exists() {
        return Err("目标名称已存在".into());
    }
    std::fs::rename(&source, &target).map_err(|e| format!("重命名失败：{e}"))?;
    Ok(normalize_target_path(&target))
}

/// 删除文件或文件夹；符号链接只删除链接本身，文件夹递归删除。
pub fn delete_entry(path: &Path) -> Result<(), String> {
    let target = normalize_target_path(path);
    let meta = std::fs::symlink_metadata(&target).map_err(|e| format!("删除失败：{e}"))?;
    if meta.is_dir() && !meta.file_type().is_symlink() {
        std::fs::remove_dir_all(&target).map_err(|e| format!("删除文件夹失败：{e}"))
    } else {
        std::fs::remove_file(&target).map_err(|e| format!("删除文件失败：{e}"))
    }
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

    /// 展开路径的所有祖先目录并返回规范化后的目标路径（用于定位活动文件）。
    pub fn reveal_path(&mut self, path: &Path) -> Option<PathBuf> {
        let target = normalize_target_path(path);
        if !target.starts_with(&self.root) {
            return None;
        }
        let relative: Vec<_> = target
            .strip_prefix(&self.root)
            .ok()?
            .components()
            .map(|c| c.as_os_str().to_os_string())
            .collect();
        if relative.is_empty() {
            return Some(target);
        }
        // 目录尚未加载或磁盘上刚新增时先刷新，再逐级展开祖先目录。
        self.refresh();
        let mut current = self.root.clone();
        let last = relative.len() - 1;
        for (i, component) in relative.into_iter().enumerate() {
            current.push(component);
            if i < last {
                expand_path(&mut self.root_node, &current);
            }
        }
        Some(target)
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

fn collect_expanded(node: &FileNode, out: &mut Vec<PathBuf>) {
    if let Some(children) = &node.children {
        for child in children {
            if child.is_dir && child.expanded {
                out.push(child.path.clone());
                collect_expanded(child, out);
            }
        }
    }
}

fn expand_path(node: &mut FileNode, path: &Path) -> bool {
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

/// 全文搜索选项。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchOptions {
    /// 搜索文本或正则表达式。
    pub query: String,
    /// 是否区分大小写。
    pub case_sensitive: bool,
    /// 是否只匹配整词。
    pub whole_word: bool,
    /// 是否将查询视为正则表达式。
    pub regex: bool,
    /// 包含过滤（逗号 / 分号分隔的 glob，如 `src/**,*.rs`）。
    pub include: String,
    /// 排除过滤（逗号 / 分号分隔的 glob）。
    pub exclude: String,
    /// 总匹配数上限，达到后截断结果。
    pub max_matches: usize,
}

impl Default for SearchOptions {
    fn default() -> Self {
        Self {
            query: String::new(),
            case_sensitive: false,
            whole_word: false,
            regex: false,
            include: String::new(),
            exclude: String::new(),
            max_matches: 5000,
        }
    }
}

/// 兼容旧调用：不区分大小写的文本搜索，返回结果（不含错误）。
pub fn search_workspace(
    root: &Path,
    query: &str,
    case_sensitive: bool,
    max_matches: usize,
) -> SearchOutcome {
    let options = SearchOptions {
        query: query.to_string(),
        case_sensitive,
        max_matches,
        ..SearchOptions::default()
    };
    let cancel = AtomicBool::new(false);
    search_workspace_with_options(root, &options, &cancel).unwrap_or_default()
}

/// 支持整词、正则、包含 / 排除过滤与取消的全文搜索。
pub fn search_workspace_with_options(
    root: &Path,
    options: &SearchOptions,
    cancel: &AtomicBool,
) -> Result<SearchOutcome, String> {
    let mut outcome = SearchOutcome::default();
    if options.query.is_empty() || options.max_matches == 0 {
        return Ok(outcome);
    }
    let include = parse_globs(&options.include);
    let exclude = parse_globs(&options.exclude);
    let regex = if options.regex {
        let mut builder = RegexBuilder::new(&options.query);
        builder
            .case_insensitive(!options.case_sensitive)
            .multi_line(true)
            .backtrack_limit(REGEX_BACKTRACK_LIMIT);
        Some(
            builder
                .build()
                .map_err(|e| format!("正则表达式错误：{e}"))?,
        )
    } else {
        None
    };
    let needle = if options.case_sensitive {
        options.query.clone()
    } else {
        options.query.to_lowercase()
    };
    let needle_chars = options.query.chars().count();
    let mut total = 0usize;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return Err("搜索已取消".into());
        }
        if total >= options.max_matches {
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
                continue;
            }
            if cancel.load(Ordering::Relaxed) {
                return Err("搜索已取消".into());
            }
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            let file_name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            if !path_allowed(&rel, &file_name, &include, &exclude) {
                continue;
            }
            outcome.files_scanned += 1;
            let remaining = options.max_matches.saturating_sub(total);
            let file_result = search_file(
                &path,
                root,
                &rel,
                &needle,
                needle_chars,
                options,
                regex.as_ref(),
                cancel,
                remaining,
            )?;
            if let Some(file_result) = file_result {
                total += file_result.matches.len();
                outcome.results.push(file_result);
                if total >= options.max_matches {
                    outcome.truncated = true;
                    break;
                }
            }
        }
    }
    Ok(outcome)
}

fn parse_globs(input: &str) -> Vec<String> {
    input
        .split([',', ';'])
        .map(|s| s.trim().trim_start_matches("./").to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn path_allowed(rel: &str, name: &str, include: &[String], exclude: &[String]) -> bool {
    let included = include.is_empty()
        || include
            .iter()
            .any(|p| glob_match(p, rel) || glob_match(p, name));
    if !included {
        return false;
    }
    !exclude
        .iter()
        .any(|p| glob_match(p, rel) || glob_match(p, name))
}

/// 轻量 glob 匹配：`**` 跨目录、`*` 匹配单层任意字符、`?` 匹配单个非分隔符字符。
fn glob_match(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    let mut visited = HashSet::new();
    fn rec(
        p: &[char],
        t: &[char],
        pi: usize,
        ti: usize,
        visited: &mut HashSet<(usize, usize)>,
    ) -> bool {
        if pi == p.len() {
            return ti == t.len();
        }
        if !visited.insert((pi, ti)) {
            return false;
        }
        if p[pi] == '*' {
            if pi + 1 < p.len() && p[pi + 1] == '*' {
                // ** 可匹配零个或多个任意字符（包含 /）
                let next = pi + 2;
                if next < p.len() && p[next] == '/' && rec(p, t, next + 1, ti, visited) {
                    return true;
                }
                return rec(p, t, next, ti, visited)
                    || (ti < t.len() && rec(p, t, pi, ti + 1, visited));
            }
            return rec(p, t, pi + 1, ti, visited)
                || (ti < t.len() && t[ti] != '/' && rec(p, t, pi, ti + 1, visited));
        }
        if ti >= t.len() {
            return false;
        }
        if p[pi] == '?' {
            return t[ti] != '/' && rec(p, t, pi + 1, ti + 1, visited);
        }
        p[pi] == t[ti] && rec(p, t, pi + 1, ti + 1, visited)
    }
    rec(&pattern, &text, 0, 0, &mut visited)
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

fn whole_word_ok(chars: &[char], col: usize, len: usize) -> bool {
    let left_ok = col == 0 || !is_word_char(chars[col - 1]);
    let end = col.saturating_add(len);
    let right_ok = end >= chars.len() || !is_word_char(chars[end]);
    left_ok && right_ok
}

fn make_preview(chars: &[char], col: usize, len: usize) -> (String, usize) {
    let start = col.saturating_sub(120);
    let end = (col + len + 120).min(chars.len());
    let preview = chars[start..end].iter().collect();
    (preview, col - start)
}

#[allow(clippy::too_many_arguments)]
fn search_file(
    path: &Path,
    _root: &Path,
    rel: &str,
    needle: &str,
    needle_chars: usize,
    options: &SearchOptions,
    regex: Option<&fancy_regex::Regex>,
    cancel: &AtomicBool,
    limit: usize,
) -> Result<Option<SearchFileResult>, String> {
    let Ok(meta) = std::fs::metadata(path) else {
        return Ok(None);
    };
    if !meta.is_file() || meta.len() > MAX_SEARCH_FILE_BYTES {
        return Ok(None);
    }
    let Ok(bytes) = std::fs::read(path) else {
        return Ok(None);
    };
    if bytes.iter().take(4096).any(|b| *b == 0) {
        return Ok(None);
    }
    let text = String::from_utf8_lossy(&bytes);
    let mut matches = Vec::new();
    'lines: for (line_idx, line) in text.split('\n').enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err("搜索已取消".into());
        }
        let line = line.strip_suffix('\r').unwrap_or(line);
        let chars: Vec<char> = line.chars().collect();
        let mut hits: Vec<(usize, usize)> = Vec::new();
        if let Some(re) = regex {
            let mut from = 0usize;
            while hits.len() < limit {
                let found = re
                    .find_from_pos(line, from)
                    .map_err(|e| format!("正则执行错误：{e}"))?;
                let Some(m) = found else { break };
                let col = line[..m.start()].chars().count();
                let len = m.as_str().chars().count();
                if !options.whole_word || whole_word_ok(&chars, col, len) {
                    hits.push((col, len.max(1)));
                }
                if m.end() > from {
                    from = m.end();
                } else if from < line.len() {
                    from = line[from..]
                        .char_indices()
                        .nth(1)
                        .map(|(i, _)| from + i)
                        .unwrap_or(line.len());
                } else {
                    break;
                }
                if from > line.len() {
                    break;
                }
            }
        } else {
            let haystack = if options.case_sensitive {
                line.to_string()
            } else {
                line.to_lowercase()
            };
            let mut search_from = 0usize;
            while hits.len() < limit {
                let Some(byte_idx) = haystack[search_from..].find(needle) else {
                    break;
                };
                let abs_byte = search_from + byte_idx;
                let col = haystack[..abs_byte].chars().count();
                // 兼容大小写折叠导致字符数变化的情况：以原行字符数为准裁剪
                if col < chars.len() || needle.is_empty() {
                    let len = needle_chars.max(1);
                    if !options.whole_word || whole_word_ok(&chars, col, len) {
                        hits.push((col, len));
                    }
                }
                search_from = abs_byte + needle.len().max(1);
                if search_from >= haystack.len() {
                    break;
                }
            }
        }
        for (col, len) in hits {
            let (preview, preview_col) = make_preview(&chars, col, len);
            matches.push(SearchMatch {
                line: line_idx,
                col,
                len,
                preview,
                preview_col,
            });
            if matches.len() >= limit {
                break 'lines;
            }
        }
    }
    if matches.is_empty() {
        return Ok(None);
    }
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_string();
    let rel_dir = rel
        .rsplit_once('/')
        .map(|(dir, _)| dir.to_string())
        .unwrap_or_default();
    Ok(Some(SearchFileResult {
        path: path.to_path_buf(),
        name,
        rel_dir,
        matches,
    }))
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

    #[test]
    fn 文件操作_新建重命名与删除() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let file = create_file(root, "a.txt").unwrap();
        assert!(file.is_file());
        assert!(create_file(root, "a.txt").is_err());
        assert!(create_file(root, "../escape.txt").is_err());

        let folder = create_directory(root, "sub").unwrap();
        assert!(folder.is_dir());
        assert!(create_directory(root, "sub").is_err());

        let renamed = rename_entry(&file, "b.txt").unwrap();
        assert!(!file.exists());
        assert!(renamed.is_file());
        assert!(rename_entry(&renamed, "sub").is_err());

        write(&folder.join("x.txt"), "x");
        delete_entry(&folder).unwrap();
        assert!(!folder.exists());
        delete_entry(&renamed).unwrap();
        assert!(!renamed.exists());
    }

    #[test]
    fn 全文搜索_整词正则与包含排除过滤() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(
            &root.join("src").join("a.rs"),
            "foo foo_bar\nFOO\n",
        );
        write(&root.join("src").join("b.txt"), "foo\n");
        write(&root.join("target").join("skip.rs"), "foo\n");

        let cancel = AtomicBool::new(false);
        let mut options = SearchOptions {
            query: "foo".into(),
            whole_word: true,
            ..SearchOptions::default()
        };
        let out = search_workspace_with_options(root, &options, &cancel).unwrap();
        // 整词不会匹配 foo_bar；a.rs 两个 + b.txt 一个。
        let total: usize = out.results.iter().map(|r| r.matches.len()).sum();
        assert_eq!(total, 3);

        options.include = "*.rs".into();
        let out = search_workspace_with_options(root, &options, &cancel).unwrap();
        assert_eq!(out.results.len(), 1);
        assert_eq!(out.results[0].name, "a.rs");

        options.include.clear();
        options.exclude = "src/**".into();
        let out = search_workspace_with_options(root, &options, &cancel).unwrap();
        assert_eq!(out.results.len(), 0);

        options.exclude.clear();
        options.whole_word = false;
        options.regex = true;
        options.query = "f.o".into();
        let out = search_workspace_with_options(root, &options, &cancel).unwrap();
        assert_eq!(out.results.len(), 2);

        options.query = "(".into();
        assert!(search_workspace_with_options(root, &options, &cancel).is_err());

        options.query = "foo".into();
        let cancel = AtomicBool::new(true);
        assert!(search_workspace_with_options(root, &options, &cancel).is_err());
    }
}
