//! 界面几何：矩形工具、主布局划分、标签页 / 菜单 / 命令面板 / 对话框的布局计算。
//!
//! 这里只做纯几何计算，不涉及任何绘制；渲染层与命中测试共用同一套函数，
//! 保证“画在哪里”与“点在哪里”永远一致。

use crate::commands::MenuEntry;
use crate::extensions::{ExtensionInfo, ExtensionStatus};
use crate::theme::*;

/// 逻辑坐标矩形（左上角 + 宽高，单位：逻辑像素 / egui point）。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    /// 左边界。
    pub x: f32,
    /// 上边界。
    pub y: f32,
    /// 宽度。
    pub w: f32,
    /// 高度。
    pub h: f32,
}

impl Rect {
    /// 构造矩形。
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    /// 零矩形。
    pub const fn zero() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            w: 0.0,
            h: 0.0,
        }
    }

    /// 右边界。
    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    /// 下边界。
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    /// 中心点。
    pub fn center(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    /// 是否包含点（左闭右开）。
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    /// 是否为空矩形。
    pub fn is_empty(&self) -> bool {
        self.w <= 0.0 || self.h <= 0.0
    }

    /// 四边向内收缩。
    pub fn inset(&self, dx: f32, dy: f32) -> Self {
        Self {
            x: self.x + dx,
            y: self.y + dy,
            w: (self.w - dx * 2.0).max(0.0),
            h: (self.h - dy * 2.0).max(0.0),
        }
    }

    /// 四边等量内缩。
    pub fn shrink(&self, d: f32) -> Self {
        self.inset(d, d)
    }

    /// 平移。
    pub fn translate(&self, dx: f32, dy: f32) -> Self {
        Self {
            x: self.x + dx,
            y: self.y + dy,
            ..*self
        }
    }

    /// 以中心点构造矩形。
    pub fn from_center(cx: f32, cy: f32, w: f32, h: f32) -> Self {
        Self {
            x: cx - w / 2.0,
            y: cy - h / 2.0,
            w,
            h,
        }
    }

    /// 与另一个矩形求交。
    pub fn intersect(&self, other: &Rect) -> Self {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let r = self.right().min(other.right());
        let b = self.bottom().min(other.bottom());
        Self {
            x,
            y,
            w: (r - x).max(0.0),
            h: (b - y).max(0.0),
        }
    }
}

/// 粗略估算界面文字宽度（用于标签、菜单宽度等布局；绘制时仍会按实际宽度裁剪）。
pub fn estimate_text_width(text: &str, size: f32) -> f32 {
    text.chars()
        .map(|c| {
            if c == ' ' {
                0.30 * size
            } else if c.is_ascii_uppercase() || c.is_ascii_digit() {
                0.62 * size
            } else if c.is_ascii() {
                0.52 * size
            } else {
                1.0 * size
            }
        })
        .sum()
}

/// 主界面布局划分。
#[derive(Clone, Debug, Default)]
pub struct Layout {
    /// 窗口宽。
    pub width: f32,
    /// 窗口高。
    pub height: f32,
    /// 标题栏 / 菜单栏。
    pub title_bar: Rect,
    /// 活动栏。
    pub activity_bar: Rect,
    /// 侧边栏（隐藏时为 `None`）。
    pub sidebar: Option<Rect>,
    /// 侧边栏右缘拖拽区。
    pub sidebar_resize: Rect,
    /// 编辑器区域（含标签栏、面包屑、编辑区，不含底部面板）。
    pub editor_area: Rect,
    /// 标签栏。
    pub tab_bar: Rect,
    /// 面包屑。
    pub breadcrumb: Rect,
    /// 编辑器正文区域。
    pub editor: Rect,
    /// 底部面板（隐藏时为 `None`）。
    pub panel: Option<Rect>,
    /// 面板标签栏。
    pub panel_header: Rect,
    /// 面板上缘拖拽区。
    pub panel_resize: Rect,
    /// 状态栏。
    pub status_bar: Rect,
}

