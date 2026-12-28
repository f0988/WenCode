//! IDE 主界面状态机：标签页、资源管理器、搜索、命令面板、菜单、面板与输入事件处理。
//!
//! 这一层不依赖任何 GUI 库：平台层（egui）只需把窗口输入翻译成 [`InputEvent`]，
//! 执行返回的 [`Effect`]，再按 [`IdeApp`] 的公开状态绘制即可。

use std::path::{Path, PathBuf};

use crate::commands::{filter_commands, fuzzy_match, menu_index, menus, CommandId, MenuEntry};
use crate::app_find::{compute_find_matches, parse_goto};
use crate::document::{
    char_to_byte, col_at_units, prefix_units, Cursor, Document, Eol, Language,
    Selection,
};
use crate::host_link::{HostIn, HostLink};
use crate::layout::*;
use crate::syntax::HighlightCache;
use crate::terminal::{TerminalState, TerminalStatus};
use crate::theme::*;
use crate::workspace::{strip_verbatim, TreeRow, Workspace};

/// 光标闪烁周期（毫秒）。
pub const BLINK_INTERVAL_MS: u64 = 530;
/// 通知自动消失时间（毫秒）。
pub const TOAST_DURATION_MS: u64 = 4200;
const MAX_RECENT_FILES: usize = 10;
const MAX_OUTPUT_LINES: usize = 500;
const MAX_TOASTS: usize = 4;
const MAX_QUICK_OPEN_FILES: usize = 5000;

// ------------------------------------------------------------------ 基础枚举

/// 侧边栏视图。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SidebarView {
    /// 资源管理器。
    Explorer,
    /// 搜索。
    Search,
    /// 源代码管理。
    SourceControl,
    /// 运行和调试。
    RunDebug,
    /// 扩展。
    Extensions,
}

impl SidebarView {
    /// 全部视图（活动栏顺序）。
    pub const ALL: [SidebarView; 5] = [
        SidebarView::Explorer,
        SidebarView::Search,
        SidebarView::SourceControl,
        SidebarView::RunDebug,
        SidebarView::Extensions,
    ];

    /// 视图标题。
    pub fn title(self) -> &'static str {
        match self {
            SidebarView::Explorer => "资源管理器",
            SidebarView::Search => "搜索",
            SidebarView::SourceControl => "源代码管理",
            SidebarView::RunDebug => "运行和调试",
            SidebarView::Extensions => "扩展",
        }
    }
}

/// 底部面板标签。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PanelTab {
    /// 问题。
    Problems,
    /// 输出。
    Output,
    /// 调试控制台。
    DebugConsole,
    /// 终端。
    Terminal,
}

impl PanelTab {
    /// 全部标签。
    pub const ALL: [PanelTab; 4] = [
        PanelTab::Problems,
        PanelTab::Output,
        PanelTab::DebugConsole,
        PanelTab::Terminal,
    ];

    /// 标签标题。
    pub fn title(self) -> &'static str {
        match self {
            PanelTab::Problems => "问题",
            PanelTab::Output => "输出",
            PanelTab::DebugConsole => "调试控制台",
            PanelTab::Terminal => "终端",
        }
    }
}

/// 命令面板模式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaletteMode {
    /// `>` 命令模式。
    Commands,
    /// 文件名快速打开。
    Files,
    /// 转到行 / 列（`:行[:列]`）。
    GotoLine,
    /// 更改语言模式。
    Languages,
}

/// 鼠标按键。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    /// 左键。
    Left,
    /// 中键。
    Middle,
    /// 右键。
    Right,
}

/// 修饰键状态。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    /// Ctrl。
    pub ctrl: bool,
    /// Shift。
    pub shift: bool,
    /// Alt。
    pub alt: bool,
}

/// 逻辑按键。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// ←。
    Left,
    /// →。
    Right,
    /// ↑。
    Up,
    /// ↓。
    Down,
    /// Home。
    Home,
    /// End。
    End,
    /// PageUp。
    PageUp,
    /// PageDown。
    PageDown,
    /// Backspace。
    Backspace,
    /// Delete。
    Delete,
    /// Enter。
    Enter,
    /// Tab。
    Tab,
    /// Escape。
    Escape,
    /// F1。
    F1,
    /// F3（查找下一个；配合 Shift 为上一个）。
    F3,
    /// F11。
    F11,
    /// 字母键（仅带 Ctrl / Alt 时由平台层发送，`char` 为大写 ASCII 字母）。
    Letter(char),
    /// 反引号 / 波浪号键（`Ctrl+``）。
    Backquote,
    /// 斜杠键（`Ctrl+/`）。
    Slash,
    /// 等号键（`Ctrl+=`）。
    Equals,
    /// 减号键（`Ctrl+-`）。
    Minus,
    /// 数字 0 键（`Ctrl+0`）。
    Num0,
    /// F5（启动调试）。
    F5,
}

/// 光标形状。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorKind {
    /// 默认箭头。
    Default,
    /// 文本输入（I 形）。
    Text,
    /// 水平调整（列宽 / 侧边栏）。
    ResizeHorizontal,
    /// 垂直调整（面板高度）。
    ResizeVertical,
    /// 手型（可点击）。
    PointingHand,
}

/// 窗口控制按钮。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WindowControl {
    /// 最小化。
    Minimize,
    /// 最大化 / 还原。
    Maximize,
    /// 关闭。
    Close,
}

/// 标题栏右侧布局按钮。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TitleAction {
    /// 切换侧边栏。
    ToggleSidebar,
    /// 切换底部面板。
    TogglePanel,
}

/// 侧边栏可折叠分区。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SidebarSection {
    /// 工作区文件夹。
    Folder,
}

/// 状态栏条目。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StatusItem {
    /// 远程指示。
    Remote,
    /// Git 分支。
    Branch,
    /// 错误 / 警告计数。
    Problems,
    /// 行列位置。
    Cursor,
    /// 缩进。
    Indent,
    /// 编码。
    Encoding,
    /// 行尾。
    Eol,
    /// 语言模式。
    Language,
    /// 通知铃铛。
    Bell,
}

/// 关闭确认对话框选项。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ConfirmChoice {
    /// 保存后关闭。
    Save,
    /// 不保存直接关闭。
    DontSave,
    /// 取消。
    Cancel,
}

/// 欢迎页可点击动作。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WelcomeAction {
    /// 新建文件。
    NewFile,
    /// 打开文件。
    OpenFile,
    /// 打开文件夹。
    OpenFolder,
    /// 打开最近文件（索引）。
    Recent(usize),
}

/// 通知类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastKind {
    /// 普通提示。
    Info,
    /// 错误。
    Error,
}

/// 终端右键上下文菜单动作。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TerminalMenuAction {
    /// 复制当前选区文本。
    Copy,
    /// 请求平台层读取剪贴板并粘贴到终端。
    Paste,
    /// 选中当前可见终端内容。
    SelectAll,
    /// 清除文本选区。
    ClearSelection,
}

/// 终端右键上下文菜单的弹出位置。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TerminalContextMenu {
    /// 弹出锚点 x。
    pub x: f32,
    /// 弹出锚点 y。
    pub y: f32,
}

/// 终端右键菜单宽度。
pub const TERMINAL_MENU_WIDTH: f32 = 184.0;
/// 终端右键菜单单项高度。
pub const TERMINAL_MENU_ITEM_HEIGHT: f32 = 26.0;
/// 终端右键菜单内边距。
pub const TERMINAL_MENU_PADDING: f32 = 4.0;
/// 终端右键菜单项顺序。
pub const TERMINAL_MENU_ACTIONS: [TerminalMenuAction; 4] = [
    TerminalMenuAction::Copy,
    TerminalMenuAction::Paste,
    TerminalMenuAction::SelectAll,
    TerminalMenuAction::ClearSelection,
];

/// 鼠标命中目标。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Hit {
    /// 未命中任何控件。
    None,
    /// 标题栏空白区域（可拖拽窗口）。
    TitleBar,
    /// 菜单栏标题。
    MenuBarItem(usize),
    /// 下拉菜单项。
    MenuItem {
        /// 菜单索引。
        menu: usize,
        /// 菜单项索引（含分隔线占位）。
        item: usize,
    },
    /// 窗口控制按钮。
    WindowControl(WindowControl),
    /// 标题栏布局按钮。
    TitleAction(TitleAction),
    /// 活动栏视图图标。
    ActivityBarItem(SidebarView),
    /// 活动栏账户图标。
    ActivityBarAccount,
    /// 活动栏设置图标。
    ActivityBarSettings,
    /// 侧边栏右缘拖拽区。
    SidebarResize,
    /// 侧边栏分区标题。
    SidebarSection(SidebarSection),
    /// 资源管理器树行。
    ExplorerRow(usize),
    /// “打开文件夹”按钮。
    ExplorerOpenFolderButton,
    /// 侧边栏“...”动作按钮。
    ExplorerAction,
    /// 搜索输入框。
    SearchInput,
    /// 搜索“区分大小写”切换按钮。
    SearchCaseToggle,
    /// 搜索结果文件行。
    SearchFileRow(usize),
    /// 搜索结果匹配行。
    SearchMatchRow {
        /// 文件分组索引。
        file: usize,
        /// 匹配索引。
        matcher: usize,
    },
    /// 搜索清除按钮。
    SearchClear,
    /// 编辑器标签页。
    Tab {
        /// 标签索引。
        index: usize,
    },
    /// 标签页关闭 / 脏标记按钮。
    TabClose {
        /// 标签索引。
        index: usize,
    },
    /// 标签栏空白区域。
    TabBar,
    /// 标签栏右侧“...”按钮。
    EditorMore,
    /// 编辑器正文。
    Editor,
    /// 小地图。
    Minimap,
    /// 编辑器滚动条。
    Scrollbar,
    /// 面包屑。
    Breadcrumb,
    /// 底部面板标签。
    PanelTab(PanelTab),
    /// 底部面板关闭按钮。
    PanelClose,
    /// 底部面板最大化按钮。
    PanelMaximize,
    /// 底部面板上缘拖拽区。
    PanelResize,
    /// 底部面板内容区。
    PanelBody,
    /// 状态栏条目。
    StatusBar(StatusItem),
    /// 命令面板输入框。
    PaletteInput,
    /// 命令面板列表项（索引指向 `palette.items`）。
    PaletteItem {
        /// 条目索引。
        index: usize,
    },
    /// 欢迎页动作。
    WelcomeAction(WelcomeAction),
    /// 关闭确认对话框按钮。
    ConfirmButton(ConfirmChoice),
    /// 编辑器内查找输入框。
    FindInput,
    /// 编辑器内替换输入框。
    ReplaceInput,
    /// 查找“区分大小写”切换按钮。
    FindCaseToggle,
    /// 查找“全词匹配”切换按钮。
    FindWordToggle,
    /// 查找上一个匹配。
    FindPrev,
    /// 查找下一个匹配。
    FindNext,
    /// 展开 / 收起替换行。
    FindToggleReplace,
    /// 关闭查找浮层。
    FindClose,
    /// 替换当前匹配。
    FindReplaceOne,
    /// 全部替换。
    FindReplaceAll,
    /// 查找浮层空白区域。
    FindPanel,
    /// 侧边栏空白区域。
    SidebarBody,
    /// 模态遮罩（点击关闭浮层）。
    Overlay,
    /// 终端右键菜单项。
    TerminalMenuItem(TerminalMenuAction),
}

impl Hit {
    /// 命中目标对应的鼠标光标。
    pub fn cursor(&self) -> CursorKind {
        match self {
            Hit::Editor | Hit::PaletteInput | Hit::SearchInput | Hit::FindInput | Hit::ReplaceInput => {
                CursorKind::Text
            }
            Hit::SidebarResize => CursorKind::ResizeHorizontal,
            Hit::PanelResize => CursorKind::ResizeVertical,
            Hit::WindowControl(_)
            | Hit::TitleAction(_)
            | Hit::MenuBarItem(_)
            | Hit::MenuItem { .. }
            | Hit::ActivityBarItem(_)
            | Hit::ActivityBarAccount
            | Hit::ActivityBarSettings
            | Hit::SidebarSection(_)
            | Hit::ExplorerRow(_)
            | Hit::ExplorerOpenFolderButton
            | Hit::ExplorerAction
            | Hit::SearchCaseToggle
            | Hit::SearchFileRow(_)
            | Hit::SearchMatchRow { .. }
            | Hit::SearchClear
            | Hit::FindCaseToggle
            | Hit::FindWordToggle
            | Hit::FindPrev
            | Hit::FindNext
            | Hit::FindToggleReplace
            | Hit::FindClose
            | Hit::FindReplaceOne
            | Hit::FindReplaceAll
            | Hit::Tab { .. }
            | Hit::TabClose { .. }
            | Hit::EditorMore
            | Hit::PanelTab(_)
            | Hit::PanelClose
            | Hit::PanelMaximize
            | Hit::StatusBar(_)
            | Hit::PaletteItem { .. }
            | Hit::WelcomeAction(_)
            | Hit::ConfirmButton(_)
            | Hit::Breadcrumb
            | Hit::Minimap
            | Hit::TerminalMenuItem(_) => CursorKind::PointingHand,
            _ => CursorKind::Default,
        }
    }
}

/// 拖拽状态。
#[derive(Clone, Debug, PartialEq)]
pub enum DragState {
    /// 编辑器中拖选文本。
    Select {
        /// 拖选锚点。
        anchor: Cursor,
    },
    /// 终端中拖选文本。
    TerminalSelect {
        /// 选区锚点 `(行, 列)`。
        anchor: (usize, usize),
    },
    /// 拖动编辑器滚动条。
    Scrollbar {
        /// 按下点相对滑块顶部的偏移。
        grab: f32,
        /// 轨道顶部 y。
        track_y: f32,
        /// 轨道高度。
        track_h: f32,
        /// 滑块高度。
        thumb_h: f32,
        /// 最大滚动距离。
        max_scroll: f32,
    },
    /// 拖动侧边栏宽度。
    SidebarResize,
    /// 拖动底部面板高度。
    PanelResize,
    /// 拖动小地图。
    Minimap,
}

/// 平台层需要执行的副作用。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    /// 写入剪贴板。
    SetClipboard(String),
    /// 请求平台层读取系统剪贴板并粘贴（egui 随后会回传 Paste 事件）。
    RequestPaste,
    /// 弹出“打开文件”对话框。
    RequestOpenFile,
    /// 弹出“打开文件夹”对话框。
    RequestOpenFolder,
    /// 弹出“另存为”对话框（参数为建议文件名）。
    RequestSaveAs(String),
    /// 切换全屏。
    ToggleFullScreen,
    /// 最小化窗口。
    MinimizeWindow,
    /// 最大化 / 还原窗口。
    ToggleMaximizeWindow,
    /// 向扩展宿主 / Webview 宿主发送一帧 JSON-RPC 请求（已含 `Content-Length` 头）。
    HostSend(Vec<u8>),
    /// 在后台打开文件夹（目录扫描）。
    WorkspaceOpen {
        /// 目标路径。
        path: PathBuf,
        /// 请求序号（用于丢弃过期结果）。
        request_id: u64,
    },
    /// 在后台刷新工作区目录（保留展开状态）。
    WorkspaceRefresh {
        /// 工作区根目录。
        root: PathBuf,
        /// 需要恢复展开的目录路径。
        expanded: Vec<PathBuf>,
        /// 请求序号（用于丢弃过期结果）。
        request_id: u64,
    },
    /// 在后台执行全文搜索。
    WorkspaceSearch {
        /// 工作区根目录。
        root: PathBuf,
        /// 查询文本。
        query: String,
        /// 是否区分大小写。
        case_sensitive: bool,
        /// 最大匹配数。
        max_matches: usize,
        /// 请求序号（用于丢弃过期结果）。
        request_id: u64,
    },
    /// 启动终端 PTY 进程。
    TerminalSpawn {
        /// 初始列数。
        cols: u16,
        /// 初始行数。
        rows: u16,
        /// 工作目录。
        cwd: Option<PathBuf>,
    },
    /// 向终端 PTY 写入用户输入（或应答字节）。
    TerminalWrite(Vec<u8>),
    /// 终端尺寸变化，需要调整 PTY 窗口大小。
    TerminalResize {
        /// 新列数。
        cols: u16,
        /// 新行数。
        rows: u16,
    },
    /// 退出应用。
    Exit,
}

/// 输入事件（坐标与尺寸均为逻辑像素）。
#[derive(Clone, Debug)]
pub enum InputEvent {
    /// 鼠标移动。
    MouseMove {
        /// x。
        x: f32,
        /// y。
        y: f32,
    },
    /// 鼠标离开窗口。
    MouseLeave,
    /// 鼠标按下。
    MouseDown {
        /// x。
        x: f32,
        /// y。
        y: f32,
        /// 按键。
        button: MouseButton,
        /// 修饰键。
        modifiers: Modifiers,
        /// 连续点击次数（1 / 2 / 3）。
        clicks: u8,
    },
    /// 鼠标抬起。
    MouseUp {
        /// x。
        x: f32,
        /// y。
        y: f32,
        /// 按键。
        button: MouseButton,
        /// 修饰键。
        modifiers: Modifiers,
    },
    /// 滚轮。`delta_y` 为正表示向上滚，单位为逻辑像素。
    MouseWheel {
        /// x。
        x: f32,
        /// y。
        y: f32,
        /// 纵向滚动量。
        delta_y: f32,
        /// 横向滚动量。
        delta_x: f32,
        /// 修饰键。
        modifiers: Modifiers,
    },
    /// 按键（导航键、组合键）。
    Key {
        /// 按键。
        key: Key,
        /// 修饰键。
        modifiers: Modifiers,
    },
    /// 文本输入。
    Text(String),
    /// 粘贴文本。
    Paste(String),
    /// 窗口尺寸变化。
    Resize {
        /// 逻辑宽度。
        width: f32,
        /// 逻辑高度。
        height: f32,
    },
    /// 周期时钟（光标闪烁与通知过期）。
    Tick {
        /// 单调递增毫秒数。
        now_ms: u64,
    },
    /// 终端 PTY 输出字节。
    TerminalOutput(Vec<u8>),
    /// 终端进程退出（可选退出码）。
    TerminalExited(Option<i32>),
    /// 终端启动 / 通信错误。
    TerminalError(String),
    /// 后台打开文件夹完成。
    WorkspaceOpened {
        /// 请求序号。
        request_id: u64,
        /// 目标路径。
        path: PathBuf,
        /// 打开的工作区（失败时为错误信息）。
        result: Result<crate::workspace::Workspace, String>,
    },
    /// 后台刷新工作区目录完成。
    WorkspaceRefreshed {
        /// 请求序号。
        request_id: u64,
        /// 刷新后的工作区（失败时为错误信息）。
        result: Result<crate::workspace::Workspace, String>,
    },
    /// 后台全文搜索完成。
    WorkspaceSearchDone {
        /// 请求序号。
        request_id: u64,
        /// 查询文本。
        query: String,
        /// 是否区分大小写。
        case_sensitive: bool,
        /// 搜索结果。
        outcome: crate::workspace::SearchOutcome,
    },
}

// ------------------------------------------------------------------ 状态结构

/// 打开的编辑器标签页。
pub struct EditorTab {
    /// 文档。
    pub doc: Document,
    /// 语法高亮缓存。
    pub highlight: HighlightCache,
    /// 纵向滚动偏移（逻辑像素）。
    pub scroll_y: f32,
    /// 横向滚动偏移（逻辑像素）。
    pub scroll_x: f32,
}

/// 已关闭的编辑器快照（用于“重新打开已关闭的编辑器”）。
pub struct ClosedTab {
    /// 文档内容与状态。
    pub doc: Document,
    /// 关闭时的纵向滚动偏移。
    pub scroll_y: f32,
    /// 关闭时的横向滚动偏移。
    pub scroll_x: f32,
}

/// 资源管理器状态。
#[derive(Clone, Debug, Default)]
pub struct ExplorerState {
    /// 当前选中路径。
    pub selected: Option<PathBuf>,
    /// 树区域纵向滚动偏移。
    pub scroll_y: f32,
    /// 工作区文件夹分区是否展开。
    pub folder_expanded: bool,
    /// 扁平化后的可见树行缓存。
    pub rows: Vec<TreeRow>,
}

/// 搜索分组（按文件聚合）。
#[derive(Clone, Debug)]
pub struct SearchFileGroup {
    /// 文件路径。
    pub path: PathBuf,
    /// 文件名。
    pub name: String,
    /// 相对目录。
    pub rel_dir: String,
    /// 匹配列表。
    pub matches: Vec<crate::workspace::SearchMatch>,
    /// 是否折叠。
    pub collapsed: bool,
}

/// 搜索视图状态。
#[derive(Clone, Debug, Default)]
pub struct SearchState {
    /// 查询文本。
    pub query: String,
    /// 输入框是否聚焦。
    pub focused: bool,
    /// 是否区分大小写。
    pub case_sensitive: bool,
    /// 分组结果。
    pub groups: Vec<SearchFileGroup>,
    /// 是否已经执行过搜索。
    pub searched: bool,
    /// 是否因上限截断。
    pub truncated: bool,
    /// 结果区域滚动偏移。
    pub scroll_y: f32,
    /// 匹配总数。
    pub total_matches: usize,
    /// 最近一次发起的后台搜索请求序号。
    pub request_id: u64,
    /// 是否有后台搜索正在进行。
    pub pending: bool,
}

/// 查找 / 替换浮层中当前聚焦的输入框。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FindFocus {
    /// 未聚焦（键盘输入回到编辑器）。
    None,
    /// 查找输入框。
    Query,
    /// 替换输入框。
    Replace,
}

/// 编辑器内一处匹配（同一行内的字符列范围）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FindMatch {
    /// 行号（0 起始）。
    pub line: usize,
    /// 起始字符列（含）。
    pub start: usize,
    /// 结束字符列（不含）。
    pub end: usize,
}

/// 编辑器内查找 / 替换状态。
#[derive(Clone, Debug, Default)]
pub struct FindState {
    /// 浮层是否可见。
    pub open: bool,
    /// 是否展开替换行。
    pub show_replace: bool,
    /// 当前聚焦的输入框。
    pub focus: FindFocus,
    /// 查找文本。
    pub query: String,
    /// 替换文本。
    pub replacement: String,
    /// 是否区分大小写。
    pub case_sensitive: bool,
    /// 是否全词匹配。
    pub whole_word: bool,
    /// 当前标签页中的全部匹配。
    pub matches: Vec<FindMatch>,
    /// 当前匹配在 `matches` 中的索引。
    pub current: Option<usize>,
}

impl Default for FindFocus {
    fn default() -> Self {
        FindFocus::None
    }
}

