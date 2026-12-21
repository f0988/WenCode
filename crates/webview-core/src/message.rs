//! 消息模型与校验。
//!
//! Webview 与扩展宿主之间的消息必须：
//!
//! 1. 是合法 JSON；
//! 2. 不超过配置的体积上限；
//! 3. 嵌套深度受限，避免恶意页面用超深结构拖垮序列化；
//! 4. 不包含用于原型污染的特殊键名。
//!
//! 校验在**进入核心层之前**完成，平台后端只负责搬运字符串。

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{Result, WebviewError};

/// 单条 Webview 消息。
///
/// 载荷是任意 JSON 值，但经过 [`MessageGuard`] 校验，保证结构与体积可控。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct WebviewMessage(pub Value);

impl WebviewMessage {
    /// 从 JSON 值构造。
    pub fn new(value: Value) -> Self {
        Self(value)
    }

    /// 从 JSON 文本解析（会执行完整校验）。
    pub fn from_json_str(raw: &str, guard: &MessageGuard) -> Result<Self> {
        let value = guard.parse(raw)?;
        Ok(Self(value))
    }

    /// 序列化为紧凑 JSON 文本。
    pub fn to_json_string(&self) -> Result<String> {
        Ok(serde_json::to_string(&self.0)?)
    }

    /// 借用内部 JSON 值。
    pub fn value(&self) -> &Value {
        &self.0
    }

    /// 取出内部 JSON 值。
    pub fn into_value(self) -> Value {
        self.0
    }

    /// 顶层是否为对象。
    pub fn is_object(&self) -> bool {
        self.0.is_object()
    }

    /// 顶层键名（非对象时为空）。
    pub fn keys(&self) -> Vec<&str> {
        match &self.0 {
            Value::Object(map) => map.keys().map(String::as_str).collect(),
            _ => Vec::new(),
        }
    }
}

/// 来自页面的消息，附带来源信息用于校验。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PageMessage {
    /// 消息载荷。
    pub data: Value,
    /// 页面来源（`wencode-webview://<id>`），由后端从浏览器引擎读取，
    /// 而不是页面自报。
    pub origin: String,
}

impl PageMessage {
    /// 构造。
    pub fn new(data: Value, origin: impl Into<String>) -> Self {
        Self {
            data,
            origin: origin.into(),
        }
    }
}

/// 消息校验器。
#[derive(Clone, Copy, Debug)]
pub struct MessageGuard {
    /// 最大字节数。
    pub max_bytes: usize,
    /// 最大嵌套深度。
    pub max_depth: usize,
}

impl Default for MessageGuard {
    fn default() -> Self {
        Self {
            max_bytes: 8 * 1024 * 1024,
            max_depth: 64,
        }
    }
}

/// 用于原型污染的键名，出现即拒绝。
const FORBIDDEN_KEYS: [&str; 3] = ["__proto__", "constructor", "prototype"];

impl MessageGuard {
    /// 构造。
    pub fn new(max_bytes: usize, max_depth: usize) -> Self {
        Self {
            max_bytes,
            max_depth,
        }
    }

    /// 解析并校验 JSON 文本。
    pub fn parse(&self, raw: &str) -> Result<Value> {
        if raw.len() > self.max_bytes {
            return Err(WebviewError::QuotaExceeded(format!(
                "消息体积 {} 字节超过上限 {}",
                raw.len(),
                self.max_bytes
            )));
        }
        let value: Value = serde_json::from_str(raw)?;
        self.validate_value(&value, 0)?;
        Ok(value)
    }

    /// 校验已经解析好的值。
    pub fn validate_value(&self, value: &Value, depth: usize) -> Result<()> {
        if depth > self.max_depth {
            return Err(WebviewError::QuotaExceeded(format!(
                "消息嵌套深度超过上限 {}",
                self.max_depth
            )));
        }
        match value {
            Value::Object(map) => {
                for (key, child) in map {
                    if FORBIDDEN_KEYS.contains(&key.as_str()) {
                        return Err(WebviewError::Denied(format!("消息包含禁用键名 {key:?}")));
                    }
                    self.validate_value(child, depth + 1)?;
                }
            }
            Value::Array(items) => {
                for child in items {
                    self.validate_value(child, depth + 1)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// 校验并规范化来源：来源必须与 Webview 自身的虚拟源一致。
    pub fn check_origin(&self, origin: &str, expected: &str) -> Result<()> {
        // 浏览器可能把来源规范化为 `scheme://host` 或 `scheme://host/`，
        // 也允许 `null`（`about:blank` 初始文档），但绝不允许其他源。
        let normalized = origin.trim_end_matches('/');
        if normalized == expected.trim_end_matches('/') || normalized == "null" {
            Ok(())
        } else {
            Err(WebviewError::Denied(format!(
                "消息来源 {origin:?} 与 Webview 源 {expected:?} 不匹配"
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn 拒绝超大消息() {
        let guard = MessageGuard::new(16, 8);
        let err = guard.parse(r#"{"a":"0123456789012345678901234567890"}"#);
        assert!(matches!(err, Err(WebviewError::QuotaExceeded(_))));
    }

    #[test]
    fn 拒绝过深嵌套() {
        let guard = MessageGuard::new(4096, 3);
        let deep = json!({"a":{"b":{"c":{"d":1}}}});
        let err = guard.validate_value(&deep, 0);
        assert!(matches!(err, Err(WebviewError::QuotaExceeded(_))));
    }

    #[test]
    fn 拒绝原型污染键() {
        let guard = MessageGuard::default();
        let err = guard.parse(r#"{"__proto__":{"x":1}}"#);
        assert!(matches!(err, Err(WebviewError::Denied(_))));
    }

    #[test]
    fn 来源校验() {
        let guard = MessageGuard::default();
        assert!(guard
            .check_origin("wencode-webview://wv-1", "wencode-webview://wv-1")
            .is_ok());
        assert!(guard
            .check_origin("wencode-webview://wv-1/", "wencode-webview://wv-1")
            .is_ok());
        assert!(guard.check_origin("null", "wencode-webview://wv-1").is_ok());
        assert!(guard
            .check_origin("wencode-webview://wv-2", "wencode-webview://wv-1")
            .is_err());
    }

    #[test]
    fn 消息往返() {
        let msg = WebviewMessage::new(json!({"type":"ready","n":1}));
        let text = msg.to_json_string().unwrap();
        let back = WebviewMessage::from_json_str(&text, &MessageGuard::default()).unwrap();
        assert_eq!(msg, back);
        assert!(back.is_object());
        assert_eq!(back.keys(), vec!["n", "type"]);
    }
}