impl Layout {
    /// 根据窗口尺寸与面板状态计算布局。
    pub fn compute(
        width: f32,
        height: f32,
        sidebar_visible: bool,
        sidebar_width: f32,
        panel_visible: bool,
        panel_height: f32,
    ) -> Self {
        let width = width.max(200.0);
        let height = height.max(120.0);
        let title_bar = Rect::new(0.0, 0.0, width, TITLE_BAR_HEIGHT);
        let status_bar = Rect::new(0.0, (height - STATUS_BAR_HEIGHT).max(title_bar.bottom()), width, STATUS_BAR_HEIGHT);
        let middle_y = title_bar.bottom();
        let middle_h = (status_bar.y - middle_y).max(0.0);
        let activity_bar = Rect::new(0.0, middle_y, ACTIVITY_BAR_WIDTH, middle_h);
        let sidebar = if sidebar_visible {
            let w = sidebar_width.clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH).min((width - ACTIVITY_BAR_WIDTH - 120.0).max(0.0));
            if w > 0.0 {
                Some(Rect::new(ACTIVITY_BAR_WIDTH, middle_y, w, middle_h))
            } else {
                None
            }
        } else {
            None
        };
        let sidebar_resize = match sidebar {
            Some(s) => Rect::new(s.right() - 2.0, middle_y, 4.0, middle_h),
            None => Rect::zero(),
        };
        let editor_x = sidebar.map(|s| s.right()).unwrap_or(ACTIVITY_BAR_WIDTH);
        let editor_w = (width - editor_x).max(0.0);
        let panel = if panel_visible {
            let max_h = (middle_h - 120.0).max(0.0);
            let h = panel_height.clamp(PANEL_MIN_HEIGHT, PANEL_MAX_HEIGHT).min(max_h);
            if h > 0.0 {
                Some(Rect::new(editor_x, middle_y + middle_h - h, editor_w, h))
            } else {
                None
            }
        } else {
            None
        };
        let panel_resize = match panel {
            Some(p) => Rect::new(p.x, p.y - 2.0, p.w, 5.0),
            None => Rect::zero(),
        };
        let panel_header = match panel {
            Some(p) => Rect::new(p.x, p.y, p.w, PANEL_HEADER_HEIGHT.min(p.h)),
            None => Rect::zero(),
        };
        let editor_area_h = match panel {
            Some(p) => (p.y - middle_y).max(0.0),
            None => middle_h,
        };
        let editor_area = Rect::new(editor_x, middle_y, editor_w, editor_area_h);
        let tab_bar = Rect::new(editor_area.x, editor_area.y, editor_area.w, TAB_BAR_HEIGHT.min(editor_area.h));
        let breadcrumb_y = tab_bar.bottom();
        let breadcrumb_h = BREADCRUMB_HEIGHT.min((editor_area.bottom() - breadcrumb_y).max(0.0));
        let breadcrumb = Rect::new(editor_area.x, breadcrumb_y, editor_area.w, breadcrumb_h);
        let editor_y = breadcrumb.bottom();
        let editor = Rect::new(editor_area.x, editor_y, editor_area.w, (editor_area.bottom() - editor_y).max(0.0));
        Self {
            width,
            height,
            title_bar,
            activity_bar,
            sidebar,
            sidebar_resize,
            editor_area,
            tab_bar,
            breadcrumb,
            editor,
            panel,
            panel_header,
            panel_resize,
            status_bar,
        }
    }
}

// ------------------------------------------------------------------ 标题栏

/// 标题栏各控件矩形：`(侧栏开关, 面板开关, 最小化, 最大化, 关闭)`。
pub fn title_bar_controls(title_bar: Rect) -> (Rect, Rect, Rect, Rect, Rect) {
    let h = title_bar.h;
    let close = Rect::new(title_bar.right() - WINDOW_CONTROL_WIDTH, title_bar.y, WINDOW_CONTROL_WIDTH, h);
    let max = Rect::new(close.x - WINDOW_CONTROL_WIDTH, title_bar.y, WINDOW_CONTROL_WIDTH, h);
    let min = Rect::new(max.x - WINDOW_CONTROL_WIDTH, title_bar.y, WINDOW_CONTROL_WIDTH, h);
    let panel_toggle = Rect::new(min.x - 6.0 - TITLE_ACTION_WIDTH, title_bar.y, TITLE_ACTION_WIDTH, h);
    let sidebar_toggle = Rect::new(panel_toggle.x - TITLE_ACTION_WIDTH, title_bar.y, TITLE_ACTION_WIDTH, h);
    (sidebar_toggle, panel_toggle, min, max, close)
}

/// 标题栏菜单项矩形。
pub fn menu_title_rects(title_bar: Rect, titles: &[&str]) -> Vec<Rect> {
    let mut x = title_bar.x + 8.0;
    let mut out = Vec::with_capacity(titles.len());
    for title in titles {
        let w = estimate_text_width(title, 13.0) + 16.0;
        out.push(Rect::new(x, title_bar.y, w, title_bar.h));
        x += w;
    }
    out
}