/// 命令面板条目。
#[derive(Clone, Debug)]
pub struct PaletteItem {
    /// 主标题。
    pub label: String,
    /// 次要说明（文件模式下的目录）。
    pub detail: String,
    /// 右侧快捷键。
    pub keybinding: Option<String>,
    /// 对应命令（命令模式）。
    pub command: Option<CommandId>,
    /// 对应文件（文件模式）。
    pub path: Option<PathBuf>,
    /// 跳转行（0 起始）。
    pub line: Option<usize>,
    /// 跳转列（0 起始）。
    pub col: Option<usize>,
    /// 对应语言（更改语言模式）。
    pub language: Option<Language>,
}

/// 命令面板状态。
#[derive(Clone, Debug)]
pub struct PaletteState {
    /// 模式。
    pub mode: PaletteMode,
    /// 输入文本。
    pub query: String,
    /// 当前过滤结果。
    pub items: Vec<PaletteItem>,
    /// 文件模式下的全部候选文件。
    pub all_files: Vec<PathBuf>,
    /// 当前选中项。
    pub selected: usize,
    /// 列表滚动窗口起始索引。
    pub scroll: usize,
}

/// 通知条内容（由平台层用通知组件展示）。
#[derive(Clone, Debug)]
pub struct PendingToast {
    /// 文本。
    pub text: String,
    /// 类型。
    pub kind: ToastKind,
}

/// 关闭确认对话框状态。
#[derive(Clone, Debug)]
pub struct ConfirmState {
    /// 待关闭的标签索引。
    pub tab_index: usize,
    /// 提示文本。
    pub message: String,
}

/// 编辑器几何信息（渲染层与命中测试共用）。
#[derive(Clone, Debug)]
pub struct EditorGeometry {
    /// 编辑器正文区域。
    pub area: Rect,
    /// 行号栏宽度。
    pub gutter_w: f32,
    /// 第 0 列在屏幕上的 x 坐标（已含横向滚动）。
    pub text_left: f32,
    /// 文本可显示区域右边界。
    pub text_right: f32,
    /// 小地图矩形。
    pub minimap: Option<Rect>,
    /// 滚动条区域。
    pub scrollbar: Rect,
    /// 首个可见行。
    pub first_line: usize,
    /// 可见行数。
    pub visible_lines: usize,
    /// 行高。
    pub line_height: f32,
    /// 字符宽度。
    pub char_width: f32,
    /// 最大纵向滚动。
    pub max_scroll_y: f32,
    /// 最大横向滚动。
    pub max_scroll_x: f32,
    /// 总行数。
    pub total_lines: usize,
}

/// 资源管理器布局。
#[derive(Clone, Debug)]
pub struct ExplorerLayout {
    /// 侧边栏标题区。
    pub header: Rect,
    /// 文件夹分区标题。
    pub folder_header: Rect,
    /// 文件树行起始 y。
    pub rows_origin_y: f32,
    /// 文件树可视高度。
    pub rows_visible_h: f32,
    /// 空工作区时的“打开文件夹”按钮。
    pub open_folder_button: Option<Rect>,
}

/// 搜索结果行命中信息。
#[derive(Clone, Debug)]
pub struct SearchRowHit {
    /// 分组索引。
    pub group: usize,
    /// `Some` 表示匹配行，`None` 表示文件行。
    pub matcher: Option<usize>,
    /// 行矩形。
    pub rect: Rect,
}

/// 欢迎页布局。
#[derive(Clone, Debug)]
pub struct WelcomeLayout {
    /// 内容列左边。
    pub col_x: f32,
    /// 内容列宽度。
    pub col_w: f32,
    /// 标题区。
    pub title: Rect,
    /// 副标题区。
    pub subtitle: Rect,
    /// “开始”小标题。
    pub start_header: Rect,
    /// 按钮。
    pub buttons: Vec<(Rect, WelcomeAction)>,
    /// “最近打开”小标题。
    pub recent_header: Option<Rect>,
    /// 最近文件行。
    pub recents: Vec<(Rect, usize)>,
    /// “快捷方式”小标题。
    pub shortcuts_header: Rect,
    /// 快捷方式行（矩形、说明、按键）。
    pub shortcuts: Vec<(Rect, &'static str, &'static str)>,
}

// ------------------------------------------------------------------ 主状态

/// IDE 主界面状态机。
pub struct IdeApp {
    /// 窗口逻辑宽度。
    pub width: f32,
    /// 窗口逻辑高度。
    pub height: f32,
    /// 当前布局。
    pub layout: Layout,
    /// 工作区。
    pub workspace: Option<Workspace>,
    /// 打开的标签页。
    pub tabs: Vec<EditorTab>,
    /// 活动标签索引。
    pub active_tab: Option<usize>,
    /// 侧边栏视图。
    pub sidebar_view: SidebarView,
    /// 侧边栏是否可见。
    pub sidebar_visible: bool,
    /// 侧边栏宽度。
    pub sidebar_width: f32,
    /// 底部面板是否可见。
    pub panel_visible: bool,
    /// 底部面板高度。
    pub panel_height: f32,
    /// 当前面板标签。
    pub panel_tab: PanelTab,
    /// 资源管理器状态。
    pub explorer: ExplorerState,
    /// 搜索状态。
    pub search: SearchState,
    /// 最近一次打开工作区的后台请求序号。
    pub workspace_open_request: u64,
    /// 最近一次刷新工作区目录的后台请求序号。
    pub workspace_refresh_request: u64,
    /// 编辑器内查找 / 替换状态。
    pub find: FindState,
    /// 命令面板。
    pub palette: Option<PaletteState>,
    /// 打开的菜单索引。
    pub menu_open: Option<usize>,
    /// 关闭确认对话框。
    pub confirm: Option<ConfirmState>,
    /// 关于对话框是否可见。
    pub about_visible: bool,
    /// 待展示的通知队列（平台层取走后交给通知组件显示）。
    pub pending_toasts: Vec<PendingToast>,
    /// 输出面板日志。
    pub output_log: Vec<String>,
    /// 最近打开的文件。
    pub recent_files: Vec<PathBuf>,
    /// 当前悬停目标。
    pub hover: Option<Hit>,
    /// 当前拖拽状态。
    pub drag: Option<DragState>,
    /// 光标闪烁当前是否可见。
    pub blink_on: bool,
    /// 闪烁相位基准时间。
    pub blink_epoch_ms: u64,
    /// 最近一次时钟。
    pub now_ms: u64,
    /// 等宽字符宽度（由渲染层测量后写入）。
    pub char_width: f32,
    /// 行高。
    pub line_height: f32,
    /// 是否已写入真实字体度量。
    pub metrics_ready: bool,
    /// 最近鼠标位置。
    pub cursor_pos: (f32, f32),
    /// 编辑器字体缩放倍率。
    pub zoom: f32,
    /// 最近关闭的编辑器（后进先出，用于重新打开）。
    pub closed_tabs: Vec<ClosedTab>,
    /// 是否处于 Ctrl+K 和弦等待第二键状态。
    pub chord_k: bool,
    /// 扩展宿主桥接状态（JSON-RPC 2.0：请求序号、待回计数、宿主能力摘要）。
    pub host: HostLink,
    /// 集成终端状态。
    pub terminal: TerminalState,
    /// 终端右键上下文菜单（None 表示未打开）。
    pub terminal_menu: Option<TerminalContextMenu>,
    base_char_width: f32,
    base_line_height: f32,
    untitled_counter: u32,
    pending_bg_effects: Vec<Effect>,
}

impl IdeApp {
    /// 创建主界面状态。
    pub fn new(width: f32, height: f32) -> Self {
        let mut app = Self {
            width: width.max(200.0),
            height: height.max(120.0),
            layout: Layout::default(),
            workspace: None,
            tabs: Vec::new(),
            active_tab: None,
            sidebar_view: SidebarView::Explorer,
            sidebar_visible: true,
            sidebar_width: SIDEBAR_DEFAULT_WIDTH,
            panel_visible: false,
            panel_height: PANEL_DEFAULT_HEIGHT,
            panel_tab: PanelTab::Terminal,
            explorer: ExplorerState {
                selected: None,
                scroll_y: 0.0,
                folder_expanded: true,
                rows: Vec::new(),
            },
            search: SearchState::default(),
            workspace_open_request: 0,
            workspace_refresh_request: 0,
            find: FindState::default(),
            palette: None,
            menu_open: None,
            confirm: None,
            about_visible: false,
            pending_toasts: Vec::new(),
            output_log: Vec::new(),
            recent_files: Vec::new(),
            hover: None,
            drag: None,
            blink_on: true,
            blink_epoch_ms: 0,
            now_ms: 0,
            char_width: 8.0,
            line_height: EDITOR_LINE_HEIGHT,
            metrics_ready: false,
            cursor_pos: (0.0, 0.0),
            zoom: 1.0,
            closed_tabs: Vec::new(),
            chord_k: false,
            host: HostLink::new(),
            terminal: TerminalState::new(),
            terminal_menu: None,
            base_char_width: 8.0,
            base_line_height: EDITOR_LINE_HEIGHT,
            untitled_counter: 0,
            pending_bg_effects: Vec::new(),
        };
        app.log("WenCode 主界面已启动（原生跨平台 IDE 外壳）".to_string());
        app.relayout();
        app
    }

    /// 喂入从扩展宿主（`webview-host`）读到的字节，并把消息反映到界面状态。
    pub fn on_host_bytes(&mut self, chunk: &[u8], effects: &mut Vec<Effect>) {
        match self.host.feed(chunk) {
            Ok(inbox) => self.on_host_in(inbox, effects),
            Err(err) => self.log(format!("[扩展宿主] 帧解码失败：{err}")),
        }
    }

    /// 处理从扩展宿主收到的消息。
    pub fn on_host_in(&mut self, inbox: Vec<HostIn>, _effects: &mut Vec<Effect>) {
        for message in inbox {
            match message {
                HostIn::Response { id, result, error } => {
                    if let Some(err) = error {
                        self.log(format!("[扩展宿主] 请求 {id} 失败：{err}"));
                    } else {
                        if let Some(text) = result {
                            self.log(format!("[扩展宿主] 请求 {id} 结果：{text}"));
                        }
                    }
                }
                HostIn::Notification { method, params } => {
                    self.log(format!("[扩展宿主] 通知 {method}：{params}"));
                }
                HostIn::Unknown => {
                    self.log("[扩展宿主] 收到无法归类的消息".to_string());
                }
            }
        }
    }

    /// 写入渲染层测量的字体度量（等宽字符宽度与行高）。
    pub fn set_metrics(&mut self, char_width: f32, line_height: f32) {
        if char_width.is_finite() && (2.0..64.0).contains(&char_width) {
            self.base_char_width = char_width;
        }
        if line_height.is_finite() && (6.0..128.0).contains(&line_height) {
            self.base_line_height = line_height;
        }
        self.metrics_ready = true;
        self.apply_zoom();
    }

    /// 当前编辑器字号（已应用缩放）。
    pub fn editor_font_size(&self) -> f32 {
        EDITOR_FONT_SIZE * self.zoom
    }

    /// 缩放编辑器字体（`delta` 为倍率增量）。
    pub fn zoom_editor(&mut self, delta: f32) {
        self.zoom = (self.zoom + delta).clamp(0.6, 2.4);
        self.apply_zoom();
    }

    fn apply_zoom(&mut self) {
        self.char_width = self.base_char_width * self.zoom;
        self.line_height = self.base_line_height * self.zoom;
        self.relayout();
        self.clamp_scrolls();
    }

    /// 当前活动标签。
    pub fn active_tab(&self) -> Option<&EditorTab> {
        self.active_tab.and_then(|i| self.tabs.get(i))
    }

    /// 当前活动标签（可变）。
    pub fn active_tab_mut(&mut self) -> Option<&mut EditorTab> {
        self.active_tab.and_then(move |i| self.tabs.get_mut(i))
    }

