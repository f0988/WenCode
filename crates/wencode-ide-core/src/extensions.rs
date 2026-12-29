//! 扩展发现与清单模型（最小原型）。
//!
//! 当前仅支持从本地目录扫描“已安装扩展”：目录中每个包含 `package.json` 的子目录
//! 被视为一个扩展。清单字段按 VS Code 扩展 `package.json` 的子集读取。

use std::path::{Path, PathBuf};

/// 单个扩展清单（`package.json` 子集）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionManifest {
    /// 发布者（缺省为 `unknown`）。
    pub publisher: String,
    /// 扩展名称（缺省为目录名）。
    pub name: String,
    /// 展示名（缺省为 `name`）。
    pub display_name: String,
    /// 描述。
    pub description: String,
    /// 版本。
    pub version: String,
}

impl ExtensionManifest {
    /// 扩展标识（`publisher.name`）。
    pub fn id(&self) -> String {
        format!("{}.{}", self.publisher, self.name)
    }
}

/// 已发现的本地扩展。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledExtension {
    /// 清单。
    pub manifest: ExtensionManifest,
    /// 扩展根目录。
    pub path: PathBuf,
}

/// 扩展视图状态。
#[derive(Clone, Debug, Default)]
pub struct ExtensionsState {
    /// 已发现的扩展（按展示名排序）。
    pub installed: Vec<InstalledExtension>,
    /// 最近一次扫描的目录。
    pub scan_roots: Vec<PathBuf>,
    /// 最近一次扫描错误（用于侧边栏提示）。
    pub last_error: Option<String>,
}

impl ExtensionsState {
    /// 扫描给定目录列表，合并发现的扩展（按 id 去重，先出现优先）。
    pub fn scan(&mut self, roots: Vec<PathBuf>) {
        self.scan_roots = roots.clone();
        self.last_error = None;
        let mut seen = std::collections::BTreeSet::new();
        let mut out = Vec::new();
        let mut had_readable_root = false;
        for root in &roots {
            let entries = match std::fs::read_dir(root) {
                Ok(e) => {
                    had_readable_root = true;
                    e
                }
                Err(_) => continue,
            };
            let mut dirs: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect();
            dirs.sort();
            for dir in dirs {
                let manifest_path = dir.join("package.json");
                if !manifest_path.is_file() {
                    continue;
                }
                match read_manifest(&manifest_path, &dir) {
                    Ok(manifest) => {
                        let id = manifest.id();
                        if seen.insert(id) {
                            out.push(InstalledExtension { manifest, path: dir });
                        }
                    }
                    Err(err) => {
                        // 单个扩展损坏不阻断整体扫描；记录最后一个错误供提示。
                        self.last_error = Some(err);
                    }
                }
            }
        }
        out.sort_by(|a, b| {
            a.manifest
                .display_name
                .to_lowercase()
                .cmp(&b.manifest.display_name.to_lowercase())
                .then(a.manifest.id().cmp(&b.manifest.id()))
        });
        self.installed = out;
        if !had_readable_root && self.installed.is_empty() {
            // 不把“目录不存在”当硬错误；仅在没有任何可读根时保持空状态。
            self.last_error = None;
        }
    }
}

fn read_manifest(path: &Path, dir: &Path) -> Result<ExtensionManifest, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("读取扩展清单失败 {}：{e}", path.display()))?;
    let v: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| format!("解析扩展清单失败 {}：{e}", path.display()))?;
    let obj = v
        .as_object()
        .ok_or_else(|| format!("扩展清单不是对象：{}", path.display()))?;

    let fallback_name = dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("extension")
        .to_string();
    let name = str_field(obj, "name").unwrap_or_else(|| fallback_name.clone());
    let publisher = str_field(obj, "publisher").unwrap_or_else(|| "unknown".to_string());
    let display_name = str_field(obj, "displayName").unwrap_or_else(|| name.clone());
    let description = str_field(obj, "description").unwrap_or_default();
    let version = str_field(obj, "version").unwrap_or_else(|| "0.0.0".to_string());

    Ok(ExtensionManifest {
        publisher,
        name,
        display_name,
        description,
        version,
    })
}

fn str_field(obj: &serde_json::Map<String, serde_json::Value>, key: &str) -> Option<String> {
    obj.get(key).and_then(|v| v.as_str()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// 默认用户扩展目录（`~/.wencode/extensions`）。
pub fn default_user_extensions_dir() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("WENCODE_EXTENSIONS_DIR") {
        let p = p.trim();
        if !p.is_empty() {
            return Some(PathBuf::from(p));
        }
    }
    let home = std::env::var("HOME").ok()?;
    Some(PathBuf::from(home).join(".wencode").join("extensions"))
}

/// 工作区扩展目录（`<workspace>/.wencode/extensions`）。
pub fn workspace_extensions_dir(workspace_root: &Path) -> PathBuf {
    workspace_root.join(".wencode").join("extensions")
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
    fn 扫描扩展清单() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("extensions");
        write(
            &root.join("hello").join("package.json"),
            r#"{"name":"hello","publisher":"demo","displayName":"Hello","description":"hi","version":"1.2.3"}"#,
        );
        // 缺字段时使用目录名/默认值
        write(&root.join("bare").join("package.json"), r#"{"description":"bare ext"}"#);
        // 无 package.json 的目录应忽略
        std::fs::create_dir_all(root.join("not-ext")).unwrap();

        let mut state = ExtensionsState::default();
        state.scan(vec![root]);
        assert_eq!(state.installed.len(), 2);
        // "bare" (display_name fallback to dir name) 排在 "Hello" 前
        assert_eq!(state.installed[0].manifest.display_name, "bare");
        assert_eq!(state.installed[0].manifest.name, "bare");
        assert_eq!(state.installed[0].manifest.description, "bare ext");
        assert_eq!(state.installed[1].manifest.id(), "demo.hello");
        assert_eq!(state.installed[1].manifest.version, "1.2.3");
    }
}