/// 菜单下拉面板矩形。
pub fn menu_dropdown_rect(anchor_x: f32, anchor_bottom: f32, layout: &Layout, entries: &[MenuEntry]) -> Rect {
    let mut width = MENU_WIDTH;
    for entry in entries {
        if let MenuEntry::Item {
            label, shortcut, ..
        } = entry
        {
            let need = estimate_text_width(label, 13.0)
                + estimate_text_width(shortcut, 12.0)
                + 44.0;
            width = width.max(need);
        }
    }
    let width = width.min(360.0).min(layout.width - 8.0);
    let mut height = 8.0;
    for entry in entries {
        height += match entry {
            MenuEntry::Item { .. } => MENU_ITEM_HEIGHT,
            MenuEntry::Separator => MENU_SEPARATOR_HEIGHT,
        };
    }
    let x = anchor_x.min(layout.width - width - 4.0).max(4.0);
    Rect::new(x, anchor_bottom, width, height)
}

/// 菜单项矩形列表（分隔线对应 `None`）。
pub fn menu_entry_rects(rect: Rect, entries: &[MenuEntry]) -> Vec<Option<Rect>> {
    let mut y = rect.y + 4.0;
    let mut out = Vec::with_capacity(entries.len());
    for entry in entries {
        match entry {
            MenuEntry::Item { .. } => {
                out.push(Some(Rect::new(rect.x, y, rect.w, MENU_ITEM_HEIGHT)));
                y += MENU_ITEM_HEIGHT;
            }
            MenuEntry::Separator => {
                out.push(None);
                y += MENU_SEPARATOR_HEIGHT;
            }
        }
    }
    out
}

// ------------------------------------------------------------------ 命令面板 / 对话框

/// 命令面板外框。`rows` 为可见行数（无结果时也占一行显示提示）。
pub fn palette_rect(layout: &Layout, rows: usize) -> Rect {
    let rows = rows.clamp(1, PALETTE_MAX_VISIBLE);
    let w = PALETTE_MAX_WIDTH.min((layout.width - 80.0).max(240.0));
    let h = 6.0 + PALETTE_INPUT_HEIGHT + 4.0 + rows as f32 * PALETTE_ITEM_HEIGHT + 6.0;
    let x = ((layout.width - w) / 2.0).max(0.0);
    let y = layout.title_bar.bottom() + 8.0;
    Rect::new(x, y, w, h)
}

/// 命令面板输入框。
pub fn palette_input_rect(palette: Rect) -> Rect {
    Rect::new(palette.x + 6.0, palette.y + 6.0, palette.w - 12.0, PALETTE_INPUT_HEIGHT)
}

/// 命令面板列表项矩形。
pub fn palette_item_rect(palette: Rect, index: usize) -> Rect {
    let y = palette.y + 6.0 + PALETTE_INPUT_HEIGHT + 4.0 + index as f32 * PALETTE_ITEM_HEIGHT;
    Rect::new(palette.x, y, palette.w, PALETTE_ITEM_HEIGHT)
}

/// 确认对话框矩形（居中）。
pub fn confirm_rect(layout: &Layout) -> Rect {
    let w = 440.0_f32.min(layout.width - 40.0);
    let h = 150.0;
    Rect::from_center(layout.width / 2.0, layout.height / 2.0, w, h)
}

/// 关于对话框矩形（居中）。
pub fn about_rect(layout: &Layout) -> Rect {
    let w = 560.0_f32.min(layout.width - 40.0);
    let h = 280.0;
    Rect::from_center(layout.width / 2.0, layout.height / 2.0, w, h)
}

// ------------------------------------------------------------------ 编辑器内查找 / 替换

/// 编辑器内查找 / 替换浮层宽度。
pub const FIND_WIDGET_WIDTH: f32 = 420.0;
/// 查找 / 替换浮层行高。
pub const FIND_ROW_HEIGHT: f32 = 26.0;

