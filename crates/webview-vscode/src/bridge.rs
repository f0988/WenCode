//! VS Code 页面侧 API 兼容脚本（`acquireVsCodeApi`）。
//!
//! 该脚本由 [`WebviewManager::set_script_injector`] 注入到每个 Webview 文档的
//! `<head>` 中，对齐 VS Code 页面侧 API 的实际语义：
//!
//! * `acquireVsCodeApi()` 每个页面只能成功调用一次，重复调用会抛出异常；
//! * `postMessage(data)`：向扩展宿主发送消息；
//! * `getState()` / `setState(state)`：保存页面本地状态，页面恢复时由
//!   `window.__wencodeState` 提供初始值；
//! * `onMessage(handler)`：非标准便捷包装，等价于
//!   `window.addEventListener('message', e => handler(e.data))`。
//!
//! 页面 → 宿主的方向最终交给平台原生的消息通道（Windows 为 WebView2 的
//! `window.chrome.webview.postMessage`，其他平台由对应后端暴露等价函数）；
//! 宿主 → 页面由各后端调用 `window.__wencodeReceive(json)` 派发标准
//! `MessageEvent`。
//!
//! 注意：该脚本**不**暴露任何 Node、文件系统或任意宿主接口。

use std::sync::Arc;

use webview_core::manager::ScriptInjector;
use webview_core::security::SecurityPolicy;

/// 页面侧兼容脚本（ES5 语法，兼容所有平台的 Webview 引擎）。
pub const ACQUIRE_VSCODE_SCRIPT: &str = r#"(function () {
  if (window.__wencodeBridgeInstalled) { return; }
  window.__wencodeBridgeInstalled = true;

  var acquired = false;
  var state;
  if (typeof window.__wencodeState !== 'undefined') {
    state = window.__wencodeState;
    try { delete window.__wencodeState; } catch (e) {}
  }

  function postRaw(text) {
    try {
      if (window.chrome && window.chrome.webview && window.chrome.webview.postMessage) {
        window.chrome.webview.postMessage(text);
        return true;
      }
      if (window.webview && typeof window.webview.postMessage === 'function') {
        window.webview.postMessage(text);
        return true;
      }
    } catch (e) {
      try { console.error('[wencode] 无法投递页面消息', e); } catch (_) {}
    }
    return false;
  }

  var api = {
    postMessage: function (message) {
      var text;
      try {
        text = typeof message === 'string' ? message
             : (typeof message === 'object' ? JSON.stringify(message) : String(message));
      } catch (e) {
        text = String(message);
      }
      postRaw(text);
    },
    getState: function () {
      return state;
    },
    setState: function (newState) {
      state = newState;
      return newState;
    },
    onMessage: function (handler) {
      if (typeof handler !== 'function') { return; }
      window.addEventListener('message', function (event) {
        try { handler(event.data); } catch (e) {
          try { console.error('[wencode] 页面消息处理失败', e); } catch (_) {}
        }
      });
    }
  };

  window.acquireVsCodeApi = function () {
    if (acquired) {
      throw new Error('An instance of the VS Code API has already been acquired');
    }
    acquired = true;
    return api;
  };
})();"#;

/// 返回该文档需要注入的全部兼容脚本。
pub fn vscode_scripts() -> Vec<String> {
    vec![ACQUIRE_VSCODE_SCRIPT.to_string()]
}

/// 构造 [`WebviewManager::set_script_injector`] 需要的注入器。
///
/// 注入器不区分 Webview 实例：脚本内容与 ID 无关，所有实例安全共享。
pub fn vscode_script_injector() -> ScriptInjector {
    Arc::new(|_policy: &SecurityPolicy| vscode_scripts())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 脚本不暴露宿主对象() {
        assert!(ACQUIRE_VSCODE_SCRIPT.contains("acquireVsCodeApi"));
        assert!(!ACQUIRE_VSCODE_SCRIPT.contains("require("));
        assert!(!ACQUIRE_VSCODE_SCRIPT.contains("node:"));
    }

    #[test]
    fn 脚本实现状态与单次获取语义() {
        assert!(ACQUIRE_VSCODE_SCRIPT.contains("getState"));
        assert!(ACQUIRE_VSCODE_SCRIPT.contains("setState"));
        assert!(ACQUIRE_VSCODE_SCRIPT.contains("already been acquired"));
    }

    #[test]
    fn 注入器返回脚本() {
        let scripts = vscode_scripts();
        assert_eq!(scripts.len(), 1);
        assert!(scripts[0].starts_with("(function"));
    }
}
