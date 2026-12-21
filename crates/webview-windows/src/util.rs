//! Windows 平台小工具：字符串转换、PWSTR 释放、内存流构造、版本比较。

use std::ffi::c_void;
use std::path::Path;

use windows::core::{HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::HGLOBAL;
use windows::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal;
use windows::Win32::System::Com::{CoTaskMemFree, IStream, STREAM_SEEK_SET};

use webview2_com::Microsoft::Web::WebView2::Win32::GetAvailableCoreWebView2BrowserVersionString;

/// 构造 `HSTRING`。
pub(crate) fn hstr(value: impl AsRef<str>) -> HSTRING {
    HSTRING::from(value.as_ref())
}

/// 读取 WebView2 返回的 `PWSTR` 输出参数并释放其内存。
///
/// # Safety
/// `call` 必须写入一个由 `CoTaskMemAlloc` 分配的 UTF-16 字符串指针。
pub(crate) unsafe fn take_pwstr(
    mut call: impl FnMut(*mut PWSTR) -> windows::core::Result<()>,
) -> windows::core::Result<String> {
    let mut ptr = PWSTR::null();
    call(&mut ptr)?;
    if ptr.is_null() {
        return Ok(String::new());
    }
    let text = ptr.to_string().unwrap_or_default();
    CoTaskMemFree(Some(ptr.0 as *const c_void));
    Ok(text)
}

/// 把字节切片包装为 COM `IStream`，供 `CreateWebResourceResponse` 使用。
pub(crate) fn stream_from_bytes(bytes: &[u8]) -> windows::core::Result<IStream> {
    unsafe {
        let stream = CreateStreamOnHGlobal(HGLOBAL(std::ptr::null_mut()), true)?;
        let mut written = 0u32;
        let _ = stream.Write(
            bytes.as_ptr() as *const c_void,
            bytes.len() as u32,
            Some(&mut written),
        );
        stream.Seek(0, STREAM_SEEK_SET, None)?;
        Ok(stream)
    }
}

/// 检测 WebView2 Runtime 是否可用，返回版本号。
///
/// `folder` 对应固定版本运行时的安装目录；传 `None` 时检测 Evergreen Runtime。
pub(crate) fn detect_runtime(folder: Option<&Path>) -> Result<String, String> {
    let folder_h = folder.map(|p| hstr(p.to_string_lossy()));
    let folder_ptr = folder_h
        .as_ref()
        .map(|h| PCWSTR(h.as_ptr()))
        .unwrap_or(PCWSTR::null());
    let mut version = PWSTR::null();
    let result = unsafe { GetAvailableCoreWebView2BrowserVersionString(folder_ptr, &mut version) };
    match result {
        Ok(()) => {
            if version.is_null() {
                return Err("WebView2 Loader 返回了空版本号".into());
            }
            let text = unsafe { version.to_string() }.unwrap_or_default();
            unsafe { CoTaskMemFree(Some(version.0 as *const c_void)) };
            if text.is_empty() {
                Err("WebView2 Runtime 版本号为空".into())
            } else {
                Ok(text)
            }
        }
        Err(err) => Err(format!("未检测到 WebView2 Runtime：{err}")),
    }
}

/// 比较点分版本号：`a < b` 时返回 `true`。
pub(crate) fn version_less(a: &str, b: &str) -> bool {
    let parse = |s: &str| -> Vec<u64> {
        s.split('.')
            .map(|part| part.trim().parse::<u64>().unwrap_or(0))
            .collect()
    };
    let pa = parse(a);
    let pb = parse(b);
    for i in 0..pa.len().max(pb.len()) {
        let x = pa.get(i).copied().unwrap_or(0);
        let y = pb.get(i).copied().unwrap_or(0);
        if x != y {
            return x < y;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 版本比较() {
        assert!(version_less("120.0.0.0", "121.0.0.0"));
        assert!(version_less("120.0.0.0", "120.0.1.0"));
        assert!(!version_less("120.0.1.0", "120.0.1.0"));
        assert!(!version_less("130.0.0.0", "120.0.0.0"));
    }
}