/// 编辑器内查找 / 替换浮层布局（固定在编辑器右上角）。
#[derive(Clone, Debug)]
pub struct FindLayout {
    /// 浮层外框。
    pub rect: Rect,
    /// 展开 / 收起替换行按钮。
    pub toggle_replace: Rect,
    /// 查找输入框。
    pub find_input: Rect,
    /// 区分大小写切换按钮。
    pub case_toggle: Rect,
    /// 全词匹配切换按钮。
    pub word_toggle: Rect,
    /// 上一个匹配。
    pub prev: Rect,
    /// 下一个匹配。
    pub next: Rect,
    /// 关闭按钮。
    pub close: Rect,
    /// 替换输入框（仅展开替换行时存在）。
    pub replace_input: Option<Rect>,
    /// 替换当前匹配。
    pub replace_one: Option<Rect>,
    /// 全部替换。
    pub replace_all: Option<Rect>,
}

/// 计算编辑器内查找 / 替换浮层布局。
pub fn find_layout(editor: Rect, show_replace: bool) -> FindLayout {
    let width = FIND_WIDGET_WIDTH.min((editor.w - 12.0).max(120.0));
    let height = if show_replace { 66.0 } else { 36.0 };
    let x = (editor.right() - width - 6.0).max(editor.x + 2.0);
    let y = editor.y + 8.0;
    let rect = Rect::new(x, y, width, height);
    let pad = 6.0;
    let row_h = FIND_ROW_HEIGHT;
    let btn = 24.0;
    let row1_y = y + 5.0;
    let toggle_replace = Rect::new(rect.x + 5.0, row1_y, 22.0, row_h);
    // 右侧按钮从右往左依次排列
    let mut right = rect.right() - pad;
    let close = Rect::new(right - btn, row1_y, btn, row_h);
    right -= btn + 2.0;
    let next = Rect::new(right - btn, row1_y, btn, row_h);
    right -= btn;
    let prev = Rect::new(right - btn, row1_y, btn, row_h);
    right -= btn + 4.0;
    let word_toggle = Rect::new(right - btn, row1_y, btn, row_h);
    right -= btn;
    let case_toggle = Rect::new(right - btn, row1_y, btn, row_h);
    right -= btn + 4.0;
    let input_left = toggle_replace.right() + 2.0;
    let find_input = Rect::new(input_left, row1_y, (right - input_left).max(40.0), row_h);
    let (replace_input, replace_one, replace_all) = if show_replace {
        let row2_y = row1_y + row_h + 4.0;
        let replace_all_w = 58.0;
        let replace_one_w = 44.0;
        let replace_all = Rect::new(rect.right() - pad - replace_all_w, row2_y, replace_all_w, row_h);
        let replace_one = Rect::new(
            replace_all.x - 4.0 - replace_one_w,
            row2_y,
            replace_one_w,
            row_h,
        );
        let replace_input = Rect::new(
            input_left,
            row2_y,
            (replace_one.x - 4.0 - input_left).max(40.0),
            row_h,
        );
        (Some(replace_input), Some(replace_one), Some(replace_all))
    } else {
        (None, None, None)
    };
    FindLayout {
        rect,
        toggle_replace,
        find_input,
        case_toggle,
        word_toggle,
        prev,
        next,
        close,
        replace_input,
        replace_one,
        replace_all,
    }
}

// ------------------------------------------------------------------ 侧边栏 / 面板

/// 侧边栏“打开文件夹”按钮矩形。
pub fn open_folder_button_rect(sidebar: Rect) -> Rect {
    let w = 116.0;
    let x = sidebar.x + (sidebar.w - w) / 2.0;
    let y = sidebar.y + (sidebar.h * 0.30).max(110.0);
    Rect::new(x, y, w, 30.0)
}

/// 搜索输入框矩形。
pub fn search_input_rect(sidebar: Rect) -> Rect {
    Rect::new(sidebar.x + 8.0, sidebar.y + SIDEBAR_HEADER_HEIGHT + 6.0, sidebar.w - 16.0, 28.0)
}

/// 搜索输入框右侧的清除按钮。
pub fn search_clear_rect(sidebar: Rect) -> Rect {
    let input = search_input_rect(sidebar);
    Rect::new(input.right() - 24.0, input.y + 4.0, 20.0, 20.0)
}

/// 搜索“区分大小写”切换按钮。
pub fn search_case_toggle_rect(sidebar: Rect) -> Rect {
    let input = search_input_rect(sidebar);
    Rect::new(input.x + 2.0, input.bottom() + 6.0, 24.0, 20.0)
}

/// 搜索“整词匹配”切换按钮。
pub fn search_whole_word_toggle_rect(sidebar: Rect) -> Rect {
    let input = search_input_rect(sidebar);
    Rect::new(input.x + 30.0, input.bottom() + 6.0, 32.0, 20.0)
}

