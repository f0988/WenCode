//! 扩展运行时的 IDE 侧快照。
//!
//! 该模块不包含 I/O：它只把 Node 扩展宿主通过 JSON-RPC 返回的清单、
//! 激活通知解释成可供界面展示和命令面板使用的状态。进程与 stdio 传输
//! 由平台层 `wencode-ide` 负责。

use serde_json::Value;

/// IDE 所知道的扩展宿主生命周期。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ExtensionHostStatus {
    #[default]
    Stopped,
    Starting,
    Running,
    Failed,
}

/// 清单中的一个命令贡献。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionCommand {
    pub command: String,
    pub title: String,
    pub category: Option<String>,
}

impl ExtensionCommand {
    /// 命令面板里使用的完整标题，例如「WenCode 示例: 插入当前时间」。
    pub fn palette_label(&self) -> String {
        match &self.category {
            Some(category) if !category.is_empty() => format!("{category}: {}", self.title),
            _ => self.title.clone(),
        }
    }
}

/// 单个已发现扩展的状态。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ExtensionStatus {
    #[default]
    Inactive,
    Activating,
    Active,
    Failed,
}

impl ExtensionStatus {
    pub fn from_wire(value: &str) -> Self {
        match value {
            "activating" => Self::Activating,
            "active" => Self::Active,
            "failed" => Self::Failed,
            _ => Self::Inactive,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Inactive => "未激活",
            Self::Activating => "正在激活…",
            Self::Active => "已激活",
            Self::Failed => "激活失败",
        }
    }

    pub fn is_active(self) -> bool {
        self == Self::Active
    }
}

/// 扩展清单和运行状态。字段与 Node 宿主 `extension/didChange` 中的
/// descriptor 对齐。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionInfo {
    pub id: String,
    pub name: String,
    pub publisher: Option<String>,
    pub version: String,
    pub display_name: String,
    pub description: String,
    pub status: ExtensionStatus,
    pub error: Option<String>,
    pub activation_events: Vec<String>,
    pub commands: Vec<ExtensionCommand>,
}

impl ExtensionInfo {
    pub fn display_name(&self) -> &str {
        if self.display_name.is_empty() {
            &self.id
        } else {
            &self.display_name
        }
    }

