//! VS Code Dark Modern 风格的主题色板、尺寸常量与文件图标映射。
//!
//! 颜色统一使用 `0xAARRGGBB` 打包的 [`Color`]，渲染层（egui）负责转换为自己的颜色类型。

use std::path::Path;

/// `0xAARRGGBB` 颜色。
pub type Color = u32;

/// 不透明颜色。
pub const fn rgb(r: u8, g: u8, b: u8) -> Color {
    ((r as u32) << 16) | ((g as u32) << 8) | (b as u32) | 0xFF00_0000
}

/// 带透明度的颜色。
pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color {
    ((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
}

/// 调整已有颜色的透明度（保留 RGB）。
pub const fn with_alpha(color: Color, a: u8) -> Color {
    (color & 0x00FF_FFFF) | ((a as u32) << 24)
}

/// 颜色通道拆解：`(r, g, b, a)`，范围 `0.0..=1.0`。
pub fn channels(color: Color) -> (f32, f32, f32, f32) {
    let r = ((color >> 16) & 0xFF) as f32 / 255.0;
    let g = ((color >> 8) & 0xFF) as f32 / 255.0;
    let b = (color & 0xFF) as f32 / 255.0;
    let a = ((color >> 24) & 0xFF) as f32 / 255.0;
    (r, g, b, a)
}

// ------------------------------------------------------------------ 界面颜色

/// 标题栏 / 菜单栏背景。
pub const TITLE_BAR_BG: Color = rgb(0x18, 0x18, 0x18);
/// 标题栏文字。
pub const TITLE_BAR_FG: Color = rgb(0xCC, 0xCC, 0xCC);
/// 标题栏悬停背景（半透明白）。
pub const TITLE_BAR_HOVER: Color = rgba(0xFF, 0xFF, 0xFF, 0x14);
/// 标题栏按下 / 打开菜单背景。
pub const TITLE_BAR_ACTIVE: Color = rgba(0xFF, 0xFF, 0xFF, 0x1F);
/// 关闭按钮悬停背景。
pub const CLOSE_HOVER_BG: Color = rgb(0xC4, 0x2B, 0x1C);
/// 关闭按钮悬停前景。
pub const CLOSE_HOVER_FG: Color = rgb(0xFF, 0xFF, 0xFF);

/// 下拉菜单背景。
pub const MENU_BG: Color = rgb(0x1F, 0x1F, 0x1F);
/// 下拉菜单边框。
pub const MENU_BORDER: Color = rgb(0x45, 0x45, 0x45);
/// 菜单项悬停背景。
pub const MENU_SELECTION: Color = rgb(0x00, 0x78, 0xD4);
/// 菜单文字。
pub const MENU_FG: Color = rgb(0xCC, 0xCC, 0xCC);
/// 菜单快捷键文字。
pub const MENU_SHORTCUT_FG: Color = rgb(0x9D, 0x9D, 0x9D);
/// 菜单分隔线。
pub const MENU_SEPARATOR: Color = rgb(0x3C, 0x3C, 0x3C);

/// 活动栏背景。
pub const ACTIVITY_BAR_BG: Color = rgb(0x18, 0x18, 0x18);
/// 活动栏未激活图标。
pub const ACTIVITY_BAR_FG: Color = rgb(0x9D, 0x9D, 0x9D);
/// 活动栏激活 / 悬停图标。
pub const ACTIVITY_BAR_ACTIVE: Color = rgb(0xCC, 0xCC, 0xCC);
/// 活动栏激活指示条。
pub const ACTIVITY_BAR_INDICATOR: Color = rgb(0x00, 0x78, 0xD4);
/// 活动栏徽标背景。
pub const BADGE_BG: Color = rgb(0x00, 0x78, 0xD4);

/// 侧边栏背景。
pub const SIDEBAR_BG: Color = rgb(0x18, 0x18, 0x18);
/// 侧边栏文字。
pub const SIDEBAR_FG: Color = rgb(0xCC, 0xCC, 0xCC);
/// 侧边栏标题与分区标题文字。
pub const SIDEBAR_HEADER_FG: Color = rgb(0xCC, 0xCC, 0xCC);
/// 侧边栏右侧边界线。
pub const SIDEBAR_BORDER: Color = rgb(0x2B, 0x2B, 0x2B);
/// 分区标题悬停背景。
pub const SECTION_HOVER: Color = rgba(0xFF, 0xFF, 0xFF, 0x0F);
/// 列表行悬停背景。
pub const LIST_HOVER: Color = rgb(0x2A, 0x2D, 0x2E);
/// 列表行选中背景。
pub const LIST_ACTIVE: Color = rgb(0x37, 0x37, 0x3D);
/// 列表聚焦选中背景。
pub const LIST_FOCUSED: Color = rgb(0x04, 0x39, 0x5E);
/// 侧边栏滚动条。
pub const SCROLLBAR: Color = rgba(0x79, 0x79, 0x79, 0x66);
/// 滚动条悬停 / 拖拽。
pub const SCROLLBAR_HOVER: Color = rgba(0xBF, 0xBF, 0xBF, 0x99);
/// 弱化文字。
pub const TEXT_MUTED: Color = rgb(0x9D, 0x9D, 0x9D);
/// 更弱的提示文字。
pub const TEXT_DIM: Color = rgb(0x85, 0x85, 0x85);

/// 编辑器背景。
pub const EDITOR_BG: Color = rgb(0x1F, 0x1F, 0x1F);
/// 编辑器默认文字。
pub const EDITOR_FG: Color = rgb(0xCC, 0xCC, 0xCC);
/// 当前行高亮。
pub const EDITOR_LINE_HIGHLIGHT: Color = rgb(0x2A, 0x2D, 0x2E);
/// 选区背景。
pub const EDITOR_SELECTION: Color = rgb(0x26, 0x4F, 0x78);
/// 非活动选区背景。
pub const EDITOR_SELECTION_INACTIVE: Color = rgb(0x3A, 0x3D, 0x41);
/// 行号文字。
pub const LINE_NUMBER_FG: Color = rgb(0x6E, 0x76, 0x81);
/// 当前行行号文字。
pub const LINE_NUMBER_ACTIVE: Color = rgb(0xCC, 0xCC, 0xCC);
/// 缩进参考线。
pub const INDENT_GUIDE: Color = rgb(0x40, 0x40, 0x40);
/// 光标颜色。
pub const CURSOR: Color = rgb(0xAE, 0xAF, 0xAD);
/// 查找匹配高亮背景。
pub const FIND_MATCH: Color = rgba(0xEA, 0x5C, 0x00, 0x55);
/// 括号匹配高亮。
pub const BRACKET_MATCH: Color = rgba(0x88, 0x88, 0x88, 0x55);

/// 标签栏背景。
pub const TAB_BAR_BG: Color = rgb(0x18, 0x18, 0x18);
/// 活动标签背景。
pub const TAB_ACTIVE_BG: Color = rgb(0x1F, 0x1F, 0x1F);
/// 非活动标签背景。
pub const TAB_INACTIVE_BG: Color = rgb(0x18, 0x18, 0x18);
/// 非活动标签悬停背景。
pub const TAB_HOVER_BG: Color = rgb(0x25, 0x25, 0x26);
/// 活动标签文字。
pub const TAB_ACTIVE_FG: Color = rgb(0xFF, 0xFF, 0xFF);
/// 非活动标签文字。
pub const TAB_INACTIVE_FG: Color = rgb(0xCC, 0xCC, 0xCC);
/// 活动标签顶部边框。
pub const TAB_ACTIVE_BORDER_TOP: Color = rgb(0x00, 0x78, 0xD4);
/// 标签分隔线。
pub const TAB_BORDER: Color = rgb(0x2B, 0x2B, 0x2B);

/// 面包屑文字。
pub const BREADCRUMB_FG: Color = rgb(0xCC, 0xCC, 0xCC);
/// 面包屑悬停文字。
pub const BREADCRUMB_HOVER: Color = rgb(0xFF, 0xFF, 0xFF);
/// 面包屑分隔符。
pub const BREADCRUMB_SEPARATOR: Color = rgb(0x6E, 0x6E, 0x6E);

/// 状态栏背景。
pub const STATUS_BAR_BG: Color = rgb(0x18, 0x18, 0x18);
/// 状态栏文字。
pub const STATUS_BAR_FG: Color = rgb(0xCC, 0xCC, 0xCC);
/// 状态栏悬停背景。
pub const STATUS_BAR_HOVER: Color = rgba(0xFF, 0xFF, 0xFF, 0x1A);
/// 状态栏错误 / 警告徽标背景。
pub const STATUS_BAR_BADGE_BG: Color = rgba(0x00, 0x00, 0x00, 0x33);

/// 底部面板背景。
pub const PANEL_BG: Color = rgb(0x18, 0x18, 0x18);
/// 面板顶部边框。
pub const PANEL_BORDER: Color = rgb(0x2B, 0x2B, 0x2B);
/// 面板标签文字。
pub const PANEL_TAB_FG: Color = rgb(0x9D, 0x9D, 0x9D);
/// 面板活动标签文字。
pub const PANEL_TAB_ACTIVE_FG: Color = rgb(0xCC, 0xCC, 0xCC);
/// 面板活动标签下划线。
pub const PANEL_TAB_ACTIVE_BORDER: Color = rgb(0x00, 0x78, 0xD4);
/// 面板文字。
pub const PANEL_FG: Color = rgb(0xCC, 0xCC, 0xCC);

/// 输入框背景。
pub const INPUT_BG: Color = rgb(0x31, 0x31, 0x31);
/// 输入框文字。
pub const INPUT_FG: Color = rgb(0xCC, 0xCC, 0xCC);
/// 输入框占位文字。
pub const INPUT_PLACEHOLDER: Color = rgb(0x98, 0x98, 0x98);
/// 输入框边框。
pub const INPUT_BORDER: Color = rgb(0x3C, 0x3C, 0x3C);
/// 输入框聚焦边框。
pub const INPUT_FOCUS_BORDER: Color = rgb(0x00, 0x78, 0xD4);

/// 主按钮背景。
pub const BUTTON_BG: Color = rgb(0x00, 0x78, 0xD4);
/// 主按钮悬停背景。
pub const BUTTON_HOVER: Color = rgb(0x02, 0x6E, 0xC1);
/// 主按钮文字。
pub const BUTTON_FG: Color = rgb(0xFF, 0xFF, 0xFF);
/// 次按钮背景。
pub const BUTTON_SECONDARY_BG: Color = rgb(0x31, 0x31, 0x31);
/// 次按钮悬停背景。
pub const BUTTON_SECONDARY_HOVER: Color = rgb(0x3C, 0x3C, 0x3C);

/// 命令面板背景。
pub const PALETTE_BG: Color = rgb(0x1F, 0x1F, 0x1F);
/// 命令面板边框。
pub const PALETTE_BORDER: Color = rgb(0x45, 0x45, 0x45);
/// 命令面板输入框背景。
pub const PALETTE_INPUT_BG: Color = rgb(0x1F, 0x1F, 0x1F);
/// 命令面板选中项背景。
pub const PALETTE_SELECTION: Color = rgb(0x04, 0x39, 0x5E);
/// 命令面板选中项边框。
pub const PALETTE_SELECTION_BORDER: Color = rgb(0x00, 0x78, 0xD4);
/// 命令面板列表文字。
pub const PALETTE_FG: Color = rgb(0xCC, 0xCC, 0xCC);
/// 命令面板次要文字。
pub const PALETTE_DETAIL_FG: Color = rgb(0x9D, 0x9D, 0x9D);
/// 浮层阴影。
pub const OVERLAY_SHADOW: Color = rgba(0x00, 0x00, 0x00, 0x66);
/// 对话框遮罩。
pub const MODAL_SCRIM: Color = rgba(0x00, 0x00, 0x00, 0x66);
/// 通用分隔线。
pub const SEPARATOR: Color = rgb(0x3C, 0x3C, 0x3C);
/// 通用聚焦边框。
pub const FOCUS_BORDER: Color = rgb(0x00, 0x78, 0xD4);
/// 强调色（链接 / 品牌蓝）。
pub const ACCENT: Color = rgb(0x4D, 0xAA, 0xFC);

/// 通知条背景。
pub const TOAST_BG: Color = rgb(0x1F, 0x1F, 0x1F);
/// 通知条边框。
pub const TOAST_BORDER: Color = rgb(0x45, 0x45, 0x45);
/// 通知条错误强调色。
pub const TOAST_ERROR: Color = rgb(0xF1, 0x4C, 0x4C);
/// 通知条文字。
pub const TOAST_FG: Color = rgb(0xCC, 0xCC, 0xCC);
/// 搜索匹配高亮背景。
pub const SEARCH_MATCH_BG: Color = rgb(0x61, 0x32, 0x14);
/// 搜索匹配高亮文字。
pub const SEARCH_MATCH_FG: Color = rgb(0xF8, 0xF8, 0xF8);
/// 搜索计数徽标背景。
pub const COUNT_BADGE_BG: Color = rgb(0x61, 0x61, 0x61);
/// 搜索计数徽标文字。
pub const COUNT_BADGE_FG: Color = rgb(0xF8, 0xF8, 0xF8);
/// 终端提示符颜色。
pub const TERMINAL_PROMPT: Color = rgb(0x56, 0x9C, 0xD6);
/// 终端输出文字。
pub const TERMINAL_FG: Color = rgb(0xCC, 0xCC, 0xCC);
/// 终端字号（逻辑像素）。
pub const TERMINAL_FONT_SIZE: f32 = 13.0;
/// 终端行高。
pub const TERMINAL_LINE_HEIGHT: f32 = 19.0;
/// 终端正文左右内边距。
pub const TERMINAL_PAD_X: f32 = 10.0;
/// 终端正文上下内边距。
pub const TERMINAL_PAD_Y: f32 = 6.0;
/// 终端选区高亮背景色。
pub const TERMINAL_SELECTION_BG: Color = rgba(0x26, 0x4F, 0x78, 0xCC);
/// 滚动条轨道（透明）。
pub const TRANSPARENT: Color = rgba(0x00, 0x00, 0x00, 0x00);

// ------------------------------------------------------------------ 新增的界面语义色

/// 小组件（扩展图标底座、快捷键背景等）的暗色表面。
pub const WIDGET_BG: Color = rgb(0x20, 0x20, 0x20);
/// 小组件描边色。
pub const WIDGET_BORDER: Color = rgb(0x3C, 0x3C, 0x3C);
/// 标签之间的分隔线。
pub const TAB_SEPARATOR: Color = rgb(0x2B, 0x2B, 0x2B);
/// 快捷键胶囊背景。
pub const KEYCHIP_BG: Color = rgb(0x2D, 0x2D, 0x30);
/// 快捷键胶囊边框。
pub const KEYCHIP_BORDER: Color = rgb(0x4D, 0x4D, 0x4D);
/// 当前查找匹配高亮背景。
pub const FIND_MATCH_CURRENT_BG: Color = rgba(0xEA, 0x5C, 0x00, 0x9C);
/// 当前查找匹配描边。
pub const FIND_MATCH_CURRENT_BORDER: Color = rgb(0xFF, 0x9E, 0x64);
/// 扩展条目的图标底座。
pub const ICON_TILE_BG: Color = rgb(0x2D, 0x2D, 0x30);

// ------------------------------------------------------------------ 字体与尺寸

/// 界面字体族（Windows 使用 Segoe UI，其他平台自动回退）。
pub const UI_FONT: &str = "Segoe UI";
/// 编辑器等宽字体族。
pub const EDITOR_FONT: &str = "Consolas";

/// 界面正文字号（逻辑像素）。
pub const UI_FONT_SIZE: f32 = 13.0;
/// 界面小号文字。
pub const UI_FONT_SMALL: f32 = 11.0;
/// 编辑器字号。
pub const EDITOR_FONT_SIZE: f32 = 14.0;
/// 编辑器默认行高。
pub const EDITOR_LINE_HEIGHT: f32 = 20.0;
/// 制表符宽度（空格数）。
pub const TAB_SIZE: usize = 4;

/// 标题栏高度。
pub const TITLE_BAR_HEIGHT: f32 = 32.0;
/// 活动栏宽度。
pub const ACTIVITY_BAR_WIDTH: f32 = 48.0;
/// 标签栏高度。
pub const TAB_BAR_HEIGHT: f32 = 35.0;
/// 面包屑高度。
pub const BREADCRUMB_HEIGHT: f32 = 22.0;
/// 状态栏高度。
pub const STATUS_BAR_HEIGHT: f32 = 22.0;
/// 面板标签栏高度。
pub const PANEL_HEADER_HEIGHT: f32 = 35.0;
/// 侧边栏标题高度。
pub const SIDEBAR_HEADER_HEIGHT: f32 = 35.0;
/// 侧边栏分区标题高度。
pub const SECTION_HEADER_HEIGHT: f32 = 22.0;
/// 列表 / 树行高。
pub const ROW_HEIGHT: f32 = 22.0;
/// 树每层缩进。
pub const TREE_INDENT: f32 = 8.0;
/// 标签最大宽度。
pub const TAB_MAX_WIDTH: f32 = 200.0;
/// 标签常规最小宽度。
pub const TAB_MIN_WIDTH: f32 = 104.0;
/// 标签压缩后的极限宽度。
pub const TAB_SQUEEZE_MIN_WIDTH: f32 = 76.0;
/// 标签栏右侧操作区宽度。
pub const TAB_ACTIONS_WIDTH: f32 = 38.0;
/// 窗口控制按钮宽度。
pub const WINDOW_CONTROL_WIDTH: f32 = 46.0;
/// 标题栏布局按钮宽度。
pub const TITLE_ACTION_WIDTH: f32 = 34.0;
/// 侧边栏默认宽度。
pub const SIDEBAR_DEFAULT_WIDTH: f32 = 260.0;
/// 侧边栏最小宽度。
pub const SIDEBAR_MIN_WIDTH: f32 = 170.0;
/// 侧边栏最大宽度。
pub const SIDEBAR_MAX_WIDTH: f32 = 600.0;
/// 面板默认高度。
pub const PANEL_DEFAULT_HEIGHT: f32 = 180.0;
/// 面板最小高度。
pub const PANEL_MIN_HEIGHT: f32 = 80.0;
/// 面板最大高度。
pub const PANEL_MAX_HEIGHT: f32 = 600.0;
/// 拖拽调整区域厚度。
pub const RESIZE_HANDLE: f32 = 5.0;
/// 小地图宽度。
pub const MINIMAP_WIDTH: f32 = 60.0;
/// 编辑器滚动条区域宽度。
pub const SCROLLBAR_WIDTH: f32 = 14.0;
/// 命令面板最大宽度。
pub const PALETTE_MAX_WIDTH: f32 = 600.0;
/// 命令面板输入框高度。
pub const PALETTE_INPUT_HEIGHT: f32 = 30.0;
/// 命令面板列表项高度。
pub const PALETTE_ITEM_HEIGHT: f32 = 22.0;
/// 命令面板最多可见项数。
pub const PALETTE_MAX_VISIBLE: usize = 12;
/// 菜单项高度。
pub const MENU_ITEM_HEIGHT: f32 = 24.0;
/// 菜单分隔线高度。
pub const MENU_SEPARATOR_HEIGHT: f32 = 9.0;
/// 菜单宽度。
pub const MENU_WIDTH: f32 = 240.0;
/// 单文件大小上限（超过则以占位提示打开）。
pub const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
/// 单个文件最多行数（防止极端文件拖慢渲染）。
pub const MAX_LINE_CHARS: usize = 4000;

/// 语法高亮通用配色（渲染层在需要纯色时使用）。
pub mod syntax_colors {
    use super::{rgb, Color};

    /// 关键字 / 存储类型。
    pub const KEYWORD: Color = rgb(0x56, 0x9C, 0xD6);
    /// 控制流关键字。
    pub const CONTROL: Color = rgb(0xC5, 0x86, 0xC0);
    /// 类型名。
    pub const TYPE: Color = rgb(0x4E, 0xC9, 0xB0);
    /// 函数名。
    pub const FUNCTION: Color = rgb(0xDC, 0xDC, 0xAA);
    /// 变量。
    pub const VARIABLE: Color = rgb(0x9C, 0xDC, 0xFE);
    /// 字符串。
    pub const STRING: Color = rgb(0xCE, 0x91, 0x78);
    /// 数字。
    pub const NUMBER: Color = rgb(0xB5, 0xCE, 0xA8);
    /// 注释。
    pub const COMMENT: Color = rgb(0x6A, 0x99, 0x55);
    /// 常量。
    pub const CONSTANT: Color = rgb(0x4F, 0xC1, 0xFF);
    /// 默认文字。
    pub const PLAIN: Color = rgb(0xD4, 0xD4, 0xD4);
}

// ------------------------------------------------------------------ 文件图标

/// 文件类型徽标：`(文字, 颜色)`。
///
/// 与 VS Code 默认 Seti 图标类似，用带颜色的短字母标识常见语言。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileIcon {
    /// 徽标文字（1~2 个字符）。
    pub label: &'static str,
    /// 徽标颜色。
    pub color: Color,
}

/// 根据文件名 / 扩展名返回文件类型徽标；未知类型返回 `None`（渲染默认文件图标）。
pub fn file_icon(path: &Path) -> Option<FileIcon> {
    let name = path.file_name()?.to_string_lossy().to_ascii_lowercase();
    // 特殊文件名优先
    let special = match name.as_str() {
        "cargo.toml" | "cargo.lock" => Some(("R", rgb(0xDE, 0xA5, 0x84))),
        "package.json" | "tsconfig.json" | "cargo" => Some(("{}", rgb(0xCB, 0xCB, 0x41))),
        "makefile" | "dockerfile" => Some(("M", rgb(0x9E, 0x9E, 0x9E))),
        ".gitignore" | ".gitattributes" => Some(("G", rgb(0xF1, 0x4E, 0x32))),
        "readme.md" | "readme" => Some(("M", rgb(0x51, 0x9A, 0xBA))),
        _ => None,
    };
    if let Some((label, color)) = special {
        return Some(FileIcon { label, color });
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    let icon = match ext.as_str() {
        "rs" => ("R", rgb(0xDE, 0xA5, 0x84)),
        "js" | "mjs" | "cjs" => ("JS", rgb(0xCB, 0xCB, 0x41)),
        "jsx" => ("JS", rgb(0x61, 0xDA, 0xFB)),
        "ts" => ("TS", rgb(0x51, 0x9A, 0xBA)),
        "tsx" => ("TS", rgb(0x51, 0x9A, 0xBA)),
        "json" | "jsonc" => ("{}", rgb(0xCB, 0xCB, 0x41)),
        "html" | "htm" | "xhtml" => ("<>", rgb(0xE4, 0x4D, 0x26)),
        "css" => ("#", rgb(0x51, 0x9A, 0xBA)),
        "scss" | "sass" => ("S", rgb(0xCD, 0x67, 0x99)),
        "md" | "markdown" => ("M", rgb(0x51, 0x9A, 0xBA)),
        "toml" => ("T", rgb(0x9C, 0x6A, 0x4A)),
        "yaml" | "yml" => ("Y", rgb(0xCB, 0x17, 0x1E)),
        "xml" => ("<>", rgb(0xE3, 0x79, 0x33)),
        "py" => ("PY", rgb(0x51, 0x9A, 0xBA)),
        "c" | "h" => ("C", rgb(0x59, 0x9E, 0xFF)),
        "cpp" | "cc" | "cxx" | "hpp" | "hh" => ("C+", rgb(0x59, 0x9E, 0xFF)),
        "sh" | "bash" | "zsh" => ("$", rgb(0x89, 0xE0, 0x51)),
        "lock" => ("L", rgb(0x9E, 0x9E, 0x9E)),
        "txt" | "log" => ("T", rgb(0x9E, 0x9E, 0x9E)),
        "svg" => ("<>", rgb(0xFF, 0xB1, 0x3B)),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "ico" => ("I", rgb(0xA0, 0x74, 0xC4)),
        "woff" | "woff2" | "ttf" | "otf" => ("F", rgb(0xE8, 0xBF, 0x5A)),
        _ => return None,
    };
    Some(FileIcon {
        label: icon.0,
        color: icon.1,
    })
}

/// 文件夹图标颜色（模仿 VS Code 默认灰蓝色文件夹）。
pub const FOLDER_ICON_COLOR: Color = rgb(0x90, 0xA4, 0xAE);
/// 打开状态的文件夹图标颜色。
pub const FOLDER_OPEN_ICON_COLOR: Color = rgb(0xA8, 0xB8, 0xC2);

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn 颜色拆解与打包() {
        let c = rgba(0x12, 0x34, 0x56, 0x80);
        let (r, g, b, a) = channels(c);
        assert!((r - 0x12 as f32 / 255.0).abs() < 1e-6);
        assert!((g - 0x34 as f32 / 255.0).abs() < 1e-6);
        assert!((b - 0x56 as f32 / 255.0).abs() < 1e-6);
        assert!((a - 0x80 as f32 / 255.0).abs() < 1e-6);
        assert_eq!(with_alpha(c, 0xFF), rgb(0x12, 0x34, 0x56));
    }

    #[test]
    fn 文件图标映射() {
        assert_eq!(file_icon(Path::new("a/b/main.rs")).unwrap().label, "R");
        assert_eq!(file_icon(Path::new("a/package.json")).unwrap().label, "{}");
        assert_eq!(file_icon(Path::new("a/app.tsx")).unwrap().label, "TS");
        assert!(file_icon(Path::new("a/unknown.xyz")).is_none());
    }
}