/// 搜索“正则表达式”切换按钮。
pub fn search_regex_toggle_rect(sidebar: Rect) -> Rect {
    let input = search_input_rect(sidebar);
    Rect::new(input.x + 66.0, input.bottom() + 6.0, 30.0, 20.0)
}

/// 搜索包含过滤输入框。
pub fn search_include_input_rect(sidebar: Rect) -> Rect {
    let input = search_input_rect(sidebar);
    Rect::new(
        input.x,
        input.bottom() + 30.0,
        ((input.w - 4.0) / 2.0).max(20.0),
        22.0,
    )
}

/// 搜索排除过滤输入框。
pub fn search_exclude_input_rect(sidebar: Rect) -> Rect {
    let include = search_include_input_rect(sidebar);
    Rect::new(include.right() + 4.0, include.y, include.w, include.h)
}

// ------------------------------------------------------------------ 扩展侧栏

/// 扩展卡片与侧栏左右边缘的留白。
pub const EXTENSION_CARD_MARGIN: f32 = 10.0;
/// 扩展卡片之间的垂直间距。
pub const EXTENSION_CARD_GAP: f32 = 10.0;
/// 卡片内部四周留白（顶部也用于首个内容行的起点）。
pub const EXTENSION_CARD_PADDING: f32 = 12.0;
/// 卡片头部的固定高度（图标、名称、版本与状态）。
pub const EXTENSION_HEADER_HEIGHT: f32 = 44.0;
/// 描述或错误文本单行占用的高度。
pub const EXTENSION_TEXT_LINE_HEIGHT: f32 = 18.0;
/// 命令列表标题行高度。
pub const EXTENSION_COMMANDS_LABEL_HEIGHT: f32 = 18.0;
/// 单个扩展命令行的高度。
pub const EXTENSION_COMMAND_HEIGHT: f32 = 26.0;
/// 相邻命令行之间的间距。
pub const EXTENSION_COMMAND_GAP: f32 = 2.0;
/// 卡片底部留白。
pub const EXTENSION_CARD_BOTTOM_PADDING: f32 = 10.0;
/// 卡片头部“激活”按钮的尺寸。
pub const EXTENSION_ACTIVATE_WIDTH: f32 = 66.0;
pub const EXTENSION_ACTIVATE_HEIGHT: f32 = 24.0;

fn extension_card_has_error(info: &ExtensionInfo) -> bool {
    info.error
        .as_deref()
        .is_some_and(|error| !error.trim().is_empty())
}

/// 扩展侧栏的单张卡片以及卡片内可点击控件的矩形。
#[derive(Clone, Debug, PartialEq)]
pub struct ExtensionCardLayout {
    /// 对应 `ExtensionsState::extensions` 中的下标。
    pub extension: usize,
    /// 整张卡片（同时用作悬停 / 背景的绘制范围）。
    pub rect: Rect,
    /// “激活”按钮；仅在扩展未激活或激活失败时存在。
    pub activate: Option<Rect>,
    /// “卸载”按钮（安装目录内的扩展可卸载；后端会做最终校验）。
    pub uninstall: Option<Rect>,
    /// 与扩展命令贡献一一对应的按钮矩形。
    pub commands: Vec<Rect>,
}

/// 扩展侧栏的标题右侧按钮（刷新宿主清单或失败后重试）。
pub fn extension_refresh_rect(sidebar: Rect) -> Rect {
    Rect::new(
        sidebar.right() - 28.0,
        sidebar.y + 6.0,
        22.0,
        22.0,
    )
}

/// 扩展商店搜索框。
pub fn extension_market_search_rect(sidebar: Rect) -> Rect {
    Rect::new(
        sidebar.x + EXTENSION_CARD_MARGIN,
        sidebar.y + SIDEBAR_HEADER_HEIGHT + 8.0,
        (sidebar.w - EXTENSION_CARD_MARGIN * 2.0 - 34.0).max(0.0),
        28.0,
    )
}

/// 扩展商店搜索按钮。
pub fn extension_market_search_button_rect(sidebar: Rect) -> Rect {
    let input = extension_market_search_rect(sidebar);
    Rect::new(input.right() + 6.0, input.y, 28.0, 28.0)
}

/// 商店结果卡片布局。
#[derive(Clone, Debug, PartialEq)]
pub struct MarketplaceCardLayout {
    pub index: usize,
    pub rect: Rect,
    pub install: Rect,
}

