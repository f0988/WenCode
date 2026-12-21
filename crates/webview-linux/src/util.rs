//! WebKitGTK 运行时探测与版本比较。

use webview_core::backend::Availability;

/// 首选的 WebKitGTK pkg-config 包名（WebKit2 API 4.1，对应 libsoup 3）。
pub const WEBKITGTK_PACKAGE: &str = "webkit2gtk-4.1";

/// 探测 WebKitGTK 运行时版本。
///
/// 优先通过 `pkg-config` 获取版本，其次查询 `ldconfig` 缓存；
/// 两者都不可用时，由于后端进程本身已经链接了 libwebkit2gtk，
/// 仍按“可用（版本未知）”返回。
pub fn detect_webkitgtk() -> Availability {
    match runtime_version() {
        Some(version) if version != "unknown" => Availability::Available {
            version: Some(version.clone()),
            detail: format!("WebKitGTK {version}（{WEBKITGTK_PACKAGE}）"),
        },
        Some(_) => Availability::Available {
            version: None,
            detail: "已通过 ldconfig 检测到 libwebkit2gtk（版本未知）".to_string(),
        },
        None => Availability::Available {
            version: None,
            detail: "WebKitGTK（进程已链接 libwebkit2gtk 运行时）".to_string(),
        },
    }
}

/// 获取 WebKitGTK 版本号；`"unknown"` 表示检测到库但无法读取版本。
pub fn runtime_version() -> Option<String> {
    for package in [WEBKITGTK_PACKAGE, "webkit2gtk-4.0"] {
        match std::process::Command::new("pkg-config")
            .args(["--modversion", package])
            .output()
        {
            Ok(output) if output.status.success() => {
                let version = String::from_utf8_lossy(&output.stdout).trim().to_string();
                if !version.is_empty() {
                    return Some(version);
                }
            }
            Ok(_) => {}
            // 系统没有 pkg-config，跳过。
            Err(_) => break,
        }
    }

    if let Ok(output) = std::process::Command::new("ldconfig").arg("-p").output() {
        if output.status.success() {
            let text = String::from_utf8_lossy(&output.stdout);
            let found = text
                .lines()
                .any(|line| line.contains("libwebkit2gtk-4.1.so") || line.contains("libwebkit2gtk-4.0.so"));
            if found {
                return Some("unknown".to_string());
            }
        }
    }
    None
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
        assert!(version_less("2.40.0", "2.42"));
        assert!(!version_less("2.42.1", "2.42"));
        assert!(!version_less("2.44", "2.42.0"));
        assert!(!version_less("2.42", "2.42.0"));
    }
}
