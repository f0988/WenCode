//! 命令表、菜单结构与模糊匹配（命令面板 / 快速打开共用）。

/// 可执行命令。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CommandId {
    /// 新建文本文件。
    NewFile,
    /// 打开文件对话框。
    OpenFile,
    /// 打开文件夹对话框。
    OpenFolder,
    /// 保存当前文件。
    Save,
    /// 另存为。
    SaveAs,
    /// 关闭当前编辑器。
    CloseTab,
    /// 退出应用。
    Quit,
    /// 撤销。
    Undo,
    /// 重做。
    Redo,
    /// 剪切。
    Cut,
    /// 复制。
    Copy,
    /// 粘贴。
    Paste,
    /// 全选。
    SelectAll,
    /// 删除当前行。
    DeleteLine,
    /// 在编辑器中查找。
    Find,
    /// 在编辑器中替换。
    Replace,
    /// 打开命令面板。
    ShowCommands,
    /// 打开快速打开文件面板。
    ShowFiles,
    /// 聚焦资源管理器。
    FocusExplorer,
    /// 聚焦搜索视图。
    FocusSearch,
    /// 聚焦源代码管理视图。
    FocusSourceControl,
    /// 聚焦运行和调试视图。
    FocusRunDebug,
    /// 聚焦扩展视图。
    FocusExtensions,
    /// 刷新已安装扩展列表。
    RefreshExtensions,
    /// 切换主侧栏。
    ToggleSidebar,
    /// 切换底部面板。
    TogglePanel,
    /// 切换终端面板。
    ToggleTerminal,
    /// 切换全屏。
    ToggleFullScreen,
    /// 启动调试（占位）。
    StartDebug,
    /// 显示关于对话框。
    About,
    /// 显示欢迎页。
    ShowWelcome,
    /// 全部保存。
    SaveAll,
    /// 重新打开关闭的编辑器。
    ReopenClosedEditor,
    /// 关闭其他编辑器。
    CloseOtherEditors,
    /// 关闭全部编辑器。
    CloseAllEditors,
    /// 关闭已保存的编辑器。
    CloseSavedEditors,
    /// 转到指定行 / 列。
    GotoLine,
    /// 更改语言模式。
    ChangeLanguage,
    /// 切换行注释。
    ToggleLineComment,
    /// 向下复制行。
    DuplicateLine,
    /// 上移行。
    MoveLineUp,
    /// 下移行。
    MoveLineDown,
    /// 放大编辑器字体。
    ZoomIn,
    /// 缩小编辑器字体。
    ZoomOut,
    /// 重置编辑器字体缩放。
    ZoomReset,
    /// 切换行尾序列（LF / CRLF）。
    ToggleEol,
}

/// 命令定义。
#[derive(Clone, Copy, Debug)]
pub struct CommandDef {
    /// 命令 ID。
    pub id: CommandId,
    /// 命令面板中显示的标题（含分类前缀）。
    pub title: &'static str,
    /// 快捷键展示文本（空串表示无）。
    pub keybinding: &'static str,
}