pub const EXTENSION_MARKET_CARD_HEIGHT: f32 = 74.0;

pub fn extension_marketplace_cards(sidebar: Rect, count: usize, scroll_y: f32) -> Vec<MarketplaceCardLayout> {
    let x = sidebar.x + EXTENSION_CARD_MARGIN;
    let w = (sidebar.w - EXTENSION_CARD_MARGIN * 2.0).max(0.0);
    let mut y = sidebar.y + SIDEBAR_HEADER_HEIGHT + 46.0 - scroll_y;
    let mut cards = Vec::with_capacity(count);
    for index in 0..count {
        let rect = Rect::new(x, y, w, EXTENSION_MARKET_CARD_HEIGHT);
        let install = Rect::new(rect.right() - EXTENSION_CARD_PADDING - 72.0, rect.y + 10.0, 72.0, 24.0);
        cards.push(MarketplaceCardLayout { index, rect, install });
        y = rect.bottom() + EXTENSION_CARD_GAP;
    }
    cards
}

pub fn extension_installed_section_top(sidebar: Rect, marketplace_count: usize, scroll_y: f32) -> f32 {
    let market_bottom = if marketplace_count == 0 {
        sidebar.y + SIDEBAR_HEADER_HEIGHT + 46.0
    } else {
        let last = extension_marketplace_cards(sidebar, marketplace_count, scroll_y)
            .last()
            .map(|c| c.rect.bottom())
            .unwrap_or(sidebar.y + SIDEBAR_HEADER_HEIGHT + 46.0);
        last + 10.0
    };
    // 预留“已安装扩展”标题行空间
    market_bottom + 20.0
}

/// 按扩展清单计算侧栏卡片和命令按钮的几何；渲染与命中测试共用这一结果。
///
/// 文本只显示单行并在卡片内裁剪，因此每张卡片的高度完全由描述、错误和命令数量决定。
pub fn extension_sidebar_cards(
    sidebar: Rect,
    extensions: &[ExtensionInfo],
) -> Vec<ExtensionCardLayout> {
    extension_sidebar_cards_at(sidebar, extensions, sidebar.y + SIDEBAR_HEADER_HEIGHT + 8.0)
}

pub fn extension_sidebar_cards_at(
    sidebar: Rect,
    extensions: &[ExtensionInfo],
    top_y: f32,
) -> Vec<ExtensionCardLayout> {
    let x = sidebar.x + EXTENSION_CARD_MARGIN;
    let w = (sidebar.w - EXTENSION_CARD_MARGIN * 2.0).max(0.0);
    let inner_w = (w - EXTENSION_CARD_PADDING * 2.0).max(0.0);
    let mut y = top_y;
    let mut cards = Vec::with_capacity(extensions.len());

    for (index, info) in extensions.iter().enumerate() {
        let top = y;
        let header_top = top + EXTENSION_CARD_PADDING;
        let mut cursor = header_top + EXTENSION_HEADER_HEIGHT;
        let has_description = !info.description.trim().is_empty();
        let has_error = extension_card_has_error(info);
        if has_description {
            cursor += EXTENSION_TEXT_LINE_HEIGHT;
        }
        if has_error {
            cursor += EXTENSION_TEXT_LINE_HEIGHT;
        }
        if has_description || has_error {
            cursor += 4.0;
        }

        let mut command_rects = Vec::with_capacity(info.commands.len());
        if !info.commands.is_empty() {
            cursor += EXTENSION_COMMANDS_LABEL_HEIGHT;
            for _ in &info.commands {
                command_rects.push(Rect::new(
                    x + EXTENSION_CARD_PADDING,
                    cursor,
                    inner_w,
                    EXTENSION_COMMAND_HEIGHT,
                ));
                cursor += EXTENSION_COMMAND_HEIGHT + EXTENSION_COMMAND_GAP;
            }
            cursor -= EXTENSION_COMMAND_GAP;
            cursor += 6.0;
        }

        let height = (cursor - top + EXTENSION_CARD_BOTTOM_PADDING).max(0.0);
        let rect = Rect::new(x, top, w, height);
        let activate = if matches!(info.status, ExtensionStatus::Inactive | ExtensionStatus::Failed) {
            Some(Rect::new(
                rect.right() - EXTENSION_CARD_PADDING - EXTENSION_ACTIVATE_WIDTH,
                header_top + 4.0,
                EXTENSION_ACTIVATE_WIDTH,
                EXTENSION_ACTIVATE_HEIGHT,
            ))
        } else {
            None
        };
        let uninstall_x = activate
            .map(|r| r.x - 6.0 - EXTENSION_ACTIVATE_WIDTH)
            .unwrap_or(rect.right() - EXTENSION_CARD_PADDING - EXTENSION_ACTIVATE_WIDTH);
        let uninstall = Some(Rect::new(
            uninstall_x,
            header_top + 4.0,
            EXTENSION_ACTIVATE_WIDTH,
            EXTENSION_ACTIVATE_HEIGHT,
        ));
        cards.push(ExtensionCardLayout {
            extension: index,
            rect,
            activate,
            uninstall,
            commands: command_rects,
        });
        y = rect.bottom() + EXTENSION_CARD_GAP;
    }
    cards
}

