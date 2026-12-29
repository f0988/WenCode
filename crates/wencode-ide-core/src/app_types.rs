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
    /// 已安装扩展状态（本地目录扫描）。
    pub extensions: crate::extensions::ExtensionsState,
    /// 集成终端状态。
    pub terminal: TerminalState,
    /// 终端右键上下文菜单（None 表示未打开）。
    pub terminal_menu: Option<TerminalContextMenu>,
    base_char_width: f32,
    base_line_height: f32,
    untitled_counter: u32,
    pending_bg_effects: Vec<Effect>,
}