/// 全部命令（顺序即命令面板默认顺序）。
pub const COMMANDS: &[CommandDef] = &[
    CommandDef {
        id: CommandId::ShowCommands,
        title: "查看: 显示所有命令",
        keybinding: "Ctrl+Shift+P",
    },
    CommandDef {
        id: CommandId::ShowFiles,
        title: "查看: 转到文件...",
        keybinding: "Ctrl+P",
    },
    CommandDef {
        id: CommandId::NewFile,
        title: "文件: 新建文本文件",
        keybinding: "Ctrl+N",
    },
    CommandDef {
        id: CommandId::OpenFile,
        title: "文件: 打开文件...",
        keybinding: "Ctrl+O",
    },
    CommandDef {
        id: CommandId::OpenFolder,
        title: "文件: 打开文件夹...",
        keybinding: "Ctrl+K Ctrl+O",
    },
    CommandDef {
        id: CommandId::Save,
        title: "文件: 保存",
        keybinding: "Ctrl+S",
    },
    CommandDef {
        id: CommandId::SaveAs,
        title: "文件: 另存为...",
        keybinding: "Ctrl+Shift+S",
    },
    CommandDef {
        id: CommandId::CloseTab,
        title: "查看: 关闭编辑器",
        keybinding: "Ctrl+W",
    },
    CommandDef {
        id: CommandId::Quit,
        title: "文件: 退出",
        keybinding: "Alt+F4",
    },
    CommandDef {
        id: CommandId::Undo,
        title: "编辑: 撤销",
        keybinding: "Ctrl+Z",
    },
    CommandDef {
        id: CommandId::Redo,
        title: "编辑: 重做",
        keybinding: "Ctrl+Y",
    },
    CommandDef {
        id: CommandId::Cut,
        title: "编辑: 剪切",
        keybinding: "Ctrl+X",
    },
    CommandDef {
        id: CommandId::Copy,
        title: "编辑: 复制",
        keybinding: "Ctrl+C",
    },
    CommandDef {
        id: CommandId::Paste,
        title: "编辑: 粘贴",
        keybinding: "Ctrl+V",
    },
    CommandDef {
        id: CommandId::SelectAll,
        title: "编辑: 全选",
        keybinding: "Ctrl+A",
    },
    CommandDef {
        id: CommandId::DeleteLine,
        title: "编辑: 删除行",
        keybinding: "Ctrl+Shift+K",
    },
    CommandDef {
        id: CommandId::Find,
        title: "编辑: 查找",
        keybinding: "Ctrl+F",
    },
    CommandDef {
        id: CommandId::Replace,
        title: "编辑: 替换",
        keybinding: "Ctrl+H",
    },
    CommandDef {
        id: CommandId::FocusExplorer,
        title: "查看: 显示资源管理器",
        keybinding: "Ctrl+Shift+E",
    },
    CommandDef {
        id: CommandId::FocusSearch,
        title: "查看: 搜索",
        keybinding: "Ctrl+Shift+F",
    },
    CommandDef {
        id: CommandId::FocusSourceControl,
        title: "查看: 显示源代码管理",
        keybinding: "Ctrl+Shift+G",
    },
    CommandDef {
        id: CommandId::FocusRunDebug,
        title: "查看: 显示运行和调试",
        keybinding: "Ctrl+Shift+D",
    },
    CommandDef {
        id: CommandId::FocusExtensions,
        title: "查看: 显示扩展",
        keybinding: "Ctrl+Shift+X",
    },
    CommandDef {
        id: CommandId::RefreshExtensions,
        title: "扩展: 刷新已安装扩展",
        keybinding: "",
    },
    CommandDef {
        id: CommandId::ToggleSidebar,
        title: "查看: 切换主侧栏可见性",
        keybinding: "Ctrl+B",
    },
    CommandDef {
        id: CommandId::TogglePanel,
        title: "查看: 切换面板可见性",
        keybinding: "Ctrl+J",
    },
    CommandDef {
        id: CommandId::ToggleTerminal,
        title: "终端: 切换终端",
        keybinding: "Ctrl+`",
    },
    CommandDef {
        id: CommandId::ToggleFullScreen,
        title: "查看: 切换全屏",
        keybinding: "F11",
    },
    CommandDef {
        id: CommandId::StartDebug,
        title: "运行: 启动调试",
        keybinding: "F5",
    },
    CommandDef {
        id: CommandId::ShowWelcome,
        title: "帮助: 欢迎",
        keybinding: "",
    },
    CommandDef {
        id: CommandId::About,
        title: "帮助: 关于 WenCode",
        keybinding: "",
    },
    CommandDef {
        id: CommandId::SaveAll,
        title: "文件: 全部保存",
        keybinding: "Ctrl+K S",
    },
    CommandDef {
        id: CommandId::ReopenClosedEditor,
        title: "查看: 重新打开已关闭的编辑器",
        keybinding: "Ctrl+Shift+T",
    },
    CommandDef {
        id: CommandId::CloseOtherEditors,
        title: "查看: 关闭其他编辑器",
        keybinding: "",
    },
    CommandDef {
        id: CommandId::CloseAllEditors,
        title: "查看: 关闭所有编辑器",
        keybinding: "Ctrl+K W",
    },
    CommandDef {
        id: CommandId::CloseSavedEditors,
        title: "查看: 关闭已保存的编辑器",
        keybinding: "Ctrl+K U",
    },
    CommandDef {
        id: CommandId::GotoLine,
        title: "转到: 转到行/列...",
        keybinding: "Ctrl+G",
    },
    CommandDef {
        id: CommandId::ChangeLanguage,
        title: "查看: 更改语言模式",
        keybinding: "",
    },
    CommandDef {
        id: CommandId::ToggleLineComment,
        title: "编辑: 切换行注释",
        keybinding: "Ctrl+/",
    },
    CommandDef {
        id: CommandId::DuplicateLine,
        title: "编辑: 向下复制行",
        keybinding: "Shift+Alt+Down",
    },
    CommandDef {
        id: CommandId::MoveLineUp,
        title: "编辑: 上移行",
        keybinding: "Alt+Up",
    },
    CommandDef {
        id: CommandId::MoveLineDown,
        title: "编辑: 下移行",
        keybinding: "Alt+Down",
    },
    CommandDef {
        id: CommandId::ZoomIn,
        title: "查看: 放大编辑器字体",
        keybinding: "Ctrl+=",
    },
    CommandDef {
        id: CommandId::ZoomOut,
        title: "查看: 缩小编辑器字体",
        keybinding: "Ctrl+-",
    },
    CommandDef {
        id: CommandId::ZoomReset,
        title: "查看: 重置编辑器字体缩放",
        keybinding: "Ctrl+0",
    },
    CommandDef {
        id: CommandId::ToggleEol,
        title: "文件: 切换行尾序列",
        keybinding: "",
    },
];