/// 搜索结果区域距输入框底部的偏移。
pub const SEARCH_RESULTS_OFFSET: f32 = 108.0;

/// 底部面板标签矩形列表（问题 / 输出 / 调试控制台 / 终端）。
pub fn panel_tab_rects(panel_header: Rect, titles: &[&str]) -> Vec<Rect> {
    let mut x = panel_header.x + 8.0;
    let mut out = Vec::with_capacity(titles.len());
    for title in titles {
        let w = estimate_text_width(title, 12.0) + 36.0;
        out.push(Rect::new(x, panel_header.y, w, panel_header.h));
        x += w;
    }
    out
}

/// 面板右侧关闭按钮。
pub fn panel_close_rect(panel_header: Rect) -> Rect {
    Rect::new(panel_header.right() - 30.0, panel_header.y + (panel_header.h - 22.0) / 2.0, 22.0, 22.0)
}

/// 面板右侧最大化按钮。
pub fn panel_maximize_rect(panel_header: Rect) -> Rect {
    let close = panel_close_rect(panel_header);
    Rect::new(close.x - 24.0, close.y, 22.0, 22.0)
}

/// 侧边栏分区标题矩形：`(打开的编辑器, 文件夹)`。
pub fn sidebar_section_headers(sidebar: Rect) -> (Rect, Rect, f32) {
    let y0 = sidebar.y + SIDEBAR_HEADER_HEIGHT;
    let open = Rect::new(sidebar.x, y0, sidebar.w, SECTION_HEADER_HEIGHT);
    (open, Rect::zero(), y0 + SECTION_HEADER_HEIGHT)
}

/// 标签页布局：`(整体矩形, 关闭按钮矩形)`。
#[derive(Clone, Copy, Debug)]
pub struct TabRect {
    /// 标签整体。
    pub rect: Rect,
    /// 关闭按钮 / 脏标记区域。
    pub close: Rect,
}

