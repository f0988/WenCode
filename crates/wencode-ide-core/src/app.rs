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
    /// 清空终端显示。
    ClearTerminal,
    /// 重启终端进程。
    RestartTerminal,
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
pub const TERMINAL_MENU_ACTIONS: [TerminalMenuAction; 6] = [
    TerminalMenuAction::Copy,
    TerminalMenuAction::Paste,
    TerminalMenuAction::SelectAll,
    TerminalMenuAction::ClearSelection,
    TerminalMenuAction::ClearTerminal,
    TerminalMenuAction::RestartTerminal,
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

include!("app_types.rs");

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
            extensions: crate::extensions::ExtensionsState::default(),
            terminal: TerminalState::new(),
            terminal_menu: None,
            base_char_width: 8.0,
            base_line_height: EDITOR_LINE_HEIGHT,
            untitled_counter: 0,
            pending_bg_effects: Vec::new(),
        };
        app.log("WenCode 主界面已启动（原生跨平台 IDE 外壳）".to_string());
        app.refresh_extensions();
        app.relayout();
        app
    }
}

include!("app_core.rs");
include!("app_terminal.rs");

impl IdeApp {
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
                            self.refresh_extensions();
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

}

include!("app_input.rs");

impl IdeApp {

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
}

include!("app_actions.rs");

#[cfg(test)]
#[path = "app_tests.rs"]
mod tests;