/// 按 ID 查命令定义。
pub fn command_def(id: CommandId) -> &'static CommandDef {
    COMMANDS
        .iter()
        .find(|c| c.id == id)
        .unwrap_or(&COMMANDS[0])
}

/// 菜单项。
#[derive(Clone, Debug)]
pub enum MenuEntry {
    /// 可点击的命令项。
    Item {
        /// 菜单显示文字。
        label: &'static str,
        /// 触发的命令。
        command: CommandId,
        /// 右侧快捷键提示。
        shortcut: &'static str,
    },
    /// 分隔线。
    Separator,
}

/// 顶部菜单定义。
#[derive(Clone, Debug)]
pub struct MenuDef {
    /// 菜单标题。
    pub title: &'static str,
    /// 菜单项。
    pub entries: Vec<MenuEntry>,
}

fn item(label: &'static str, command: CommandId, shortcut: &'static str) -> MenuEntry {
    MenuEntry::Item {
        label,
        command,
        shortcut,
    }
}

/// 顶部菜单栏：文件 / 编辑 / 选择 / 查看 / 转到 / 运行 / 终端 / 帮助。
pub fn menus() -> Vec<MenuDef> {
    vec![
        MenuDef {
            title: "文件",
            entries: vec![
                item("新建文本文件", CommandId::NewFile, "Ctrl+N"),
                item("打开文件...", CommandId::OpenFile, "Ctrl+O"),
                item("打开文件夹...", CommandId::OpenFolder, "Ctrl+K Ctrl+O"),
                MenuEntry::Separator,
                item("保存", CommandId::Save, "Ctrl+S"),
                item("另存为...", CommandId::SaveAs, "Ctrl+Shift+S"),
                item("全部保存", CommandId::SaveAll, "Ctrl+K S"),
                MenuEntry::Separator,
                item("关闭编辑器", CommandId::CloseTab, "Ctrl+W"),
                item("关闭其他编辑器", CommandId::CloseOtherEditors, ""),
                item("关闭所有编辑器", CommandId::CloseAllEditors, "Ctrl+K W"),
                item("关闭已保存的编辑器", CommandId::CloseSavedEditors, "Ctrl+K U"),
                item("重新打开已关闭的编辑器", CommandId::ReopenClosedEditor, "Ctrl+Shift+T"),
                MenuEntry::Separator,
                item("切换行尾序列", CommandId::ToggleEol, ""),
                MenuEntry::Separator,
                item("退出", CommandId::Quit, "Alt+F4"),
            ],
        },
        MenuDef {
            title: "编辑",
            entries: vec![
                item("撤销", CommandId::Undo, "Ctrl+Z"),
                item("重做", CommandId::Redo, "Ctrl+Y"),
                MenuEntry::Separator,
                item("剪切", CommandId::Cut, "Ctrl+X"),
                item("复制", CommandId::Copy, "Ctrl+C"),
                item("粘贴", CommandId::Paste, "Ctrl+V"),
                MenuEntry::Separator,
                item("全选", CommandId::SelectAll, "Ctrl+A"),
                item("删除行", CommandId::DeleteLine, "Ctrl+Shift+K"),
                item("切换行注释", CommandId::ToggleLineComment, "Ctrl+/"),
                item("向下复制行", CommandId::DuplicateLine, "Shift+Alt+Down"),
                item("上移行", CommandId::MoveLineUp, "Alt+Up"),
                item("下移行", CommandId::MoveLineDown, "Alt+Down"),
                MenuEntry::Separator,
                item("查找", CommandId::Find, "Ctrl+F"),
                item("替换", CommandId::Replace, "Ctrl+H"),
            ],
        },
        MenuDef {
            title: "选择",
            entries: vec![
                item("全选", CommandId::SelectAll, "Ctrl+A"),
                MenuEntry::Separator,
                item("删除行", CommandId::DeleteLine, "Ctrl+Shift+K"),
            ],
        },
        MenuDef {
            title: "查看",
            entries: vec![
                item("显示所有命令", CommandId::ShowCommands, "Ctrl+Shift+P"),
                MenuEntry::Separator,
                item("资源管理器", CommandId::FocusExplorer, "Ctrl+Shift+E"),
                item("搜索", CommandId::FocusSearch, "Ctrl+Shift+F"),
                item("源代码管理", CommandId::FocusSourceControl, "Ctrl+Shift+G"),
                item("运行和调试", CommandId::FocusRunDebug, "Ctrl+Shift+D"),
                item("扩展", CommandId::FocusExtensions, "Ctrl+Shift+X"),
                MenuEntry::Separator,
                item("切换侧边栏", CommandId::ToggleSidebar, "Ctrl+B"),
                item("切换面板", CommandId::TogglePanel, "Ctrl+J"),
                item("切换终端", CommandId::ToggleTerminal, "Ctrl+`"),
                MenuEntry::Separator,
                item("全屏", CommandId::ToggleFullScreen, "F11"),
                MenuEntry::Separator,
                item("更改语言模式", CommandId::ChangeLanguage, ""),
                item("放大编辑器字体", CommandId::ZoomIn, "Ctrl+="),
                item("缩小编辑器字体", CommandId::ZoomOut, "Ctrl+-"),
                item("重置编辑器字体缩放", CommandId::ZoomReset, "Ctrl+0"),
            ],
        },
        MenuDef {
            title: "转到",
            entries: vec![
                item("转到文件...", CommandId::ShowFiles, "Ctrl+P"),
                item("转到行/列...", CommandId::GotoLine, "Ctrl+G"),
                item("更改语言模式", CommandId::ChangeLanguage, ""),
                MenuEntry::Separator,
                item("欢迎", CommandId::ShowWelcome, ""),
            ],
        },
        MenuDef {
            title: "运行",
            entries: vec![
                item("运行和调试", CommandId::FocusRunDebug, "Ctrl+Shift+D"),
                item("启动调试", CommandId::StartDebug, "F5"),
            ],
        },
        MenuDef {
            title: "终端",
            entries: vec![
                item("切换终端", CommandId::ToggleTerminal, "Ctrl+`"),
                item("切换面板", CommandId::TogglePanel, "Ctrl+J"),
            ],
        },
        MenuDef {
            title: "帮助",
            entries: vec![
                item("欢迎", CommandId::ShowWelcome, ""),
                item("显示所有命令", CommandId::ShowCommands, "Ctrl+Shift+P"),
                MenuEntry::Separator,
                item("关于 WenCode", CommandId::About, ""),
            ],
        },
    ]
}