/// 计算标签页矩形（放不下时按比例压缩，最小到 [`TAB_SQUEEZE_MIN_WIDTH`]）。
pub fn tab_rects(tab_bar: Rect, titles: &[&str]) -> Vec<TabRect> {
    let avail = (tab_bar.w - TAB_ACTIONS_WIDTH).max(0.0);
    let natural: Vec<f32> = titles
        .iter()
        .map(|t| {
            (estimate_text_width(t, 13.0) + 16.0 + 8.0 + 18.0 + 22.0).clamp(TAB_MIN_WIDTH, TAB_MAX_WIDTH)
        })
        .collect();
    let total: f32 = natural.iter().sum();
    let widths: Vec<f32> = if total <= avail || total <= 0.0 {
        natural
    } else {
        let scale = avail / total;
        natural
            .iter()
            .map(|w| (w * scale).max(TAB_SQUEEZE_MIN_WIDTH))
            .collect()
    };
    let mut x = tab_bar.x;
    let mut out = Vec::with_capacity(titles.len());
    for w in widths {
        let rect = Rect::new(x, tab_bar.y, w, tab_bar.h);
        let close = Rect::new(rect.right() - 28.0, rect.y + (rect.h - 18.0) / 2.0, 18.0, 18.0);
        out.push(TabRect { rect, close });
        x += w;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 布局划分_侧栏与面板() {
        let l = Layout::compute(1400.0, 900.0, true, 260.0, true, 180.0);
        assert_eq!(l.title_bar.h, TITLE_BAR_HEIGHT);
        assert_eq!(l.status_bar.bottom(), 900.0);
        let sidebar = l.sidebar.unwrap();
        assert_eq!(sidebar.x, ACTIVITY_BAR_WIDTH);
        assert_eq!(sidebar.w, 260.0);
        assert_eq!(l.editor_area.x, ACTIVITY_BAR_WIDTH + 260.0);
        let panel = l.panel.unwrap();
        assert_eq!(panel.bottom(), l.status_bar.y);
        assert_eq!(panel.h, 180.0);
        assert_eq!(l.editor_area.bottom(), panel.y);
        assert_eq!(l.editor.bottom(), l.editor_area.bottom());

        let hidden = Layout::compute(1400.0, 900.0, false, 260.0, false, 180.0);
        assert!(hidden.sidebar.is_none());
        assert!(hidden.panel.is_none());
        assert_eq!(hidden.editor_area.x, ACTIVITY_BAR_WIDTH);
        assert_eq!(hidden.editor_area.bottom(), hidden.status_bar.y);
    }

    #[test]
    fn 标签压缩与命中矩形() {
        let l = Layout::compute(1000.0, 700.0, true, 260.0, false, 180.0);
        let titles: Vec<String> = (0..12).map(|i| format!("file_{i}.rs")).collect();
        let refs: Vec<&str> = titles.iter().map(String::as_str).collect();
        let rects = tab_rects(l.tab_bar, &refs);
        assert_eq!(rects.len(), 12);
        for r in &rects {
            assert!(r.rect.w >= TAB_SQUEEZE_MIN_WIDTH - 0.01);
            assert!(r.close.right() <= r.rect.right());
        }
        // 相邻标签首尾相接
        for pair in rects.windows(2) {
            assert!((pair[0].rect.right() - pair[1].rect.x).abs() < 0.01);
        }
    }

    #[test]
    fn 菜单与面板几何() {
        let l = Layout::compute(1200.0, 800.0, true, 260.0, false, 180.0);
        let rect = palette_rect(&l, 3);
        assert!(rect.x >= 0.0 && rect.right() <= 1200.0);
        assert!(rect.y > l.title_bar.bottom());
        let input = palette_input_rect(rect);
        assert!(input.y > rect.y && input.bottom() < rect.bottom());
        let item = palette_item_rect(rect, 0);
        assert!(item.y > input.bottom());
        let confirm = confirm_rect(&l);
        assert!((confirm.x + confirm.w / 2.0 - 600.0).abs() < 0.01);
    }

    #[test]
    fn 查找浮层布局() {
        let l = Layout::compute(1280.0, 720.0, true, 260.0, false, 200.0);
        let fl = find_layout(l.editor, false);
        assert!(fl.rect.x >= l.editor.x);
        assert!(fl.rect.right() <= l.editor.right());
        assert!(fl.rect.y >= l.editor.y);
        assert!(fl.find_input.w > 100.0);
        assert!(fl.replace_input.is_none());
        // 查找行内按钮不重叠且都在浮层内
        for r in [
            fl.toggle_replace,
            fl.find_input,
            fl.case_toggle,
            fl.word_toggle,
            fl.prev,
            fl.next,
            fl.close,
        ] {
            assert!(r.x >= fl.rect.x && r.right() <= fl.rect.right() + 0.01);
        }
        assert!(fl.toggle_replace.right() <= fl.find_input.x);
        assert!(fl.find_input.right() <= fl.case_toggle.x);
        assert!(fl.case_toggle.right() <= fl.word_toggle.x);
        assert!(fl.word_toggle.right() <= fl.prev.x);
        assert!(fl.prev.right() <= fl.next.x);
        assert!(fl.next.right() <= fl.close.x);

        // 展开替换行：高度增加，按钮互不重叠
        let fl2 = find_layout(l.editor, true);
        assert!(fl2.rect.h > fl.rect.h);
        let ri = fl2.replace_input.unwrap();
        let ro = fl2.replace_one.unwrap();
        let ra = fl2.replace_all.unwrap();
        assert!(ri.w > 80.0);
        assert!(ri.right() <= ro.x);
        assert!(ro.right() <= ra.x);
        assert!(ra.right() <= fl2.rect.right() + 0.01);
        assert!(ro.y >= fl2.find_input.bottom());
        assert!(ra.bottom() <= fl2.rect.bottom());

        // 窄编辑器下自动收窄且不超出右边界
        let narrow = Layout::compute(900.0, 600.0, true, 260.0, false, 200.0);
        let fl3 = find_layout(narrow.editor, true);
        assert!(fl3.rect.right() <= narrow.editor.right());
        assert!(fl3.find_input.w >= 40.0);
    }
}