    fn from_descriptor(value: &Value) -> Option<Self> {
        let object = value.as_object()?;
        let id = object.get("id")?.as_str()?.trim();
        if id.is_empty() {
            return None;
        }
        let text = |key: &str| {
            object
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let status = object
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("inactive");
        let commands = object
            .get("commands")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| {
                        let obj = item.as_object()?;
                        let command = obj.get("command")?.as_str()?.to_string();
                        if command.is_empty() {
                            return None;
                        }
                        Some(ExtensionCommand {
                            command,
                            title: obj
                                .get("title")
                                .and_then(Value::as_str)
                                .unwrap_or("未命名命令")
                                .to_string(),
                            category: obj
                                .get("category")
                                .and_then(Value::as_str)
                                .map(str::to_string),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Some(Self {
            id: id.to_string(),
            name: text("name"),
            publisher: object
                .get("publisher")
                .and_then(Value::as_str)
                .map(str::to_string),
            version: text("version"),
            display_name: text("displayName"),
            description: text("description"),
            status: ExtensionStatus::from_wire(status),
            error: object
                .get("error")
                .and_then(Value::as_str)
                .map(str::to_string),
            activation_events: object
                .get("activationEvents")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default(),
            commands,
        })
    }
}

/// 从 `extensions/list` 响应体解析出的扩展列表。
pub fn parse_extension_list(text: &str) -> Result<Vec<ExtensionInfo>, String> {
    let value: Value = serde_json::from_str(text).map_err(|e| format!("无法解析扩展列表：{e}"))?;
    let items = value
        .get("extensions")
        .and_then(Value::as_array)
        .ok_or_else(|| "扩展列表响应缺少 extensions 数组".to_string())?;
    Ok(items.iter().filter_map(ExtensionInfo::from_descriptor).collect())
}

/// 扩展宿主在 IDE 里的完整状态。初始为 Stopped，收到列表后 loaded=true。
#[derive(Clone, Debug, Default)]
pub struct ExtensionsState {
    pub status: ExtensionHostStatus,
    pub loaded: bool,
    pub extensions: Vec<ExtensionInfo>,
    /// 最后一次宿主级错误（无法启动、协议失败、列表失败）。
    pub error: Option<String>,
}

impl ExtensionsState {
    pub fn new() -> Self {
        Self::default()
    }

    /// 发起一次新的宿主会话（可以作为失败后的重试）。
    pub fn begin_start(&mut self) {
        self.status = ExtensionHostStatus::Starting;
        self.loaded = false;
        self.extensions.clear();
        self.error = None;
    }

    /// 宿主启动失败或意外退出。旧清单已经不能代表可执行的能力。
    pub fn mark_failed(&mut self, message: impl Into<String>) {
        self.status = ExtensionHostStatus::Failed;
        self.loaded = false;
        self.extensions.clear();
        self.error = Some(message.into());
    }

    /// 应用 `extensions/list` 响应；失败信息来自 JSON-RPC error。
    pub fn apply_list_response(&mut self, result: Option<&str>, error: Option<&str>) -> Result<(), String> {
        // 能收到列表响应就说明宿主连接仍然存活；列表失败不应把状态卡在 Starting，
        // 否则刷新按钮无法再次发出请求。
        self.status = ExtensionHostStatus::Running;
        self.loaded = false;
        self.extensions.clear();
        if let Some(message) = error {
            let message = format!("获取扩展列表失败：{message}");
            self.error = Some(message.clone());
            return Err(message);
        }
        let Some(text) = result else {
            let message = "扩展列表响应没有 result".to_string();
            self.error = Some(message.clone());
            return Err(message);
        };
        let list = match parse_extension_list(text) {
            Ok(list) => list,
            Err(message) => {
                self.error = Some(message.clone());
                return Err(message);
            }
        };
        self.extensions = list;
        self.loaded = true;
        self.error = None;
        Ok(())
    }

    /// 应用 `extension/didChange` 通知（params.extension）。
    /// 返回 `Ok(false)` 表示通知格式不正确，调用方可以记录日志。
    pub fn apply_did_change(&mut self, params: &str) -> Result<bool, String> {
        let value: Value = serde_json::from_str(params).map_err(|e| format!("无法解析扩展状态通知：{e}"))?;
        let Some(descriptor) = value.get("extension") else {
            return Ok(false);
        };
        let Some(updated) = ExtensionInfo::from_descriptor(descriptor) else {
            return Ok(false);
        };
        if let Some(existing) = self.extensions.iter_mut().find(|item| item.id == updated.id) {
            *existing = updated;
        } else {
            self.extensions.push(updated);
        }
        Ok(true)
    }

    /// 按命令贡献 ID 查找所属扩展与命令。
    pub fn command(&self, command: &str) -> Option<(&ExtensionInfo, &ExtensionCommand)> {
        self.extensions
            .iter()
            .flat_map(|ext| ext.commands.iter().map(move |item| (ext, item)))
            .find(|(_, item)| item.command == command)
    }

    /// 所有扩展贡献的命令（按清单顺序）。
    pub fn commands(&self) -> impl Iterator<Item = (&ExtensionInfo, &ExtensionCommand)> {
        self.extensions
            .iter()
            .flat_map(|ext| ext.commands.iter().map(move |item| (ext, item)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = r#"{"extensions":[{"id":"wencode.demo","name":"demo","publisher":"wencode","version":"0.1.0","displayName":"演示","description":"说明","status":"inactive","activationEvents":["onCommand:wencode.demo.hello"],"commands":[{"command":"wencode.demo.hello","title":"问候","category":"示例"}]}]}"#;
    const ACTIVE: &str = r#"{"extension":{"id":"wencode.demo","name":"demo","publisher":"wencode","version":"0.1.0","displayName":"演示","description":"说明","status":"active","error":null,"activationEvents":["onCommand:wencode.demo.hello"],"commands":[{"command":"wencode.demo.hello","title":"问候","category":"示例"}]}}"#;

    #[test]
    fn parses_list_and_exposes_command_contributions() {
        let mut state = ExtensionsState::new();
        state.begin_start();
        state.apply_list_response(Some(LIST), None).unwrap();
        assert_eq!(state.status, ExtensionHostStatus::Running);
        assert!(state.loaded);
        assert_eq!(state.extensions.len(), 1);
        let ext = &state.extensions[0];
        assert_eq!(ext.display_name(), "演示");
        assert_eq!(ext.status, ExtensionStatus::Inactive);
        assert_eq!(ext.commands[0].palette_label(), "示例: 问候");
        let (owner, command) = state.command("wencode.demo.hello").unwrap();
        assert_eq!(owner.id, "wencode.demo");
        assert_eq!(command.title, "问候");
        assert_eq!(state.commands().count(), 1);
    }

    #[test]
    fn did_change_upserts_status_and_keeps_unknown_valid_extensions() {
        let mut state = ExtensionsState::new();
        state.apply_list_response(Some(LIST), None).unwrap();
        let changed = state.apply_did_change(ACTIVE).unwrap();
        assert!(changed);
        assert_eq!(state.extensions[0].status, ExtensionStatus::Active);
        let new_ext = r#"{"extension":{"id":"wencode.other","status":"failed","error":"boom"}}"#;
        assert!(state.apply_did_change(new_ext).unwrap());
        assert_eq!(state.extensions.len(), 2);
        assert_eq!(state.extensions[1].status, ExtensionStatus::Failed);
        assert_eq!(state.extensions[1].error.as_deref(), Some("boom"));
        assert!(!state.apply_did_change(r#"{"extension":{"status":"active"}}"#).unwrap());
    }

    #[test]
    fn list_failure_is_visible_and_retry_clears_it() {
        let mut state = ExtensionsState::new();
        state.apply_list_response(Some(LIST), None).unwrap();
        assert!(state.apply_list_response(None, Some("-32603: nope")).is_err());
        assert!(!state.loaded);
        assert!(state.extensions.is_empty());
        assert!(state.error.as_deref().unwrap().contains("nope"));
        assert_eq!(state.status, ExtensionHostStatus::Running);
        state.begin_start();
        assert_eq!(state.status, ExtensionHostStatus::Starting);
        assert!(state.error.is_none());
    }

    #[test]
    fn host_failure_discards_stale_and_rejects_malformed_list() {
        let mut state = ExtensionsState::new();
        assert!(state.apply_list_response(Some("{}"), None).is_err());
        assert!(!state.loaded);
        state.apply_list_response(Some(LIST), None).unwrap();
        assert!(state.apply_list_response(Some("{}"), None).is_err());
        assert_eq!(state.status, ExtensionHostStatus::Running);
        assert!(state.error.is_some());
        assert!(state.extensions.is_empty());
        assert!(state.apply_list_response(None, None).is_err());
        assert_eq!(state.status, ExtensionHostStatus::Running);
        assert!(state.error.as_deref().unwrap().contains("result"));
        state.apply_list_response(Some(LIST), None).unwrap();
        state.mark_failed("进程已退出");
        assert_eq!(state.status, ExtensionHostStatus::Failed);
        assert!(state.extensions.is_empty());
        assert!(state.error.is_some());
    }
}