/// 菜单索引常量。
pub mod menu_index {
    /// 文件。
    pub const FILE: usize = 0;
    /// 编辑。
    pub const EDIT: usize = 1;
    /// 选择。
    pub const SELECT: usize = 2;
    /// 查看。
    pub const VIEW: usize = 3;
    /// 转到。
    pub const GO: usize = 4;
    /// 运行。
    pub const RUN: usize = 5;
    /// 终端。
    pub const TERMINAL: usize = 6;
    /// 帮助。
    pub const HELP: usize = 7;
}

/// 模糊匹配：使用 `fuzzy-matcher` 的 Skim 算法（与 fzf / VS Code 快速打开同类的
/// 子序列打分：连续匹配、词首匹配得分更高）。空查询返回 `Some(0)`。
pub fn fuzzy_match(query: &str, target: &str) -> Option<i32> {
    use fuzzy_matcher::skim::SkimMatcherV2;
    use fuzzy_matcher::FuzzyMatcher;
    use std::sync::OnceLock;

    let query = query.trim();
    if query.is_empty() {
        return Some(0);
    }
    static MATCHER: OnceLock<SkimMatcherV2> = OnceLock::new();
    let matcher = MATCHER.get_or_init(|| SkimMatcherV2::default().ignore_case());
    matcher
        .fuzzy_match(target, query)
        .map(|score| score.clamp(i32::MIN as i64, i32::MAX as i64) as i32)
}

