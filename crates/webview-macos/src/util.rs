//! macOS 版本探测与比较。

use webview_core::backend::Availability;

/// 当前 macOS 产品版本（`sw_vers -productVersion`）。
pub fn runtime_version() -> Option<String> {
    let output = std::process::Command::new("sw_vers")
        .arg("-productVersion")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let version = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if version.is_empty() {
        None
    } else {
        Some(version)
    }
}

/// 探测 WKWebView 是否可用。
///
/// 后端直接链接系统 WebKit 框架，因此只要进程能够加载，WKWebView 即可用；
/// 版本信息用于诊断展示与最低系统版本检查。
pub fn detect_wkwebview() -> Availability {
    match runtime_version() {
        Some(version) => Availability::Available {
            version: Some(version.clone()),
            detail: format!("WKWebView（macOS {version}，系统 WebKit 框架）"),
        },
        None => Availability::Available {
            version: None,
            detail: "WKWebView（系统 WebKit 框架）".to_string(),
        },
    }
}

/// 判断 `current` 是否低于 `minimum`（按点分隔的数字段比较）。
pub fn version_less(current: &str, minimum: &str) -> bool {
    let current = parse_version(current);
    let minimum = parse_version(minimum);
    if minimum.is_empty() {
        return false;
    }
    for index in 0..current.len().max(minimum.len()) {
        let a = current.get(index).copied().unwrap_or(0);
        let b = minimum.get(index).copied().unwrap_or(0);
        if a != b {
            return a < b;
        }
    }
    false
}

fn parse_version(version: &str) -> Vec<u64> {
    version
        .trim()
        .split(|c: char| !c.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .filter_map(|part| part.parse::<u64>().ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 版本比较() {
        assert!(version_less("12.6", "13.0"));
        assert!(!version_less("14.1", "13.0"));
        assert!(!version_less("13", "13.0.0"));
    }
}