    /// 重新计算布局并约束尺寸。
    pub fn relayout(&mut self) {
        let max_sidebar = (self.width - ACTIVITY_BAR_WIDTH - 320.0).max(SIDEBAR_MIN_WIDTH);
        self.sidebar_width = self
            .sidebar_width
            .clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH.min(max_sidebar));
        let max_panel = (self.height - TITLE_BAR_HEIGHT - STATUS_BAR_HEIGHT - 140.0).max(PANEL_MIN_HEIGHT);
        self.panel_height = self
            .panel_height
            .clamp(PANEL_MIN_HEIGHT, PANEL_MAX_HEIGHT.min(max_panel));
        self.layout = Layout::compute(
            self.width,
            self.height,
            self.sidebar_visible,
            self.sidebar_width,
            self.panel_visible,
            self.panel_height,
        );
    }

    /// 把各处滚动偏移约束在合法范围内。
    pub fn clamp_scrolls(&mut self) {
        let geo = self.editor_geometry();
        if let Some(idx) = self.active_tab {
            if let Some(tab) = self.tabs.get_mut(idx) {
                tab.scroll_y = tab.scroll_y.clamp(0.0, geo.max_scroll_y);
                tab.scroll_x = tab.scroll_x.clamp(0.0, geo.max_scroll_x);
            }
        }
        let max_explorer = self.max_explorer_scroll();
        self.explorer.scroll_y = self.explorer.scroll_y.clamp(0.0, max_explorer);
        let max_search = self.max_search_scroll();
        self.search.scroll_y = self.search.scroll_y.clamp(0.0, max_search);
    }

    // ------------------------------------------------------------ 日志与通知

    /// 追加一条输出日志。
    pub fn log(&mut self, line: String) {
        self.output_log.push(line);
        if self.output_log.len() > MAX_OUTPUT_LINES {
            let overflow = self.output_log.len() - MAX_OUTPUT_LINES;
            self.output_log.drain(0..overflow);
        }
    }

    /// 弹出普通通知。
    pub fn toast_info(&mut self, text: impl Into<String>) {
        self.push_toast(text.into(), ToastKind::Info);
    }

    /// 弹出错误通知。
    pub fn toast_error(&mut self, text: impl Into<String>) {
        let text = text.into();
        self.log(format!("错误：{text}"));
        self.push_toast(text, ToastKind::Error);
    }

    fn push_toast(&mut self, text: String, kind: ToastKind) {
        self.pending_toasts.push(PendingToast { text, kind });
        if self.pending_toasts.len() > MAX_TOASTS {
            let overflow = self.pending_toasts.len() - MAX_TOASTS;
            self.pending_toasts.drain(0..overflow);
        }
    }

    /// 取走待展示的通知（由平台层在每帧绘制前调用）。
    pub fn take_pending_toasts(&mut self) -> Vec<PendingToast> {
        std::mem::take(&mut self.pending_toasts)
    }

    fn push_recent(&mut self, path: &Path) {
        self.recent_files.retain(|p| p != path);
        self.recent_files.insert(0, path.to_path_buf());
        self.recent_files.truncate(MAX_RECENT_FILES);
    }

    fn reset_blink(&mut self) {
        self.blink_on = true;
        self.blink_epoch_ms = self.now_ms;
    }

    /// 距离下一次需要重绘的时间（毫秒），用于光标闪烁。
    pub fn ms_until_next_tick(&self) -> u64 {
        let blink = BLINK_INTERVAL_MS - (self.now_ms % BLINK_INTERVAL_MS);
        blink.clamp(16, BLINK_INTERVAL_MS)
    }

    /// 时钟推进：切换光标闪烁。返回 `(副作用, 是否需要重绘)`。
    pub fn tick(&mut self, now_ms: u64) -> (Vec<Effect>, bool) {
        self.now_ms = now_ms;
        let mut dirty = false;
        if now_ms / BLINK_INTERVAL_MS != self.blink_epoch_ms / BLINK_INTERVAL_MS {
            self.blink_on = !self.blink_on;
            self.blink_epoch_ms = now_ms;
            dirty = true;
        }
        (Vec::new(), dirty)
    }

    // ------------------------------------------------------------ 编辑器几何

    /// 计算当前活动标签的编辑器几何信息。
    pub fn editor_geometry(&self) -> EditorGeometry {
        let area = self.layout.editor;
        let tab = self.active_tab();
        let total_lines = tab.map(|t| t.doc.line_count()).unwrap_or(1).max(1);
        let digits = total_lines.to_string().len().max(2) as f32;
        let gutter_w = (digits * self.char_width + 26.0).max(46.0);
        let scrollbar = Rect::new(area.right() - SCROLLBAR_WIDTH, area.y, SCROLLBAR_WIDTH, area.h);
        let minimap = if area.w > 520.0 {
            Some(Rect::new(
                scrollbar.x - 4.0 - MINIMAP_WIDTH,
                area.y,
                MINIMAP_WIDTH,
                area.h,
            ))
        } else {
            None
        };
        let text_right = minimap.map(|m| m.x - 4.0).unwrap_or(scrollbar.x - 2.0);
        let text_left_base = area.x + gutter_w + 12.0;
        let visible_lines = ((area.h / self.line_height).ceil() as usize + 1).max(1);
        let (scroll_y, scroll_x) = tab.map(|t| (t.scroll_y, t.scroll_x)).unwrap_or((0.0, 0.0));
        let first_line = if scroll_y <= 0.0 {
            0
        } else {
            (scroll_y / self.line_height).floor() as usize
        };
        let content_h = total_lines as f32 * self.line_height + 8.0;
        let max_scroll_y = (content_h - area.h).max(0.0);
        let max_units = tab.map(|t| t.doc.max_line_units()).unwrap_or(0.0);
        let text_w = (text_right - text_left_base).max(50.0);
        let max_scroll_x = (max_units * self.char_width + 24.0 - text_w).max(0.0);
        EditorGeometry {
            area,
            gutter_w,
            text_left: text_left_base - scroll_x,
            text_right,
            minimap,
            scrollbar,
            first_line,
            visible_lines,
            line_height: self.line_height,
            char_width: self.char_width,
            max_scroll_y,
            max_scroll_x,
            total_lines,
        }
    }

    fn editor_pos_from_point(&self, geo: &EditorGeometry, x: f32, y: f32) -> Cursor {
        let Some(tab) = self.active_tab() else {
            return Cursor::default();
        };
        let line = ((y - geo.area.y + tab.scroll_y) / geo.line_height)
            .floor()
            .max(0.0) as usize;
        let line = line.min(tab.doc.line_count().saturating_sub(1));
        let units = (x - geo.text_left) / geo.char_width;
        let prefix = prefix_units(&tab.doc.line(line), TAB_SIZE);
        Cursor::new(line, col_at_units(&prefix, units))
    }

    // ------------------------------------------------------------ 资源管理器

    /// 重新生成可见树行缓存。
    fn refresh_rows(&mut self) {
        self.explorer.rows = self
            .workspace
            .as_ref()
            .map(|w| w.visible_rows())
            .unwrap_or_default();
    }

    /// 资源管理器布局（侧边栏可见时）。
    pub fn explorer_layout(&self) -> Option<ExplorerLayout> {
        let sidebar = self.layout.sidebar?;
        if self.sidebar_view != SidebarView::Explorer {
            return None;
        }
        let header = Rect::new(sidebar.x, sidebar.y, sidebar.w, SIDEBAR_HEADER_HEIGHT);
        let mut y = sidebar.y + SIDEBAR_HEADER_HEIGHT;
        let folder_header = Rect::new(sidebar.x, y, sidebar.w, SECTION_HEADER_HEIGHT);
        y += SECTION_HEADER_HEIGHT;
        let rows_visible_h = (sidebar.bottom() - y).max(0.0);
        let open_folder_button = if self.workspace.is_none() {
            Some(open_folder_button_rect(sidebar))
        } else {
            None
        };
        Some(ExplorerLayout {
            header,
            folder_header,
            rows_origin_y: y,
            rows_visible_h,
            open_folder_button,
        })
    }

    fn max_explorer_scroll(&self) -> f32 {
        let Some(el) = self.explorer_layout() else {
            return 0.0;
        };
        let content = if self.explorer.folder_expanded {
            self.explorer.rows.len() as f32 * ROW_HEIGHT
        } else {
            0.0
        };
        (content - el.rows_visible_h).max(0.0)
    }

    /// 搜索视图的行矩形（含滚动偏移）。
    pub fn search_row_rects(&self) -> Vec<SearchRowHit> {
        let Some(sidebar) = self.layout.sidebar else {
            return Vec::new();
        };
        if self.sidebar_view != SidebarView::Search {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut y = search_input_rect(sidebar).bottom() + SEARCH_RESULTS_OFFSET - self.search.scroll_y;
        for (gi, group) in self.search.groups.iter().enumerate() {
            out.push(SearchRowHit {
                group: gi,
                matcher: None,
                rect: Rect::new(sidebar.x, y, sidebar.w, ROW_HEIGHT),
            });
            y += ROW_HEIGHT;
            if !group.collapsed {
                for mi in 0..group.matches.len() {
                    out.push(SearchRowHit {
                        group: gi,
                        matcher: Some(mi),
                        rect: Rect::new(sidebar.x, y, sidebar.w, ROW_HEIGHT),
                    });
                    y += ROW_HEIGHT;
                }
            }
        }
        out
    }

    fn max_search_scroll(&self) -> f32 {
        let Some(sidebar) = self.layout.sidebar else {
            return 0.0;
        };
        if self.sidebar_view != SidebarView::Search {
            return 0.0;
        }
        let mut total = 0.0;
        for group in &self.search.groups {
            total += ROW_HEIGHT;
            if !group.collapsed {
                total += group.matches.len() as f32 * ROW_HEIGHT;
            }
        }
        let top = search_input_rect(sidebar).bottom() + SEARCH_RESULTS_OFFSET;
        let visible = (sidebar.bottom() - top).max(0.0);
        (total - visible).max(0.0)
    }

    // ------------------------------------------------------------ 状态栏 / 通知 / 欢迎页

    /// 状态栏左右两侧条目的矩形（从左到右）。
    pub fn status_item_rects(&self) -> (Vec<(StatusItem, Rect)>, Vec<(StatusItem, Rect)>) {
        let bar = self.layout.status_bar;
        let h = bar.h;
        let mut left = Vec::new();
        let mut x = bar.x + 2.0;
        left.push((StatusItem::Remote, Rect::new(x, bar.y, 26.0, h)));
        x += 26.0;
        if let Some(branch) = self.workspace.as_ref().and_then(|w| w.git_branch.clone()) {
            let w = 24.0 + estimate_text_width(&branch, 12.0) + 10.0;
            left.push((StatusItem::Branch, Rect::new(x, bar.y, w, h)));
            x += w;
        }
        left.push((StatusItem::Problems, Rect::new(x, bar.y, 58.0, h)));

        let mut right_rev: Vec<(StatusItem, Rect)> = Vec::new();
        let mut rx = bar.right() - 4.0;
        let push_right = |item: StatusItem, w: f32, rx: &mut f32, out: &mut Vec<(StatusItem, Rect)>| {
            *rx -= w;
            out.push((item, Rect::new(*rx, bar.y, w, h)));
        };
        push_right(StatusItem::Bell, 24.0, &mut rx, &mut right_rev);
        if let Some(tab) = self.active_tab() {
            let w = estimate_text_width(tab.doc.language.display_name(), 12.0) + 18.0;
            push_right(StatusItem::Language, w, &mut rx, &mut right_rev);
            let w = estimate_text_width(tab.doc.eol.as_str(), 12.0) + 18.0;
            push_right(StatusItem::Eol, w, &mut rx, &mut right_rev);
        } else {
            let w = estimate_text_width("LF", 12.0) + 18.0;
            push_right(StatusItem::Eol, w, &mut rx, &mut right_rev);
        }
        push_right(StatusItem::Encoding, estimate_text_width("UTF-8", 12.0) + 18.0, &mut rx, &mut right_rev);
        push_right(StatusItem::Indent, estimate_text_width("空格: 4", 12.0) + 18.0, &mut rx, &mut right_rev);
        if let Some(tab) = self.active_tab() {
            let text = format!("行 {}, 列 {}", tab.doc.cursor.line + 1, tab.doc.cursor.col + 1);
            let w = estimate_text_width(&text, 12.0) + 20.0;
            push_right(StatusItem::Cursor, w, &mut rx, &mut right_rev);
        }
        right_rev.reverse();
        (left, right_rev)
    }

    /// 欢迎页布局（无活动标签时）。
    pub fn welcome_layout(&self) -> WelcomeLayout {
        let area = self.layout.editor;
        let col_w = 440.0_f32.min((area.w - 64.0).max(240.0));
        let col_x = area.x + (area.w - col_w) / 2.0;
        let mut y = area.y + (area.h * 0.07).max(16.0);
        let title = Rect::new(col_x, y, col_w, 30.0);
        let subtitle = Rect::new(col_x, y + 34.0, col_w, 18.0);
        y += 34.0 + 18.0 + 22.0;
        let start_header = Rect::new(col_x, y, col_w, 22.0);
        y += 28.0;
        let btn_w = 320.0_f32.min(col_w);
        let mut buttons = Vec::new();
        for action in [WelcomeAction::NewFile, WelcomeAction::OpenFile, WelcomeAction::OpenFolder] {
            buttons.push((Rect::new(col_x, y, btn_w, 24.0), action));
            y += 26.0;
        }
        y += 14.0;
        let mut recent_header = None;
        let mut recents = Vec::new();
        if !self.recent_files.is_empty() {
            recent_header = Some(Rect::new(col_x, y, col_w, 22.0));
            y += 26.0;
            for i in 0..self.recent_files.len().min(8) {
                recents.push((Rect::new(col_x, y, col_w, 22.0), i));
                y += 24.0;
            }
            y += 12.0;
        }
        let shortcuts_header = Rect::new(col_x, y, col_w, 22.0);
        y += 26.0;
        let mut shortcuts = Vec::new();
        for (label, keys) in [
            ("显示所有命令", "Ctrl+Shift+P"),
            ("转到文件", "Ctrl+P"),
            ("打开文件", "Ctrl+O"),
            ("保存", "Ctrl+S"),
            ("切换侧边栏", "Ctrl+B"),
            ("切换面板", "Ctrl+J"),
        ] {
            shortcuts.push((Rect::new(col_x, y, col_w, 24.0), label, keys));
            y += 24.0;
        }
        WelcomeLayout {
            col_x,
            col_w,
            title,
            subtitle,
            start_header,
            buttons,
            recent_header,
            recents,
            shortcuts_header,
            shortcuts,
        }
    }

    /// 关闭确认对话框的三个按钮。
    pub fn confirm_button_rects(&self) -> Vec<(ConfirmChoice, Rect)> {
        let rect = confirm_rect(&self.layout);
        let h = 28.0;
        let y = rect.bottom() - 16.0 - h;
        let save = Rect::new(rect.right() - 16.0 - 76.0, y, 76.0, h);
        let dont = Rect::new(save.x - 8.0 - 88.0, y, 88.0, h);
        let cancel = Rect::new(dont.x - 8.0 - 68.0, y, 68.0, h);
        vec![
            (ConfirmChoice::Save, save),
            (ConfirmChoice::DontSave, dont),
            (ConfirmChoice::Cancel, cancel),
        ]
    }

    // ------------------------------------------------------------ 命中测试

    /// 计算某点命中的界面元素。
    pub fn hit_test(&self, x: f32, y: f32) -> Hit {
        // 1) 模态层
        if self.about_visible {
            return Hit::Overlay;
        }
        if self.confirm.is_some() {
            for (choice, rect) in self.confirm_button_rects() {
                if rect.contains(x, y) {
                    return Hit::ConfirmButton(choice);
                }
            }
            return Hit::Overlay;
        }
        if let Some(p) = &self.palette {
            let rows = p.items.len().min(PALETTE_MAX_VISIBLE).max(1);
            let prect = palette_rect(&self.layout, rows);
            if prect.contains(x, y) {
                if palette_input_rect(prect).contains(x, y) {
                    return Hit::PaletteInput;
                }
                for i in 0..rows {
                    if palette_item_rect(prect, i).contains(x, y) {
                        let index = p.scroll + i;
                        if index < p.items.len() {
                            return Hit::PaletteItem { index };
                        }
                        return Hit::Overlay;
                    }
                }
                return Hit::Overlay;
            }
            return Hit::Overlay;
        }
        if let Some(open) = self.menu_open {
            let menus = menus();
            if let Some(menu) = menus.get(open) {
                let titles: Vec<&str> = menus.iter().map(|m| m.title).collect();
                let title_rects = menu_title_rects(self.layout.title_bar, &titles);
                if let Some(anchor) = title_rects.get(open) {
                    let drop = menu_dropdown_rect(anchor.x, anchor.bottom(), &self.layout, &menu.entries);
                    let rects = menu_entry_rects(drop, &menu.entries);
                    for (i, r) in rects.iter().enumerate() {
                        if let Some(r) = r {
                            if r.contains(x, y) {
                                return Hit::MenuItem { menu: open, item: i };
                            }
                        }
                    }
                }
            }
            for (i, r) in menu_title_rects(self.layout.title_bar, &menus.iter().map(|m| m.title).collect::<Vec<_>>()).iter().enumerate() {
                if r.contains(x, y) {
                    return Hit::MenuBarItem(i);
                }
            }
            return Hit::Overlay;
        }
        // 终端右键菜单（模态）：命中菜单项或遮罩。
        if self.terminal_menu.is_some() {
            for (action, r) in self.terminal_menu_items() {
                if r.contains(x, y) {
                    return Hit::TerminalMenuItem(action);
                }
            }
            return Hit::Overlay;
        }

        // 2) 标题栏
        let tb = self.layout.title_bar;
        if tb.contains(x, y) {
            let (sb, pb, min, max, close) = title_bar_controls(tb);
            if sb.contains(x, y) {
                return Hit::TitleAction(TitleAction::ToggleSidebar);
            }
            if pb.contains(x, y) {
                return Hit::TitleAction(TitleAction::TogglePanel);
            }
            if min.contains(x, y) {
                return Hit::WindowControl(WindowControl::Minimize);
            }
            if max.contains(x, y) {
                return Hit::WindowControl(WindowControl::Maximize);
            }
            if close.contains(x, y) {
                return Hit::WindowControl(WindowControl::Close);
            }
            let menus = menus();
            let titles: Vec<&str> = menus.iter().map(|m| m.title).collect();
            for (i, r) in menu_title_rects(tb, &titles).iter().enumerate() {
                if r.contains(x, y) {
                    return Hit::MenuBarItem(i);
                }
            }
            return Hit::TitleBar;
        }

        // 4) 状态栏
        let (left, right) = self.status_item_rects();
        for (item, rect) in left.iter().chain(right.iter()) {
            if rect.contains(x, y) {
                return Hit::StatusBar(*item);
            }
        }

        // 5) 活动栏
        let ab = self.layout.activity_bar;
        if ab.contains(x, y) {
            let item_h = 48.0;
            let top_start = ab.y + 4.0;
            for (i, view) in SidebarView::ALL.iter().enumerate() {
                let r = Rect::new(ab.x, top_start + i as f32 * item_h, ab.w, item_h);
                if r.contains(x, y) {
                    return Hit::ActivityBarItem(*view);
                }
            }
            let settings = Rect::new(ab.x, ab.bottom() - 48.0, ab.w, 48.0);
            if settings.contains(x, y) {
                return Hit::ActivityBarSettings;
            }
            let account = Rect::new(ab.x, ab.bottom() - 96.0, ab.w, 48.0);
            if account.contains(x, y) {
                return Hit::ActivityBarAccount;
            }
            return Hit::None;
        }

        // 6) 侧边栏
        if let Some(sidebar) = self.layout.sidebar {
            if self.layout.sidebar_resize.contains(x, y) {
                return Hit::SidebarResize;
            }
            if sidebar.contains(x, y) {
                if y < sidebar.y + SIDEBAR_HEADER_HEIGHT {
                    return Hit::SidebarBody;
                }
                match self.sidebar_view {
                    SidebarView::Explorer => {
                        if let Some(el) = self.explorer_layout() {
                            if el.folder_header.contains(x, y) {
                                return Hit::SidebarSection(SidebarSection::Folder);
                            }
                            if let Some(btn) = el.open_folder_button {
                                if btn.contains(x, y) {
                                    return Hit::ExplorerOpenFolderButton;
                                }
                            }
                            if self.workspace.is_some()
                                && self.explorer.folder_expanded
                                && y >= el.rows_origin_y
                                && y < el.rows_origin_y + el.rows_visible_h
                            {
                                let rel = y - el.rows_origin_y + self.explorer.scroll_y;
                                let idx = (rel / ROW_HEIGHT).floor().max(0.0) as usize;
                                if idx < self.explorer.rows.len() {
                                    return Hit::ExplorerRow(idx);
                                }
                            }
                        }
                        return Hit::SidebarBody;
                    }
                    SidebarView::Search => {
                        if !self.search.query.is_empty() && search_clear_rect(sidebar).contains(x, y) {
                            return Hit::SearchClear;
                        }
                        if search_input_rect(sidebar).contains(x, y) {
                            return Hit::SearchInput;
                        }
                        if search_case_toggle_rect(sidebar).contains(x, y) {
                            return Hit::SearchCaseToggle;
                        }
                        for row in self.search_row_rects() {
                            if row.rect.contains(x, y) {
                                return match row.matcher {
                                    None => Hit::SearchFileRow(row.group),
                                    Some(m) => Hit::SearchMatchRow {
                                        file: row.group,
                                        matcher: m,
                                    },
                                };
                            }
                        }
                        return Hit::SidebarBody;
                    }
                    _ => return Hit::SidebarBody,
                }
            }
        }

        // 7) 底部面板
        if let Some(panel) = self.layout.panel {
            if self.layout.panel_resize.contains(x, y) {
                return Hit::PanelResize;
            }
            if panel.contains(x, y) {
                let header = self.layout.panel_header;
                if header.contains(x, y) {
                    let titles: Vec<&str> = PanelTab::ALL.iter().map(|t| t.title()).collect();
                    for (i, r) in panel_tab_rects(header, &titles).iter().enumerate() {
                        if r.contains(x, y) {
                            return Hit::PanelTab(PanelTab::ALL[i]);
                        }
                    }
                    if panel_close_rect(header).contains(x, y) {
                        return Hit::PanelClose;
                    }
                    if panel_maximize_rect(header).contains(x, y) {
                        return Hit::PanelMaximize;
                    }
                    return Hit::PanelBody;
                }
                return Hit::PanelBody;
            }
        }

        // 8) 编辑器区域
        let area = self.layout.editor_area;
        if area.contains(x, y) {
            let tab_bar = self.layout.tab_bar;
            if tab_bar.contains(x, y) {
                let titles: Vec<String> = self.tabs.iter().map(|t| t.doc.title.clone()).collect();
                let refs: Vec<&str> = titles.iter().map(String::as_str).collect();
                let limit = tab_bar.right() - TAB_ACTIONS_WIDTH;
                for (i, tr) in tab_rects(tab_bar, &refs).iter().enumerate() {
                    if tr.rect.x >= limit {
                        break;
                    }
                    if tr.close.contains(x, y) {
                        return Hit::TabClose { index: i };
                    }
                    if tr.rect.contains(x, y) {
                        return Hit::Tab { index: i };
                    }
                }
                let more = Rect::new(limit, tab_bar.y, TAB_ACTIONS_WIDTH, tab_bar.h);
                if more.contains(x, y) {
                    return Hit::EditorMore;
                }
                return Hit::TabBar;
            }
            if self.layout.breadcrumb.contains(x, y) {
                return Hit::Breadcrumb;
            }
            // 编辑器内查找 / 替换浮层（覆盖在编辑器右上角，优先于编辑器命中）
            if self.find.open && self.active_tab.is_some() {
                let fl = find_layout(self.layout.editor, self.find.show_replace);
                if fl.rect.contains(x, y) {
                    if fl.close.contains(x, y) {
                        return Hit::FindClose;
                    }
                    if fl.toggle_replace.contains(x, y) {
                        return Hit::FindToggleReplace;
                    }
                    if fl.find_input.contains(x, y) {
                        return Hit::FindInput;
                    }
                    if fl.case_toggle.contains(x, y) {
                        return Hit::FindCaseToggle;
                    }
                    if fl.word_toggle.contains(x, y) {
                        return Hit::FindWordToggle;
                    }
                    if fl.prev.contains(x, y) {
                        return Hit::FindPrev;
                    }
                    if fl.next.contains(x, y) {
                        return Hit::FindNext;
                    }
                    if let Some(r) = fl.replace_input {
                        if r.contains(x, y) {
                            return Hit::ReplaceInput;
                        }
                    }
                    if let Some(r) = fl.replace_one {
                        if r.contains(x, y) {
                            return Hit::FindReplaceOne;
                        }
                    }
                    if let Some(r) = fl.replace_all {
                        if r.contains(x, y) {
                            return Hit::FindReplaceAll;
                        }
                    }
                    return Hit::FindPanel;
                }
            }
            if self.layout.editor.contains(x, y) {
                if self.active_tab.is_none() {
                    let wl = self.welcome_layout();
                    for (rect, action) in &wl.buttons {
                        if rect.contains(x, y) {
                            return Hit::WelcomeAction(*action);
                        }
                    }
                    for (rect, idx) in &wl.recents {
                        if rect.contains(x, y) {
                            return Hit::WelcomeAction(WelcomeAction::Recent(*idx));
                        }
                    }
                    return Hit::None;
                }
                let geo = self.editor_geometry();
                if let Some(m) = geo.minimap {
                    if m.contains(x, y) {
                        return Hit::Minimap;
                    }
                }
                if geo.scrollbar.contains(x, y) {
                    return Hit::Scrollbar;
                }
                return Hit::Editor;
            }
            return Hit::None;
        }

        Hit::None
    }

    // ------------------------------------------------------------ 集成终端

    /// 终端正文字号（随编辑器缩放）。
    pub fn terminal_font_size(&self) -> f32 {
        TERMINAL_FONT_SIZE * self.zoom
    }

    /// 终端行高（随编辑器缩放）。
    pub fn terminal_line_height(&self) -> f32 {
        TERMINAL_LINE_HEIGHT * self.zoom
    }

    /// 终端等宽字符宽度（按字号比例换算）。
    pub fn terminal_char_width(&self) -> f32 {
        self.char_width * (TERMINAL_FONT_SIZE / EDITOR_FONT_SIZE)
    }

    /// 终端正文矩形（仅当底部面板显示终端标签时）。
    pub fn terminal_body_rect(&self) -> Option<Rect> {
        if !self.panel_visible || self.panel_tab != PanelTab::Terminal {
            return None;
        }
        let panel = self.layout.panel?;
        let header = self.layout.panel_header;
        let body = Rect::new(
            panel.x,
            header.bottom(),
            panel.w,
            (panel.bottom() - header.bottom()).max(0.0),
        );
        if body.w < 40.0 || body.h < 20.0 {
            None
        } else {
            Some(body)
        }
    }

    fn terminal_grid_for_body(&self, body: Rect) -> (u16, u16) {
        let char_w = self.terminal_char_width().max(1.0);
        let line_h = self.terminal_line_height().max(1.0);
        let usable_w = (body.w - TERMINAL_PAD_X * 2.0).max(char_w);
        let usable_h = (body.h - TERMINAL_PAD_Y * 2.0).max(line_h);
        let cols = (usable_w / char_w).floor().clamp(20.0, 400.0) as u16;
        let rows = (usable_h / line_h).floor().clamp(3.0, 200.0) as u16;
        (cols, rows)
    }

    /// 把屏幕坐标换算为终端视口内的单元格 `(行, 列)`；超出网格时夹取到边缘。
    fn terminal_cell_at(&self, x: f32, y: f32) -> Option<(usize, usize)> {
        let body = self.terminal_body_rect()?;
        let rows = self.terminal.emulator.visible_rows();
        if rows.is_empty() {
            return None;
        }
        let char_w = self.terminal_char_width().max(1.0);
        let line_h = self.terminal_line_height().max(1.0);
        let ox = body.x + TERMINAL_PAD_X;
        let oy = body.y + TERMINAL_PAD_Y;
        let row = ((y - oy) / line_h).floor();
        let row = row.clamp(0.0, (rows.len() - 1) as f32) as usize;
        let cols = rows[row].len().max(1);
        let col = ((x - ox) / char_w).floor();
        let col = col.clamp(0.0, (cols - 1) as f32) as usize;
        Some((row, col))
    }

    /// 终端右键菜单的矩形与各菜单项矩形（已夹取在窗口范围内）。
    fn terminal_menu_layout(
        &self,
    ) -> Option<(
        Rect,
        [(TerminalMenuAction, Rect); TERMINAL_MENU_ACTIONS.len()],
    )> {
        let menu = self.terminal_menu?;
        let height = TERMINAL_MENU_PADDING * 2.0
            + TERMINAL_MENU_ACTIONS.len() as f32 * TERMINAL_MENU_ITEM_HEIGHT;
        let x = menu.x.clamp(0.0, (self.width - TERMINAL_MENU_WIDTH).max(0.0));
        let y = menu.y.clamp(0.0, (self.height - height).max(0.0));
        let rect = Rect::new(x, y, TERMINAL_MENU_WIDTH, height);
        let items = std::array::from_fn(|i| {
            let r = Rect::new(
                x + TERMINAL_MENU_PADDING,
                y + TERMINAL_MENU_PADDING + i as f32 * TERMINAL_MENU_ITEM_HEIGHT,
                TERMINAL_MENU_WIDTH - TERMINAL_MENU_PADDING * 2.0,
                TERMINAL_MENU_ITEM_HEIGHT,
            );
            (TERMINAL_MENU_ACTIONS[i], r)
        });
        Some((rect, items))
    }

    /// 当前终端右键菜单的外框矩形（未打开时为 None）。
    pub fn terminal_menu_rect(&self) -> Option<Rect> {
        self.terminal_menu_layout().map(|(rect, _)| rect)
    }

    /// 当前终端右键菜单各项的矩形（未打开时为空）。
    pub fn terminal_menu_items(&self) -> Vec<(TerminalMenuAction, Rect)> {
        self.terminal_menu_layout()
            .map(|(_, items)| items.to_vec())
            .unwrap_or_default()
    }

    /// 指定菜单动作当前是否可用。
    pub fn terminal_menu_enabled(&self, action: TerminalMenuAction) -> bool {
        match action {
            TerminalMenuAction::Copy | TerminalMenuAction::ClearSelection => {
                !self.terminal.selected_text.is_empty()
            }
            TerminalMenuAction::Paste => self.terminal.is_running(),
            TerminalMenuAction::SelectAll => self
                .terminal
                .emulator
                .visible_rows()
                .iter()
                .any(|row| row.iter().any(|cell| cell.ch != ' ' && cell.ch != '\0')),
        }
    }

    /// 执行终端右键菜单动作；副作用写入 `effects`。
    fn apply_terminal_menu_action(
        &mut self,
        action: TerminalMenuAction,
        effects: &mut Vec<Effect>,
    ) {
        match action {
            TerminalMenuAction::Copy => {
                if !self.terminal.selected_text.is_empty() {
                    effects.push(Effect::SetClipboard(self.terminal.selected_text.clone()));
                }
            }
            TerminalMenuAction::Paste => {
                if self.terminal.is_running() {
                    effects.push(Effect::RequestPaste);
                }
            }
            TerminalMenuAction::SelectAll => {
                let rows = self.terminal.emulator.visible_rows();
                if let Some(last_row) = rows
                    .iter()
                    .rposition(|row| row.iter().any(|cell| cell.ch != ' ' && cell.ch != '\0'))
                {
                    let last_col = rows[last_row].len().saturating_sub(1);
                    self.terminal.set_selection((0, 0), (last_row, last_col));
                }
            }
            TerminalMenuAction::ClearSelection => {
                self.terminal.clear_selection();
            }
        }
    }

    /// 终端当前是否应独占键盘输入。
    fn terminal_captures_keyboard(&self) -> bool {
        self.terminal.focused && self.terminal_body_rect().is_some()
    }

    /// 根据当前面板布局同步终端尺寸；首次显示终端时请求平台层启动 PTY。
    fn sync_terminal(&mut self, effects: &mut Vec<Effect>) {
        let Some(body) = self.terminal_body_rect() else {
            self.terminal.focused = false;
            self.terminal_menu = None;
            return;
        };
        let (cols, rows) = self.terminal_grid_for_body(body);
        match self.terminal.status {
            TerminalStatus::NotStarted => {
                self.terminal.cols = cols;
                self.terminal.rows = rows;
                self.terminal
                    .emulator
                    .resize(cols as usize, rows as usize);
                self.terminal.status = TerminalStatus::Running;
                let cwd = self.workspace.as_ref().map(|w| w.root.clone());
                effects.push(Effect::TerminalSpawn { cols, rows, cwd });
            }
            TerminalStatus::Running => {
                if cols != self.terminal.cols || rows != self.terminal.rows {
                    self.terminal.cols = cols;
                    self.terminal.rows = rows;
                    self.terminal
                        .emulator
                        .resize(cols as usize, rows as usize);
                    self.terminal.clear_selection();
                    effects.push(Effect::TerminalResize { cols, rows });
                }
            }
            TerminalStatus::Exited(_) | TerminalStatus::Failed(_) => {}
        }
    }

    fn handle_terminal_key(&mut self, key: Key, modifiers: Modifiers) -> Vec<Effect> {
        let mut effects = Vec::new();
        // 终端聚焦时仍保留少数全局快捷键。
        if modifiers.ctrl && !modifiers.alt && key == Key::Backquote {
            return self.execute_command(CommandId::ToggleTerminal);
        }
        if key == Key::F11 {
            return self.execute_command(CommandId::ToggleFullScreen);
        }
        if key == Key::F1
            || (modifiers.ctrl
                && modifiers.shift
                && matches!(key, Key::Letter('P')))
        {
            self.open_palette(PaletteMode::Commands);
            return effects;
        }

        // 进程未运行：Enter 重新启动终端，其余按键消费掉。
        if !self.terminal.is_running() {
            if key == Key::Enter {
                self.terminal.emulator.reset();
                self.terminal.status = TerminalStatus::NotStarted;
                self.terminal.focused = true;
                self.terminal.clear_selection();
            }
            return effects;
        }

        // Ctrl+C / Ctrl+Shift+C：有选区时复制，无选区时 Ctrl+C 仍发送中断信号。
        if modifiers.ctrl && !modifiers.alt && key == Key::Letter('C') {
            if !self.terminal.selected_text.is_empty() {
                let text = self.terminal.selected_text.clone();
                effects.push(Effect::SetClipboard(text));
                return effects;
            }
            if modifiers.shift {
                // Ctrl+Shift+C 在无选区时保持静默，避免向 shell 发送 SIGINT。
                return effects;
            }
        }

        // Shift+PageUp / PageDown 浏览滚动历史，不发给 shell。
        if modifiers.shift && matches!(key, Key::PageUp | Key::PageDown) {
            let step = (self.terminal.rows as usize / 2).max(1);
            if key == Key::PageUp {
                self.terminal.emulator.scroll_view_up(step);
            } else {
                self.terminal.emulator.scroll_view_down(step);
            }
            self.terminal.clear_selection();
            return effects;
        }

        let ctrl = modifiers.ctrl;
        let shift = modifiers.shift;
        let alt = modifiers.alt;
        let app_cursor = self.terminal.emulator.app_cursor_keys();
        let mod_code = 1 + (shift as u8) + ((alt as u8) << 1) + ((ctrl as u8) << 2);

        let mut out: Vec<u8> = Vec::new();
        match key {
            Key::Left | Key::Right | Key::Up | Key::Down | Key::Home | Key::End => {
                let final_byte = match key {
                    Key::Up => b'A',
                    Key::Down => b'B',
                    Key::Right => b'C',
                    Key::Left => b'D',
                    Key::Home => b'H',
                    _ => b'F',
                };
                if ctrl || shift || alt {
                    let seq = format!("\x1b[1;{}{}", mod_code, final_byte as char);
                    out.extend_from_slice(seq.as_bytes());
                } else if app_cursor {
                    out.extend_from_slice(&[0x1b, b'O', final_byte]);
                } else {
                    out.extend_from_slice(&[0x1b, b'[', final_byte]);
                }
            }
            Key::Enter => {
                if alt {
                    out.push(0x1b);
                }
                out.push(b'\r');
            }
            Key::Backspace => {
                if alt {
                    out.push(0x1b);
                }
                out.push(0x7f);
            }
            Key::Tab => {
                if shift {
                    out.extend_from_slice(b"\x1b[Z");
                } else {
                    if alt {
                        out.push(0x1b);
                    }
                    out.push(b'\t');
                }
            }
            Key::Escape => out.push(0x1b),
            Key::Delete => {
                if ctrl || shift || alt {
                    let seq = format!("\x1b[3;{}~", mod_code);
                    out.extend_from_slice(seq.as_bytes());
                } else {
                    out.extend_from_slice(b"\x1b[3~");
                }
            }
            Key::PageUp => {
                if ctrl || alt {
                    let seq = format!("\x1b[5;{}~", mod_code);
                    out.extend_from_slice(seq.as_bytes());
                } else {
                    out.extend_from_slice(b"\x1b[5~");
                }
            }
            Key::PageDown => {
                if ctrl || alt {
                    let seq = format!("\x1b[6;{}~", mod_code);
                    out.extend_from_slice(seq.as_bytes());
                } else {
                    out.extend_from_slice(b"\x1b[6~");
                }
            }
            Key::F3 => out.extend_from_slice(b"\x1bOR"),
            Key::F5 => out.extend_from_slice(b"\x1b[15~"),
            Key::Letter(ch) => {
                if ctrl {
                    if alt {
                        out.push(0x1b);
                    }
                    let code = (ch.to_ascii_uppercase() as u8) & 0x1f;
                    out.push(code);
                } else if alt {
                    out.push(0x1b);
                    out.push(ch.to_ascii_lowercase() as u8);
                } else {
                    out.push(ch as u8);
                }
            }
            Key::Slash if ctrl && !alt => out.push(0x1f),
            _ => {}
        }
        if !out.is_empty() {
            self.terminal.emulator.scroll_to_bottom();
            self.terminal.clear_selection();
            effects.push(Effect::TerminalWrite(out));
        }
        effects
    }

    // ------------------------------------------------------------ 事件入口

    /// 处理一个输入事件，返回需要平台层执行的副作用。
    pub fn handle(&mut self, event: InputEvent) -> Vec<Effect> {
        let mut effects = Vec::new();
        match event {
            InputEvent::Resize { width, height } => {
                self.width = width.max(200.0);
                self.height = height.max(120.0);
                self.relayout();
                self.clamp_scrolls();
            }
            InputEvent::MouseMove { x, y } => {
                self.cursor_pos = (x, y);
                if let Some(drag) = self.drag.clone() {
                    self.handle_drag_move(x, y, &drag);
                }
                let hit = self.hit_test(x, y);
                self.hover = if hit == Hit::None { None } else { Some(hit) };
            }
            InputEvent::MouseLeave => {
                self.hover = None;
            }
            InputEvent::MouseDown {
                x,
                y,
                button,
                modifiers,
                clicks,
            } => {
                self.cursor_pos = (x, y);
                self.chord_k = false;
                self.reset_blink();
                effects.extend(self.handle_mouse_down(x, y, button, modifiers, clicks));
            }
            InputEvent::MouseUp { .. } => {
                self.drag = None;
            }
            InputEvent::MouseWheel {
                x,
                y,
                delta_y,
                delta_x,
                modifiers,
            } => {
                self.handle_wheel(x, y, delta_y, delta_x, modifiers);
            }
            InputEvent::Key { key, modifiers } => {
                self.reset_blink();
                effects.extend(self.handle_key(key, modifiers));
            }
            InputEvent::Text(text) => {
                effects.extend(self.handle_text(&text));
            }
            InputEvent::Paste(text) => {
                self.terminal_menu = None;
                let modal = self.about_visible
                    || self.confirm.is_some()
                    || self.menu_open.is_some()
                    || self.palette.is_some();
                if !modal && self.terminal_captures_keyboard() {
                    if self.terminal.is_running() && !text.is_empty() {
                        let normalized = text.replace("\r\n", "\r").replace('\n', "\r");
                        let bytes = if self.terminal.emulator.bracketed_paste() {
                            let mut buf = Vec::with_capacity(normalized.len() + 12);
                            buf.extend_from_slice(b"\x1b[200~");
                            buf.extend_from_slice(normalized.as_bytes());
                            buf.extend_from_slice(b"\x1b[201~");
                            buf
                        } else {
                            normalized.into_bytes()
                        };
                        self.terminal.emulator.scroll_to_bottom();
                        self.terminal.clear_selection();
                        effects.push(Effect::TerminalWrite(bytes));
                    }
                } else {
                    self.handle_paste(&text);
                }
            }
            InputEvent::WorkspaceOpened {
                request_id,
                path,
                result,
            } => {
                if request_id == self.workspace_open_request {
                    match result {
                        Ok(ws) => {
                            self.log(format!("已打开文件夹：{}", ws.root.display()));
                            if let Some(branch) = &ws.git_branch {
                                self.log(format!("Git 分支：{branch}"));
                            }
                            self.workspace = Some(ws);
                            self.explorer.selected = None;
                            self.explorer.scroll_y = 0.0;
                            self.explorer.folder_expanded = true;
                            self.sidebar_view = SidebarView::Explorer;
                            self.sidebar_visible = true;
                            self.search.query.clear();
                            self.search.groups.clear();
                            self.search.searched = false;
                            self.search.truncated = false;
                            self.search.total_matches = 0;
                            self.search.scroll_y = 0.0;
                            self.search.pending = false;
                            self.refresh_rows();
                        }
                        Err(err) => {
                            self.toast_error(format!("打开文件夹失败（{}）：{err}", path.display()));
                        }
                    }
                }
            }
            InputEvent::WorkspaceRefreshed { request_id, result } => {
                if request_id == self.workspace_refresh_request {
                    match result {
                        Ok(ws) => {
                            self.workspace = Some(ws);
                            self.refresh_rows();
                            // 目录刷新完成后，继续按原逻辑重载磁盘上已变更且无未保存修改的文件。
                            self.reload_open_files_from_disk();
                            // 若当前有搜索条件，重新触发后台搜索。
                            if !self.search.query.is_empty() {
                                self.schedule_search();
                            }
                        }
                        Err(err) => {
                            self.log(format!("[工作区] 刷新失败：{err}"));
                        }
                    }
                }
            }
            InputEvent::WorkspaceSearchDone {
                request_id,
                query,
                case_sensitive,
                outcome,
            } => {
                if request_id == self.search.request_id
                    && query == self.search.query
                    && case_sensitive == self.search.case_sensitive
                {
                    self.search.total_matches =
                        outcome.results.iter().map(|r| r.matches.len()).sum();
                    self.search.truncated = outcome.truncated;
                    self.search.groups = outcome
                        .results
                        .into_iter()
                        .map(|r| SearchFileGroup {
                            path: r.path,
                            name: r.name,
                            rel_dir: r.rel_dir,
                            matches: r.matches,
                            collapsed: false,
                        })
                        .collect();
                    self.search.searched = true;
                    self.search.pending = false;
                    self.search.scroll_y = 0.0;
                }
            }
            InputEvent::TerminalOutput(bytes) => {
                let replies = self.terminal.emulator.feed(&bytes);
                // 新输出会移动甚至挤掉历史行，选区坐标不再可信；拖动选择期间暂时保留。
                if !matches!(self.drag, Some(DragState::TerminalSelect { .. })) {
                    self.terminal.clear_selection();
                }
                if !replies.is_empty() {
                    effects.push(Effect::TerminalWrite(replies));
                }
            }
            InputEvent::TerminalExited(code) => {
                if matches!(self.terminal.status, TerminalStatus::Running) {
                    self.terminal.status = TerminalStatus::Exited(code);
                    let detail = match code {
                        Some(c) => format!("退出码 {c}"),
                        None => "未知状态".to_string(),
                    };
                    let notice =
                        format!("\r\n[终端进程已退出（{detail}）。按 Enter 重新启动终端]\r\n");
                    let _ = self.terminal.emulator.feed(notice.as_bytes());
                    self.log(format!("[终端] 进程已退出（{detail}）"));
                }
            }
            InputEvent::TerminalError(msg) => {
                self.terminal.status = TerminalStatus::Failed(msg.clone());
                let notice = format!("\r\n[终端错误：{msg}]\r\n");
                let _ = self.terminal.emulator.feed(notice.as_bytes());
                self.log(format!("[终端] {msg}"));
                self.toast_error(format!("终端错误：{msg}"));
            }
            InputEvent::Tick { now_ms } => {
                let (e, _) = self.tick(now_ms);
                effects.extend(e);
                // 鼠标停在终端上下边缘不动时，由 Tick 持续驱动拖选自动滚动。
                if matches!(self.drag, Some(DragState::TerminalSelect { .. })) {
                    let (x, y) = self.cursor_pos;
                    if let Some(drag) = self.drag.clone() {
                        self.handle_drag_move(x, y, &drag);
                    }
                }
                self.sync_terminal(&mut effects);
                return effects;
            }
        }
        self.relayout();
        self.clamp_scrolls();
        self.sync_terminal(&mut effects);
        effects.extend(std::mem::take(&mut self.pending_bg_effects));
        effects
    }

    fn handle_drag_move(&mut self, x: f32, y: f32, drag: &DragState) {
        match drag {
            DragState::Select { anchor } => {
                let Some(idx) = self.active_tab else {
                    return;
                };
                let geo = self.editor_geometry();
                let mut delta = 0.0f32;
                if y < geo.area.y + 4.0 {
                    delta = -geo.line_height;
                } else if y > geo.area.bottom() - 4.0 {
                    delta = geo.line_height;
                }
                if delta != 0.0 {
                    let max_scroll = geo.max_scroll_y;
                    let tab = &mut self.tabs[idx];
                    tab.scroll_y = (tab.scroll_y + delta).clamp(0.0, max_scroll);
                }
                let geo = self.editor_geometry();
                let pos = self.editor_pos_from_point(&geo, x, y);
                self.tabs[idx].doc.drag_select(*anchor, pos);
            }
            DragState::Scrollbar {
                grab,
                track_y,
                track_h,
                thumb_h,
                max_scroll,
            } => {
                let Some(idx) = self.active_tab else {
                    return;
                };
                let travel = (track_h - thumb_h).max(1.0);
                let ratio = ((y - track_y - grab) / travel).clamp(0.0, 1.0);
                self.tabs[idx].scroll_y = ratio * max_scroll;
            }
            DragState::TerminalSelect { anchor } => {
                let Some(body) = self.terminal_body_rect() else {
                    return;
                };
                let line_h = self.terminal_line_height().max(1.0);
                let row_count = self.terminal.emulator.visible_rows().len().max(1);
                let edge = 4.0;
                let focus = self.terminal_cell_at(x, y);
                let mut anchor = *anchor;

                if y < body.y + edge {
                    // 拖到终端上边缘：向上回滚历史，并把锚点行同步下移以保持指向同一内容。
                    let over = (body.y + edge - y).max(0.0);
                    let steps = (1.0 + (over / line_h).floor()).clamp(1.0, 4.0) as usize;
                    let scrolled = self.terminal.emulator.scroll_view_up(steps);
                    if scrolled > 0 {
                        anchor.0 = (anchor.0 + scrolled).min(row_count - 1);
                        if let Some(mut f) = focus {
                            f.0 = 0;
                            self.terminal.set_selection(anchor, f);
                        }
                        self.drag = Some(DragState::TerminalSelect { anchor });
                    } else if let Some(f) = focus {
                        self.terminal.set_selection(anchor, f);
                    }
                } else if y > body.bottom() - edge {
                    // 拖到终端下边缘：向下回滚，并把锚点行同步上移。
                    let over = (y - (body.bottom() - edge)).max(0.0);
                    let steps = (1.0 + (over / line_h).floor()).clamp(1.0, 4.0) as usize;
                    let scrolled = self.terminal.emulator.scroll_view_down(steps);
                    if scrolled > 0 {
                        anchor.0 = anchor.0.saturating_sub(scrolled);
                        if let Some(mut f) = focus {
                            f.0 = row_count - 1;
                            self.terminal.set_selection(anchor, f);
                        }
                        self.drag = Some(DragState::TerminalSelect { anchor });
                    } else if let Some(f) = focus {
                        self.terminal.set_selection(anchor, f);
                    }
                } else if let Some(f) = focus {
                    self.terminal.set_selection(anchor, f);
                }
            }
            DragState::SidebarResize => {
                self.sidebar_width = (x - ACTIVITY_BAR_WIDTH).max(SIDEBAR_MIN_WIDTH);
                self.relayout();
                self.clamp_scrolls();
            }
            DragState::PanelResize => {
                let bottom = self.layout.status_bar.y;
                self.panel_height = (bottom - y).max(PANEL_MIN_HEIGHT);
                self.relayout();
                self.clamp_scrolls();
            }
            DragState::Minimap => {
                self.scroll_from_minimap(y);
            }
        }
    }

    fn scroll_from_minimap(&mut self, y: f32) {
        let Some(idx) = self.active_tab else {
            return;
        };
        let geo = self.editor_geometry();
        let Some(minimap) = geo.minimap else {
            return;
        };
        let rel = ((y - minimap.y) / minimap.h.max(1.0)).clamp(0.0, 1.0);
        let line = (rel * geo.total_lines as f32).floor() as usize;
        let target = line as f32 * geo.line_height - geo.area.h * 0.5;
        self.tabs[idx].scroll_y = target.clamp(0.0, geo.max_scroll_y);
    }

    fn handle_wheel(&mut self, x: f32, y: f32, delta_y: f32, delta_x: f32, modifiers: Modifiers) {
        if self.terminal_menu.is_some() {
            self.terminal_menu = None;
            return;
        }
        if self.about_visible || self.confirm.is_some() || self.palette.is_some() || self.menu_open.is_some() {
            return;
        }
        if let Some(body) = self.terminal_body_rect() {
            if body.contains(x, y) {
                let line_h = self.terminal_line_height().max(1.0);
                let lines = ((delta_y.abs() / line_h).ceil() as usize).max(1);
                if delta_y > 0.0 {
                    self.terminal.emulator.scroll_view_up(lines);
                } else if delta_y < 0.0 {
                    self.terminal.emulator.scroll_view_down(lines);
                }
                // 滚动会改变视口内容，旧选区不再对应原来的行。
                self.terminal.clear_selection();
                return;
            }
        }
        if let Some(sidebar) = self.layout.sidebar {
            if sidebar.contains(x, y) {
                match self.sidebar_view {
                    SidebarView::Explorer => {
                        let max = self.max_explorer_scroll();
                        self.explorer.scroll_y = (self.explorer.scroll_y - delta_y).clamp(0.0, max);
                    }
                    SidebarView::Search => {
                        let max = self.max_search_scroll();
                        self.search.scroll_y = (self.search.scroll_y - delta_y).clamp(0.0, max);
                    }
                    _ => {}
                }
                return;
            }
        }
        let area = self.layout.editor_area;
        if area.contains(x, y) {
            if self.layout.tab_bar.contains(x, y) {
                if delta_y < 0.0 {
                    if let Some(idx) = self.active_tab {
                        if idx + 1 < self.tabs.len() {
                            self.active_tab = Some(idx + 1);
                        }
                    }
                } else if delta_y > 0.0 {
                    if let Some(idx) = self.active_tab {
                        if idx > 0 {
                            self.active_tab = Some(idx - 1);
                        }
                    }
                }
                return;
            }
            if self.layout.editor.contains(x, y) {
                let Some(idx) = self.active_tab else {
                    return;
                };
                let geo = self.editor_geometry();
                let horizontal = modifiers.shift || delta_x.abs() > delta_y.abs();
                let tab = &mut self.tabs[idx];
                if horizontal {
                    let d = if delta_x != 0.0 { delta_x } else { delta_y };
                    tab.scroll_x = (tab.scroll_x - d).clamp(0.0, geo.max_scroll_x);
                } else {
                    tab.scroll_y = (tab.scroll_y - delta_y).clamp(0.0, geo.max_scroll_y);
                }
            }
        }
    }

    fn handle_mouse_down(
        &mut self,
        x: f32,
        y: f32,
        button: MouseButton,
        modifiers: Modifiers,
        clicks: u8,
    ) -> Vec<Effect> {
        let mut effects = Vec::new();
        if button == MouseButton::Right {
            // 右键打开终端上下文菜单（保留当前选区）。
            let modal = self.about_visible
                || self.confirm.is_some()
                || self.palette.is_some()
                || self.menu_open.is_some();
            if modal {
                self.terminal_menu = None;
                return effects;
            }
            let on_terminal = self
                .terminal_body_rect()
                .map(|body| body.contains(x, y))
                .unwrap_or(false);
            if on_terminal {
                self.terminal.focused = true;
                self.search.focused = false;
                self.find.focus = FindFocus::None;
                self.drag = None;
                self.terminal_menu = Some(TerminalContextMenu { x, y });
            } else {
                self.terminal_menu = None;
            }
            return effects;
        }
        let hit = self.hit_test(x, y);

        // 关于对话框：任意点击关闭
        if self.about_visible {
            if button == MouseButton::Left {
                self.about_visible = false;
            }
            return effects;
        }
        // 关闭确认对话框
        if let Some(confirm) = self.confirm.clone() {
            match hit {
                Hit::ConfirmButton(ConfirmChoice::Save) => {
                    self.confirm = None;
                    effects.extend(self.save_tab(confirm.tab_index));
                    if !self.is_tab_dirty(confirm.tab_index) {
                        self.close_tab_inner(confirm.tab_index);
                    }
                }
                Hit::ConfirmButton(ConfirmChoice::DontSave) => {
                    self.confirm = None;
                    self.close_tab_inner(confirm.tab_index);
                }
                _ => {
                    self.confirm = None;
                }
            }
            return effects;
        }
        // 命令面板
        if self.palette.is_some() {
            match hit {
                Hit::PaletteItem { index } => {
                    if let Some(p) = self.palette.as_mut() {
                        if index < p.items.len() {
                            p.selected = index;
                        }
                    }
                    effects.extend(self.palette_activate());
                }
                Hit::PaletteInput => {}
                _ => {
                    self.palette = None;
                }
            }
            return effects;
        }
        // 下拉菜单
        if let Some(open) = self.menu_open {
            match hit {
                Hit::MenuItem { menu, item } => {
                    let all = menus();
                    let cmd = all
                        .get(menu)
                        .and_then(|m| m.entries.get(item))
                        .and_then(|e| match e {
                            MenuEntry::Item { command, .. } => Some(*command),
                            MenuEntry::Separator => None,
                        });
                    self.menu_open = None;
                    if let Some(cmd) = cmd {
                        effects.extend(self.execute_command(cmd));
                    }
                }
                Hit::MenuBarItem(idx) => {
                    self.menu_open = if idx == open { None } else { Some(idx) };
                }
                _ => {
                    self.menu_open = None;
                }
            }
            return effects;
        }
        // 终端右键菜单：左键点菜单项执行动作，点击其他位置仅关闭菜单。
        if self.terminal_menu.is_some() {
            self.terminal_menu = None;
            if let Hit::TerminalMenuItem(action) = hit {
                if self.terminal_menu_enabled(action) {
                    self.apply_terminal_menu_action(action, &mut effects);
                }
            }
            return effects;
        }

        // 点击终端以外的区域时让终端失焦（拖动面板高度 / 最大化按钮例外，焦点保持不变）。
        if !matches!(
            hit,
            Hit::PanelResize
                | Hit::PanelMaximize
                | Hit::PanelClose
                | Hit::PanelTab(_)
                | Hit::PanelBody
        ) {
            self.terminal.focused = false;
            self.terminal.clear_selection();
        }

        match hit {
            Hit::None | Hit::Overlay | Hit::Breadcrumb | Hit::SidebarBody => {}
            Hit::PanelBody => {
                if self.panel_tab == PanelTab::Terminal {
                    self.terminal.focused = true;
                    self.search.focused = false;
                    self.find.focus = FindFocus::None;
                    // 左键按下开始一次终端文本拖选。
                    if button == MouseButton::Left {
                        self.terminal.clear_selection();
                        if let Some(cell) = self.terminal_cell_at(x, y) {
                            self.drag = Some(DragState::TerminalSelect { anchor: cell });
                        }
                    }
                }
            }
            Hit::TitleBar => {}
            Hit::MenuBarItem(idx) => {
                self.menu_open = if self.menu_open == Some(idx) { None } else { Some(idx) };
            }
            Hit::MenuItem { .. } | Hit::TerminalMenuItem(_) => {}
            Hit::WindowControl(WindowControl::Close) => effects.push(Effect::Exit),
            Hit::WindowControl(WindowControl::Minimize) => effects.push(Effect::MinimizeWindow),
            Hit::WindowControl(WindowControl::Maximize) => effects.push(Effect::ToggleMaximizeWindow),
            Hit::TitleAction(TitleAction::ToggleSidebar) => {
                effects.extend(self.execute_command(CommandId::ToggleSidebar));
            }
            Hit::TitleAction(TitleAction::TogglePanel) => {
                effects.extend(self.execute_command(CommandId::TogglePanel));
            }
            Hit::ActivityBarItem(view) => {
                if self.sidebar_visible && self.sidebar_view == view {
                    self.sidebar_visible = false;
                } else {
                    self.sidebar_visible = true;
                    self.sidebar_view = view;
                }
                if self.sidebar_view != SidebarView::Search {
                    self.search.focused = false;
                }
            }
            Hit::ActivityBarAccount => {
                self.toast_info("WenCode 账户：本地模式（未登录）");
            }
            Hit::ActivityBarSettings => {
                self.open_palette(PaletteMode::Commands);
            }
            Hit::SidebarResize => {
                self.drag = Some(DragState::SidebarResize);
            }
            Hit::SidebarSection(SidebarSection::Folder) => {
                self.explorer.folder_expanded = !self.explorer.folder_expanded;
            }
            Hit::ExplorerRow(i) => {
                if let Some(row) = self.explorer.rows.get(i).cloned() {
                    self.explorer.selected = Some(row.path.clone());
                    if row.is_dir {
                        self.toggle_dir(&row.path);
                    } else {
                        self.search.focused = false;
                        effects.extend(self.open_file(&row.path, None, None));
                    }
                }
            }
            Hit::ExplorerOpenFolderButton => effects.push(Effect::RequestOpenFolder),
            Hit::ExplorerAction => {}
            Hit::SearchInput => {
                self.search.focused = true;
            }
            Hit::SearchFileRow(i) => {
                if let Some(group) = self.search.groups.get_mut(i) {
                    group.collapsed = !group.collapsed;
                }
                self.clamp_scrolls();
            }
            Hit::SearchMatchRow { file, matcher } => {
                let target = self
                    .search
                    .groups
                    .get(file)
                    .and_then(|g| g.matches.get(matcher).map(|m| (g.path.clone(), m.line, m.col)));
                if let Some((path, line, col)) = target {
                    self.search.focused = false;
                    effects.extend(self.open_file(&path, Some(line), Some(col)));
                }
            }
            Hit::SearchClear => {
                self.search.query.clear();
                self.schedule_search();
            }
            Hit::SearchCaseToggle => {
                self.search.case_sensitive = !self.search.case_sensitive;
                self.schedule_search();
            }
            Hit::FindInput => {
                self.find.focus = FindFocus::Query;
                self.search.focused = false;
                self.reset_blink();
            }
            Hit::ReplaceInput => {
                self.find.focus = FindFocus::Replace;
                self.search.focused = false;
                self.reset_blink();
            }
            Hit::FindClose => self.close_find(),
            Hit::FindToggleReplace => {
                self.find.show_replace = !self.find.show_replace;
                if !self.find.show_replace && self.find.focus == FindFocus::Replace {
                    self.find.focus = FindFocus::Query;
                }
            }
            Hit::FindCaseToggle => {
                self.find.case_sensitive = !self.find.case_sensitive;
                self.refresh_find_matches();
                self.jump_to_current_find();
            }
            Hit::FindWordToggle => {
                self.find.whole_word = !self.find.whole_word;
                self.refresh_find_matches();
                self.jump_to_current_find();
            }
            Hit::FindPrev => self.find_step(false),
            Hit::FindNext => self.find_step(true),
            Hit::FindReplaceOne => self.find_replace_one(),
            Hit::FindReplaceAll => self.find_replace_all(),
            Hit::FindPanel => {}
            Hit::Tab { index } => {
                if button == MouseButton::Middle {
                    effects.extend(self.close_tab(index));
                } else if index < self.tabs.len() {
                    self.active_tab = Some(index);
                    self.search.focused = false;
                    self.find.focus = FindFocus::None;
                    if self.find.open {
                        self.refresh_find_matches();
                    }
                }
            }
            Hit::TabClose { index } => {
                effects.extend(self.close_tab(index));
            }
            Hit::TabBar => {}
            Hit::EditorMore => {
                self.menu_open = Some(menu_index::VIEW);
            }
            Hit::Editor => {
                self.search.focused = false;
                self.find.focus = FindFocus::None;
                if let Some(idx) = self.active_tab {
                    let geo = self.editor_geometry();
                    let pos = self.editor_pos_from_point(&geo, x, y);
                    let mut drag_anchor = None;
                    {
                        let tab = &mut self.tabs[idx];
                        match clicks {
                            2 => tab.doc.select_word_at(pos),
                            3 => tab.doc.select_line_at(pos.line),
                            _ => {
                                if modifiers.shift {
                                    let anchor = tab
                                        .doc
                                        .selection
                                        .map(|s| s.anchor)
                                        .unwrap_or(tab.doc.cursor);
                                    tab.doc.drag_select(anchor, pos);
                                } else {
                                    tab.doc.set_cursor(pos, false);
                                    drag_anchor = Some(pos);
                                }
                            }
                        }
                    }
                    if let Some(anchor) = drag_anchor {
                        self.drag = Some(DragState::Select { anchor });
                    }
                }
            }
            Hit::Minimap => {
                self.scroll_from_minimap(y);
                self.drag = Some(DragState::Minimap);
            }
            Hit::Scrollbar => {
                if let Some(idx) = self.active_tab {
                    let geo = self.editor_geometry();
                    if geo.max_scroll_y > 0.0 && geo.area.h > 0.0 {
                        let content_h = geo.total_lines as f32 * geo.line_height;
                        let ratio = (geo.area.h / content_h.max(1.0)).min(1.0);
                        let thumb_h = (geo.area.h * ratio).max(24.0);
                        let travel = (geo.area.h - thumb_h).max(1.0);
                        let thumb_y = geo.area.y + (self.tabs[idx].scroll_y / geo.max_scroll_y) * travel;
                        let grab = if y >= thumb_y && y <= thumb_y + thumb_h {
                            y - thumb_y
                        } else {
                            let new_thumb_y = (y - thumb_h / 2.0).clamp(geo.area.y, geo.area.y + travel);
                            self.tabs[idx].scroll_y = ((new_thumb_y - geo.area.y) / travel) * geo.max_scroll_y;
                            thumb_h / 2.0
                        };
                        self.drag = Some(DragState::Scrollbar {
                            grab,
                            track_y: geo.area.y,
                            track_h: geo.area.h,
                            thumb_h,
                            max_scroll: geo.max_scroll_y,
                        });
                    }
                }
            }
            Hit::PanelTab(tab) => {
                self.terminal_menu = None;
                self.panel_tab = tab;
                self.terminal.focused = tab == PanelTab::Terminal;
                if tab == PanelTab::Terminal {
                    self.search.focused = false;
                    self.find.focus = FindFocus::None;
                } else {
                    self.terminal.clear_selection();
                }
            }
            Hit::PanelClose => {
                self.terminal_menu = None;
                self.panel_visible = false;
                self.terminal.focused = false;
                self.terminal.clear_selection();
            }
            Hit::PanelMaximize => {
                if self.panel_height > 320.0 {
                    self.panel_height = PANEL_DEFAULT_HEIGHT;
                } else {
                    self.panel_height = (self.height * 0.46).clamp(260.0, 460.0);
                }
            }
            Hit::PanelResize => {
                self.drag = Some(DragState::PanelResize);
            }
            Hit::StatusBar(item) => match item {
                StatusItem::Problems => {
                    if self.panel_visible && self.panel_tab == PanelTab::Problems {
                        self.panel_visible = false;
                    } else {
                        self.panel_visible = true;
                        self.panel_tab = PanelTab::Problems;
                    }
                }
                StatusItem::Branch => {
                    self.sidebar_visible = true;
                    self.sidebar_view = SidebarView::SourceControl;
                }
                StatusItem::Cursor => self.open_palette(PaletteMode::GotoLine),
                StatusItem::Language => self.open_palette(PaletteMode::Languages),
                StatusItem::Eol => effects.extend(self.execute_command(CommandId::ToggleEol)),
                _ => {}
            },
            Hit::PaletteInput | Hit::PaletteItem { .. } => {}
            Hit::WelcomeAction(action) => match action {
                WelcomeAction::NewFile => effects.extend(self.execute_command(CommandId::NewFile)),
                WelcomeAction::OpenFile => effects.push(Effect::RequestOpenFile),
                WelcomeAction::OpenFolder => effects.push(Effect::RequestOpenFolder),
                WelcomeAction::Recent(i) => {
                    if let Some(path) = self.recent_files.get(i).cloned() {
                        effects.extend(self.open_file(&path, None, None));
                    }
                }
            },
            Hit::ConfirmButton(_) => {}
        }
        effects
    }

    // ------------------------------------------------------------ 键盘与文本

    fn handle_key(&mut self, key: Key, modifiers: Modifiers) -> Vec<Effect> {
        let mut effects = Vec::new();
        if self.about_visible {
            if matches!(key, Key::Escape | Key::Enter) {
                self.about_visible = false;
            }
            return effects;
        }
        if let Some(confirm) = self.confirm.clone() {
            match key {
                Key::Escape => self.confirm = None,
                Key::Enter => {
                    self.confirm = None;
                    effects.extend(self.save_tab(confirm.tab_index));
                    if !self.is_tab_dirty(confirm.tab_index) {
                        self.close_tab_inner(confirm.tab_index);
                    }
                }
                _ => {}
            }
            return effects;
        }
        if self.palette.is_some() {
            match key {
                Key::Escape => self.palette = None,
                Key::Enter => effects.extend(self.palette_activate()),
                Key::Up => self.palette_move(-1),
                Key::Down => self.palette_move(1),
                Key::PageUp => self.palette_move(-10),
                Key::PageDown => self.palette_move(10),
                Key::Tab => self.palette_move(if modifiers.shift { -1 } else { 1 }),
                Key::Backspace => self.palette_backspace(),
                _ => {}
            }
            return effects;
        }
        if self.menu_open.is_some() && key == Key::Escape {
            self.menu_open = None;
            return effects;
        }
        if self.terminal_menu.is_some() {
            self.terminal_menu = None;
            if key == Key::Escape {
                return effects;
            }
        }
        if self.chord_k {
            self.chord_k = false;
            if let Key::Letter(ch) = key {
                match ch.to_ascii_uppercase() {
                    'S' => return self.execute_command(CommandId::SaveAll),
                    'W' => return self.execute_command(CommandId::CloseAllEditors),
                    'U' => return self.execute_command(CommandId::CloseSavedEditors),
                    'O' => return self.execute_command(CommandId::OpenFolder),
                    _ => {}
                }
            }
            return effects;
        }

        // 终端聚焦时优先把按键交给终端（保留的全局快捷键在内部处理）。
        if self.terminal_captures_keyboard() {
            return self.handle_terminal_key(key, modifiers);
        }

        // 全局快捷键
        if modifiers.ctrl || modifiers.alt {
            if modifiers.alt && !modifiers.ctrl {
                if modifiers.shift && key == Key::Down {
                    return self.execute_command(CommandId::DuplicateLine);
                }
                match key {
                    Key::Up if !modifiers.shift => {
                        return self.execute_command(CommandId::MoveLineUp);
                    }
                    Key::Down if !modifiers.shift => {
                        return self.execute_command(CommandId::MoveLineDown);
                    }
                    _ => {}
                }
            }
            if modifiers.ctrl && key == Key::Tab {
                self.cycle_tab(if modifiers.shift { -1 } else { 1 });
                return effects;
            }
            if modifiers.ctrl && matches!(key, Key::PageDown | Key::PageUp) {
                self.cycle_tab(if key == Key::PageDown { 1 } else { -1 });
                return effects;
            }
            if let Key::Letter(ch) = key {
                if modifiers.ctrl && !modifiers.alt {
                    let up = ch.to_ascii_uppercase();
                    match (up, modifiers.shift) {
                        ('P', true) => {
                            self.open_palette(PaletteMode::Commands);
                            return effects;
                        }
                        ('P', false) => {
                            self.open_palette(PaletteMode::Files);
                            return effects;
                        }
                        ('F', false) => {
                            self.open_find(false);
                            return effects;
                        }
                        ('H', false) => {
                            self.open_find(true);
                            return effects;
                        }
                        ('B', false) => return self.execute_command(CommandId::ToggleSidebar),
                        ('J', false) => return self.execute_command(CommandId::TogglePanel),
                        ('S', true) => return self.execute_command(CommandId::SaveAs),
                        ('S', false) => return self.execute_command(CommandId::Save),
                        ('N', false) => return self.execute_command(CommandId::NewFile),
                        ('O', false) => return self.execute_command(CommandId::OpenFile),
                        ('W', false) => return self.execute_command(CommandId::CloseTab),
                        ('Z', false) => return self.execute_command(CommandId::Undo),
                        ('Z', true) | ('Y', false) => return self.execute_command(CommandId::Redo),
                        ('A', false) => return self.execute_command(CommandId::SelectAll),
                        ('C', false) => return self.execute_command(CommandId::Copy),
                        ('X', false) => return self.execute_command(CommandId::Cut),
                        ('K', true) => return self.execute_command(CommandId::DeleteLine),
                        ('K', false) => {
                            self.chord_k = true;
                            return effects;
                        }
                        ('G', false) => {
                            self.open_palette(PaletteMode::GotoLine);
                            return effects;
                        }
                        ('T', true) => return self.execute_command(CommandId::ReopenClosedEditor),
                        ('E', true) => return self.execute_command(CommandId::FocusExplorer),
                        ('F', true) => return self.execute_command(CommandId::FocusSearch),
                        ('G', true) => return self.execute_command(CommandId::FocusSourceControl),
                        ('D', true) => return self.execute_command(CommandId::FocusRunDebug),
                        ('X', true) => return self.execute_command(CommandId::FocusExtensions),
                        _ => {}
                    }
                }
                return effects;
            }
            if key == Key::Backquote && modifiers.ctrl {
                return self.execute_command(CommandId::ToggleTerminal);
            }
            if modifiers.ctrl && !modifiers.alt {
                match key {
                    Key::Slash if !modifiers.shift => {
                        return self.execute_command(CommandId::ToggleLineComment);
                    }
                    Key::Equals => return self.execute_command(CommandId::ZoomIn),
                    Key::Minus => return self.execute_command(CommandId::ZoomOut),
                    Key::Num0 => return self.execute_command(CommandId::ZoomReset),
                    _ => {}
                }
            }
        }
        if key == Key::F1 {
            self.open_palette(PaletteMode::Commands);
            return effects;
        }
        if key == Key::F3 {
            if self.find.open {
                self.find_step(!modifiers.shift);
            }
            return effects;
        }
        if key == Key::F11 {
            return self.execute_command(CommandId::ToggleFullScreen);
        }
        if key == Key::F5 {
            return self.execute_command(CommandId::StartDebug);
        }
        if key == Key::Escape {
            if self.find.open {
                self.close_find();
            } else if self.search.focused {
                self.search.focused = false;
            } else if let Some(idx) = self.active_tab {
                self.tabs[idx].doc.selection = None;
            }
            return effects;
        }
        // 搜索输入框
        if self.search.focused && self.sidebar_visible && self.sidebar_view == SidebarView::Search {
            match key {
                Key::Backspace => {
                    self.search.query.pop();
                    self.schedule_search();
                }
                Key::Enter => self.search.focused = false,
                _ => {}
            }
            return effects;
        }
        // 编辑器内查找 / 替换输入框
        if self.find.open && self.find.focus != FindFocus::None {
            match self.find.focus {
                FindFocus::Query => match key {
                    Key::Backspace => {
                        self.find.query.pop();
                        self.refresh_find_matches();
                        self.jump_to_current_find();
                        self.reset_blink();
                    }
                    Key::Enter => self.find_step(!modifiers.shift),
                    Key::Tab => {
                        if self.find.show_replace {
                            self.find.focus = FindFocus::Replace;
                        }
                    }
                    _ => {}
                },
                FindFocus::Replace => match key {
                    Key::Backspace => {
                        self.find.replacement.pop();
                        self.reset_blink();
                    }
                    Key::Enter => self.find_replace_one(),
                    Key::Tab => {
                        self.find.focus = FindFocus::Query;
                    }
                    _ => {}
                },
                FindFocus::None => {}
            }
            return effects;
        }
        // 编辑器按键
        let Some(idx) = self.active_tab else {
            return effects;
        };
        let rows = self.editor_geometry().visible_lines.saturating_sub(1).max(1);
        let mut changed = false;
        let mut navigated = false;
        {
            let tab = &mut self.tabs[idx];
            let doc = &mut tab.doc;
            match key {
                Key::Left => {
                    doc.move_left(modifiers.shift, modifiers.ctrl);
                    navigated = true;
                }
                Key::Right => {
                    doc.move_right(modifiers.shift, modifiers.ctrl);
                    navigated = true;
                }
                Key::Up => {
                    doc.move_up(modifiers.shift);
                    navigated = true;
                }
                Key::Down => {
                    doc.move_down(modifiers.shift);
                    navigated = true;
                }
                Key::Home => {
                    doc.move_home(modifiers.shift, modifiers.ctrl);
                    navigated = true;
                }
                Key::End => {
                    doc.move_end(modifiers.shift, modifiers.ctrl);
                    navigated = true;
                }
                Key::PageUp => {
                    doc.move_page(modifiers.shift, -1, rows);
                    navigated = true;
                }
                Key::PageDown => {
                    doc.move_page(modifiers.shift, 1, rows);
                    navigated = true;
                }
                Key::Backspace => {
                    if doc.backspace() {
                        changed = true;
                    }
                }
                Key::Delete => {
                    if doc.delete() {
                        changed = true;
                    }
                }
                Key::Enter => {
                    if !doc.read_only {
                        doc.insert_newline();
                        changed = true;
                    }
                }
                Key::Tab => {
                    if !doc.read_only {
                        if modifiers.shift {
                            doc.outdent();
                        } else {
                            doc.insert_tab();
                        }
                        changed = true;
                    }
                }
                _ => {}
            }
        }
        if changed {
            self.after_edit(idx);
        } else if navigated {
            self.ensure_cursor_visible();
        }
        effects
    }

    fn handle_text(&mut self, text: &str) -> Vec<Effect> {
        let mut effects = Vec::new();
        self.terminal_menu = None;
        if self.about_visible || self.confirm.is_some() || self.menu_open.is_some() {
            return effects;
        }
        if self.terminal_captures_keyboard() {
            if self.terminal.is_running() && !text.is_empty() {
                self.terminal.emulator.scroll_to_bottom();
                self.terminal.clear_selection();
                effects.push(Effect::TerminalWrite(text.as_bytes().to_vec()));
            }
            return effects;
        }
        let clean: String = text.chars().filter(|c| !c.is_control()).collect();
        if clean.is_empty() {
            return effects;
        }
        if self.chord_k {
            self.chord_k = false;
            let lower = clean.trim().to_ascii_lowercase();
            match lower.as_str() {
                "s" => return self.execute_command(CommandId::SaveAll),
                "w" => return self.execute_command(CommandId::CloseAllEditors),
                "u" => return self.execute_command(CommandId::CloseSavedEditors),
                "o" => return self.execute_command(CommandId::OpenFolder),
                _ => return effects,
            }
        }
        if self.palette.is_some() {
            if let Some(p) = self.palette.as_mut() {
                p.query.push_str(&clean);
            }
            self.refresh_palette();
            return effects;
        }
        if self.find.open && self.find.focus != FindFocus::None {
            match self.find.focus {
                FindFocus::Query => {
                    self.find.query.push_str(&clean);
                    self.refresh_find_matches();
                    self.jump_to_current_find();
                }
                FindFocus::Replace => {
                    self.find.replacement.push_str(&clean);
                }
                FindFocus::None => {}
            }
            self.reset_blink();
            return effects;
        }
        if self.search.focused && self.sidebar_visible && self.sidebar_view == SidebarView::Search {
            self.search.query.push_str(&clean);
            self.schedule_search();
            return effects;
        }
        if let Some(idx) = self.active_tab {
            if !self.tabs[idx].doc.read_only {
                self.tabs[idx].doc.insert_text(&clean);
                self.after_edit(idx);
            }
        }
        effects
    }

    fn handle_paste(&mut self, text: &str) {
        if self.about_visible || self.confirm.is_some() || self.menu_open.is_some() {
            return;
        }
        if self.palette.is_some() {
            return;
        }
        if self.find.open && self.find.focus != FindFocus::None {
            let clean: String = text.chars().filter(|c| !c.is_control()).collect();
            match self.find.focus {
                FindFocus::Query => {
                    self.find.query.push_str(&clean);
                    self.refresh_find_matches();
                    self.jump_to_current_find();
                }
                FindFocus::Replace => {
                    self.find.replacement.push_str(&clean);
                }
                FindFocus::None => {}
            }
            self.reset_blink();
            return;
        }
        if self.search.focused && self.sidebar_visible && self.sidebar_view == SidebarView::Search {
            let clean: String = text.chars().filter(|c| !c.is_control()).collect();
            self.search.query.push_str(&clean);
            self.schedule_search();
            return;
        }
        if let Some(idx) = self.active_tab {
            if !self.tabs[idx].doc.read_only {
                self.tabs[idx].doc.insert_text(text);
                self.after_edit(idx);
            }
        }
    }

    fn after_edit(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        let line = self.tabs[idx].doc.cursor.line;
        {
            let tab = &mut self.tabs[idx];
            tab.highlight.update(&tab.doc.lines(), line);
        }
        self.reset_blink();
        if self.find.open {
            self.refresh_find_matches();
        }
        self.ensure_cursor_visible();
    }

    fn after_undo_redo(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        {
            let tab = &mut self.tabs[idx];
            tab.highlight.rebuild(&tab.doc.lines());
        }
        self.reset_blink();
        if self.find.open {
            self.refresh_find_matches();
        }
        self.ensure_cursor_visible();
    }

    fn ensure_cursor_visible(&mut self) {
        let Some(idx) = self.active_tab else {
            return;
        };
        let geo = self.editor_geometry();
        let tab = &mut self.tabs[idx];
        let line = tab.doc.cursor.line;
        let line_top = line as f32 * geo.line_height;
        let line_bottom = line_top + geo.line_height;
        if line_top < tab.scroll_y + geo.line_height * 0.5 {
            tab.scroll_y = (line_top - geo.line_height).max(0.0);
        } else if line_bottom > tab.scroll_y + geo.area.h - geo.line_height {
            tab.scroll_y = (line_bottom - geo.area.h + geo.line_height).max(0.0);
        }
        tab.scroll_y = tab.scroll_y.clamp(0.0, geo.max_scroll_y);
        let prefix = prefix_units(&tab.doc.line(line), TAB_SIZE);
        let col = tab.doc.cursor.col.min(prefix.len().saturating_sub(1));
        let caret_x = prefix[col] * geo.char_width;
        let view_w = (geo.text_right - geo.text_left - 24.0).max(60.0);
        if caret_x < tab.scroll_x + 8.0 {
            tab.scroll_x = (caret_x - 8.0).max(0.0);
        } else if caret_x > tab.scroll_x + view_w {
            tab.scroll_x = caret_x - view_w;
        }
        tab.scroll_x = tab.scroll_x.clamp(0.0, geo.max_scroll_x);
    }

    // ------------------------------------------------------------ 命令与文档操作

    /// 执行命令。
    pub fn execute_command(&mut self, cmd: CommandId) -> Vec<Effect> {
        let mut effects = Vec::new();
        match cmd {
            CommandId::NewFile => self.new_file(),
            CommandId::OpenFile => effects.push(Effect::RequestOpenFile),
            CommandId::OpenFolder => effects.push(Effect::RequestOpenFolder),
            CommandId::Save => effects.extend(self.save_active()),
            CommandId::SaveAs => {
                if let Some(idx) = self.active_tab {
                    let name = self.tabs[idx].doc.title.clone();
                    effects.push(Effect::RequestSaveAs(name));
                }
            }
            CommandId::CloseTab => {
                if let Some(idx) = self.active_tab {
                    effects.extend(self.close_tab(idx));
                }
            }
            CommandId::Quit => effects.push(Effect::Exit),
            CommandId::Undo => {
                if let Some(idx) = self.active_tab {
                    if self.tabs[idx].doc.undo() {
                        self.after_undo_redo(idx);
                    }
                }
            }
            CommandId::Redo => {
                if let Some(idx) = self.active_tab {
                    if self.tabs[idx].doc.redo() {
                        self.after_undo_redo(idx);
                    }
                }
            }
            CommandId::Cut => {
                if let Some(idx) = self.active_tab {
                    if let Some(text) = self.tabs[idx].doc.cut() {
                        effects.push(Effect::SetClipboard(text));
                        self.after_edit(idx);
                    }
                }
            }
            CommandId::Copy => {
                if let Some(idx) = self.active_tab {
                    if let Some(text) = self.tabs[idx].doc.selected_text() {
                        effects.push(Effect::SetClipboard(text));
                    }
                }
            }
            CommandId::Paste => {}
            CommandId::SelectAll => {
                if let Some(idx) = self.active_tab {
                    self.tabs[idx].doc.select_all();
                    self.ensure_cursor_visible();
                }
            }
            CommandId::DeleteLine => {
                if let Some(idx) = self.active_tab {
                    if !self.tabs[idx].doc.read_only {
                        self.tabs[idx].doc.delete_line();
                        self.after_edit(idx);
                    }
                }
            }
            CommandId::Find => self.open_find(false),
            CommandId::Replace => self.open_find(true),
            CommandId::ShowCommands => self.open_palette(PaletteMode::Commands),
            CommandId::ShowFiles => self.open_palette(PaletteMode::Files),
            CommandId::FocusExplorer => {
                self.sidebar_visible = true;
                self.sidebar_view = SidebarView::Explorer;
                self.search.focused = false;
                self.terminal.focused = false;
            }
            CommandId::FocusSearch => {
                self.sidebar_visible = true;
                self.sidebar_view = SidebarView::Search;
                self.search.focused = true;
                self.terminal.focused = false;
                self.reset_blink();
            }
            CommandId::FocusSourceControl => {
                self.sidebar_visible = true;
                self.sidebar_view = SidebarView::SourceControl;
                self.search.focused = false;
                self.terminal.focused = false;
            }
            CommandId::FocusRunDebug => {
                self.sidebar_visible = true;
                self.sidebar_view = SidebarView::RunDebug;
                self.search.focused = false;
                self.terminal.focused = false;
            }
            CommandId::FocusExtensions => {
                self.sidebar_visible = true;
                self.sidebar_view = SidebarView::Extensions;
                self.search.focused = false;
                self.terminal.focused = false;
                // 第一次打开扩展侧边栏时向宿主询问能力，打通 IDE ⇄ 扩展宿主的通路。
                if !self.host.is_connected() {
                    effects.push(Effect::HostSend(self.host.frame_capabilites()));
                }
            }
            CommandId::ToggleSidebar => {
                self.sidebar_visible = !self.sidebar_visible;
            }
            CommandId::TogglePanel => {
                self.terminal_menu = None;
                self.panel_visible = !self.panel_visible;
                if self.panel_visible && self.panel_tab == PanelTab::Terminal {
                    self.terminal.focused = true;
                    self.search.focused = false;
                    self.find.focus = FindFocus::None;
                } else if !self.panel_visible {
                    self.terminal.focused = false;
                }
            }
            CommandId::ToggleTerminal => {
                self.terminal_menu = None;
                if self.panel_visible && self.panel_tab == PanelTab::Terminal {
                    self.panel_visible = false;
                    self.terminal.focused = false;
                } else {
                    self.panel_visible = true;
                    self.panel_tab = PanelTab::Terminal;
                    self.terminal.focused = true;
                    self.search.focused = false;
                    self.find.focus = FindFocus::None;
                }
            }
            CommandId::ToggleFullScreen => effects.push(Effect::ToggleFullScreen),
            CommandId::StartDebug => {
                self.toast_info("尚未配置调试器：当前版本聚焦主界面外壳，调试器将在后续版本接入");
            }
            CommandId::About => {
                self.about_visible = true;
                self.palette = None;
                self.menu_open = None;
            }
            CommandId::ShowWelcome => {
                self.active_tab = None;
                self.close_find();
            }
            CommandId::SaveAll => {
                let mut untitled: Option<usize> = None;
                for i in 0..self.tabs.len() {
                    if self.tabs[i].doc.path.is_some() {
                        effects.extend(self.save_tab(i));
                    } else if untitled.is_none() {
                        untitled = Some(i);
                    }
                }
                match untitled {
                    Some(i) => {
                        self.active_tab = Some(i);
                        effects.extend(self.save_tab(i));
                    }
                    None => self.toast_info("已保存所有文件"),
                }
            }
            CommandId::ReopenClosedEditor => {
                if let Some(closed) = self.closed_tabs.pop() {
                    let highlight = HighlightCache::new(closed.doc.language, &closed.doc.lines());
                    self.tabs.push(EditorTab {
                        doc: closed.doc,
                        highlight,
                        scroll_y: closed.scroll_y,
                        scroll_x: closed.scroll_x,
                    });
                    self.active_tab = Some(self.tabs.len() - 1);
                    self.search.focused = false;
                    let title = self.tabs[self.tabs.len() - 1].doc.title.clone();
                    self.log(format!("已重新打开：{title}"));
                }
            }
            CommandId::CloseOtherEditors => {
                let mut i = self.tabs.len();
                while i > 0 {
                    i -= 1;
                    if Some(i) != self.active_tab && !self.is_tab_dirty(i) {
                        self.close_tab_inner(i);
                    }
                }
                let kept_dirty = (0..self.tabs.len())
                    .any(|i| Some(i) != self.active_tab && self.is_tab_dirty(i));
                if kept_dirty {
                    self.toast_info("已保留有未保存更改的编辑器");
                }
            }
            CommandId::CloseAllEditors => {
                let mut i = self.tabs.len();
                while i > 0 {
                    i -= 1;
                    if !self.is_tab_dirty(i) {
                        self.close_tab_inner(i);
                    }
                }
                if !self.tabs.is_empty() {
                    self.toast_info("已保留有未保存更改的编辑器");
                }
            }
            CommandId::CloseSavedEditors => {
                let mut i = self.tabs.len();
                while i > 0 {
                    i -= 1;
                    if !self.is_tab_dirty(i) {
                        self.close_tab_inner(i);
                    }
                }
            }
            CommandId::GotoLine => self.open_palette(PaletteMode::GotoLine),
            CommandId::ChangeLanguage => self.open_palette(PaletteMode::Languages),
            CommandId::ToggleLineComment => {
                if let Some(idx) = self.active_tab {
                    if self.tabs[idx].doc.toggle_line_comment() {
                        self.after_edit(idx);
                    }
                }
            }
            CommandId::DuplicateLine => {
                if let Some(idx) = self.active_tab {
                    if self.tabs[idx].doc.duplicate_lines() {
                        self.after_edit(idx);
                    }
                }
            }
            CommandId::MoveLineUp => {
                if let Some(idx) = self.active_tab {
                    if self.tabs[idx].doc.move_lines(-1) {
                        self.after_edit(idx);
                    }
                }
            }
            CommandId::MoveLineDown => {
                if let Some(idx) = self.active_tab {
                    if self.tabs[idx].doc.move_lines(1) {
                        self.after_edit(idx);
                    }
                }
            }
            CommandId::ZoomIn => self.zoom_editor(0.1),
            CommandId::ZoomOut => self.zoom_editor(-0.1),
            CommandId::ZoomReset => {
                self.zoom = 1.0;
                self.apply_zoom();
            }
            CommandId::ToggleEol => {
                if let Some(idx) = self.active_tab {
                    let eol = match self.tabs[idx].doc.eol {
                        Eol::Lf => Eol::CrLf,
                        Eol::CrLf => Eol::Lf,
                    };
                    self.tabs[idx].doc.eol = eol;
                    self.tabs[idx].doc.modified = true;
                    self.log(format!(
                        "已将行尾序列切换为 {}",
                        match eol {
                            Eol::Lf => "LF",
                            Eol::CrLf => "CRLF",
                        }
                    ));
                }
            }
        }
        effects
    }

    fn new_file(&mut self) {
        self.untitled_counter += 1;
        let title = format!("Untitled-{}", self.untitled_counter);
        let doc = Document::empty(title, Language::PlainText);
        let highlight = HighlightCache::new(doc.language, &doc.lines());
        self.tabs.push(EditorTab {
            doc,
            highlight,
            scroll_y: 0.0,
            scroll_x: 0.0,
        });
        self.active_tab = Some(self.tabs.len() - 1);
        self.search.focused = false;
        self.log(format!("已新建文件：Untitled-{}", self.untitled_counter));
    }

    /// 打开文件（可跳转到指定行 / 列，0 起始）。已打开则直接激活。
    pub fn open_file(&mut self, path: &Path, line: Option<usize>, col: Option<usize>) -> Vec<Effect> {
        let canonical = std::fs::canonicalize(path)
            .map(|p| strip_verbatim(&p))
            .unwrap_or_else(|_| path.to_path_buf());
        if let Some(idx) = self
            .tabs
            .iter()
            .position(|t| t.doc.path.as_deref() == Some(canonical.as_path()))
        {
            self.active_tab = Some(idx);
            self.search.focused = false;
            self.jump_to(idx, line, col);
            return Vec::new();
        }
        match Document::load(&canonical) {
            Ok(doc) => {
                let highlight = HighlightCache::new(doc.language, &doc.lines());
                self.tabs.push(EditorTab {
                    doc,
                    highlight,
                    scroll_y: 0.0,
                    scroll_x: 0.0,
                });
                let idx = self.tabs.len() - 1;
                self.active_tab = Some(idx);
                self.search.focused = false;
                self.push_recent(&canonical);
                self.log(format!("已打开文件：{}", canonical.display()));
                self.relayout();
                self.jump_to(idx, line, col);
            }
            Err(err) => self.toast_error(err),
        }
        Vec::new()
    }

    fn jump_to(&mut self, idx: usize, line: Option<usize>, col: Option<usize>) {
        if idx >= self.tabs.len() {
            return;
        }
        let area_h = self.layout.editor.h;
        let line_height = self.line_height;
        {
            let tab = &mut self.tabs[idx];
            let max_line = tab.doc.line_count().saturating_sub(1);
            let l = line.unwrap_or(0).min(max_line);
            let c = col.unwrap_or(0).min(tab.doc.line_len(l));
            tab.doc.cursor = Cursor::new(l, c);
            tab.doc.selection = None;
            if line.is_some() {
                tab.scroll_y = (l as f32 * line_height - area_h * 0.35).max(0.0);
                tab.scroll_x = 0.0;
            }
        }
        self.clamp_scrolls();
        if self.find.open {
            self.refresh_find_matches();
        }
    }

    /// 打开文件夹作为工作区。
    pub fn open_folder(&mut self, path: &Path) -> Vec<Effect> {
        self.workspace_open_request = self.workspace_open_request.wrapping_add(1);
        self.log(format!("正在打开文件夹：{}", path.display()));
        vec![Effect::WorkspaceOpen {
            path: path.to_path_buf(),
            request_id: self.workspace_open_request,
        }]
    }

    /// 磁盘内容变化后刷新：后台重读工作区目录（保留展开状态），
    /// 并立即重载磁盘上已修改且当前没有未保存改动的打开文件。
    pub fn refresh_from_disk(&mut self) -> Vec<Effect> {
        self.reload_open_files_from_disk();
        self.schedule_workspace_refresh();
        let effects = std::mem::take(&mut self.pending_bg_effects);
        self.relayout();
        self.clamp_scrolls();
        effects
    }

    /// 重载磁盘上已变更且无未保存修改的已打开文件（同步，小量 IO）。
    fn reload_open_files_from_disk(&mut self) {
        let mut reloaded: Vec<String> = Vec::new();
        for i in 0..self.tabs.len() {
            if self.tabs[i].doc.modified || self.tabs[i].doc.read_only {
                continue;
            }
            let Some(path) = self.tabs[i].doc.path.clone() else {
                continue;
            };
            let Ok(meta) = std::fs::metadata(&path) else {
                continue;
            };
            if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
                continue;
            }
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            if bytes.iter().take(8192).any(|b| *b == 0) {
                continue;
            }
            let text = String::from_utf8_lossy(&bytes);
            let current = self.tabs[i].doc.to_text().replace("\r\n", "\n");
            let new_text = text.replace("\r\n", "\n");
            if current == new_text {
                continue;
            }
            let cursor = self.tabs[i].doc.cursor;
            let selection = self.tabs[i].doc.selection;
            let title = self.tabs[i].doc.title.clone();
            let language = self.tabs[i].doc.language;
            let mut doc = Document::from_text(Some(path.clone()), title.clone(), language, &text);
            doc.cursor = doc.clamp_pos(cursor);
            doc.selection = selection;
            self.tabs[i].doc = doc;
            let tab = &mut self.tabs[i];
            tab.highlight.rebuild(&tab.doc.lines());
            reloaded.push(title);
        }
        for name in reloaded {
            self.log(format!("文件已在磁盘上更改，已重新加载：{name}"));
        }
        if self.find.open {
            self.refresh_find_matches();
        }
    }

    fn schedule_search(&mut self) {
        let query = self.search.query.clone();
        if query.is_empty() {
            self.search.groups.clear();
            self.search.searched = false;
            self.search.truncated = false;
            self.search.total_matches = 0;
            self.search.scroll_y = 0.0;
            self.search.pending = false;
            return;
        }
        let Some(root) = self.workspace.as_ref().map(|w| w.root.clone()) else {
            self.search.groups.clear();
            self.search.searched = true;
            self.search.truncated = false;
            self.search.total_matches = 0;
            self.search.pending = false;
            return;
        };
        self.search.request_id = self.search.request_id.wrapping_add(1);
        self.search.pending = true;
        self.pending_bg_effects.push(Effect::WorkspaceSearch {
            root,
            query,
            case_sensitive: self.search.case_sensitive,
            max_matches: 200,
            request_id: self.search.request_id,
        });
    }

    fn schedule_workspace_refresh(&mut self) {
        let Some(ws) = self.workspace.as_ref() else {
            return;
        };
        let mut expanded = Vec::new();
        crate::workspace::collect_expanded(&ws.root_node, &mut expanded);
        self.workspace_refresh_request = self.workspace_refresh_request.wrapping_add(1);
        self.pending_bg_effects.push(Effect::WorkspaceRefresh {
            root: ws.root.clone(),
            expanded,
            request_id: self.workspace_refresh_request,
        });
    }

    fn toggle_dir(&mut self, path: &Path) {
        if let Some(ws) = self.workspace.as_mut() {
            ws.toggle_dir(path);
        }
        self.refresh_rows();
        self.clamp_scrolls();
    }

    fn save_active(&mut self) -> Vec<Effect> {
        match self.active_tab {
            Some(idx) => self.save_tab(idx),
            None => Vec::new(),
        }
    }

    fn save_tab(&mut self, idx: usize) -> Vec<Effect> {
        if idx >= self.tabs.len() {
            return Vec::new();
        }
        if self.tabs[idx].doc.path.is_some() {
            let display = self.tabs[idx]
                .doc
                .path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            match self.tabs[idx].doc.save() {
                Ok(()) => self.log(format!("已保存：{display}")),
                Err(err) => self.toast_error(err),
            }
            Vec::new()
        } else {
            vec![Effect::RequestSaveAs(self.tabs[idx].doc.title.clone())]
        }
    }

    /// 另存为指定路径（平台层在对话框确认后调用）。
    pub fn save_active_as(&mut self, path: &Path) -> Vec<Effect> {
        let Some(idx) = self.active_tab else {
            return Vec::new();
        };
        let path = strip_verbatim(&std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()));
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("untitled")
            .to_string();
        let language = Language::from_path(&path);
        {
            let tab = &mut self.tabs[idx];
            tab.doc.path = Some(path.clone());
            tab.doc.title = name;
            tab.doc.language = language;
            tab.doc.read_only = false;
            tab.doc.message = None;
            tab.highlight = HighlightCache::new(language, &tab.doc.lines());
        }
        match self.tabs[idx].doc.save() {
            Ok(()) => {
                self.log(format!("已保存：{}", path.display()));
                self.push_recent(&path);
            }
            Err(err) => self.toast_error(err),
        }
        Vec::new()
    }

    fn is_tab_dirty(&self, idx: usize) -> bool {
        self.tabs
            .get(idx)
            .map(|t| t.doc.modified && !t.doc.read_only)
            .unwrap_or(false)
    }

    fn set_tab_language(&mut self, idx: usize, language: Language) {
        if idx >= self.tabs.len() {
            return;
        }
        let tab = &mut self.tabs[idx];
        tab.doc.language = language;
        tab.highlight = HighlightCache::new(language, &tab.doc.lines());
        let title = tab.doc.title.clone();
        self.log(format!(
            "已更改语言模式：{title} → {}",
            language.display_name()
        ));
    }

    /// 关闭标签：有未保存修改时弹出确认对话框。
    pub fn close_tab(&mut self, index: usize) -> Vec<Effect> {
        if index >= self.tabs.len() {
            return Vec::new();
        }
        let tab = &self.tabs[index];
        if tab.doc.modified && !tab.doc.read_only {
            let message = format!("是否保存对“{}”的更改？", tab.doc.title);
            self.confirm = Some(ConfirmState {
                tab_index: index,
                message,
            });
            return Vec::new();
        }
        self.close_tab_inner(index);
        Vec::new()
    }

    fn close_tab_inner(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        let tab = self.tabs.remove(index);
        self.closed_tabs.push(ClosedTab {
            doc: tab.doc,
            scroll_y: tab.scroll_y,
            scroll_x: tab.scroll_x,
        });
        if self.closed_tabs.len() > 20 {
            self.closed_tabs.remove(0);
        }
        if self.tabs.is_empty() {
            self.active_tab = None;
        } else {
            self.active_tab = match self.active_tab {
                Some(a) if a == index => Some(index.min(self.tabs.len() - 1)),
                Some(a) if a > index => Some(a - 1),
                other => other,
            };
        }
        self.relayout();
        self.clamp_scrolls();
        if self.find.open {
            if self.tabs.is_empty() {
                self.close_find();
            } else {
                self.refresh_find_matches();
            }
        }
    }

    // ------------------------------------------------------------ 编辑器内查找 / 替换

    /// 打开编辑器内查找（`replace` 为真时同时展开替换行）。Ctrl+F / Ctrl+H。
    pub fn open_find(&mut self, replace: bool) {
        let Some(idx) = self.active_tab else {
            return;
        };
        self.search.focused = false;
        self.terminal.focused = false;
        self.menu_open = None;
        self.find.open = true;
        self.find.show_replace = replace;
        self.find.focus = FindFocus::Query;
        // 用当前单行选区预填查找内容（与 VS Code 行为一致）
        let selected = self.tabs[idx].doc.selection_range().and_then(|(start, end)| {
            if start.line == end.line && start != end {
                let line = self.tabs[idx].doc.line(start.line);
                let a = char_to_byte(&line, start.col);
                let b = char_to_byte(&line, end.col);
                Some((start, end, line[a..b].to_string()))
            } else {
                None
            }
        });
        if let Some((_, _, text)) = &selected {
            if !text.is_empty() && text.chars().count() <= 200 {
                self.find.query = text.clone();
            }
        }
        self.refresh_find_matches();
        if let Some((start, end, _)) = selected {
            if let Some(i) = self.find.matches.iter().position(|m| {
                m.line == start.line && m.start == start.col && m.end == end.col
            }) {
                self.find.current = Some(i);
            }
        }
        self.jump_to_current_find();
        self.reset_blink();
    }

    /// 关闭编辑器内查找 / 替换浮层（保留当前选区）。
    pub fn close_find(&mut self) {
        self.find.open = false;
        self.find.focus = FindFocus::None;
        self.find.matches.clear();
        self.find.current = None;
    }

    /// 重新计算当前标签页的查找匹配；保留仍然有效的当前项，
    /// 否则选择光标所在（或其后最近）的匹配。
    fn refresh_find_matches(&mut self) {
        let Some(idx) = self.active_tab else {
            self.find.matches.clear();
            self.find.current = None;
            return;
        };
        let prev = self
            .find
            .current
            .and_then(|i| self.find.matches.get(i).copied());
        let doc = &self.tabs[idx].doc;
        let matches = compute_find_matches(
            &doc.lines(),
            &self.find.query,
            self.find.case_sensitive,
            self.find.whole_word,
        );
        self.find.matches = matches;
        if self.find.matches.is_empty() {
            self.find.current = None;
            return;
        }
        if let Some(prev) = prev {
            if let Some(i) = self.find.matches.iter().position(|m| *m == prev) {
                self.find.current = Some(i);
                return;
            }
        }
        let cur = doc.cursor;
        let pos = self
            .find
            .matches
            .iter()
            .position(|m| m.line > cur.line || (m.line == cur.line && m.end > cur.col))
            .unwrap_or(0);
        self.find.current = Some(pos);
    }

    /// 选中当前匹配并滚动到可见位置。
    fn jump_to_current_find(&mut self) {
        let Some(idx) = self.active_tab else {
            return;
        };
        let Some(m) = self
            .find
            .current
            .and_then(|i| self.find.matches.get(i).copied())
        else {
            return;
        };
        {
            let doc = &mut self.tabs[idx].doc;
            let start = Cursor::new(m.line, m.start);
            let end = Cursor::new(m.line, m.end);
            doc.cursor = end;
            doc.selection = Some(Selection::new(start, end));
        }
        self.reset_blink();
        self.ensure_cursor_visible();
    }

    /// 跳到下一个 / 上一个匹配（循环）。
    fn find_step(&mut self, forward: bool) {
        if !self.find.open {
            return;
        }
        let n = self.find.matches.len();
        if n == 0 {
            return;
        }
        let cur = self.find.current.unwrap_or(0) as i32;
        let next = if forward {
            (cur + 1).rem_euclid(n as i32)
        } else {
            (cur - 1).rem_euclid(n as i32)
        };
        self.find.current = Some(next as usize);
        self.jump_to_current_find();
    }

    /// 替换当前匹配，并跳到下一个匹配。
    fn find_replace_one(&mut self) {
        let Some(idx) = self.active_tab else {
            return;
        };
        let Some(m) = self
            .find
            .current
            .and_then(|i| self.find.matches.get(i).copied())
        else {
            return;
        };
        if self.tabs[idx].doc.read_only {
            return;
        }
        let replacement = self.find.replacement.clone();
        let start = Cursor::new(m.line, m.start);
        let end = Cursor::new(m.line, m.end);
        let changed = self.tabs[idx].doc.replace_range(start, end, &replacement);
        if changed {
            self.after_edit(idx);
            self.jump_to_current_find();
        }
    }

    /// 替换当前标签页中的全部匹配（单次撤销快照）。
    fn find_replace_all(&mut self) {
        let Some(idx) = self.active_tab else {
            return;
        };
        if self.tabs[idx].doc.read_only || self.find.matches.is_empty() {
            return;
        }
        let replacement = self.find.replacement.clone();
        let matches = self.find.matches.clone();
        let mut count = 0usize;
        let changed = {
            let doc = &mut self.tabs[idx].doc;
            let lines = doc.lines();
            let mut new_lines = lines.clone();
            for (li, line) in lines.iter().enumerate() {
                let mut out = String::with_capacity(line.len());
                let mut last = 0usize;
                let mut touched = false;
                for m in matches.iter().filter(|m| m.line == li) {
                    let a = char_to_byte(line, m.start);
                    let b = char_to_byte(line, m.end);
                    if a < last {
                        continue;
                    }
                    out.push_str(&line[last..a]);
                    out.push_str(&replacement);
                    last = b;
                    count += 1;
                    touched = true;
                }
                if touched {
                    out.push_str(&line[last..]);
                    new_lines[li] = out;
                }
            }
            let cursor = doc.cursor;
            doc.replace_lines(new_lines, cursor, None)
        };
        if changed {
            self.after_edit(idx);
            self.toast_info(format!("已替换 {count} 处匹配"));
        }
    }

    /// 循环切换标签页（Ctrl+Tab / Ctrl+PageDown 等）。
    fn cycle_tab(&mut self, delta: i32) {
        let n = self.tabs.len();
        if n == 0 {
            return;
        }
        let cur = self.active_tab.unwrap_or(0) as i32;
        let next = (cur + delta).rem_euclid(n as i32) as usize;
        self.active_tab = Some(next);
        self.find.focus = FindFocus::None;
        if self.find.open {
            self.refresh_find_matches();
        }
    }

    // ------------------------------------------------------------ 命令面板

    fn open_palette(&mut self, mode: PaletteMode) {
        self.chord_k = false;
        self.menu_open = None;
        self.terminal_menu = None;
        self.about_visible = false;
        self.search.focused = false;
        self.terminal.focused = false;
        let all_files: Vec<PathBuf> = if mode == PaletteMode::Files {
            self.workspace
                .as_ref()
                .map(|w| w.list_files(MAX_QUICK_OPEN_FILES))
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        self.palette = Some(PaletteState {
            mode,
            query: String::new(),
            items: Vec::new(),
            all_files,
            selected: 0,
            scroll: 0,
        });
        self.refresh_palette();
    }

    fn refresh_palette(&mut self) {
        let Some((mode, query, all_files)) = self
            .palette
            .as_ref()
            .map(|p| (p.mode, p.query.clone(), p.all_files.clone()))
        else {
            return;
        };
        let items: Vec<PaletteItem> = match mode {
            PaletteMode::Commands => filter_commands(&query)
                .into_iter()
                .map(|def| PaletteItem {
                    label: def.title.to_string(),
                    detail: String::new(),
                    keybinding: if def.keybinding.is_empty() {
                        None
                    } else {
                        Some(def.keybinding.to_string())
                    },
                    command: Some(def.id),
                    path: None,
                    line: None,
                    col: None,
                    language: None,
                })
                .collect(),
            PaletteMode::Files => {
                let trimmed = query.trim();
                let mut scored: Vec<(i32, &PathBuf)> = all_files
                    .iter()
                    .filter_map(|path| {
                        let rel = self
                            .workspace
                            .as_ref()
                            .map(|w| w.relative(path))
                            .unwrap_or_else(|| path.to_string_lossy().to_string());
                        if trimmed.is_empty() {
                            return Some((0, path));
                        }
                        let name = path
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or_default();
                        let name_score = fuzzy_match(trimmed, name);
                        let rel_score = fuzzy_match(trimmed, &rel);
                        match (name_score, rel_score) {
                            (Some(n), Some(r)) => Some((n.max(r) + 10, path)),
                            (Some(n), None) => Some((n + 10, path)),
                            (None, Some(r)) => Some((r, path)),
                            (None, None) => None,
                        }
                    })
                    .collect();
                if !trimmed.is_empty() {
                    scored.sort_by(|a, b| b.0.cmp(&a.0));
                }
                scored
                    .into_iter()
                    .map(|(_, path)| {
                        let name = path
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or_default()
                            .to_string();
                        let rel = self
                            .workspace
                            .as_ref()
                            .map(|w| w.relative(path))
                            .unwrap_or_default();
                        let detail = match rel.rfind('/') {
                            Some(idx) => rel[..idx].to_string(),
                            None => String::new(),
                        };
                        PaletteItem {
                            label: name,
                            detail,
                            keybinding: None,
                            command: None,
                            path: Some(path.clone()),
                            line: None,
                            col: None,
                            language: None,
                        }
                    })
                    .collect()
            }
            PaletteMode::GotoLine => {
                let trimmed = query.trim();
                let label = match parse_goto(trimmed) {
                    Some((line, col)) => format!("转到第 {line} 行，第 {col} 列"),
                    None if trimmed.is_empty() => "输入行号或 行:列，按 Enter 跳转".to_string(),
                    None => "无法识别，请输入例如 12 或 12:5".to_string(),
                };
                vec![PaletteItem {
                    label,
                    detail: String::new(),
                    keybinding: None,
                    command: None,
                    path: None,
                    line: None,
                    col: None,
                    language: None,
                }]
            }
            PaletteMode::Languages => {
                let trimmed = query.trim();
                let mut langs: Vec<Language> = Language::ALL.to_vec();
                if !trimmed.is_empty() {
                    let mut scored: Vec<(i32, Language)> = langs
                        .iter()
                        .filter_map(|lang| {
                            fuzzy_match(trimmed, lang.display_name()).map(|score| (score, *lang))
                        })
                        .collect();
                    scored.sort_by(|a, b| b.0.cmp(&a.0));
                    langs = scored.into_iter().map(|(_, lang)| lang).collect();
                }
                langs
                    .into_iter()
                    .map(|lang| PaletteItem {
                        label: lang.display_name().to_string(),
                        detail: String::new(),
                        keybinding: None,
                        command: None,
                        path: None,
                        line: None,
                        col: None,
                        language: Some(lang),
                    })
                    .collect()
            }
        };
        if let Some(p) = self.palette.as_mut() {
            p.items = items;
            p.selected = 0;
            p.scroll = 0;
        }
    }

    fn palette_move(&mut self, delta: i32) {
        let Some(p) = self.palette.as_mut() else {
            return;
        };
        if p.items.is_empty() {
            p.selected = 0;
            p.scroll = 0;
            return;
        }
        let last = p.items.len() - 1;
        let next = (p.selected as i32 + delta).clamp(0, last as i32) as usize;
        p.selected = next;
        if next < p.scroll {
            p.scroll = next;
        }
        if next >= p.scroll + PALETTE_MAX_VISIBLE {
            p.scroll = next + 1 - PALETTE_MAX_VISIBLE;
        }
    }

    fn palette_backspace(&mut self) {
        if let Some(p) = self.palette.as_mut() {
            p.query.pop();
        }
        self.refresh_palette();
    }

    fn palette_activate(&mut self) -> Vec<Effect> {
        let Some(p) = self.palette.take() else {
            return Vec::new();
        };
        if p.mode == PaletteMode::GotoLine {
            if let Some((line, col)) = parse_goto(&p.query) {
                if let Some(idx) = self.active_tab {
                    self.jump_to(idx, Some(line - 1), Some(col - 1));
                    self.reset_blink();
                }
            }
            return Vec::new();
        }
        let Some(item) = p.items.get(p.selected).cloned() else {
            return Vec::new();
        };
        if let Some(lang) = item.language {
            if let Some(idx) = self.active_tab {
                self.set_tab_language(idx, lang);
            }
            return Vec::new();
        }
        if let Some(cmd) = item.command {
            return self.execute_command(cmd);
        }
        if let Some(path) = item.path {
            return self.open_file(&path, item.line, item.col);
        }
        Vec::new()
    }

    // ------------------------------------------------------------ 搜索

}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_find::parse_goto;

    fn app() -> IdeApp {
        let mut app = IdeApp::new(1400.0, 900.0);
        app.handle(InputEvent::Resize {
            width: 1400.0,
            height: 900.0,
        });
        app
    }

    fn key(app: &mut IdeApp, key: Key, ctrl: bool, shift: bool) -> Vec<Effect> {
        app.handle(InputEvent::Key {
            key,
            modifiers: Modifiers {
                ctrl,
                shift,
                alt: false,
            },
        })
    }

    fn click(app: &mut IdeApp, x: f32, y: f32) -> Vec<Effect> {
        app.handle(InputEvent::MouseMove { x, y });
        let effects = app.handle(InputEvent::MouseDown {
            x,
            y,
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
            clicks: 1,
        });
        app.handle(InputEvent::MouseUp {
            x,
            y,
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
        });
        effects
    }

    #[test]
    fn 标题栏与菜单点击() {
        let mut app = app();
        // 点击“文件”菜单
        let menus = menus();
        let titles: Vec<&str> = menus.iter().map(|m| m.title).collect();
        let rects = menu_title_rects(app.layout.title_bar, &titles);
        let r = rects[0];
        click(&mut app, r.x + 4.0, r.y + 10.0);
        assert_eq!(app.menu_open, Some(0));
        // 点击“新建文本文件”菜单项
        let drop = menu_dropdown_rect(r.x, r.bottom(), &app.layout, &menus[0].entries);
        let items = menu_entry_rects(drop, &menus[0].entries);
        let item = items[0].unwrap();
        click(&mut app, item.x + 10.0, item.y + 8.0);
        assert_eq!(app.menu_open, None);
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.tabs[0].doc.title, "Untitled-1");

        // 点击关闭按钮返回退出效果
        let (_, _, _, _, close) = title_bar_controls(app.layout.title_bar);
        let effects = click(&mut app, close.x + 10.0, close.y + 10.0);
        assert_eq!(effects, vec![Effect::Exit]);
    }

    #[test]
    fn 工作区打开文件编辑保存与关闭确认() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src").join("main.rs"), "fn main() {}\n").unwrap();

        let mut app = app();
        app.open_folder(root);
        assert_eq!(app.explorer.rows.len(), 1);
        assert_eq!(app.explorer.rows[0].name, "src");

        // 点击文件夹行展开
        let el = app.explorer_layout().unwrap();
        let sx = root_x(&app);
        let row_y = el.rows_origin_y + 10.0;
        click(&mut app, sx + 80.0, row_y);
        assert_eq!(app.explorer.rows.len(), 2);
        assert_eq!(app.explorer.rows[1].name, "main.rs");

        // 点击文件行打开
        let file_y = el.rows_origin_y + ROW_HEIGHT + 10.0;
        click(&mut app, sx + 90.0, file_y);
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.tabs[0].doc.language, Language::Rust);
        assert!(app.active_tab().unwrap().doc.path.is_some());

        // 点击编辑区并输入（点击在第 0 列）
        let geo = app.editor_geometry();
        click(&mut app, geo.text_left + 1.0, geo.area.y + 10.0);
        app.handle(InputEvent::Text("// hi".into()));
        assert_eq!(app.tabs[0].doc.line(0), "// hifn main() {}");
        assert!(app.tabs[0].doc.modified);

        // Ctrl+S 保存到磁盘
        let effects = key(&mut app, Key::Letter('S'), true, false);
        assert!(effects.is_empty());
        let saved = std::fs::read_to_string(root.join("src").join("main.rs")).unwrap();
        assert_eq!(saved, "// hifn main() {}\n");
        assert!(!app.tabs[0].doc.modified);

        // 再次编辑后 Ctrl+W 触发确认
        app.handle(InputEvent::Text("x".into()));
        key(&mut app, Key::Letter('W'), true, false);
        assert!(app.confirm.is_some());
        let rects = app.confirm_button_rects();
        let dont = rects.iter().find(|(c, _)| *c == ConfirmChoice::DontSave).unwrap().1;
        click(&mut app, dont.x + 5.0, dont.y + 5.0);
        assert!(app.tabs.is_empty());
        assert!(app.confirm.is_none());
    }

    fn root_x(app: &IdeApp) -> f32 {
        app.layout.sidebar.unwrap().x
    }

    #[test]
    fn 命令面板与快捷键() {
        let mut app = app();
        key(&mut app, Key::Letter('P'), true, true);
        assert!(app.palette.is_some());
        assert_eq!(app.palette.as_ref().unwrap().mode, PaletteMode::Commands);
        app.handle(InputEvent::Text("新建".into()));
        let p = app.palette.as_ref().unwrap();
        assert!(p.items.iter().any(|i| i.command == Some(CommandId::NewFile)));
        key(&mut app, Key::Enter, false, false);
        assert!(app.palette.is_none());
        assert_eq!(app.tabs.len(), 1);

        // Ctrl+B 切换侧边栏，Ctrl+J 切换面板，Ctrl+` 切换终端
        key(&mut app, Key::Letter('B'), true, false);
        assert!(!app.sidebar_visible);
        key(&mut app, Key::Letter('B'), true, false);
        assert!(app.sidebar_visible);
        key(&mut app, Key::Letter('J'), true, false);
        assert!(app.panel_visible);
        assert_eq!(app.panel_tab, PanelTab::Terminal);
        key(&mut app, Key::Backquote, true, false);
        assert!(!app.panel_visible);
        key(&mut app, Key::Backquote, true, false);
        assert!(app.panel_visible);
        assert_eq!(app.panel_tab, PanelTab::Terminal);
    }

    #[test]
    fn 搜索视图与快速打开() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("a.rs"), "fn hello() {}\nlet hello = 1;\n").unwrap();
        std::fs::write(root.join("b.txt"), "nothing\n").unwrap();

        let mut app = app();
        app.open_folder(root);
        key(&mut app, Key::Letter('F'), true, true);
        assert_eq!(app.sidebar_view, SidebarView::Search);
        assert!(app.search.focused);
        app.handle(InputEvent::Text("hello".into()));
        assert_eq!(app.search.groups.len(), 1);
        assert_eq!(app.search.total_matches, 2);
        // 点击第二条匹配跳转到第 2 行
        let rows = app.search_row_rects();
        let second = rows.iter().find(|r| r.matcher == Some(1)).unwrap();
        click(&mut app, second.rect.x + 40.0, second.rect.y + 10.0);
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.tabs[0].doc.cursor.line, 1);
        assert_eq!(app.tabs[0].doc.cursor.col, 4);

        // Ctrl+P 快速打开并输入过滤
        key(&mut app, Key::Letter('P'), true, false);
        assert_eq!(app.palette.as_ref().unwrap().mode, PaletteMode::Files);
        app.handle(InputEvent::Text("btxt".into()));
        let p = app.palette.as_ref().unwrap();
        assert_eq!(p.items.len(), 1);
        assert_eq!(p.items[0].label, "b.txt");
        key(&mut app, Key::Enter, false, false);
        assert_eq!(app.tabs.len(), 2);
        assert_eq!(app.tabs[1].doc.title, "b.txt");
    }

    #[test]
    fn 编辑器鼠标定位与滚轮滚动() {
        let mut app = app();
        key(&mut app, Key::Letter('N'), true, false);
        for i in 0..80 {
            app.handle(InputEvent::Text(format!("line {i}")));
            app.handle(InputEvent::Key {
                key: Key::Enter,
                modifiers: Modifiers::default(),
            });
            app.handle(InputEvent::Text("abcdef".into()));
            app.handle(InputEvent::Key {
                key: Key::Enter,
                modifiers: Modifiers::default(),
            });
        }
        // 回到文档开头，让视口滚到顶部
        key(&mut app, Key::Home, true, false);
        let geo = app.editor_geometry();
        assert!(geo.max_scroll_y > 0.0);
        assert_eq!(app.active_tab().unwrap().scroll_y, 0.0);
        // 点击第 3 行第 2 列附近（第 3 行内容为 "line 1"）
        let x = geo.text_left + geo.char_width * 2.0 + 1.0;
        let y = geo.area.y + geo.line_height * 2.0 + 5.0;
        click(&mut app, x, y);
        let doc = &app.active_tab().unwrap().doc;
        assert_eq!(doc.cursor.line, 2);
        assert_eq!(doc.cursor.col, 2);
        assert_eq!(doc.line(2), "line 1");

        // 滚轮向下滚动
        app.handle(InputEvent::MouseWheel {
            x: geo.area.x + 50.0,
            y: geo.area.y + 50.0,
            delta_y: -60.0,
            delta_x: 0.0,
            modifiers: Modifiers::default(),
        });
        assert!(app.active_tab().unwrap().scroll_y > 0.0);

        // 撤销 / 重做
        key(&mut app, Key::Letter('Z'), true, false);
        key(&mut app, Key::Letter('Y'), true, false);
    }

    #[test]
    fn 关闭确认之保存分支() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let file = root.join("a.txt");
        std::fs::write(&file, "abc").unwrap();
        let mut app = app();
        app.open_file(&file, None, None);
        app.handle(InputEvent::Text("X".into()));
        assert!(app.tabs[0].doc.modified);
        key(&mut app, Key::Letter('W'), true, false);
        assert!(app.confirm.is_some());
        // 回车 = 保存并关闭
        key(&mut app, Key::Enter, false, false);
        assert!(app.tabs.is_empty());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "Xabc");
    }

    #[test]
    fn 编辑器内查找与替换() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let file = root.join("a.rs");
        std::fs::write(&file, "let foo = 1;\nlet foo_bar = foo;\nfn foo() {}\n").unwrap();
        let mut app = app();
        app.open_file(&file, None, None);

        // Ctrl+F 打开查找浮层并输入
        key(&mut app, Key::Letter('F'), true, false);
        assert!(app.find.open);
        assert_eq!(app.find.focus, FindFocus::Query);
        app.handle(InputEvent::Text("foo".into()));
        // foo_bar 中的 foo 也算 → 共 4 处
        assert_eq!(app.find.matches.len(), 4);
        assert_eq!(app.find.current, Some(0));
        let doc = &app.tabs[0].doc;
        assert_eq!(doc.selected_text().unwrap(), "foo");
        assert_eq!(doc.cursor, Cursor::new(0, 7));

        // Enter 跳到下一个
        key(&mut app, Key::Enter, false, false);
        assert_eq!(app.find.current, Some(1));
        assert_eq!(app.tabs[0].doc.cursor.line, 1);
        assert_eq!(app.tabs[0].doc.cursor.col, 7);

        // Shift+Enter 回到上一个
        key(&mut app, Key::Enter, false, true);
        assert_eq!(app.find.current, Some(0));
        assert_eq!(app.tabs[0].doc.cursor.line, 0);

        // 全词匹配：foo_bar 中的 foo 不再匹配
        let fl = find_layout(app.layout.editor, app.find.show_replace);
        click(&mut app, fl.word_toggle.x + 5.0, fl.word_toggle.y + 5.0);
        assert!(app.find.whole_word);
        assert_eq!(app.find.matches.len(), 3);

        // 区分大小写：追加 B 后无结果，退格恢复
        click(&mut app, fl.case_toggle.x + 5.0, fl.case_toggle.y + 5.0);
        assert!(app.find.case_sensitive);
        assert_eq!(app.find.matches.len(), 3);
        click(&mut app, fl.find_input.x + 20.0, fl.find_input.y + 10.0);
        app.handle(InputEvent::Text("B".into()));
        assert!(app.find.matches.is_empty());
        assert_eq!(app.find.current, None);
        key(&mut app, Key::Backspace, false, false);
        assert_eq!(app.find.matches.len(), 3);

        // Ctrl+H 展开替换，Tab 切到替换输入框
        key(&mut app, Key::Letter('H'), true, false);
        assert!(app.find.show_replace);
        assert_eq!(app.find.focus, FindFocus::Query);
        key(&mut app, Key::Tab, false, false);
        assert_eq!(app.find.focus, FindFocus::Replace);
        app.handle(InputEvent::Text("bar".into()));
        assert_eq!(app.find.replacement, "bar");

        // 全部替换（3 处），可一次撤销
        let fl = find_layout(app.layout.editor, app.find.show_replace);
        let all = fl.replace_all.unwrap();
        click(&mut app, all.x + 5.0, all.y + 5.0);
        assert_eq!(app.tabs[0].doc.line(0), "let bar = 1;");
        assert_eq!(app.tabs[0].doc.line(1), "let foo_bar = bar;");
        assert_eq!(app.tabs[0].doc.line(2), "fn bar() {}");
        assert!(app.tabs[0].doc.modified);
        assert!(app.find.matches.is_empty());
        key(&mut app, Key::Letter('Z'), true, false);
        assert_eq!(app.tabs[0].doc.line(0), "let foo = 1;");
        assert_eq!(app.tabs[0].doc.line(1), "let foo_bar = foo;");

        // 逐个替换：先输入替换文本再点击“替换”
        app.find.replacement.clear();
        app.tabs[0].doc.selection = Some(Selection::new(Cursor::new(0, 4), Cursor::new(0, 7)));
        app.tabs[0].doc.cursor = Cursor::new(0, 7);
        key(&mut app, Key::Letter('H'), true, false);
        assert_eq!(app.find.current, Some(0));
        click(&mut app, fl.find_input.x + 20.0, fl.find_input.y + 10.0);
        key(&mut app, Key::Tab, false, false);
        app.handle(InputEvent::Text("baz".into()));
        let one = fl.replace_one.unwrap();
        click(&mut app, one.x + 5.0, one.y + 5.0);
        assert_eq!(app.tabs[0].doc.line(0), "let baz = 1;");
        assert_eq!(app.tabs[0].doc.line(1), "let foo_bar = foo;");
        // 替换后自动选中下一个匹配
        assert_eq!(app.tabs[0].doc.cursor.line, 1);
        assert_eq!(app.tabs[0].doc.selected_text().unwrap(), "foo");

        // Esc 关闭浮层
        key(&mut app, Key::Escape, false, false);
        assert!(!app.find.open);
        assert_eq!(app.find.focus, FindFocus::None);
        assert!(app.find.matches.is_empty());
    }

    #[test]
    fn 查找跨标签与标签切换() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let a = root.join("a.txt");
        let b = root.join("b.txt");
        std::fs::write(&a, "alpha\nalpha\n").unwrap();
        std::fs::write(&b, "alpha beta\n").unwrap();
        let mut app = app();
        app.open_file(&a, None, None);
        app.open_file(&b, None, None);
        assert_eq!(app.active_tab, Some(1));

        key(&mut app, Key::Letter('F'), true, false);
        app.handle(InputEvent::Text("alpha".into()));
        assert_eq!(app.find.matches.len(), 1);

        // Ctrl+Shift+Tab 切到上一个标签，匹配按新标签重新计算
        key(&mut app, Key::Tab, true, true);
        assert_eq!(app.active_tab, Some(0));
        assert_eq!(app.find.focus, FindFocus::None);
        assert_eq!(app.find.matches.len(), 2);

        // Ctrl+Tab 回到下一个
        key(&mut app, Key::Tab, true, false);
        assert_eq!(app.active_tab, Some(1));
        assert_eq!(app.find.matches.len(), 1);

        // Ctrl+PageUp / Ctrl+PageDown
        key(&mut app, Key::PageUp, true, false);
        assert_eq!(app.active_tab, Some(0));
        key(&mut app, Key::PageDown, true, false);
        assert_eq!(app.active_tab, Some(1));

        // F3 / Shift+F3 在浮层未聚焦时也能跳转
        key(&mut app, Key::F3, false, false);
        assert_eq!(app.find.current, Some(0));
        key(&mut app, Key::F3, false, true);
        assert_eq!(app.find.current, Some(0));

        // 打开查找时用当前单行选区预填查询
        let doc = &mut app.tabs[1].doc;
        doc.selection = Some(Selection::new(Cursor::new(0, 0), Cursor::new(0, 5)));
        doc.cursor = Cursor::new(0, 5);
        key(&mut app, Key::Letter('F'), true, false);
        assert_eq!(app.find.query, "alpha");
    }

    #[test]
    fn 缩放跳转解析与重新打开编辑器() {
        let mut app = app();
        key(&mut app, Key::Equals, true, false);
        assert!((app.zoom - 1.1).abs() < 1e-6);
        key(&mut app, Key::Minus, true, false);
        assert!((app.zoom - 1.0).abs() < 1e-6);
        key(&mut app, Key::Equals, true, false);
        key(&mut app, Key::Num0, true, false);
        assert!((app.zoom - 1.0).abs() < 1e-6);
        assert_eq!(parse_goto("12"), Some((12, 1)));
        assert_eq!(parse_goto("3:7"), Some((3, 7)));
        assert_eq!(parse_goto("0"), None);
        assert_eq!(parse_goto("x"), None);

        key(&mut app, Key::Letter('N'), true, false);
        assert_eq!(app.tabs.len(), 1);
        key(&mut app, Key::Letter('W'), true, false);
        assert!(app.tabs.is_empty());
        key(&mut app, Key::Letter('T'), true, true);
        assert_eq!(app.tabs.len(), 1);
    }

    #[test]
    fn 跳转面板语言模式与行操作命令() {
        let mut app = app();
        key(&mut app, Key::Letter('N'), true, false);
        app.handle(InputEvent::Text("alpha".into()));
        key(&mut app, Key::Enter, false, false);
        app.handle(InputEvent::Text("beta".into()));

        key(&mut app, Key::Letter('G'), true, false);
        assert_eq!(
            app.palette.as_ref().map(|p| p.mode),
            Some(PaletteMode::GotoLine)
        );
        app.handle(InputEvent::Text("2".into()));
        key(&mut app, Key::Enter, false, false);
        assert_eq!(app.tabs[0].doc.cursor.line, 1);

        app.set_tab_language(0, Language::Rust);
        app.execute_command(CommandId::ToggleLineComment);
        assert_eq!(app.tabs[0].doc.line(1), "// beta");

        let before = app.tabs[0].doc.line_count();
        app.execute_command(CommandId::DuplicateLine);
        assert_eq!(app.tabs[0].doc.line_count(), before + 1);

        app.execute_command(CommandId::ToggleEol);
        assert_eq!(app.tabs[0].doc.eol, Eol::CrLf);
    }

    fn terminal_line(app: &IdeApp, row: usize) -> String {
        let rows = app.terminal.emulator.visible_rows();
        let text: String = rows[row]
            .iter()
            .filter(|c| c.ch != '\0')
            .map(|c| c.ch)
            .collect();
        text.trim_end().to_string()
    }

    fn terminal_menu_click(app: &mut IdeApp, action: TerminalMenuAction) -> Vec<Effect> {
        let r = app
            .terminal_menu_items()
            .into_iter()
            .find(|(a, _)| *a == action)
            .map(|(_, r)| r)
            .expect("菜单应包含该动作");
        click(app, r.x + r.w / 2.0, r.y + r.h / 2.0)
    }

    #[test]
    fn 终端启动输入粘贴与退出重启() {
        let mut app = app();
        let fx = key(&mut app, Key::Letter('J'), true, false);
        assert!(app.panel_visible);
        assert_eq!(app.panel_tab, PanelTab::Terminal);
        assert!(app.terminal.focused);
        assert_eq!(app.terminal.status, TerminalStatus::Running);
        let spawn = fx.iter().find_map(|e| match e {
            Effect::TerminalSpawn { cols, rows, .. } => Some((*cols, *rows)),
            _ => None,
        });
        let (cols, rows) = spawn.expect("首次显示终端应请求启动 PTY");
        assert_eq!((app.terminal.cols, app.terminal.rows), (cols, rows));
        assert_eq!(app.terminal.emulator.cols(), cols as usize);
        assert_eq!(app.terminal.emulator.rows(), rows as usize);

        // 模拟 shell 输出
        app.handle(InputEvent::TerminalOutput(b"hello\r\nworld".to_vec()));
        assert_eq!(terminal_line(&app, 0), "hello");
        assert_eq!(terminal_line(&app, 1), "world");

        // 文本输入
        let fx = app.handle(InputEvent::Text("echo".into()));
        assert_eq!(fx, vec![Effect::TerminalWrite(b"echo".to_vec())]);

        // Enter / Ctrl+C / 方向键
        let fx = app.handle(InputEvent::Key {
            key: Key::Enter,
            modifiers: Modifiers::default(),
        });
        assert_eq!(fx, vec![Effect::TerminalWrite(vec![b'\r'])]);
        let fx = key(&mut app, Key::Letter('C'), true, false);
        assert_eq!(fx, vec![Effect::TerminalWrite(vec![0x03])]);
        let fx = app.handle(InputEvent::Key {
            key: Key::Up,
            modifiers: Modifiers::default(),
        });
        assert_eq!(fx, vec![Effect::TerminalWrite(b"\x1b[A".to_vec())]);
        let fx = app.handle(InputEvent::Key {
            key: Key::Up,
            modifiers: Modifiers {
                ctrl: true,
                shift: false,
                alt: false,
            },
        });
        assert_eq!(fx, vec![Effect::TerminalWrite(b"\x1b[1;5A".to_vec())]);

        // Bracketed paste：统一换行为 CR 并包裹 ST 标记
        app.handle(InputEvent::TerminalOutput(b"\x1b[?2004h".to_vec()));
        let fx = app.handle(InputEvent::Paste("a\nb".into()));
        assert_eq!(
            fx,
            vec![Effect::TerminalWrite(b"\x1b[200~a\rb\x1b[201~".to_vec())]
        );

        // DSR 光标报告：应回写 ESC[row;colR
        let fx = app.handle(InputEvent::TerminalOutput(b"\x1b[6n".to_vec()));
        assert_eq!(
            fx,
            vec![Effect::TerminalWrite(b"\x1b[2;6R".to_vec())]
        );

        // 退出后输入被消费；Enter 重新启动并重新请求 spawn
        app.handle(InputEvent::TerminalExited(Some(7)));
        assert_eq!(app.terminal.status, TerminalStatus::Exited(Some(7)));
        let fx = app.handle(InputEvent::Text("ignored".into()));
        assert!(fx.is_empty());
        let fx = key(&mut app, Key::Enter, false, false);
        assert!(matches!(app.terminal.status, TerminalStatus::Running));
        assert!(fx
            .iter()
            .any(|e| matches!(e, Effect::TerminalSpawn { .. })));
        assert_eq!(terminal_line(&app, 0), "");
    }

    #[test]
    fn 终端焦点切换滚轮回滚与尺寸同步() {
        let mut app = app();
        key(&mut app, Key::Letter('J'), true, false);
        let body = app.terminal_body_rect().unwrap();

        // 点击编辑区使终端失焦
        let editor = app.layout.editor;
        click(&mut app, editor.x + 20.0, editor.y + 10.0);
        assert!(!app.terminal.focused);

        // 点击终端正文重新聚焦
        click(&mut app, body.x + 20.0, body.y + 10.0);
        assert!(app.terminal.focused);

        // F1 打开命令面板：终端失焦，文字进入命令面板而不是终端
        let fx = key(&mut app, Key::F1, false, false);
        assert!(app.palette.is_some());
        assert!(!app.terminal.focused);
        assert!(fx.is_empty());
        let fx = app.handle(InputEvent::Text("x".into()));
        assert!(fx.is_empty());
        assert!(app.palette.as_ref().unwrap().query.contains('x'));
        key(&mut app, Key::Escape, false, false);
        assert!(app.palette.is_none());

        // 重新点击终端并输出足够多行以产生滚动历史
        click(&mut app, body.x + 20.0, body.y + 10.0);
        assert!(app.terminal.focused);
        let mut out = Vec::new();
        for i in 0..40 {
            out.extend_from_slice(format!("line{i}\r\n").as_bytes());
        }
        app.handle(InputEvent::TerminalOutput(out));
        assert!(app.terminal.emulator.scrollback_len() > 0);

        let line_h = app.terminal_line_height();
        app.handle(InputEvent::MouseWheel {
            x: body.x + 20.0,
            y: body.y + 10.0,
            delta_y: line_h * 2.0,
            delta_x: 0.0,
            modifiers: Modifiers::default(),
        });
        assert_eq!(app.terminal.emulator.view_offset(), 2);
        app.handle(InputEvent::MouseWheel {
            x: body.x + 20.0,
            y: body.y + 10.0,
            delta_y: -line_h * 10.0,
            delta_x: 0.0,
            modifiers: Modifiers::default(),
        });
        assert_eq!(app.terminal.emulator.view_offset(), 0);

        // 改变窗口尺寸时同步终端行列并发出 TerminalResize
        let old = (
            app.terminal.emulator.cols(),
            app.terminal.emulator.rows(),
        );
        let fx = app.handle(InputEvent::Resize {
            width: 900.0,
            height: 650.0,
        });
        let new = (
            app.terminal.emulator.cols(),
            app.terminal.emulator.rows(),
        );
        assert_ne!(old, new);
        assert!(fx.iter().any(|e| match e {
            Effect::TerminalResize { cols, rows } => {
                *cols as usize == new.0 && *rows as usize == new.1
            }
            _ => false,
        }));

        // Ctrl+` 隐藏 / 再次显示终端并恢复焦点
        let fx = key(&mut app, Key::Backquote, true, false);
        assert!(fx.is_empty());
        assert!(!app.panel_visible);
        assert!(!app.terminal.focused);
        let fx = key(&mut app, Key::Backquote, true, false);
        assert!(fx.is_empty());
        assert!(app.panel_visible);
        assert_eq!(app.panel_tab, PanelTab::Terminal);
        assert!(app.terminal.focused);
    }

    #[test]
    fn 终端拖选复制与选区清除() {
        let mut app = app();
        key(&mut app, Key::Letter('J'), true, false);
        let body = app.terminal_body_rect().unwrap();
        app.handle(InputEvent::TerminalOutput(
            b"hello world\r\nsecond line".to_vec(),
        ));
        let cw = app.terminal_char_width().max(1.0);
        let lh = app.terminal_line_height().max(1.0);
        let ox = body.x + TERMINAL_PAD_X;
        let oy = body.y + TERMINAL_PAD_Y;
        let x0 = ox + cw * 0.5;
        let y0 = oy + lh * 0.5;
        let x1 = ox + cw * 5.5;
        let y1 = oy + lh * 1.5;

        // 左键按下并拖动选择第 0 行 0..=5 列与第 1 行 0..=5 列
        app.handle(InputEvent::MouseDown {
            x: x0,
            y: y0,
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
            clicks: 1,
        });
        app.handle(InputEvent::MouseMove { x: x1, y: y1 });
        app.handle(InputEvent::MouseUp {
            x: x1,
            y: y1,
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
        });
        assert!(app.terminal.selection.is_some());
        assert_eq!(app.terminal.selected_text, "hello world\nsecond");

        // Ctrl+C 有选区时复制到剪贴板，不发送中断字符
        let fx = key(&mut app, Key::Letter('C'), true, false);
        assert_eq!(fx, vec![Effect::SetClipboard("hello world\nsecond".to_string())]);

        // 右键弹出上下文菜单，而不是静默复制
        let fx = app.handle(InputEvent::MouseDown {
            x: x1,
            y: y1,
            button: MouseButton::Right,
            modifiers: Modifiers::default(),
            clicks: 1,
        });
        assert!(fx.is_empty());
        assert!(app.terminal_menu.is_some());
        assert!(app.terminal_menu_rect().is_some());
        assert_eq!(app.terminal_menu_items().len(), 4);
        assert!(app.terminal_menu_enabled(TerminalMenuAction::Copy));
        assert!(app.terminal_menu_enabled(TerminalMenuAction::Paste));
        assert!(app.terminal_menu_enabled(TerminalMenuAction::SelectAll));
        assert!(app.terminal_menu_enabled(TerminalMenuAction::ClearSelection));

        // 点击菜单“复制”
        let fx = terminal_menu_click(&mut app, TerminalMenuAction::Copy);
        assert_eq!(fx, vec![Effect::SetClipboard("hello world\nsecond".to_string())]);
        assert!(app.terminal_menu.is_none());

        // 点击菜单“粘贴”向平台层请求读取剪贴板
        app.handle(InputEvent::MouseDown {
            x: x1,
            y: y1,
            button: MouseButton::Right,
            modifiers: Modifiers::default(),
            clicks: 1,
        });
        let fx = terminal_menu_click(&mut app, TerminalMenuAction::Paste);
        assert_eq!(fx, vec![Effect::RequestPaste]);
        assert!(app.terminal_menu.is_none());

        // Escape 与点击菜单外部均只关闭菜单
        app.handle(InputEvent::MouseDown {
            x: x1,
            y: y1,
            button: MouseButton::Right,
            modifiers: Modifiers::default(),
            clicks: 1,
        });
        let fx = key(&mut app, Key::Escape, false, false);
        assert!(fx.is_empty());
        assert!(app.terminal_menu.is_none());
        app.handle(InputEvent::MouseDown {
            x: x1,
            y: y1,
            button: MouseButton::Right,
            modifiers: Modifiers::default(),
            clicks: 1,
        });
        let editor = app.layout.editor;
        let fx = click(&mut app, editor.x + 20.0, editor.y + 10.0);
        assert!(fx.is_empty());
        assert!(app.terminal_menu.is_none());
        assert!(app.terminal.selection.is_some());

        // 菜单元动作“清除选择”
        app.terminal_menu = Some(TerminalContextMenu { x: x1, y: y1 });
        let fx = terminal_menu_click(&mut app, TerminalMenuAction::ClearSelection);
        assert!(fx.is_empty());
        assert!(app.terminal.selection.is_none());
        assert!(app.terminal.selected_text.is_empty());

        // 输入会清除选区；此后 Ctrl+C 恢复发送 0x03
        let fx = key(&mut app, Key::Letter('A'), true, false);
        assert_eq!(fx, vec![Effect::TerminalWrite(vec![0x01])]);
        assert!(app.terminal.selection.is_none());
        assert!(app.terminal.selected_text.is_empty());
        let fx = key(&mut app, Key::Letter('C'), true, false);
        assert_eq!(fx, vec![Effect::TerminalWrite(vec![0x03])]);

        // 无选区时右键菜单仍弹出，但复制/清除禁用；“全选”可用
        let fx = app.handle(InputEvent::MouseDown {
            x: x1,
            y: y1,
            button: MouseButton::Right,
            modifiers: Modifiers::default(),
            clicks: 1,
        });
        assert!(fx.is_empty());
        assert!(app.terminal_menu.is_some());
        assert!(!app.terminal_menu_enabled(TerminalMenuAction::Copy));
        assert!(!app.terminal_menu_enabled(TerminalMenuAction::ClearSelection));
        assert!(app.terminal_menu_enabled(TerminalMenuAction::SelectAll));
        let fx = terminal_menu_click(&mut app, TerminalMenuAction::SelectAll);
        assert!(fx.is_empty());
        assert!(app.terminal.selection.is_some());
        assert!(app.terminal.selected_text.contains("hello world"));
        assert!(app.terminal.selected_text.contains("second"));

        // 再次选中后点击编辑器：选区与焦点一并清除
        app.handle(InputEvent::MouseDown {
            x: x0,
            y: y0,
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
            clicks: 1,
        });
        app.handle(InputEvent::MouseMove { x: x1, y: y1 });
        app.handle(InputEvent::MouseUp {
            x: x1,
            y: y1,
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
        });
        assert!(!app.terminal.selected_text.is_empty());
        let editor = app.layout.editor;
        click(&mut app, editor.x + 20.0, editor.y + 10.0);
        assert!(app.terminal.selection.is_none());
        assert!(!app.terminal.focused);
    }

    #[test]
    fn 终端拖选边缘自动滚动() {
        let mut app = app();
        key(&mut app, Key::Letter('J'), true, false);
        let body = app.terminal_body_rect().unwrap();

        let mut out = Vec::new();
        for i in 0..60 {
            out.extend_from_slice(format!("line{i:02}\r\n").as_bytes());
        }
        app.handle(InputEvent::TerminalOutput(out));
        assert!(app.terminal.emulator.scrollback_len() > 0);
        assert_eq!(app.terminal.emulator.view_offset(), 0);

        let cw = app.terminal_char_width().max(1.0);
        let lh = app.terminal_line_height().max(1.0);
        let x = body.x + TERMINAL_PAD_X + cw * 1.5;
        let y = body.y + TERMINAL_PAD_Y + lh * 5.5;

        // 从第 5 行开始左键拖选
        app.handle(InputEvent::MouseDown {
            x,
            y,
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
            clicks: 1,
        });
        assert!(matches!(app.drag, Some(DragState::TerminalSelect { .. })));

        // 拖到终端正文上边缘：向上滚动一行，锚点行同步下移，活动端固定在首行。
        app.handle(InputEvent::MouseMove {
            x,
            y: body.y + 1.0,
        });
        assert_eq!(app.terminal.emulator.view_offset(), 1);
        let sel = app.terminal.selection.unwrap();
        assert_eq!(sel.anchor.0, 6);
        assert_eq!(sel.focus.0, 0);
        assert!(matches!(
            app.drag,
            Some(DragState::TerminalSelect { anchor: (6, _) })
        ));

        // 鼠标停在边缘不动时，Tick 持续驱动滚动。
        for i in 0..3 {
            app.handle(InputEvent::Tick {
                now_ms: 1000 + i * 30,
            });
        }
        let up_offset = app.terminal.emulator.view_offset();
        assert!(up_offset >= 4);
        let rows = app.terminal.emulator.visible_rows().len();
        let sel = app.terminal.selection.unwrap();
        // 锚点行最多下移到可见末行后夹取，仍在当前视口内保持拖选。
        assert_eq!(sel.anchor.0, rows - 1);
        assert_eq!(sel.focus.0, 0);
        assert!(!app.terminal.selected_text.is_empty());

        // 拖到终端正文下边缘：向下回滚并持续滚到底部。
        app.handle(InputEvent::MouseMove {
            x,
            y: body.bottom() + 2.0,
        });
        assert!(app.terminal.emulator.view_offset() < up_offset);
        let after_down_one = app.terminal.emulator.view_offset();
        app.handle(InputEvent::Tick { now_ms: 1200 });
        assert!(app.terminal.emulator.view_offset() < after_down_one);
        for i in 0..40 {
            app.handle(InputEvent::Tick {
                now_ms: 1300 + i * 30,
            });
        }
        assert_eq!(app.terminal.emulator.view_offset(), 0);
        let sel = app.terminal.selection.unwrap();
        assert_eq!(sel.focus.0, app.terminal.emulator.rows() - 1);

        // 松开鼠标后停止自动滚动。
        app.handle(InputEvent::MouseUp {
            x,
            y: body.bottom() + 2.0,
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
        });
        assert!(app.drag.is_none());
    }
}