/// 命令面板过滤：按标题模糊匹配并排序。
pub fn filter_commands(query: &str) -> Vec<&'static CommandDef> {
    let mut matched: Vec<(i32, &'static CommandDef)> = COMMANDS
        .iter()
        .filter_map(|def| fuzzy_match(query, def.title).map(|score| (score, def)))
        .collect();
    if !query.trim().is_empty() {
        matched.sort_by(|a, b| b.0.cmp(&a.0));
    }
    matched.into_iter().map(|(_, def)| def).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 模糊匹配基础() {
        assert_eq!(fuzzy_match("", "任意"), Some(0));
        assert!(fuzzy_match("显示", "查看: 显示所有命令").is_some());
        assert!(fuzzy_match("示命", "查看: 显示所有命令").is_some());
        assert!(fuzzy_match("zzz", "查看: 显示所有命令").is_none());
        // 连续匹配得分高于分散匹配
        let a = fuzzy_match("save", "文件: save").unwrap();
        let b = fuzzy_match("sav", "s-a-v").unwrap();
        assert!(a > b);
    }

    #[test]
    fn 命令过滤与菜单完整() {
        let all = filter_commands("");
        assert_eq!(all.len(), COMMANDS.len());
        let filtered = filter_commands("终端");
        assert!(filtered.iter().any(|c| c.id == CommandId::ToggleTerminal));
        assert!(filtered.len() < all.len());

        let menus = menus();
        assert_eq!(menus.len(), 8);
        assert_eq!(menus[menu_index::FILE].title, "文件");
        assert_eq!(menus[menu_index::HELP].title, "帮助");
        // 菜单中引用的命令都在命令表中
        for menu in &menus {
            for entry in &menu.entries {
                if let MenuEntry::Item { command, .. } = entry {
                    assert!(COMMANDS.iter().any(|c| c.id == *command), "{command:?} 未登记");
                }
            }
        }
    }
}
