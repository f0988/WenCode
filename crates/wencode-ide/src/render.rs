//! 界面绘制：把 [`IdeApp`] 的公开状态按 VS Code Dark Modern 风格逐区域画出来。
//!
//! 所有坐标都来自 `wencode-ide-core` 的布局函数（与命中测试共用同一套几何），
//! 因此“画在哪里”和“点在哪里”严格一致。

use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, Painter, Pos2, Rect as ERect, Stroke, StrokeKind,
};

use wencode_ide_core::app::{
    ConfirmState, DragState, EditorGeometry, EditorTab, ExplorerMenuAction, ExplorerPromptKind,
    FindFocus, Hit, IdeApp, PaletteMode, PaletteState, PanelTab, SearchField, SidebarView,
    StatusItem, TerminalMenuAction, TitleAction, WelcomeAction, WindowControl,
};
use wencode_ide_core::commands::{menus, MenuEntry};
use wencode_ide_core::document::prefix_units;
use wencode_ide_core::extensions::{ExtensionHostStatus, ExtensionInfo, ExtensionStatus};
use wencode_ide_core::layout::*;
use wencode_ide_core::terminal::{resolve_colors, TerminalStatus};
use wencode_ide_core::theme::*;

use crate::fonts::{font_bold, font_mono, font_ui};
use crate::icons::{self, IconKind};

// ------------------------------------------------------------------ 小工具

/// 把核心层的 `0xAARRGGBB` 转为 egui 颜色。
pub fn col(color: u32) -> Color32 {
    Color32::from_rgba_unmultiplied(
        ((color >> 16) & 0xFF) as u8,
        ((color >> 8) & 0xFF) as u8,
        (color & 0xFF) as u8,
        ((color >> 24) & 0xFF) as u8,
    )
}

fn er(r: Rect) -> ERect {
    ERect::from_min_size(Pos2::new(r.x, r.y), egui::vec2(r.w.max(0.0), r.h.max(0.0)))
}

fn pos(x: f32, y: f32) -> Pos2 {
    Pos2::new(x, y)
}

fn fill(p: &Painter, r: Rect, color: u32) {
    if r.w > 0.0 && r.h > 0.0 {
        p.rect_filled(er(r), 0.0, col(color));
    }
}

fn fill_r(p: &Painter, r: Rect, radius: u8, color: u32) {
    if r.w > 0.0 && r.h > 0.0 {
        p.rect_filled(er(r), CornerRadius::same(radius), col(color));
    }
}

fn stroke_r(p: &Painter, r: Rect, radius: u8, color: u32, width: f32) {
    if r.w > 0.0 && r.h > 0.0 {
        p.rect_stroke(
            er(r),
            CornerRadius::same(radius),
            Stroke::new(width, col(color)),
            StrokeKind::Inside,
        );
    }
}

fn icon_rect(r: Rect, size: f32) -> Rect {
    Rect::from_center(r.x + r.w / 2.0, r.y + r.h / 2.0, size, size)
}

fn hovered(app: &IdeApp, target: &Hit) -> bool {
    app.hover.as_ref() == Some(target)
}

/// 多层半透明圆角矩形模拟柔和阴影（低透明度、逐层展开，避免生硬的色带）。
fn soft_shadow(p: &Painter, rect: Rect, radius: u8) {
    for i in 0..10 {
        let t = i as f32 / 9.0;
        let expand = 14.0 * (1.0 - t) + 1.0;
        let dy = 2.0 + expand * 0.35;
        let r = Rect::new(
            rect.x - expand,
            rect.y - expand + dy,
            rect.w + expand * 2.0,
            rect.h + expand * 2.0,
        );
        p.rect_filled(
            er(r),
            CornerRadius::same((radius as f32 + expand).min(255.0) as u8),
            col(rgba(0x00, 0x00, 0x00, 0x07)),
        );
    }
}

// ------------------------------------------------------------------ 过渡动画
//
// 所有过渡都由 `animate_bool_with_time` 驱动：它按 id 保存“从 0 到 1”的时间插值，
// 每帧都必须调用一次才能让隐藏目标也完成回落到 0（这样下次显示时动画才会重新播放）。
// 绘制时把进度乘到透明度 / 颜色上，而不是突然切换状态。

/// 悬停过渡进度（0..=1）。每个可交互目标每帧都会调用，保证动画状态被预播种。
fn hover_t(painter: &Painter, app: &IdeApp, target: &Hit) -> f32 {
    painter.ctx().animate_bool_with_time(
        egui::Id::new(("wv-hover", target)),
        hovered(app, target),
        0.10,
    )
}

/// 激活 / 选中状态过渡进度（0..=1）。
fn active_t(painter: &Painter, key: impl std::hash::Hash, active: bool, ms: f32) -> f32 {
    painter
        .ctx()
        .animate_bool_with_time(egui::Id::new(("wv-active", key)), active, ms)
}

/// 光标闪烁过渡：让光标在出现 / 消失时短促淡入淡出，而不是整块硬闪。
/// `key` 用于区分不同输入位置的光标，避免相互覆盖动画状态。
fn caret_alpha(painter: &Painter, key: impl std::hash::Hash, visible: bool) -> f32 {
    painter
        .ctx()
        .animate_bool_with_time(egui::Id::new(("wv-caret", key)), visible, 0.06)
}

/// 颜色线性插值（保持 alpha）。
fn mix_color(a: u32, b: u32, t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    let lerp = |x: u32, y: u32| -> u32 {
        (x as f32 + (y as f32 - x as f32) * t)
            .round()
            .clamp(0.0, 255.0) as u32
    };
    (a & 0xFF00_0000)
        | (lerp((a >> 16) & 0xFF, (b >> 16) & 0xFF) << 16)
        | (lerp((a >> 8) & 0xFF, (b >> 8) & 0xFF) << 8)
        | lerp(a & 0xFF, b & 0xFF)
}

/// 按进度 `t` 绘制透明度淡入的矩形填充。
fn fill_t(p: &Painter, r: Rect, color: u32, t: f32) {
    if t > 0.001 {
        let mut q = p.clone();
        q.set_opacity(q.opacity() * t);
        fill(&q, r, color);
    }
}

/// 按进度 `t` 绘制透明度淡入的圆角填充。
fn fill_r_t(p: &Painter, r: Rect, radius: u8, color: u32, t: f32) {
    if t > 0.001 {
        let mut q = p.clone();
        q.set_opacity(q.opacity() * t);
        fill_r(&q, r, radius, color);
    }
}

/// 按进度 `t` 绘制透明度淡入的圆角描边。
fn stroke_r_t(p: &Painter, r: Rect, radius: u8, color: u32, width: f32, t: f32) {
    if t > 0.001 {
        let mut q = p.clone();
        q.set_opacity(q.opacity() * t);
        stroke_r(&q, r, radius, color, width);
    }
}

/// 浮层入场：以前景独立图层绘制，围绕 `origin`（通常为浮层左上角）轻微缩放、上移并淡入。
fn overlay_painter(
    painter: &Painter,
    key: &str,
    origin: Pos2,
    t: f32,
    scale_from: f32,
    slide: f32,
) -> Painter {
    let ctx = painter.ctx();
    let t = t.clamp(0.0, 1.0);
    let layer_id = egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::new(("wv-overlay", key)),
    );
    let scale = scale_from + (1.0 - scale_from) * t;
    let translation = egui::vec2(
        origin.x * (1.0 - scale),
        origin.y * (1.0 - scale) + (1.0 - t) * slide,
    );
    ctx.set_transform_layer(layer_id, egui::emath::TSTransform::new(translation, scale));
    let mut p = ctx.layer_painter(layer_id);
    p.set_opacity(t);
    p
}

// ------------------------------------------------------------------ 入口

/// 绘制整个界面。
pub fn draw(painter: &Painter, app: &IdeApp, maximized: bool) {
    // 浮层入场进度：每帧都对目标状态取样，浮层隐藏期间动画值会回落到 0，下次打开即可重播。
    let ctx = painter.ctx();
    let menu_t = ctx.animate_bool_with_time(
        egui::Id::new("wv-appear-menu"),
        app.menu_open.is_some(),
        0.14,
    );
    let palette_t = ctx.animate_bool_with_time(
        egui::Id::new("wv-appear-palette"),
        app.palette.is_some(),
        0.14,
    );
    let confirm_t = ctx.animate_bool_with_time(
        egui::Id::new("wv-appear-confirm"),
        app.confirm.is_some(),
        0.14,
    );
    let about_t = ctx.animate_bool_with_time(
        egui::Id::new("wv-appear-about"),
        app.about_visible,
        0.14,
    );
    let terminal_menu_t = ctx.animate_bool_with_time(
        egui::Id::new("wv-appear-terminal-menu"),
        app.terminal_menu.is_some(),
        0.12,
    );
    let window = Rect::new(0.0, 0.0, app.width, app.height);
    fill(painter, window, EDITOR_BG);
    draw_title_bar(painter, app, maximized);
    draw_activity_bar(painter, app);
    if let Some(sidebar) = app.layout.sidebar {
        draw_sidebar(painter, app, sidebar);
    }
    draw_editor_area(painter, app);
    if let Some(panel) = app.layout.panel {
        draw_panel(painter, app, panel);
    }
    draw_status_bar(painter, app);
    if let Some(open) = app.menu_open {
        draw_menu(painter, app, open, menu_t);
    }
    if let Some(palette) = &app.palette {
        draw_palette(painter, app, palette, palette_t);
    }
    if let Some(confirm) = &app.confirm {
        draw_confirm(painter, app, confirm, confirm_t);
    }
    if app.about_visible {
        draw_about(painter, app, about_t);
    }
    if let Some(rect) = app.terminal_menu_rect() {
        draw_terminal_menu(painter, app, rect, terminal_menu_t);
    }
    if let Some(rect) = app.explorer_menu_rect() {
        draw_explorer_menu(painter, app, rect);
    }
    if let Some(prompt) = &app.explorer_prompt {
        draw_explorer_prompt(painter, app, prompt);
    }
    if app.explorer_delete.is_some() {
        draw_explorer_delete(painter, app);
    }
    // 窗口外框
    painter.rect_stroke(
        er(Rect::new(0.5, 0.5, app.width - 1.0, app.height - 1.0)),
        0.0,
        Stroke::new(1.0_f32, col(WIDGET_BORDER)),
        StrokeKind::Inside,
    );
}

// ------------------------------------------------------------------ 标题栏

fn draw_title_bar(painter: &Painter, app: &IdeApp, maximized: bool) {
    let tb = app.layout.title_bar;
    fill(painter, tb, TITLE_BAR_BG);

    // 菜单标题
    let menus = menus();
    let titles: Vec<&str> = menus.iter().map(|m| m.title).collect();
    let rects = menu_title_rects(tb, &titles);
    for (i, r) in rects.iter().enumerate() {
        let is_open = app.menu_open == Some(i);
        let active = active_t(painter, ("menu", i), is_open, 0.14);
        let hover = hover_t(painter, app, &Hit::MenuBarItem(i));
        let item_rect = Rect::new(r.x, r.y + 4.0, r.w, r.h - 8.0);
        if active > 0.001 {
            fill_r_t(painter, item_rect, 4, TITLE_BAR_ACTIVE, active);
        }
        if hover > 0.001 && !is_open {
            fill_r_t(painter, item_rect, 4, TITLE_BAR_HOVER, hover * (1.0 - active));
        }
        painter.text(
            pos(r.x + r.w / 2.0, r.y + r.h / 2.0),
            Align2::CENTER_CENTER,
            titles[i],
            font_ui(13.0),
            col(TITLE_BAR_FG),
        );
    }

    let (sb, pb, min, max, close) = title_bar_controls(tb);

    // 布局切换按钮
    for (rect, action, icon) in [
        (sb, TitleAction::ToggleSidebar, IconKind::ToggleSidebar),
        (pb, TitleAction::TogglePanel, IconKind::TogglePanel),
    ] {
        let t = hover_t(painter, app, &Hit::TitleAction(action));
        let hit_rect = Rect::new(rect.x + 2.0, rect.y + 4.0, rect.w - 4.0, rect.h - 8.0);
        fill_r_t(painter, hit_rect, 4, TITLE_BAR_HOVER, t);
        icons::draw(
            painter,
            icon,
            icon_rect(rect, 16.0),
            col(TITLE_BAR_FG),
            col(TITLE_BAR_BG),
        );
    }

    // 窗口控制按钮
    for (rect, control) in [
        (min, WindowControl::Minimize),
        (max, WindowControl::Maximize),
        (close, WindowControl::Close),
    ] {
        let t = hover_t(painter, app, &Hit::WindowControl(control));
        let is_close = control == WindowControl::Close;
        if t > 0.001 {
            fill_t(
                painter,
                rect,
                if is_close { CLOSE_HOVER_BG } else { TITLE_BAR_HOVER },
                t,
            );
        }
        let fg = if is_close {
            mix_color(TITLE_BAR_FG, CLOSE_HOVER_FG, t)
        } else {
            TITLE_BAR_FG
        };
        draw_window_control(painter, rect, control, maximized, fg);
    }
}

/// 以细线矢量绘制窗口控制按钮（与 Windows 11 / VS Code 的轻量风格一致）。
fn draw_window_control(
    painter: &Painter,
    rect: Rect,
    control: WindowControl,
    maximized: bool,
    fg: u32,
) {
    let c = Pos2::new(rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
    let stroke = Stroke::new(1.0_f32, col(fg));
    match control {
        WindowControl::Minimize => {
            painter.line_segment([pos(c.x - 5.0, c.y), pos(c.x + 5.0, c.y)], stroke);
        }
        WindowControl::Maximize => {
            if maximized {
                // 还原：叠放的两个小方框
                let back = ERect::from_min_size(pos(c.x - 5.0, c.y - 5.0), egui::vec2(8.0, 8.0));
                let front = ERect::from_min_size(pos(c.x - 2.0, c.y - 2.0), egui::vec2(8.0, 8.0));
                painter.rect_stroke(back, 0.0, stroke, StrokeKind::Inside);
                painter.rect_stroke(front, 0.0, stroke, StrokeKind::Inside);
            } else {
                let r = ERect::from_center_size(c, egui::vec2(10.0, 10.0));
                painter.rect_stroke(r, 0.0, stroke, StrokeKind::Inside);
            }
        }
        WindowControl::Close => {
            painter.line_segment([pos(c.x - 5.0, c.y - 5.0), pos(c.x + 5.0, c.y + 5.0)], stroke);
            painter.line_segment([pos(c.x + 5.0, c.y - 5.0), pos(c.x - 5.0, c.y + 5.0)], stroke);
        }
    }
}

// ------------------------------------------------------------------ 活动栏

fn view_icon(view: SidebarView) -> IconKind {
    match view {
        SidebarView::Explorer => IconKind::Explorer,
        SidebarView::Search => IconKind::Search,
        SidebarView::SourceControl => IconKind::SourceControl,
        SidebarView::RunDebug => IconKind::RunDebug,
        SidebarView::Extensions => IconKind::Extensions,
    }
}

fn draw_activity_bar(painter: &Painter, app: &IdeApp) {
    let ab = app.layout.activity_bar;
    fill(painter, ab, ACTIVITY_BAR_BG);
    let item_h = 48.0;
    for (i, view) in SidebarView::ALL.iter().enumerate() {
        let r = Rect::new(ab.x, ab.y + 4.0 + i as f32 * item_h, ab.w, item_h);
        let active = app.sidebar_visible && app.sidebar_view == *view;
        let a = active_t(painter, ("activity", view), active, 0.16);
        let h = hover_t(painter, app, &Hit::ActivityBarItem(*view));
        if a > 0.001 {
            // 左侧通高指示条（与 VS Code 一致，无圆角）
            fill_t(
                painter,
                Rect::new(ab.x, r.y, 2.0, r.h),
                ACTIVITY_BAR_INDICATOR,
                a,
            );
        }
        let color = mix_color(ACTIVITY_BAR_FG, ACTIVITY_BAR_ACTIVE, a.max(h));
        icons::draw(
            painter,
            view_icon(*view),
            icon_rect(r, 24.0),
            col(color),
            col(ACTIVITY_BAR_BG),
        );
    }
    // 底部：账户、设置
    let settings = Rect::new(ab.x, ab.bottom() - 48.0, ab.w, 48.0);
    let account = Rect::new(ab.x, ab.bottom() - 96.0, ab.w, 48.0);
    for (rect, hit, icon) in [
        (account, Hit::ActivityBarAccount, IconKind::Account),
        (settings, Hit::ActivityBarSettings, IconKind::Settings),
    ] {
        let t = hover_t(painter, app, &hit);
        let color = mix_color(ACTIVITY_BAR_FG, ACTIVITY_BAR_ACTIVE, t);
        icons::draw(
            painter,
            icon,
            icon_rect(rect, 24.0),
            col(color),
            col(ACTIVITY_BAR_BG),
        );
    }
}

// ------------------------------------------------------------------ 侧边栏

fn draw_sidebar(painter: &Painter, app: &IdeApp, sidebar: Rect) {
    fill(painter, sidebar, SIDEBAR_BG);
    // 标题
    let header = Rect::new(sidebar.x, sidebar.y, sidebar.w, SIDEBAR_HEADER_HEIGHT);
    painter.text(
        pos(header.x + 20.0, header.y + header.h / 2.0),
        Align2::LEFT_CENTER,
        app.sidebar_view.title(),
        font_bold(11.0),
        col(SIDEBAR_HEADER_FG),
    );
    let more = Rect::new(header.right() - 28.0, header.y + 6.0, 22.0, 22.0);
    let (header_action, header_icon) = if app.sidebar_view == SidebarView::Extensions {
        (Hit::ExtensionRefresh, IconKind::Refresh)
    } else {
        (Hit::ExplorerAction, IconKind::More)
    };
    let more_t = hover_t(painter, app, &header_action);
    fill_r_t(painter, more, 4, SECTION_HOVER, more_t);
    icons::draw(
        painter,
        header_icon,
        icon_rect(more, 16.0),
        col(mix_color(SIDEBAR_HEADER_FG, BUTTON_FG, more_t)),
        col(SIDEBAR_BG),
    );

    match app.sidebar_view {
        SidebarView::Explorer => draw_explorer(painter, app, sidebar),
        SidebarView::Search => draw_search(painter, app, sidebar),
        SidebarView::SourceControl => draw_source_control(painter, app, sidebar),
        SidebarView::RunDebug => draw_run_debug(painter, app, sidebar),
        SidebarView::Extensions => draw_extensions(painter, app, sidebar),
    }

    // 右侧边界线
    fill(
        painter,
        Rect::new(sidebar.right() - 1.0, sidebar.y, 1.0, sidebar.h),
        SIDEBAR_BORDER,
    );
}

fn draw_section_header(painter: &Painter, rect: Rect, title: &str, expanded: bool, is_hover: bool) {
    let t = painter.ctx().animate_bool_with_time(
        egui::Id::new((
            "wv-section-hover",
            rect.x.to_bits(),
            rect.y.to_bits(),
            title,
        )),
        is_hover,
        0.10,
    );
    fill_t(painter, rect, SECTION_HOVER, t);
    icons::draw(
        painter,
        if expanded {
            IconKind::ChevronDown
        } else {
            IconKind::ChevronRight
        },
        Rect::new(rect.x + 4.0, rect.y + (rect.h - 16.0) / 2.0, 16.0, 16.0),
        col(SIDEBAR_HEADER_FG),
        col(SIDEBAR_BG),
    );
    painter.text(
        pos(rect.x + 24.0, rect.y + rect.h / 2.0),
        Align2::LEFT_CENTER,
        title,
        font_bold(11.0),
        col(SIDEBAR_HEADER_FG),
    );
}

/// 根据文件路径选择语义化的 Codicon 图标与着色（模拟 VS Code 默认 Seti 图标）。
fn file_icon_spec(path: Option<&std::path::Path>) -> (IconKind, u32) {
    let Some(path) = path else {
        return (IconKind::File, SIDEBAR_FG);
    };
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match name.as_str() {
        "cargo.toml" | "cargo.lock" => (IconKind::Package, rgb(0xDE, 0xA5, 0x84)),
        "package.json" | "package-lock.json" => (IconKind::FileJson, rgb(0xCB, 0xCB, 0x41)),
        "readme.md" | "readme" => (IconKind::FileMarkdown, rgb(0x51, 0x9A, 0xBA)),
        ".gitignore" | ".gitattributes" => (IconKind::Code, rgb(0xF1, 0x4E, 0x32)),
        "dockerfile" | "makefile" => (IconKind::Code, rgb(0x9E, 0x9E, 0x9E)),
        _ => match ext.as_str() {
            "rs" => (IconKind::FileCode, rgb(0xDE, 0xA5, 0x84)),
            "js" | "mjs" | "cjs" => (IconKind::FileCode, rgb(0xCB, 0xCB, 0x41)),
            "ts" | "tsx" | "jsx" => (IconKind::FileCode, rgb(0x51, 0x9A, 0xBA)),
            "json" | "jsonc" => (IconKind::FileJson, rgb(0xCB, 0xCB, 0x41)),
            "md" | "markdown" => (IconKind::FileMarkdown, rgb(0x51, 0x9A, 0xBA)),
            "html" | "htm" | "xhtml" | "xml" | "svg" => (IconKind::Code, rgb(0xE4, 0x4D, 0x26)),
            "css" | "scss" | "sass" | "less" => (IconKind::Code, rgb(0x51, 0x9A, 0xBA)),
            "py" => (IconKind::FileCode, rgb(0x51, 0x9A, 0xBA)),
            "c" | "h" | "cpp" | "cc" | "cxx" | "hpp" | "hh" => {
                (IconKind::Code, rgb(0x59, 0x9E, 0xFF))
            }
            "sh" | "bash" | "zsh" => (IconKind::Code, rgb(0x89, 0xE0, 0x51)),
            "lock" => (IconKind::Lock, rgb(0x9E, 0x9E, 0x9E)),
            "txt" | "log" => (IconKind::File, rgb(0x9E, 0x9E, 0x9E)),
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "ico" | "bmp" => {
                (IconKind::FileMedia, rgb(0xA0, 0x74, 0xC4))
            }
            "pdf" => (IconKind::FilePdf, rgb(0xE4, 0x4D, 0x26)),
            "zip" | "gz" | "tar" | "7z" | "rar" => (IconKind::FileZip, rgb(0xE8, 0xBF, 0x5A)),
            "exe" | "dll" | "so" | "dylib" | "bin" => {
                (IconKind::FileBinary, rgb(0x9E, 0x9E, 0x9E))
            }
            "ttf" | "otf" | "woff" | "woff2" => (IconKind::File, rgb(0xE8, 0xBF, 0x5A)),
            "toml" | "yaml" | "yml" | "ini" | "cfg" | "conf" => {
                (IconKind::Code, rgb(0x9C, 0xDC, 0xFE))
            }
            "env" => (IconKind::Key, rgb(0xCB, 0xCB, 0x41)),
            "sql" | "db" | "sqlite" => (IconKind::Database, rgb(0x9C, 0xDC, 0xFE)),
            _ => (IconKind::File, SIDEBAR_FG),
        },
    }
}

fn draw_file_icon(painter: &Painter, path: Option<&std::path::Path>, rect: Rect, fallback: u32) {
    let (icon, color) = if path.is_some() {
        file_icon_spec(path)
    } else {
        (IconKind::File, fallback)
    };
    icons::draw(painter, icon, rect, col(color), col(SIDEBAR_BG));
}

fn draw_explorer(painter: &Painter, app: &IdeApp, sidebar: Rect) {
    let Some(el) = app.explorer_layout() else {
        return;
    };
    // 文件夹分区
    let folder_title = match &app.workspace {
        Some(ws) => ws.name.clone(),
        None => "无打开的文件夹".to_string(),
    };
    draw_section_header(
        painter,
        el.folder_header,
        &folder_title,
        app.explorer.folder_expanded,
        hovered(app, &Hit::SidebarSection(wencode_ide_core::app::SidebarSection::Folder)),
    );

    if app.workspace.is_none() {
        // 空状态
        if let Some(btn) = el.open_folder_button {
            let cx = sidebar.x + sidebar.w / 2.0;
            let big = Rect::from_center(cx, btn.y - 84.0, 44.0, 44.0);
            icons::draw(
                painter,
                IconKind::Folder,
                big,
                col(with_alpha(FOLDER_ICON_COLOR, 0x66)),
                col(SIDEBAR_BG),
            );
            painter.text(
                pos(cx, btn.y - 40.0),
                Align2::CENTER_CENTER,
                "尚未打开文件夹。",
                font_ui(13.0),
                col(SIDEBAR_FG),
            );
            painter.text(
                pos(cx, btn.y - 20.0),
                Align2::CENTER_CENTER,
                "打开文件夹以浏览和编辑文件。",
                font_ui(12.0),
                col(TEXT_MUTED),
            );
            let t = hover_t(painter, app, &Hit::ExplorerOpenFolderButton);
            fill_r(painter, btn, 2, mix_color(BUTTON_BG, BUTTON_HOVER, t));
            painter.text(
                pos(cx, btn.y + btn.h / 2.0),
                Align2::CENTER_CENTER,
                "打开文件夹",
                font_ui(13.0),
                col(BUTTON_FG),
            );
        }
        return;
    }

    if !app.explorer.folder_expanded || el.rows_visible_h <= 0.0 {
        return;
    }
    let rows_area = Rect::new(sidebar.x, el.rows_origin_y, sidebar.w, el.rows_visible_h);
    let rows_clip = painter.with_clip_rect(er(rows_area));
    let mut y = el.rows_origin_y - app.explorer.scroll_y;
    for (i, row) in app.explorer.rows.iter().enumerate() {
        let r = Rect::new(sidebar.x, y, sidebar.w, ROW_HEIGHT);
        y += ROW_HEIGHT;
        if r.bottom() < rows_area.y || r.y > rows_area.bottom() {
            continue;
        }
        let row_hover = hover_t(painter, app, &Hit::ExplorerRow(i));
        let selected = app.explorer.selected.as_deref() == Some(row.path.as_path());
        let selected_t = active_t(painter, ("explorer-sel", &row.path), selected, 0.12);
        let row_rect = r;
        fill_t(&rows_clip, row_rect, LIST_FOCUSED, selected_t);
        fill_t(
            &rows_clip,
            row_rect,
            LIST_HOVER,
            row_hover * (1.0 - selected_t),
        );
        // 层级缩进参考线
        for d in 0..row.depth {
            let gx = sidebar.x + 16.0 + d as f32 * TREE_INDENT + 1.0;
            painter.line_segment(
                [pos(gx, r.y), pos(gx, r.bottom())],
                Stroke::new(1.0_f32, col(INDENT_GUIDE)),
            );
        }
        let indent = 8.0 + row.depth as f32 * TREE_INDENT;
        let name_x;
        if row.is_dir {
            icons::draw(
                &rows_clip,
                if row.expanded {
                    IconKind::ChevronDown
                } else {
                    IconKind::ChevronRight
                },
                Rect::new(r.x + indent, r.y + 3.0, 16.0, 16.0),
                col(SIDEBAR_FG),
                col(SIDEBAR_BG),
            );
            icons::draw(
                &rows_clip,
                if row.expanded {
                    IconKind::FolderOpen
                } else {
                    IconKind::Folder
                },
                Rect::new(r.x + indent + 17.0, r.y + 3.0, 16.0, 16.0),
                col(if row.expanded {
                    FOLDER_OPEN_ICON_COLOR
                } else {
                    FOLDER_ICON_COLOR
                }),
                col(SIDEBAR_BG),
            );
            name_x = r.x + indent + 38.0;
        } else {
            draw_file_icon(
                &rows_clip,
                Some(&row.path),
                Rect::new(r.x + indent + 17.0, r.y + 3.0, 16.0, 16.0),
                SIDEBAR_FG,
            );
            name_x = r.x + indent + 38.0;
        }
        let label_clip = rows_clip.with_clip_rect(er(Rect::new(
            name_x,
            r.y,
            (r.right() - 8.0 - name_x).max(0.0),
            r.h,
        )));
        label_clip.text(
            pos(name_x, r.y + r.h / 2.0),
            Align2::LEFT_CENTER,
            &row.name,
            font_ui(13.0),
            col(SIDEBAR_FG),
        );
    }
    // 侧边栏滚动条
    let content_h = app.explorer.rows.len() as f32 * ROW_HEIGHT;
    if content_h > el.rows_visible_h {
        draw_scrollbar_track(
            painter,
            rows_area,
            content_h,
            el.rows_visible_h,
            app.explorer.scroll_y,
            false,
        );
    }
}

fn draw_scrollbar_track(
    painter: &Painter,
    track: Rect,
    content_h: f32,
    visible_h: f32,
    scroll_y: f32,
    active: bool,
) {
    let max_scroll = (content_h - visible_h).max(0.0);
    if max_scroll <= 0.0 || visible_h <= 0.0 {
        return;
    }
    let thumb_h = (visible_h / content_h * visible_h).clamp(20.0, visible_h);
    let travel = (visible_h - thumb_h).max(1.0);
    let ty = track.y + (scroll_y / max_scroll).clamp(0.0, 1.0) * travel;
    let t = painter.ctx().animate_bool_with_time(
        egui::Id::new((
            "wv-scrollbar",
            track.x.to_bits(),
            track.y.to_bits(),
            track.w.to_bits(),
            track.h.to_bits(),
        )),
        active,
        0.12,
    );
    let color = mix_color(SCROLLBAR, SCROLLBAR_HOVER, t);
    fill_r(
        painter,
        Rect::new(track.right() - 9.0, ty, 6.0, thumb_h),
        0,
        color,
    );
}

fn draw_search_field(
    painter: &Painter,
    app: &IdeApp,
    rect: Rect,
    hit: &Hit,
    text: &str,
    placeholder: &str,
    focused: bool,
) {
    fill_r(painter, rect, 2, INPUT_BG);
    let focus_t = active_t(
        painter,
        &format!("search-focus-{hit:?}"),
        focused,
        0.12,
    );
    stroke_r(
        painter,
        rect,
        2,
        mix_color(INPUT_BORDER, INPUT_FOCUS_BORDER, focus_t),
        1.0,
    );
    let cy = rect.y + rect.h / 2.0;
    let text_x = rect.x + 8.0;
    let clip = painter.with_clip_rect(er(Rect::new(
        rect.x + 4.0,
        rect.y + 2.0,
        rect.w - 8.0,
        rect.h - 4.0,
    )));
    if text.is_empty() {
        clip.text(
            pos(text_x, cy),
            Align2::LEFT_CENTER,
            placeholder,
            font_ui(11.5),
            col(INPUT_PLACEHOLDER),
        );
    } else {
        let galley = clip.layout_no_wrap(text.to_string(), font_ui(11.5), col(INPUT_FG));
        let w = galley.size().x;
        let gh = galley.size().y;
        clip.galley(pos(text_x, cy - gh / 2.0), galley, col(INPUT_FG));
        let caret = caret_alpha(painter, hit, focused && app.blink_on);
        if caret > 0.001 {
            fill_t(
                &clip,
                Rect::new(text_x + w + 1.0, cy - 7.0, 1.5, 14.0),
                INPUT_FG,
                caret,
            );
        }
    }
}

fn draw_search_toggle(
    painter: &Painter,
    app: &IdeApp,
    rect: Rect,
    hit: &Hit,
    label: &str,
    active: bool,
    id: &str,
) {
    let t = hover_t(painter, app, hit);
    let on = active_t(painter, id, active, 0.12);
    fill_r_t(painter, rect, 2, LIST_FOCUSED, on);
    fill_r_t(painter, rect, 2, LIST_HOVER, t * (1.0 - on));
    stroke_r_t(painter, rect, 2, INPUT_FOCUS_BORDER, 1.0, on);
    painter.text(
        pos(rect.x + rect.w / 2.0, rect.y + rect.h / 2.0),
        Align2::CENTER_CENTER,
        label,
        font_bold(11.0),
        col(mix_color(SIDEBAR_FG, BUTTON_FG, on)),
    );
}

fn draw_search(painter: &Painter, app: &IdeApp, sidebar: Rect) {
    let input = search_input_rect(sidebar);
    let has_query = !app.search.query.is_empty();
    let query_focused = app.search.focused && app.search.focus_field == SearchField::Query;
    draw_search_field(
        painter,
        app,
        input,
        &Hit::SearchInput,
        &app.search.query,
        "搜索",
        query_focused,
    );
    if has_query {
        let clear = search_clear_rect(sidebar);
        let clear_hover = hover_t(painter, app, &Hit::SearchClear);
        fill_r_t(painter, clear, 4, SECTION_HOVER, clear_hover);
        icons::draw(
            painter,
            IconKind::Close,
            icon_rect(clear, 13.0),
            col(mix_color(TEXT_MUTED, rgb(0xE0, 0xE0, 0xE0), clear_hover)),
            col(INPUT_BG),
        );
    }

    draw_search_toggle(
        painter,
        app,
        search_case_toggle_rect(sidebar),
        &Hit::SearchCaseToggle,
        "Aa",
        app.search.case_sensitive,
        "search-case",
    );
    draw_search_toggle(
        painter,
        app,
        search_whole_word_toggle_rect(sidebar),
        &Hit::SearchWholeWordToggle,
        "ab",
        app.search.whole_word,
        "search-word",
    );
    draw_search_toggle(
        painter,
        app,
        search_regex_toggle_rect(sidebar),
        &Hit::SearchRegexToggle,
        ".*",
        app.search.regex,
        "search-regex",
    );

    let include = search_include_input_rect(sidebar);
    let exclude = search_exclude_input_rect(sidebar);
    draw_search_field(
        painter,
        app,
        include,
        &Hit::SearchIncludeInput,
        &app.search.include,
        "包含：src/**, *.rs",
        app.search.focused && app.search.focus_field == SearchField::Include,
    );
    draw_search_field(
        painter,
        app,
        exclude,
        &Hit::SearchExcludeInput,
        &app.search.exclude,
        "排除：target/**",
        app.search.focused && app.search.focus_field == SearchField::Exclude,
    );

    let summary = if let Some(err) = &app.search.error {
        format!("搜索错误：{err}")
    } else if !has_query {
        "输入以在工作区中搜索；Tab 切换过滤条件".to_string()
    } else if app.search.pending {
        "正在搜索…".to_string()
    } else if app.search.searched {
        format!(
            "{} 个结果位于 {} 个文件中{}",
            app.search.total_matches,
            app.search.groups.len(),
            if app.search.truncated { "（已截断）" } else { "" }
        )
    } else {
        String::new()
    };
    if !summary.is_empty() {
        let sy = include.bottom() + 10.0;
        let clip = painter.with_clip_rect(er(Rect::new(
            sidebar.x + 8.0,
            sy,
            (sidebar.w - 16.0).max(0.0),
            18.0,
        )));
        clip.text(
            pos(sidebar.x + 10.0, sy + 9.0),
            Align2::LEFT_CENTER,
            summary,
            font_ui(11.0),
            col(if app.search.error.is_some() {
                rgb(0xF4, 0x87, 0x71)
            } else {
                TEXT_MUTED
            }),
        );
    }

    let rows_top = input.bottom() + SEARCH_RESULTS_OFFSET;
    if has_query && !app.search.pending && app.search.searched && app.search.groups.is_empty() {
        painter.text(
            pos(sidebar.x + 16.0, rows_top + 12.0),
            Align2::LEFT_CENTER,
            if app.search.error.is_some() {
                "请检查搜索表达式"
            } else {
                "未找到结果"
            },
            font_ui(13.0),
            col(TEXT_MUTED),
        );
        return;
    }
    if !has_query || !app.search.searched || app.search.pending {
        return;
    }

    let rows_clip = painter.with_clip_rect(er(Rect::new(
        sidebar.x,
        rows_top,
        sidebar.w,
        (sidebar.bottom() - rows_top).max(0.0),
    )));
    for row in app.search_row_rects() {
        if row.rect.bottom() < rows_top || row.rect.y > sidebar.bottom() {
            continue;
        }
        let Some(group) = app.search.groups.get(row.group) else {
            continue;
        };
        match row.matcher {
            None => {
                let t = hover_t(painter, app, &Hit::SearchFileRow(row.group));
                fill_t(&rows_clip, row.rect, LIST_HOVER, t);
                icons::draw(
                    &rows_clip,
                    if group.collapsed {
                        IconKind::ChevronRight
                    } else {
                        IconKind::ChevronDown
                    },
                    Rect::new(row.rect.x + 6.0, row.rect.y + 3.0, 16.0, 16.0),
                    col(SIDEBAR_FG),
                    col(SIDEBAR_BG),
                );
                draw_file_icon(
                    &rows_clip,
                    Some(&group.path),
                    Rect::new(row.rect.x + 24.0, row.rect.y + 3.0, 16.0, 16.0),
                    SIDEBAR_FG,
                );
                let count_text = group.matches.len().to_string();
                let badge_w = estimate_text_width(&count_text, 10.0) + 12.0;
                let badge = Rect::new(
                    row.rect.right() - 12.0 - badge_w,
                    row.rect.y + 4.0,
                    badge_w,
                    15.0,
                );
                let name_clip = rows_clip.with_clip_rect(er(Rect::new(
                    row.rect.x + 44.0,
                    row.rect.y,
                    (badge.x - 6.0 - (row.rect.x + 44.0)).max(0.0),
                    row.rect.h,
                )));
                name_clip.text(
                    pos(row.rect.x + 44.0, row.rect.y + row.rect.h / 2.0),
                    Align2::LEFT_CENTER,
                    &group.name,
                    font_ui(13.0),
                    col(SIDEBAR_FG),
                );
                fill_r(&rows_clip, badge, 7, COUNT_BADGE_BG);
                rows_clip.text(
                    pos(badge.x + badge.w / 2.0, badge.y + badge.h / 2.0),
                    Align2::CENTER_CENTER,
                    count_text,
                    font_ui(10.0),
                    col(COUNT_BADGE_FG),
                );
            }
            Some(mi) => {
                let Some(m) = group.matches.get(mi) else {
                    continue;
                };
                let t = hover_t(
                    &rows_clip,
                    app,
                    &Hit::SearchMatchRow {
                        file: row.group,
                        matcher: mi,
                    },
                );
                fill_t(&rows_clip, row.rect, LIST_HOVER, t);
                rows_clip.text(
                    pos(row.rect.x + 28.0, row.rect.y + row.rect.h / 2.0),
                    Align2::LEFT_CENTER,
                    format!("{}", m.line + 1),
                    font_ui(11.0),
                    col(TEXT_MUTED),
                );
                let x0 = row.rect.x + 54.0;
                let mut job = LayoutJob::default();
                job.wrap.max_width = f32::INFINITY;
                let chars: Vec<char> = m.preview.chars().collect();
                let start = m.preview_col.min(chars.len());
                let end = (start + m.len).min(chars.len());
                let base = TextFormat {
                    font_id: font_ui(12.0),
                    color: col(SIDEBAR_FG),
                    ..Default::default()
                };
                let hl = TextFormat {
                    font_id: font_ui(12.0),
                    color: col(SEARCH_MATCH_FG),
                    background: col(SEARCH_MATCH_BG),
                    ..Default::default()
                };
                let before: String = chars[..start].iter().collect();
                let matched: String = chars[start..end].iter().collect();
                let after: String = chars[end..].iter().collect();
                if !before.is_empty() {
                    job.append(&before, 0.0, base.clone());
                }
                if !matched.is_empty() {
                    job.append(&matched, 0.0, hl);
                }
                if !after.is_empty() {
                    job.append(&after, 0.0, base);
                }
                let galley = rows_clip.layout_job(job);
                let gh = galley.size().y;
                let preview_clip = rows_clip.with_clip_rect(er(Rect::new(
                    x0,
                    row.rect.y,
                    (row.rect.right() - 8.0 - x0).max(0.0),
                    row.rect.h,
                )));
                preview_clip.galley(
                    pos(x0, row.rect.y + (row.rect.h - gh) / 2.0),
                    galley,
                    col(SIDEBAR_FG),
                );
            }
        }
    }
    let content_h: f32 = app
        .search
        .groups
        .iter()
        .map(|g| ROW_HEIGHT * (1.0 + if g.collapsed { 0.0 } else { g.matches.len() as f32 }))
        .sum();
    let visible_h = (sidebar.bottom() - rows_top).max(0.0);
    if content_h > visible_h {
        draw_scrollbar_track(
            painter,
            Rect::new(sidebar.x, rows_top, sidebar.w, visible_h),
            content_h,
            visible_h,
            app.search.scroll_y,
            false,
        );
    }
}
fn draw_source_control(painter: &Painter, app: &IdeApp, sidebar: Rect) {
    let x = sidebar.x + 20.0;
    let mut y = sidebar.y + SIDEBAR_HEADER_HEIGHT + 22.0;
    let clip = painter.with_clip_rect(er(sidebar));
    match &app.workspace {
        Some(ws) => match &ws.git_branch {
            Some(branch) => {
                clip.text(
                    pos(x, y),
                    Align2::LEFT_CENTER,
                    format!("存储库：{}", ws.name),
                    font_bold(11.0),
                    col(SIDEBAR_FG),
                );
                y += 26.0;
                icons::draw(
                    &clip,
                    IconKind::Branch,
                    Rect::new(x, y - 7.0, 14.0, 14.0),
                    col(SIDEBAR_FG),
                    col(SIDEBAR_BG),
                );
                clip.text(
                    pos(x + 20.0, y),
                    Align2::LEFT_CENTER,
                    format!("当前分支：{branch}"),
                    font_ui(12.0),
                    col(SIDEBAR_FG),
                );
                y += 28.0;
                clip.text(
                    pos(x, y),
                    Align2::LEFT_CENTER,
                    "没有暂存的更改",
                    font_ui(12.0),
                    col(TEXT_MUTED),
                );
                y += 20.0;
                clip.text(
                    pos(x, y),
                    Align2::LEFT_CENTER,
                    "工作区是干净的。",
                    font_ui(12.0),
                    col(TEXT_MUTED),
                );
            }
            None => {
                clip.text(
                    pos(x, y),
                    Align2::LEFT_CENTER,
                    "未打开源代码管理存储库",
                    font_ui(13.0),
                    col(SIDEBAR_FG),
                );
                y += 22.0;
                clip.text(
                    pos(x, y),
                    Align2::LEFT_CENTER,
                    "当前工作区未检测到 Git 存储库。",
                    font_ui(12.0),
                    col(TEXT_MUTED),
                );
            }
        },
        None => {
            clip.text(
                pos(x, y),
                Align2::LEFT_CENTER,
                "未打开文件夹",
                font_ui(13.0),
                col(SIDEBAR_FG),
            );
            y += 22.0;
            clip.text(
                pos(x, y),
                Align2::LEFT_CENTER,
                "打开文件夹后将显示 Git 存储库信息。",
                font_ui(12.0),
                col(TEXT_MUTED),
            );
        }
    }
}

fn draw_run_debug(painter: &Painter, _app: &IdeApp, sidebar: Rect) {
    let x = sidebar.x + 20.0;
    let mut y = sidebar.y + SIDEBAR_HEADER_HEIGHT + 22.0;
    let clip = painter.with_clip_rect(er(sidebar));
    icons::draw(
        &clip,
        IconKind::RunDebug,
        Rect::new(x, y - 10.0, 20.0, 20.0),
        col(SIDEBAR_HEADER_FG),
        col(SIDEBAR_BG),
    );
    clip.text(
        pos(x + 28.0, y),
        Align2::LEFT_CENTER,
        "运行和调试",
        font_bold(12.0),
        col(SIDEBAR_FG),
    );
    y += 32.0;
    clip.text(
        pos(x, y),
        Align2::LEFT_CENTER,
        "要自定义运行和调试，请打开一个文件夹",
        font_ui(12.0),
        col(TEXT_MUTED),
    );
    y += 18.0;
    clip.text(
        pos(x, y),
        Align2::LEFT_CENTER,
        "并创建启动配置。",
        font_ui(12.0),
        col(TEXT_MUTED),
    );
    y += 26.0;
    clip.text(
        pos(x, y),
        Align2::LEFT_CENTER,
        "当前版本聚焦主界面外壳，调试器适配器",
        font_ui(12.0),
        col(TEXT_MUTED),
    );
    y += 18.0;
    clip.text(
        pos(x, y),
        Align2::LEFT_CENTER,
        "将在后续版本接入。",
        font_ui(12.0),
        col(TEXT_MUTED),
    );
}

fn draw_extensions(painter: &Painter, app: &IdeApp, sidebar: Rect) {
    let state = &app.extensions;
    let clip = painter.with_clip_rect(er(sidebar));

    // 商店搜索框
    let search_rect = extension_market_search_rect(sidebar);
    draw_search_field(
        &clip,
        app,
        search_rect,
        &Hit::ExtensionMarketSearch,
        &state.marketplace.query,
        "在扩展商店中搜索（Open VSX）",
        state.marketplace.focused,
    );
    let submit = extension_market_search_button_rect(sidebar);
    let submit_hit = Hit::ExtensionMarketSearchSubmit;
    let t = hover_t(&clip, app, &submit_hit);
    fill_r(&clip, submit, 4, mix_color(BUTTON_SECONDARY_BG, BUTTON_SECONDARY_HOVER, t));
    stroke_r(&clip, submit, 4, mix_color(SIDEBAR_BORDER, ACCENT, t), 1.0);
    icons::draw(&clip, IconKind::Search, icon_rect(submit, 14.0), col(mix_color(SIDEBAR_FG, BUTTON_FG, t)), col(mix_color(BUTTON_SECONDARY_BG, BUTTON_SECONDARY_HOVER, t)));

    let mcount = state.marketplace.extensions.len();
    // 商店状态/结果
    let info_y = search_rect.bottom() + 8.0;
    if state.marketplace.searching {
        clip.text(pos(sidebar.x + 16.0, info_y), Align2::LEFT_TOP, "正在搜索扩展商店…", font_ui(12.0), col(TEXT_MUTED));
    } else if let Some(err) = state.marketplace.error.as_deref() {
        let msg = if err.chars().count() > 90 { format!("{}…", err.chars().take(90).collect::<String>()) } else { err.to_string() };
        clip.text(pos(sidebar.x + 16.0, info_y), Align2::LEFT_TOP, msg, font_ui(11.0), col(TOAST_ERROR));
    } else if state.marketplace.searched && mcount == 0 {
        clip.text(pos(sidebar.x + 16.0, info_y), Align2::LEFT_TOP, "没有找到匹配的扩展。", font_ui(12.0), col(TEXT_MUTED));
    }

    for card in extension_marketplace_cards(sidebar, mcount, app.extensions_scroll_y) {
        let Some(item) = state.marketplace.extensions.get(card.index) else { continue; };
        if card.rect.bottom() < sidebar.y + SIDEBAR_HEADER_HEIGHT || card.rect.y > sidebar.bottom() { continue; }
        let bg = mix_color(SIDEBAR_BG, ICON_TILE_BG, 0.34);
        fill_r(&clip, card.rect, 6, bg);
        stroke_r(&clip, card.rect, 6, SIDEBAR_BORDER, 1.0);
        let title = item.display_name();
        let title_clip = clip.with_clip_rect(er(Rect::new(card.rect.x + 10.0, card.rect.y + 8.0, (card.rect.w - 100.0).max(0.0), 18.0)));
        title_clip.text(pos(card.rect.x + 10.0, card.rect.y + 9.0), Align2::LEFT_TOP, title, font_bold(12.0), col(SIDEBAR_FG));
        let meta = format!("{}  v{}", item.publisher, item.version);
        let meta_clip = clip.with_clip_rect(er(Rect::new(card.rect.x + 10.0, card.rect.y + 28.0, (card.rect.w - 100.0).max(0.0), 16.0)));
        meta_clip.text(pos(card.rect.x + 10.0, card.rect.y + 28.0), Align2::LEFT_TOP, meta, font_ui(11.0), col(TEXT_MUTED));
        let desc = item.description.trim();
        if !desc.is_empty() {
            let desc_clip = clip.with_clip_rect(er(Rect::new(card.rect.x + 10.0, card.rect.y + 46.0, (card.rect.w - 20.0).max(0.0), 18.0)));
            desc_clip.text(pos(card.rect.x + 10.0, card.rect.y + 46.0), Align2::LEFT_TOP, desc, font_ui(11.0), col(SIDEBAR_FG));
        }
        let installed = state.extensions.iter().any(|e| e.id.eq_ignore_ascii_case(&item.id));
        let installing = state.marketplace.installing.contains(&item.id);
        let (label, enabled) = if installing { ("安装中…", false) } else if installed { ("已安装", false) } else { ("安装", true) };
        let hit = Hit::ExtensionMarketInstall { extension_id: item.id.clone() };
        let t = if enabled { hover_t(&clip, app, &hit) } else { 0.0 };
        let bg = if !enabled { mix_color(BUTTON_SECONDARY_BG, SIDEBAR_BG, 0.35) } else { mix_color(BUTTON_SECONDARY_BG, BUTTON_SECONDARY_HOVER, t) };
        fill_r(&clip, card.install, 4, bg);
        stroke_r(&clip, card.install, 4, mix_color(SIDEBAR_BORDER, ACCENT, t), 1.0);
        clip.with_clip_rect(er(card.install)).text(pos(card.install.x + card.install.w / 2.0, card.install.y + card.install.h / 2.0), Align2::CENTER_CENTER, label, font_bold(11.0), col(if enabled { BUTTON_FG } else { TEXT_MUTED }));
    }

    // 已安装扩展分区
    let installed_top = extension_installed_section_top(sidebar, mcount, app.extensions_scroll_y);
    let label_y = installed_top - 18.0;
    if label_y > sidebar.y + SIDEBAR_HEADER_HEIGHT {
        clip.text(pos(sidebar.x + 12.0, label_y.max(sidebar.y + SIDEBAR_HEADER_HEIGHT + 44.0)), Align2::LEFT_TOP, "已安装扩展", font_bold(11.0), col(TEXT_MUTED));
    }

    // 宿主状态提示（在已安装列表区域内）
    if let Some(error) = state.error.as_deref() {
        let title = if state.status == ExtensionHostStatus::Failed { "扩展宿主不可用" } else { "扩展列表加载失败" };
        draw_extensions_notice_at(&clip, sidebar, installed_top.max(sidebar.y + SIDEBAR_HEADER_HEIGHT + 60.0), title, &format!("{error}\n\n点击右上角刷新重试。"), TOAST_ERROR, SIDEBAR_FG);
        return;
    }
    match state.status {
        ExtensionHostStatus::Stopped => {
            draw_extensions_notice_at(&clip, sidebar, installed_top.max(sidebar.y + SIDEBAR_HEADER_HEIGHT + 60.0), "扩展宿主尚未启动", "点击右上角刷新按钮启动扩展宿主。", EDITOR_FG, TEXT_MUTED);
        }
        ExtensionHostStatus::Starting => {
            draw_extensions_notice_at(&clip, sidebar, installed_top.max(sidebar.y + SIDEBAR_HEADER_HEIGHT + 60.0), "正在启动扩展宿主…", "正在加载工作区、内置和用户扩展。", EDITOR_FG, TEXT_MUTED);
        }
        ExtensionHostStatus::Failed => {
            draw_extensions_notice_at(&clip, sidebar, installed_top.max(sidebar.y + SIDEBAR_HEADER_HEIGHT + 60.0), "扩展宿主不可用", "扩展宿主意外停止。点击右上角刷新重试。", TOAST_ERROR, SIDEBAR_FG);
        }
        ExtensionHostStatus::Running if !state.loaded => {
            draw_extensions_notice_at(&clip, sidebar, installed_top.max(sidebar.y + SIDEBAR_HEADER_HEIGHT + 60.0), "正在读取扩展…", "等待扩展宿主返回扩展清单。", EDITOR_FG, TEXT_MUTED);
        }
        ExtensionHostStatus::Running if state.extensions.is_empty() => {
            draw_extensions_notice_at(&clip, sidebar, installed_top.max(sidebar.y + SIDEBAR_HEADER_HEIGHT + 60.0), "未发现已安装扩展", "可在上方商店搜索并安装 VS Code 扩展（Open VSX）。", EDITOR_FG, TEXT_MUTED);
        }
        ExtensionHostStatus::Running => {
            for card in extension_sidebar_cards_at(sidebar, &state.extensions, installed_top) {
                let Some(info) = state.extensions.get(card.extension) else { continue; };
                if card.rect.bottom() < sidebar.y + SIDEBAR_HEADER_HEIGHT || card.rect.y > sidebar.bottom() { continue; }
                draw_extension_card(&clip, app, info, &card);
            }
        }
    }
}

fn draw_extensions_notice_at(
    painter: &Painter,
    sidebar: Rect,
    top_y: f32,
    title: &str,
    detail: &str,
    accent: u32,
    detail_color: u32,
) {
    let x = sidebar.x + 16.0;
    let width = (sidebar.w - 32.0).max(0.0);
    let y = top_y;
    let tile = Rect::new(x, y, 30.0, 30.0);
    fill_r(painter, tile, 5, ICON_TILE_BG);
    icons::draw(painter, IconKind::Extensions, icon_rect(tile, 17.0), col(accent), col(ICON_TILE_BG));
    let title_y = y + 48.0;
    painter.text(pos(x, title_y), Align2::LEFT_TOP, title, font_bold(13.0), col(SIDEBAR_FG));
    let detail_y = title_y + 26.0;
    if detail_y + 12.0 < sidebar.bottom() {
        let mut job = LayoutJob::default();
        job.wrap.max_width = width;
        job.append(detail, 0.0, TextFormat { font_id: font_ui(12.0), color: col(detail_color), ..Default::default() });
        let galley = painter.layout_job(job);
        painter.galley(pos(x, detail_y), galley, col(detail_color));
    }
}

fn extension_status_color(status: ExtensionStatus) -> u32 {
    match status {
        ExtensionStatus::Inactive => TEXT_MUTED,
        ExtensionStatus::Activating => ACCENT,
        ExtensionStatus::Active => rgb(0x89, 0xD1, 0x85),
        ExtensionStatus::Failed => TOAST_ERROR,
    }
}

fn draw_extension_card(
    painter: &Painter,
    app: &IdeApp,
    info: &ExtensionInfo,
    card: &ExtensionCardLayout,
) {
    let card_bg = mix_color(SIDEBAR_BG, ICON_TILE_BG, 0.38);
    let card_edge = match info.status {
        ExtensionStatus::Failed => mix_color(SIDEBAR_BORDER, TOAST_ERROR, 0.45),
        ExtensionStatus::Active => {
            mix_color(SIDEBAR_BORDER, rgb(0x89, 0xD1, 0x85), 0.30)
        }
        _ => SIDEBAR_BORDER,
    };
    fill_r(painter, card.rect, 6, card_bg);
    stroke_r(painter, card.rect, 6, card_edge, 1.0);

    let header_top = card.rect.y + EXTENSION_CARD_PADDING;
    let tile = Rect::new(
        card.rect.x + EXTENSION_CARD_PADDING,
        header_top + 6.0,
        32.0,
        32.0,
    );
    fill_r(painter, tile, 5, ICON_TILE_BG);
    let accent = if info.status == ExtensionStatus::Failed {
        TOAST_ERROR
    } else {
        rgb(0x6C, 0xB6, 0xF5)
    };
    icons::draw(
        painter,
        IconKind::Extensions,
        icon_rect(tile, 18.0),
        col(accent),
        col(ICON_TILE_BG),
    );

    let text_x = card.rect.x + EXTENSION_CARD_PADDING + 32.0 + 10.0;
    let right_limit = card
        .uninstall
        .or(card.activate)
        .map(|button| button.x - 6.0)
        .unwrap_or(card.rect.right() - EXTENSION_CARD_PADDING);
    let header_text = Rect::new(
        text_x,
        header_top,
        (right_limit - text_x).max(0.0),
        EXTENSION_HEADER_HEIGHT,
    );
    let header_clip = painter.with_clip_rect(er(header_text));
    header_clip.text(
        pos(text_x, header_top + 11.0),
        Align2::LEFT_CENTER,
        info.display_name(),
        font_bold(13.0),
        col(SIDEBAR_FG),
    );
    let version = info.version.trim().trim_start_matches('v');
    let meta = if version.is_empty() {
        info.status.label().to_string()
    } else {
        format!("v{version} · {}", info.status.label())
    };
    header_clip.text(
        pos(text_x, header_top + 29.0),
        Align2::LEFT_CENTER,
        meta,
        font_ui(11.0),
        col(extension_status_color(info.status)),
    );

    if let Some(button) = card.activate {
        let hit = Hit::ExtensionActivate {
            extension_id: info.id.clone(),
        };
        let t = hover_t(painter, app, &hit);
        let button_bg = mix_color(BUTTON_SECONDARY_BG, BUTTON_SECONDARY_HOVER, t);
        fill_r(painter, button, 4, button_bg);
        stroke_r(
            painter,
            button,
            4,
            mix_color(SIDEBAR_BORDER, BUTTON_BG, t),
            1.0,
        );
        let label = if info.status == ExtensionStatus::Failed {
            "重试"
        } else {
            "激活"
        };
        painter.with_clip_rect(er(button)).text(
            pos(button.x + button.w / 2.0, button.y + button.h / 2.0),
            Align2::CENTER_CENTER,
            label,
            font_bold(11.0),
            col(BUTTON_FG),
        );
    }
    if let Some(button) = card.uninstall {
        let hit = Hit::ExtensionUninstall {
            extension_id: info.id.clone(),
        };
        let t = hover_t(painter, app, &hit);
        let button_bg = mix_color(BUTTON_SECONDARY_BG, BUTTON_SECONDARY_HOVER, t);
        fill_r(painter, button, 4, button_bg);
        stroke_r(painter, button, 4, mix_color(SIDEBAR_BORDER, TOAST_ERROR, t * 0.6), 1.0);
        painter.with_clip_rect(er(button)).text(
            pos(button.x + button.w / 2.0, button.y + button.h / 2.0),
            Align2::CENTER_CENTER,
            "卸载",
            font_bold(11.0),
            col(mix_color(BUTTON_FG, TOAST_ERROR, t * 0.35)),
        );
    }

    let text_x = card.rect.x + EXTENSION_CARD_PADDING;
    let text_w = (card.rect.w - EXTENSION_CARD_PADDING * 2.0).max(0.0);
    let mut cursor = header_top + EXTENSION_HEADER_HEIGHT;
    let description = info.description.trim();
    if !description.is_empty() {
        let line = painter.with_clip_rect(er(Rect::new(
            text_x,
            cursor,
            text_w,
            EXTENSION_TEXT_LINE_HEIGHT,
        )));
        line.text(
            pos(text_x, cursor + EXTENSION_TEXT_LINE_HEIGHT / 2.0),
            Align2::LEFT_CENTER,
            description,
            font_ui(12.0),
            col(SIDEBAR_FG),
        );
        cursor += EXTENSION_TEXT_LINE_HEIGHT;
    }
    let error = info
        .error
        .as_deref()
        .map(str::trim)
        .filter(|message| !message.is_empty());
    if let Some(error) = error {
        let line = painter.with_clip_rect(er(Rect::new(
            text_x,
            cursor,
            text_w,
            EXTENSION_TEXT_LINE_HEIGHT,
        )));
        line.text(
            pos(text_x, cursor + EXTENSION_TEXT_LINE_HEIGHT / 2.0),
            Align2::LEFT_CENTER,
            error,
            font_ui(12.0),
            col(TOAST_ERROR),
        );
        cursor += EXTENSION_TEXT_LINE_HEIGHT;
    }
    if !description.is_empty() || error.is_some() {
        cursor += 4.0;
    }

    if !info.commands.is_empty() {
        painter.text(
            pos(text_x, cursor + EXTENSION_COMMANDS_LABEL_HEIGHT / 2.0),
            Align2::LEFT_CENTER,
            "命令",
            font_bold(11.0),
            col(TEXT_MUTED),
        );
        cursor += EXTENSION_COMMANDS_LABEL_HEIGHT;
        for (index, command) in info.commands.iter().enumerate() {
            let Some(row) = card.commands.get(index) else {
                break;
            };
            let hit = Hit::ExtensionCommand {
                extension_id: info.id.clone(),
                command: command.command.clone(),
            };
            let t = hover_t(painter, app, &hit);
            let row_bg = mix_color(card_bg, LIST_HOVER, t);
            fill_r(painter, *row, 4, row_bg);
            stroke_r_t(
                painter,
                *row,
                4,
                PALETTE_SELECTION_BORDER,
                1.0,
                t,
            );
            let label_clip = painter.with_clip_rect(er(Rect::new(
                row.x + 8.0,
                row.y,
                (row.w - 8.0 - 24.0).max(0.0),
                row.h,
            )));
            label_clip.text(
                pos(row.x + 8.0, row.y + row.h / 2.0),
                Align2::LEFT_CENTER,
                command.palette_label(),
                font_ui(12.0),
                col(mix_color(SIDEBAR_FG, BUTTON_FG, t)),
            );
            icons::draw(
                painter,
                IconKind::Play,
                Rect::new(row.right() - 22.0, row.y + (row.h - 14.0) / 2.0, 14.0, 14.0),
                col(mix_color(TEXT_MUTED, ACCENT, t)),
                col(row_bg),
            );
            let _ = cursor;
        }
    }
}


// ------------------------------------------------------------------ 编辑器区域

fn draw_editor_area(painter: &Painter, app: &IdeApp) {
    let area = app.layout.editor_area;
    fill(painter, area, EDITOR_BG);
    draw_tab_bar(painter, app);
    draw_breadcrumb(painter, app);
    draw_editor_content(painter, app);
    let find_t = painter.ctx().animate_bool_with_time(
        egui::Id::new("wv-appear-find"),
        app.find.open && app.active_tab.is_some(),
        0.12,
    );
    draw_find_widget(painter, app, find_t);
}

fn draw_tab_bar(painter: &Painter, app: &IdeApp) {
    let tab_bar = app.layout.tab_bar;
    if tab_bar.w <= 0.0 || tab_bar.h <= 0.0 {
        return;
    }
    fill(painter, tab_bar, TAB_BAR_BG);
    let titles: Vec<String> = app.tabs.iter().map(|t| t.doc.title.clone()).collect();
    let refs: Vec<&str> = titles.iter().map(String::as_str).collect();
    let rects = tab_rects(tab_bar, &refs);
    let limit = tab_bar.right() - TAB_ACTIONS_WIDTH;
    let tabs_clip = painter.with_clip_rect(er(Rect::new(
        tab_bar.x,
        tab_bar.y,
        (limit - tab_bar.x).max(0.0),
        tab_bar.h,
    )));
    for (i, tr) in rects.iter().enumerate() {
        if tr.rect.x >= limit {
            break;
        }
        let Some(tab) = app.tabs.get(i) else {
            break;
        };
        let active = app.active_tab == Some(i);
        let active_f = active_t(painter, ("tab-active", &tab.doc.path), active, 0.14);
        let tab_hover = hover_t(painter, app, &Hit::Tab { index: i });
        let close_hover = hover_t(painter, app, &Hit::TabClose { index: i });
        let tab_rect = tr.rect;
        let bg = mix_color(
            mix_color(TAB_INACTIVE_BG, TAB_HOVER_BG, tab_hover),
            TAB_ACTIVE_BG,
            active_f,
        );
        fill(&tabs_clip, tab_rect, bg);
        fill_t(
            &tabs_clip,
            Rect::new(tab_rect.x, tab_rect.y, tab_rect.w, 2.0),
            TAB_ACTIVE_BORDER_TOP,
            active_f,
        );
        if active_f < 0.999 {
            fill_t(
                &tabs_clip,
                Rect::new(tab_rect.right() - 1.0, tab_rect.y + 5.0, 1.0, tab_rect.h - 10.0),
                TAB_SEPARATOR,
                1.0 - active_f,
            );
        }
        let fg = mix_color(TAB_INACTIVE_FG, TAB_ACTIVE_FG, active_f);
        let cy = tab_rect.y + tab_rect.h / 2.0;
        draw_file_icon(
            &tabs_clip,
            tab.doc.path.as_deref(),
            Rect::new(tr.rect.x + 10.0, cy - 8.0, 16.0, 16.0),
            TAB_INACTIVE_FG,
        );
        let label_rect = Rect::new(
            tr.rect.x + 32.0,
            tab_rect.y,
            (tr.rect.w - 32.0 - 28.0).max(0.0),
            tab_rect.h,
        );
        let label_clip = tabs_clip.with_clip_rect(er(label_rect));
        label_clip.text(
            pos(label_rect.x, cy),
            Align2::LEFT_CENTER,
            &tab.doc.title,
            font_ui(13.0),
            col(fg),
        );
        let close = Rect::new(tr.close.x, cy - 9.0, 18.0, 18.0);
        fill_r_t(&tabs_clip, close, 4, TITLE_BAR_HOVER, close_hover);
        if tab.doc.modified {
            let dot_t = 1.0 - close_hover;
            if dot_t > 0.001 {
                let mut q = tabs_clip.clone();
                q.set_opacity(q.opacity() * dot_t);
                q.circle_filled(
                    pos(close.x + close.w / 2.0, close.y + close.h / 2.0),
                    3.5,
                    col(fg),
                );
            }
        }
        let show_close = if tab.doc.modified {
            close_hover
        } else {
            active_f.max(tab_hover).max(close_hover)
        };
        if show_close > 0.001 {
            let mut q = tabs_clip.clone();
            q.set_opacity(q.opacity() * show_close);
            icons::draw(
                &q,
                IconKind::Close,
                icon_rect(close, 14.0),
                col(fg),
                col(bg),
            );
        }
    }
    // 右侧更多操作
    let more = Rect::new(limit, tab_bar.y, TAB_ACTIONS_WIDTH, tab_bar.h);
    let more_t = hover_t(painter, app, &Hit::EditorMore);
    fill_r_t(
        painter,
        Rect::new(more.x + 4.0, more.y + 6.0, more.w - 8.0, more.h - 12.0),
        4,
        TITLE_BAR_HOVER,
        more_t,
    );
    icons::draw(
        painter,
        IconKind::More,
        icon_rect(more, 16.0),
        col(SIDEBAR_FG),
        col(TAB_BAR_BG),
    );
}
fn draw_breadcrumb(painter: &Painter, app: &IdeApp) {
    let bc = app.layout.breadcrumb;
    if bc.w <= 0.0 || bc.h <= 0.0 {
        return;
    }
    fill(painter, bc, EDITOR_BG);
    let Some(tab) = app.active_tab() else {
        return;
    };
    let mut parts: Vec<String> = Vec::new();
    if let Some(ws) = &app.workspace {
        if let Some(rel) = tab.doc.path.as_ref().and_then(|p| p.strip_prefix(&ws.root).ok()) {
            parts.push(ws.name.clone());
            if let Some(parent) = rel.parent() {
                for comp in parent.iter() {
                    if let Some(s) = comp.to_str() {
                        parts.push(s.to_string());
                    }
                }
            }
            parts.push(tab.doc.title.clone());
        } else {
            parts.push(tab.doc.title.clone());
        }
    } else {
        parts.push(tab.doc.title.clone());
    }
    let clip = painter.with_clip_rect(er(bc));
    let widths: Vec<f32> = parts.iter().map(|p| estimate_text_width(p, 12.0)).collect();
    let sep_w = 12.0_f32;
    let max_w = (bc.w - 32.0).max(0.0);
    let seg_w = |start: usize| -> f32 {
        widths[start..].iter().sum::<f32>() + sep_w * (parts.len() - start - 1) as f32
    };
    let mut start = 0usize;
    while start + 1 < parts.len() && seg_w(start) > max_w {
        start += 1;
    }
    let mut x = bc.x + 16.0;
    if start > 0 {
        clip.text(
            pos(x, bc.y + bc.h / 2.0),
            Align2::LEFT_CENTER,
            "…",
            font_ui(12.0),
            col(TEXT_MUTED),
        );
        x += 10.0;
        icons::draw(
            &clip,
            IconKind::ChevronRight,
            Rect::new(x, bc.y + (bc.h - 12.0) / 2.0, 12.0, 12.0),
            col(BREADCRUMB_SEPARATOR),
            col(EDITOR_BG),
        );
        x += sep_w;
    }
    for (offset, part) in parts[start..].iter().enumerate() {
        let i = start + offset;
        if offset > 0 {
            icons::draw(
                &clip,
                IconKind::ChevronRight,
                Rect::new(x, bc.y + (bc.h - 12.0) / 2.0, 12.0, 12.0),
                col(BREADCRUMB_SEPARATOR),
                col(EDITOR_BG),
            );
            x += sep_w;
        }
        let w = widths[i];
        let last = i + 1 == parts.len();
        let color = if last {
            BREADCRUMB_FG
        } else {
            TEXT_MUTED
        };
        clip.text(
            pos(x, bc.y + bc.h / 2.0),
            Align2::LEFT_CENTER,
            part,
            font_ui(12.0),
            col(color),
        );
        x += w;
    }
}

fn draw_editor_content(painter: &Painter, app: &IdeApp) {
    let ed = app.layout.editor;
    if ed.w <= 0.0 || ed.h <= 0.0 {
        return;
    }
    fill(painter, ed, EDITOR_BG);
    let Some(idx) = app.active_tab else {
        draw_welcome(painter, app);
        return;
    };
    let tab = &app.tabs[idx];
    let clip = painter.with_clip_rect(er(ed));
    if let Some(message) = &tab.doc.message {
        let cx = ed.x + ed.w / 2.0;
        let cy = ed.y + ed.h / 2.0;
        icons::draw(
            &clip,
            IconKind::File,
            Rect::from_center(cx, cy - 36.0, 40.0, 40.0),
            col(TEXT_MUTED),
            col(EDITOR_BG),
        );
        let msg_clip = clip.with_clip_rect(er(Rect::new(
            ed.x + 40.0,
            cy - 10.0,
            (ed.w - 80.0).max(0.0),
            30.0,
        )));
        msg_clip.text(
            pos(cx, cy + 4.0),
            Align2::CENTER_CENTER,
            message,
            font_ui(14.0),
            col(EDITOR_FG),
        );
        return;
    }
    let geo = app.editor_geometry();
    let total = tab.doc.line_count();
    let first = geo.first_line.min(total.saturating_sub(1));
    let last = (first + geo.visible_lines + 1).min(total);
    let selection = tab.doc.selection_range();
    let caret = caret_alpha(painter, "editor", app.blink_on);
    let find_matches: &[wencode_ide_core::app::FindMatch] = if app.find.open {
        &app.find.matches
    } else {
        &[]
    };

    for line_idx in first..last {
        let y = ed.y + line_idx as f32 * geo.line_height - tab.scroll_y;
        if y + geo.line_height < ed.y - 1.0 || y > ed.bottom() + 1.0 {
            continue;
        }
        let line_text = tab.doc.line(line_idx);
        let prefix = prefix_units(&line_text, TAB_SIZE);
        let char_count = prefix.len().saturating_sub(1);

        // 当前行高亮
        if line_idx == tab.doc.cursor.line {
            fill(
                &clip,
                Rect::new(ed.x, y, (geo.text_right - ed.x).max(0.0), geo.line_height),
                EDITOR_LINE_HIGHLIGHT,
            );
        }
        // 缩进参考线
        let leading_spaces = line_text.chars().take_while(|c| *c == ' ').count();
        if leading_spaces > 0 && char_count > leading_spaces {
            let mut lvl = TAB_SIZE;
            while lvl < leading_spaces {
                let gx = geo.text_left + lvl as f32 * geo.char_width;
                if gx > geo.text_left && gx < geo.text_right {
                    painter.line_segment(
                        [pos(gx + 0.5, y), pos(gx + 0.5, y + geo.line_height)],
                        Stroke::new(1.0_f32, col(INDENT_GUIDE)),
                    );
                }
                lvl += TAB_SIZE;
            }
        }
        // 选区
        if let Some((start, end)) = selection {
            if line_idx >= start.line && line_idx <= end.line {
                let from_col = if line_idx == start.line { start.col } else { 0 };
                let to_col = if line_idx == end.line {
                    end.col
                } else {
                    char_count
                };
                let x0 = geo.text_left + prefix[from_col.min(char_count)] * geo.char_width;
                let x1 = geo.text_left + prefix[to_col.min(char_count)] * geo.char_width;
                let w = if line_idx == end.line {
                    (x1 - x0).max(2.0)
                } else {
                    (x1 - x0).max(6.0)
                };
                fill(
                    &clip,
                    Rect::new(x0, y, w, geo.line_height),
                    EDITOR_SELECTION,
                );
            }
        }
        // 查找匹配高亮（当前匹配用更深的橙色并描边）
        if !find_matches.is_empty() {
            let lo = find_matches.partition_point(|m| m.line < line_idx);
            let hi = find_matches.partition_point(|m| m.line <= line_idx);
            for (mi, m) in find_matches[lo..hi].iter().enumerate() {
                let c0 = m.start.min(char_count);
                let c1 = m.end.min(char_count);
                let x0 = geo.text_left + prefix[c0] * geo.char_width;
                let x1 = geo.text_left + prefix[c1] * geo.char_width;
                let r = Rect::new(x0, y + 1.0, (x1 - x0).max(2.0), geo.line_height - 2.0);
                if app.find.current == Some(lo + mi) {
                    fill(&clip, r, FIND_MATCH_CURRENT_BG);
                    stroke_r(&clip, r, 0, FIND_MATCH_CURRENT_BORDER, 1.0);
                } else {
                    fill(&clip, r, FIND_MATCH);
                }
            }
        }
        // 行号
        let ln_color = if line_idx == tab.doc.cursor.line {
            LINE_NUMBER_ACTIVE
        } else {
            LINE_NUMBER_FG
        };
        let gutter_clip = painter.with_clip_rect(er(Rect::new(
            ed.x,
            y,
            geo.gutter_w,
            geo.line_height,
        )));
        gutter_clip.text(
            pos(ed.x + geo.gutter_w - 14.0, y + geo.line_height / 2.0),
            Align2::RIGHT_CENTER,
            format!("{}", line_idx + 1),
            font_mono(app.editor_font_size()),
            col(ln_color),
        );

        // 文本
        draw_editor_line(
            painter,
            &clip,
            &geo,
            tab,
            line_idx,
            y,
            &line_text,
            &prefix,
            app.editor_font_size(),
        );

        // 光标
        if caret > 0.001 && line_idx == tab.doc.cursor.line {
            let col = tab.doc.cursor.col.min(char_count);
            let cx = geo.text_left + prefix[col] * geo.char_width;
            if cx >= geo.text_left - 1.0 && cx <= geo.text_right {
                fill_t(
                    &clip,
                    Rect::new(cx, y + 2.0, 2.0, geo.line_height - 4.0),
                    CURSOR,
                    caret,
                );
            }
        }
    }

    // 小地图
    if let Some(m) = geo.minimap {
        draw_minimap(painter, app, tab, &geo, m);
    }
    // 滚动条
    if geo.max_scroll_y > 0.0 {
        let sb = geo.scrollbar;
        let content_h = total as f32 * geo.line_height;
        let thumb_h = (geo.area.h / content_h.max(1.0) * geo.area.h).clamp(24.0, geo.area.h);
        let travel = (geo.area.h - thumb_h).max(1.0);
        let ty = geo.area.y + (tab.scroll_y / geo.max_scroll_y).clamp(0.0, 1.0) * travel;
        let active = matches!(app.drag, Some(DragState::Scrollbar { .. }))
            || hovered(app, &Hit::Scrollbar);
        let bar_t = painter.ctx().animate_bool_with_time(
            egui::Id::new("wv-editor-scrollbar"),
            active,
            0.12,
        );
        let color = mix_color(SCROLLBAR, SCROLLBAR_HOVER, bar_t);
        fill_r(
            painter,
            Rect::new(
                sb.right() - 9.0,
                ty + 2.0,
                6.0,
                (thumb_h - 4.0).max(8.0),
            ),
            0,
            color,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_editor_line(
    painter: &Painter,
    clip: &Painter,
    geo: &EditorGeometry,
    tab: &EditorTab,
    line_idx: usize,
    y: f32,
    line_text: &str,
    prefix: &[f32],
    font_size: f32,
) {
    let chars: Vec<char> = line_text.chars().collect();
    let n = chars.len();
    if n == 0 {
        return;
    }
    // 可见字符窗口，避免为超长行创建巨大的文本布局
    let view_left = geo.text_left - geo.char_width * 2.0;
    let view_right = geo.text_right + geo.char_width * 2.0;
    let mut vis_start = 0usize;
    while vis_start < n && geo.text_left + prefix[vis_start + 1] * geo.char_width < view_left {
        vis_start += 1;
    }
    let mut vis_end = vis_start;
    while vis_end < n && geo.text_left + prefix[vis_end] * geo.char_width <= view_right {
        vis_end += 1;
    }
    if vis_start >= vis_end {
        return;
    }
    let base_color = col(EDITOR_FG);
    let font = font_mono(font_size);
    let tokens = tab.highlight.tokens(line_idx);
    let mut cursor = 0usize;
    for tok in tokens {
        let tok_start = tok.start.min(n);
        let tok_end = (tok.start + tok.len).min(n);
        if tok_end <= vis_start {
            cursor = cursor.max(tok_end);
            continue;
        }
        if tok_start >= vis_end {
            break;
        }
        let plain_from = cursor.max(vis_start);
        if tok_start > plain_from {
            let to = tok_start.min(vis_end);
            if to > plain_from {
                let s: String = chars[plain_from..to].iter().collect();
                let x = geo.text_left + prefix[plain_from] * geo.char_width;
                draw_token_text(clip, &s, x, y, geo.line_height, font.clone(), base_color, false);
            }
        }
        let from = tok_start.max(vis_start).max(cursor);
        let to = tok_end.min(vis_end);
        if to > from {
            let s: String = chars[from..to].iter().collect();
            let x = geo.text_left + prefix[from] * geo.char_width;
            let color = Color32::from_rgba_unmultiplied(
                ((tok.color >> 16) & 0xFF) as u8,
                ((tok.color >> 8) & 0xFF) as u8,
                (tok.color & 0xFF) as u8,
                255,
            );
            draw_token_text(clip, &s, x, y, geo.line_height, font.clone(), color, tok.italic);
        }
        cursor = cursor.max(tok_end);
    }
    let tail_from = cursor.max(vis_start);
    if tail_from < vis_end {
        let s: String = chars[tail_from..vis_end].iter().collect();
        let x = geo.text_left + prefix[tail_from] * geo.char_width;
        draw_token_text(clip, &s, x, y, geo.line_height, font, base_color, false);
    }
    let _ = painter;
}

fn draw_token_text(
    painter: &Painter,
    text: &str,
    x: f32,
    y: f32,
    line_height: f32,
    font: egui::FontId,
    color: Color32,
    italic: bool,
) {
    let mut job = LayoutJob::default();
    job.wrap.max_width = f32::INFINITY;
    job.append(
        text,
        0.0,
        TextFormat {
            font_id: font,
            color,
            italics: italic,
            ..Default::default()
        },
    );
    let galley = painter.layout_job(job);
    let ty = y + (line_height - galley.size().y) * 0.5;
    painter.galley(pos(x, ty), galley, color);
}

fn draw_minimap(
    painter: &Painter,
    app: &IdeApp,
    tab: &EditorTab,
    geo: &EditorGeometry,
    m: Rect,
) {
    let clip = painter.with_clip_rect(er(m));
    fill(&clip, m, EDITOR_BG);
    let total = tab.doc.line_count();
    if total == 0 || m.h < 8.0 {
        return;
    }
    // 真实压缩后的行距；文件很长时按比例抽样，保证只布局有限的文本行。
    let line_step = (m.h / total as f32).min(3.0);
    let mut draw_every = if line_step < 0.75 {
        (0.75 / line_step).ceil() as usize
    } else {
        1
    };
    let max_sampled_lines = 220usize;
    if total > max_sampled_lines {
        draw_every = draw_every.max(total.div_ceil(max_sampled_lines));
    }
    let step = (line_step * draw_every as f32).max(1.0);
    // 用极小的等宽字体真实排版字符，缩略图里能看到字形而不是一条条色块横杠。
    let font_size = (step * 1.15).clamp(2.0, 4.5);
    let font = font_mono(font_size);
    let max_chars = ((m.w - 10.0) / (font_size * 0.62)).max(12.0) as usize;
    let default_color = Color32::from_rgba_unmultiplied(0xD4, 0xD4, 0xD4, 130);
    let mut y = m.y + 1.0;
    let mut li = 0usize;
    while li < total && y < m.bottom() {
        let line_text = tab.doc.line(li);
        let chars: Vec<char> = line_text.chars().take(max_chars).collect();
        let has_content = chars.iter().any(|c| !c.is_whitespace());
        if has_content {
            let tokens = tab.highlight.tokens(li);
            let mut job = LayoutJob::default();
            let mut col_idx = 0usize;
            let push_run = |job: &mut LayoutJob, from: usize, to: usize, color: Color32| {
                if to <= from {
                    return;
                }
                let text: String = chars[from..to].iter().collect();
                job.append(
                    &text,
                    0.0,
                    TextFormat {
                        font_id: font.clone(),
                        color,
                        ..Default::default()
                    },
                );
            };
            for tok in tokens {
                let ts = tok.start.min(chars.len());
                let te = (tok.start + tok.len).min(chars.len());
                if ts > col_idx {
                    push_run(&mut job, col_idx, ts, default_color);
                }
                let from = ts.max(col_idx);
                if te > from {
                    let color = Color32::from_rgba_unmultiplied(
                        ((tok.color >> 16) & 0xFF) as u8,
                        ((tok.color >> 8) & 0xFF) as u8,
                        (tok.color & 0xFF) as u8,
                        170,
                    );
                    push_run(&mut job, from, te, color);
                }
                col_idx = col_idx.max(te);
            }
            if col_idx < chars.len() {
                push_run(&mut job, col_idx, chars.len(), default_color);
            }
            if !job.sections.is_empty() {
                let galley = clip.layout_job(job);
                let ty = y + (step - galley.size().y).max(0.0) * 0.5;
                clip.galley(pos(m.x + 4.0, ty), galley, default_color);
            }
        }
        li += draw_every;
        y += step;
    }
    // 视口滑块
    let first = (tab.scroll_y / geo.line_height).max(0.0);
    let visible = geo.area.h / geo.line_height;
    let y0 = m.y + (first / total as f32) * m.h;
    let h0 = ((visible / total as f32) * m.h).max(14.0).min(m.h);
    let top = y0.min(m.bottom() - h0).max(m.y);
    painter.rect_filled(
        ERect::from_min_size(pos(m.x, top), egui::vec2(m.w, h0)),
        0.0,
        Color32::from_rgba_unmultiplied(0x79, 0x79, 0x79, 0x40),
    );
    let _ = app;
}

// ------------------------------------------------------------------ 欢迎页

fn draw_welcome(painter: &Painter, app: &IdeApp) {
    let wl = app.welcome_layout();
    let area = app.layout.editor;
    let clip = painter.with_clip_rect(er(area));
    // 标题：左对齐的纯文字标题，不使用品牌方块，更接近 VS Code 欢迎页的克制风格。
    clip.text(
        pos(wl.title.x, wl.title.y + wl.title.h / 2.0),
        Align2::LEFT_CENTER,
        "WenCode",
        font_ui(20.0),
        col(SIDEBAR_HEADER_FG),
    );
    clip.text(
        pos(wl.subtitle.x, wl.subtitle.y + wl.subtitle.h / 2.0),
        Align2::LEFT_CENTER,
        "原生 · 高性能 · 跨平台 IDE（兼容 VS Code 扩展生态）",
        font_ui(12.5),
        col(TEXT_MUTED),
    );
    clip.text(
        pos(wl.col_x, wl.start_header.y + wl.start_header.h / 2.0),
        Align2::LEFT_CENTER,
        "开始",
        font_bold(13.0),
        col(SIDEBAR_HEADER_FG),
    );
    for (rect, action) in &wl.buttons {
        let t = hover_t(painter, app, &Hit::WelcomeAction(*action));
        let (label, icon) = match action {
            WelcomeAction::NewFile => ("新建文件", IconKind::NewFile),
            WelcomeAction::OpenFile => ("打开文件...", IconKind::GoToFile),
            WelcomeAction::OpenFolder => ("打开文件夹...", IconKind::FolderOpen),
            WelcomeAction::Recent(_) => continue,
        };
        fill_r_t(&clip, *rect, 2, LIST_HOVER, t);
        icons::draw(
            &clip,
            icon,
            Rect::new(rect.x + 4.0, rect.y + (rect.h - 16.0) / 2.0, 16.0, 16.0),
            col(ACCENT),
            col(EDITOR_BG),
        );
        clip.text(
            pos(rect.x + 28.0, rect.y + rect.h / 2.0),
            Align2::LEFT_CENTER,
            label,
            font_ui(13.0),
            col(ACCENT),
        );
    }
    if let Some(rh) = wl.recent_header {
        clip.text(
            pos(wl.col_x, rh.y + rh.h / 2.0),
            Align2::LEFT_CENTER,
            "最近打开",
            font_bold(13.0),
            col(SIDEBAR_HEADER_FG),
        );
    }
    for (rect, idx) in &wl.recents {
        let Some(path) = app.recent_files.get(*idx) else {
            continue;
        };
        let t = hover_t(painter, app, &Hit::WelcomeAction(WelcomeAction::Recent(*idx)));
        fill_r_t(&clip, *rect, 2, LIST_HOVER, t);
        draw_file_icon(
            &clip,
            Some(path),
            Rect::new(rect.x + 4.0, rect.y + (rect.h - 16.0) / 2.0, 16.0, 16.0),
            ACCENT,
        );
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_string();
        let name_clip = clip.with_clip_rect(er(Rect::new(
            rect.x + 28.0,
            rect.y,
            140.0_f32.min((rect.w - 32.0).max(0.0)),
            rect.h,
        )));
        name_clip.text(
            pos(rect.x + 28.0, rect.y + rect.h / 2.0),
            Align2::LEFT_CENTER,
            name,
            font_ui(13.0),
            col(SIDEBAR_FG),
        );
        let parent = path
            .parent()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        let detail_x = rect.x + 176.0;
        let detail_clip = clip.with_clip_rect(er(Rect::new(
            detail_x,
            rect.y,
            (rect.right() - 4.0 - detail_x).max(0.0),
            rect.h,
        )));
        detail_clip.text(
            pos(detail_x, rect.y + rect.h / 2.0),
            Align2::LEFT_CENTER,
            parent,
            font_ui(11.5),
            col(TEXT_MUTED),
        );
    }
    clip.text(
        pos(wl.col_x, wl.shortcuts_header.y + wl.shortcuts_header.h / 2.0),
        Align2::LEFT_CENTER,
        "快捷方式",
        font_bold(13.0),
        col(SIDEBAR_HEADER_FG),
    );
    for (rect, label, keys) in &wl.shortcuts {
        clip.text(
            pos(rect.x + 4.0, rect.y + rect.h / 2.0),
            Align2::LEFT_CENTER,
            *label,
            font_ui(13.0),
            col(SIDEBAR_FG),
        );
        draw_key_chips(&clip, rect.right() - 4.0, rect.y + rect.h / 2.0, keys);
    }
}
fn draw_key_chips(painter: &Painter, right_x: f32, cy: f32, keys: &str) {
    let parts: Vec<&str> = keys.split('+').collect();
    let mut x = right_x;
    for part in parts.iter().rev() {
        let w = estimate_text_width(part, 11.0) + 12.0;
        let r = Rect::new(x - w, cy - 9.0, w, 18.0);
        fill_r(painter, r, 3, KEYCHIP_BG);
        stroke_r(painter, r, 3, KEYCHIP_BORDER, 1.0);
        painter.text(
            pos(r.x + r.w / 2.0, cy),
            Align2::CENTER_CENTER,
            *part,
            font_ui(11.0),
            col(SIDEBAR_FG),
        );
        x -= w + 4.0;
    }
}
// ------------------------------------------------------------------ 底部面板

fn panel_tab_icon(tab: PanelTab) -> IconKind {
    match tab {
        PanelTab::Problems => IconKind::Error,
        PanelTab::Output => IconKind::Output,
        PanelTab::DebugConsole => IconKind::DebugConsole,
        PanelTab::Terminal => IconKind::Terminal,
    }
}

fn draw_panel(painter: &Painter, app: &IdeApp, panel: Rect) {
    fill(painter, panel, PANEL_BG);
    fill(painter, Rect::new(panel.x, panel.y, panel.w, 1.0), PANEL_BORDER);
    let header = app.layout.panel_header;
    let titles: Vec<&str> = PanelTab::ALL.iter().map(|t| t.title()).collect();
    let rects = panel_tab_rects(header, &titles);
    for (i, r) in rects.iter().enumerate() {
        let tab = PanelTab::ALL[i];
        let active = app.panel_tab == tab;
        let a = active_t(painter, ("panel-tab", tab), active, 0.12);
        let h = hover_t(painter, app, &Hit::PanelTab(tab));
        let fg = mix_color(PANEL_TAB_FG, PANEL_TAB_ACTIVE_FG, a.max(h));
        fill_t(painter, *r, SECTION_HOVER, h * (1.0 - a));
        icons::draw(
            painter,
            panel_tab_icon(tab),
            Rect::new(r.x + 8.0, r.y + (r.h - 16.0) / 2.0, 16.0, 16.0),
            col(fg),
            col(PANEL_BG),
        );
        painter.text(
            pos(r.x + 28.0, r.y + r.h / 2.0),
            Align2::LEFT_CENTER,
            titles[i],
            font_ui(12.0),
            col(fg),
        );
        fill_t(
            painter,
            Rect::new(r.x, r.bottom() - 1.0, r.w, 1.0),
            PANEL_TAB_ACTIVE_BORDER,
            a,
        );
    }
    let close = panel_close_rect(header);
    let maximize = panel_maximize_rect(header);
    for (rect, hit, icon) in [
        (maximize, Hit::PanelMaximize, IconKind::ChevronUp),
        (close, Hit::PanelClose, IconKind::Close),
    ] {
        let t = hover_t(painter, app, &hit);
        fill_r_t(painter, rect, 4, TITLE_BAR_HOVER, t);
        icons::draw(
            painter,
            icon,
            icon_rect(rect, 15.0),
            col(PANEL_TAB_ACTIVE_FG),
            col(PANEL_BG),
        );
    }

    let body = Rect::new(
        panel.x,
        header.bottom(),
        panel.w,
        (panel.bottom() - header.bottom()).max(0.0),
    );
    if body.h <= 2.0 {
        return;
    }
    let clip = painter.with_clip_rect(er(body));
    match app.panel_tab {
        PanelTab::Problems => {
            clip.text(
                pos(body.x + 20.0, body.y + 18.0),
                Align2::LEFT_CENTER,
                "在打开的编辑器中未检测到问题。",
                font_ui(13.0),
                col(TEXT_MUTED),
            );
        }
        PanelTab::Output => {
            let mut y = body.y + 10.0;
            for line in &app.output_log {
                if y > body.bottom() - 6.0 {
                    break;
                }
                clip.text(
                    pos(body.x + 16.0, y + 9.0),
                    Align2::LEFT_CENTER,
                    line,
                    font_mono(12.0),
                    col(PANEL_FG),
                );
                y += 18.0;
            }
        }
        PanelTab::DebugConsole => {
            clip.text(
                pos(body.x + 20.0, body.y + 18.0),
                Align2::LEFT_CENTER,
                "调试控制台：启动调试会话后在此查看表达式求值结果。",
                font_ui(13.0),
                col(TEXT_MUTED),
            );
        }
        PanelTab::Terminal => draw_terminal(painter, app, body),
    }
}

/// 绘制集成终端：按模拟器单元格网格渲染背景、文本、下划线 / 删除线与光标。
fn draw_terminal(painter: &Painter, app: &IdeApp, body: Rect) {
    let clip = painter.with_clip_rect(er(body));
    let emu = &app.terminal.emulator;
    let font_size = app.terminal_font_size();
    let line_h = app.terminal_line_height();
    let char_w = app.terminal_char_width().max(1.0);
    let ox = body.x + TERMINAL_PAD_X;
    let oy = body.y + TERMINAL_PAD_Y;
    let rows = emu.visible_rows();
    let max_cols = (((body.w - TERMINAL_PAD_X * 2.0).max(char_w)) / char_w).floor() as usize;
    let font = font_mono(font_size);

    for (r, row) in rows.iter().enumerate() {
        let y = oy + r as f32 * line_h;
        if y + 1.0 > body.bottom() {
            break;
        }
        let cols = row.len().min(max_cols);
        if cols == 0 {
            continue;
        }

        // 背景色块（合并相邻同色单元格）
        let mut c = 0;
        while c < cols {
            let (_, bg) = resolve_colors(row[c].style, TERMINAL_FG, PANEL_BG);
            let start = c;
            while c < cols
                && resolve_colors(row[c].style, TERMINAL_FG, PANEL_BG).1 == bg
            {
                c += 1;
            }
            if bg != PANEL_BG {
                fill(
                    &clip,
                    Rect::new(
                        ox + start as f32 * char_w,
                        y,
                        (c - start) as f32 * char_w,
                        line_h,
                    ),
                    bg,
                );
            }
        }

        // 文本选区高亮（覆盖在背景之上、文字之下）
        if let Some(sel) = app.terminal.selection {
            let ((sr, sc), (er, ec)) = sel.normalized();
            if r >= sr && r <= er {
                let c0 = if r == sr { sc } else { 0 }.min(cols - 1);
                let c1 = if r == er { ec } else { cols - 1 }.min(cols - 1);
                if c0 <= c1 {
                    fill(
                        &clip,
                        Rect::new(
                            ox + c0 as f32 * char_w,
                            y,
                            (c1 - c0 + 1) as f32 * char_w,
                            line_h,
                        ),
                        TERMINAL_SELECTION_BG,
                    );
                }
            }
        }

        // 前景文字（合并相邻同样式字符合成一次文本绘制）
        let mut c = 0;
        while c < cols {
            let cell = &row[c];
            if cell.ch == ' ' || cell.ch == '\0' {
                c += 1;
                continue;
            }
            let style = cell.style;
            let (fg, _) = resolve_colors(style, TERMINAL_FG, PANEL_BG);
            let fg = if style.dim { with_alpha(fg, 0x99) } else { fg };
            let start = c;
            let mut text = String::new();
            while c < cols {
                let next = &row[c];
                if next.ch == '\0' {
                    // 宽字符第二格：不单独绘制，但计入文本列宽。
                    c += 1;
                    continue;
                }
                if next.ch == ' ' {
                    break;
                }
                let (nfg, _) = resolve_colors(next.style, TERMINAL_FG, PANEL_BG);
                let nfg = if next.style.dim {
                    with_alpha(nfg, 0x99)
                } else {
                    nfg
                };
                if nfg != fg
                    || next.style.underline != style.underline
                    || next.style.strikethrough != style.strikethrough
                {
                    break;
                }
                text.push(next.ch);
                c += 1;
            }
            if text.is_empty() {
                continue;
            }
            let x = ox + start as f32 * char_w;
            let cy = y + line_h * 0.5;
            clip.text(
                pos(x, cy),
                Align2::LEFT_CENTER,
                &text,
                font.clone(),
                col(fg),
            );
            let run_w = (c - start) as f32 * char_w;
            if style.underline {
                clip.line_segment(
                    [pos(x, y + line_h - 2.0), pos(x + run_w, y + line_h - 2.0)],
                    Stroke::new(1.0_f32, col(fg)),
                );
            }
            if style.strikethrough {
                clip.line_segment(
                    [pos(x, y + line_h * 0.5), pos(x + run_w, y + line_h * 0.5)],
                    Stroke::new(1.0_f32, col(fg)),
                );
            }
        }
    }

    // 光标：聚焦时为闪烁实心块，失焦时为空心框。
    if let Some((cr, cc)) = emu.cursor_view_pos() {
        if cr < rows.len() && cc < rows[cr].len() && cc < max_cols {
            let cx = ox + cc as f32 * char_w;
            let cy = oy + cr as f32 * line_h;
            let rect = Rect::new(cx, cy, char_w, line_h);
            let running = app.terminal.status == TerminalStatus::Running;
            if running && app.terminal.focused {
                if app.blink_on {
                    fill(&clip, rect, TERMINAL_FG);
                    let cell = &rows[cr][cc];
                    if cell.ch != ' ' && cell.ch != '\0' {
                        clip.text(
                            pos(cx, cy + line_h * 0.5),
                            Align2::LEFT_CENTER,
                            cell.ch.to_string(),
                            font.clone(),
                            col(PANEL_BG),
                        );
                    }
                }
            } else if running {
                clip.rect_stroke(
                    er(rect),
                    CornerRadius::same(0),
                    Stroke::new(1.0_f32, col(TERMINAL_FG)),
                    StrokeKind::Inside,
                );
            }
        }
    }
}
// ------------------------------------------------------------------ 状态栏

fn draw_status_bar(painter: &Painter, app: &IdeApp) {
    let bar = app.layout.status_bar;
    fill(painter, bar, STATUS_BAR_BG);
    fill(painter, Rect::new(bar.x, bar.y, bar.w, 1.0), PANEL_BORDER);
    let (left, right) = app.status_item_rects();
    for (item, r) in left.iter().chain(right.iter()) {
        let t = hover_t(painter, app, &Hit::StatusBar(*item));
        fill_t(painter, *r, STATUS_BAR_HOVER, t);
        let fg = col(STATUS_BAR_FG);
        let bg = col(STATUS_BAR_BG);
        let cy = r.y + r.h / 2.0;
        match item {
            StatusItem::Remote => {
                icons::draw(painter, IconKind::Remote, icon_rect(*r, 14.0), fg, bg)
            }
            StatusItem::Branch => {
                icons::draw(
                    painter,
                    IconKind::Branch,
                    Rect::new(r.x + 6.0, r.y + 5.0, 13.0, 13.0),
                    fg,
                    bg,
                );
                let branch = app
                    .workspace
                    .as_ref()
                    .and_then(|w| w.git_branch.clone())
                    .unwrap_or_default();
                painter.text(
                    pos(r.x + 22.0, cy),
                    Align2::LEFT_CENTER,
                    branch,
                    font_ui(12.0),
                    fg,
                );
            }
            StatusItem::Problems => {
                icons::draw(
                    painter,
                    IconKind::Error,
                    Rect::new(r.x + 6.0, r.y + 5.0, 13.0, 13.0),
                    fg,
                    bg,
                );
                painter.text(pos(r.x + 22.0, cy), Align2::LEFT_CENTER, "0", font_ui(12.0), fg);
                icons::draw(
                    painter,
                    IconKind::Warning,
                    Rect::new(r.x + 34.0, r.y + 5.0, 13.0, 13.0),
                    fg,
                    bg,
                );
                painter.text(pos(r.x + 50.0, cy), Align2::LEFT_CENTER, "0", font_ui(12.0), fg);
            }
            StatusItem::Cursor => {
                let text = match app.active_tab() {
                    Some(t) => format!("行 {}, 列 {}", t.doc.cursor.line + 1, t.doc.cursor.col + 1),
                    None => String::new(),
                };
                painter.text(pos(r.x + 10.0, cy), Align2::LEFT_CENTER, text, font_ui(12.0), fg);
            }
            StatusItem::Indent => {
                painter.text(
                    pos(r.x + 10.0, cy),
                    Align2::LEFT_CENTER,
                    "空格: 4",
                    font_ui(12.0),
                    fg,
                );
            }
            StatusItem::Encoding => {
                painter.text(
                    pos(r.x + 10.0, cy),
                    Align2::LEFT_CENTER,
                    "UTF-8",
                    font_ui(12.0),
                    fg,
                );
            }
            StatusItem::Eol => {
                let eol = app
                    .active_tab()
                    .map(|t| t.doc.eol.as_str())
                    .unwrap_or("LF");
                painter.text(pos(r.x + 10.0, cy), Align2::LEFT_CENTER, eol, font_ui(12.0), fg);
            }
            StatusItem::Language => {
                let lang = app
                    .active_tab()
                    .map(|t| t.doc.language.display_name())
                    .unwrap_or("纯文本");
                painter.text(
                    pos(r.x + 10.0, cy),
                    Align2::LEFT_CENTER,
                    lang,
                    font_ui(12.0),
                    fg,
                );
            }
            StatusItem::Bell => {
                icons::draw(painter, IconKind::Bell, icon_rect(*r, 14.0), fg, bg)
            }
        }
    }
}
// ------------------------------------------------------------------ 浮层：菜单 / 命令面板 / 对话框 / 通知

fn draw_menu(painter: &Painter, app: &IdeApp, open: usize, appear: f32) {
    let menus = menus();
    let Some(menu) = menus.get(open) else {
        return;
    };
    let titles: Vec<&str> = menus.iter().map(|m| m.title).collect();
    let title_rects = menu_title_rects(app.layout.title_bar, &titles);
    let Some(anchor) = title_rects.get(open) else {
        return;
    };
    let drop = menu_dropdown_rect(anchor.x, anchor.bottom(), &app.layout, &menu.entries);
    if appear <= 0.001 {
        return;
    }
    let popup = overlay_painter(
        painter,
        "menu",
        pos(drop.x, drop.y),
        appear,
        0.98,
        -4.0,
    );
    let painter = &popup;
    soft_shadow(painter, drop, 4);
    fill_r(painter, drop, 4, MENU_BG);
    stroke_r(painter, drop, 4, MENU_BORDER, 1.0);
    let mut y = drop.y + 4.0;
    for (i, entry) in menu.entries.iter().enumerate() {
        match entry {
            MenuEntry::Separator => {
                fill(
                    painter,
                    Rect::new(drop.x + 8.0, y + 4.0, drop.w - 16.0, 1.0),
                    MENU_SEPARATOR,
                );
                y += MENU_SEPARATOR_HEIGHT;
            }
            MenuEntry::Item {
                label,
                shortcut,
                ..
            } => {
                let r = Rect::new(drop.x, y, drop.w, MENU_ITEM_HEIGHT);
                let h = hover_t(painter, app, &Hit::MenuItem { menu: open, item: i });
                fill_t(painter, r, MENU_SELECTION, h);
                painter.text(
                    pos(r.x + 12.0, r.y + r.h / 2.0),
                    Align2::LEFT_CENTER,
                    *label,
                    font_ui(13.0),
                    col(mix_color(MENU_FG, rgb(0xFF, 0xFF, 0xFF), h)),
                );
                if !shortcut.is_empty() {
                    painter.text(
                        pos(r.right() - 12.0, r.y + r.h / 2.0),
                        Align2::RIGHT_CENTER,
                        *shortcut,
                        font_ui(12.0),
                        col(mix_color(MENU_SHORTCUT_FG, rgb(0xFF, 0xFF, 0xFF), h)),
                    );
                }
                y += MENU_ITEM_HEIGHT;
            }
        }
    }
}
fn draw_terminal_menu(painter: &Painter, app: &IdeApp, rect: Rect, appear: f32) {
    if appear <= 0.001 {
        return;
    }
    let popup = overlay_painter(
        painter,
        "terminal-menu",
        pos(rect.x, rect.y),
        appear,
        0.97,
        -4.0,
    );
    let painter = &popup;
    soft_shadow(painter, rect, 4);
    fill_r(painter, rect, 4, MENU_BG);
    stroke_r(painter, rect, 4, MENU_BORDER, 1.0);

    for (action, r) in app.terminal_menu_items() {
        let enabled = app.terminal_menu_enabled(action);
        let h = if enabled {
            hover_t(painter, app, &Hit::TerminalMenuItem(action))
        } else {
            0.0
        };
        if enabled && h > 0.001 {
            fill_r_t(painter, r, 3, MENU_SELECTION, h);
        }
        let (label, shortcut) = match action {
            TerminalMenuAction::Copy => ("复制", "Ctrl+C"),
            TerminalMenuAction::Paste => ("粘贴", "Ctrl+V"),
            TerminalMenuAction::SelectAll => ("全选", ""),
            TerminalMenuAction::ClearSelection => ("清除选择", ""),
        };
        let base_fg = if enabled {
            MENU_FG
        } else {
            mix_color(MENU_FG, MENU_BG, 0.45)
        };
        painter.text(
            pos(r.x + 10.0, r.y + r.h / 2.0),
            Align2::LEFT_CENTER,
            label,
            font_ui(13.0),
            col(mix_color(
                base_fg,
                rgb(0xFF, 0xFF, 0xFF),
                if enabled { h } else { 0.0 },
            )),
        );
        if !shortcut.is_empty() {
            let base_shortcut = if enabled {
                MENU_SHORTCUT_FG
            } else {
                mix_color(MENU_SHORTCUT_FG, MENU_BG, 0.45)
            };
            painter.text(
                pos(r.right() - 10.0, r.y + r.h / 2.0),
                Align2::RIGHT_CENTER,
                shortcut,
                font_ui(12.0),
                col(mix_color(
                    base_shortcut,
                    rgb(0xFF, 0xFF, 0xFF),
                    if enabled { h } else { 0.0 },
                )),
            );
        }
    }
}

fn draw_palette(painter: &Painter, app: &IdeApp, p: &PaletteState, appear: f32) {
    let rows = p.items.len().min(PALETTE_MAX_VISIBLE).max(1);
    let rect = palette_rect(&app.layout, rows);
    if appear <= 0.001 {
        return;
    }
    let popup = overlay_painter(
        painter,
        "palette",
        pos(rect.x, rect.y),
        appear,
        0.97,
        -6.0,
    );
    let painter = &popup;
    soft_shadow(painter, rect, 6);
    fill_r(painter, rect, 6, PALETTE_BG);
    stroke_r(painter, rect, 6, PALETTE_BORDER, 1.0);

    // 输入区域：与面板融为一体，仅在底部画一条分隔线。
    let input = palette_input_rect(rect);
    fill(
        painter,
        Rect::new(rect.x + 6.0, input.bottom(), rect.w - 12.0, 1.0),
        MENU_SEPARATOR,
    );
    let cy = input.y + input.h / 2.0;
    let mut text_x = input.x + 12.0;
    let prefix = match p.mode {
        PaletteMode::Commands => ">",
        PaletteMode::GotoLine => ":",
        PaletteMode::Languages => "A",
        PaletteMode::Files => "",
    };
    if !prefix.is_empty() {
        painter.text(
            pos(text_x, cy),
            Align2::LEFT_CENTER,
            prefix,
            font_ui(14.0),
            col(PALETTE_DETAIL_FG),
        );
        text_x += 14.0;
    } else {
        icons::draw(
            painter,
            IconKind::Search,
            Rect::new(input.x + 9.0, cy - 7.0, 14.0, 14.0),
            col(PALETTE_DETAIL_FG),
            col(PALETTE_INPUT_BG),
        );
        text_x += 14.0;
    }
    if p.query.is_empty() {
        let placeholder = match p.mode {
            PaletteMode::Commands => "输入命令名称进行搜索",
            PaletteMode::Files => "按文件名搜索",
            PaletteMode::GotoLine => "输入行号或 行:列，按 Enter 跳转",
            PaletteMode::Languages => "选择语言模式（按 Enter 应用）",
        };
        painter.text(
            pos(text_x, cy),
            Align2::LEFT_CENTER,
            placeholder,
            font_ui(13.0),
            col(INPUT_PLACEHOLDER),
        );
    } else {
        let clip = painter.with_clip_rect(er(input.shrink(4.0)));
        let galley = clip.layout_no_wrap(p.query.clone(), font_ui(13.0), col(PALETTE_FG));
        let w = galley.size().x;
        let gh = galley.size().y;
        clip.galley(pos(text_x, cy - gh / 2.0), galley, col(PALETTE_FG));
        let caret = caret_alpha(painter, "palette", app.blink_on);
        if caret > 0.001 {
            fill_t(
                &clip,
                Rect::new(text_x + w + 1.0, cy - 8.0, 1.5, 16.0),
                PALETTE_FG,
                caret,
            );
        }
    }

    if p.items.is_empty() {
        let r = palette_item_rect(rect, 0);
        painter.text(
            pos(r.x + 14.0, r.y + r.h / 2.0),
            Align2::LEFT_CENTER,
            "没有匹配的结果",
            font_ui(13.0),
            col(TEXT_MUTED),
        );
        return;
    }
    for row in 0..rows {
        let idx = p.scroll + row;
        let Some(item) = p.items.get(idx) else {
            break;
        };
        let r = palette_item_rect(rect, row);
        let selected = idx == p.selected;
        let sel_t = active_t(painter, ("palette-sel", idx), selected, 0.10);
        let h = hover_t(painter, app, &Hit::PaletteItem { index: idx });
        fill_t(painter, r, PALETTE_SELECTION, sel_t);
        fill_t(painter, r, LIST_HOVER, h * (1.0 - sel_t));
        let mut x = r.x + 12.0;
        if p.mode == PaletteMode::Files || p.mode == PaletteMode::Languages {
            draw_file_icon(
                painter,
                item.path.as_deref(),
                Rect::new(x, r.y + 3.0, 16.0, 16.0),
                PALETTE_FG,
            );
            x += 22.0;
        }
        let label_clip = painter.with_clip_rect(er(Rect::new(
            x,
            r.y,
            (r.right() - 84.0 - x).max(0.0),
            r.h,
        )));
        let galley = label_clip.layout_no_wrap(item.label.clone(), font_ui(13.0), col(PALETTE_FG));
        let lw = galley.size().x;
        let gh = galley.size().y;
        label_clip.galley(pos(x, r.y + (r.h - gh) / 2.0), galley, col(PALETTE_FG));
        if !item.detail.is_empty() {
            let dx = x + lw + 8.0;
            let detail_clip = painter.with_clip_rect(er(Rect::new(
                dx,
                r.y,
                (r.right() - 76.0 - dx).max(0.0),
                r.h,
            )));
            detail_clip.text(
                pos(dx, r.y + r.h / 2.0),
                Align2::LEFT_CENTER,
                &item.detail,
                font_ui(12.0),
                col(PALETTE_DETAIL_FG),
            );
        }
        if let Some(kb) = &item.keybinding {
            painter.text(
                pos(r.right() - 12.0, r.y + r.h / 2.0),
                Align2::RIGHT_CENTER,
                kb,
                font_ui(11.0),
                col(PALETTE_DETAIL_FG),
            );
        }
    }
}
fn draw_explorer_menu(painter: &Painter, app: &IdeApp, rect: Rect) {
    soft_shadow(painter, rect, 4);
    fill_r(painter, rect, 4, MENU_BG);
    stroke_r(painter, rect, 4, MENU_BORDER, 1.0);
    for (action, r) in app.explorer_menu_items() {
        let h = hover_t(painter, app, &Hit::ExplorerMenuItem(action));
        if h > 0.001 {
            fill_r_t(painter, r, 3, MENU_SELECTION, h);
        }
        let enabled = !matches!(
            action,
            ExplorerMenuAction::Rename | ExplorerMenuAction::Delete
        ) || app.explorer.selected.is_some()
            || app
                .explorer_menu
                .as_ref()
                .and_then(|m| m.target.as_ref())
                .is_some();
        let color = if enabled {
            mix_color(MENU_FG, rgb(0xFF, 0xFF, 0xFF), h)
        } else {
            mix_color(MENU_FG, MENU_BG, 0.55)
        };
        painter.text(
            pos(r.x + 10.0, r.y + r.h / 2.0),
            Align2::LEFT_CENTER,
            action.title(),
            font_ui(13.0),
            col(color),
        );
    }
}

fn draw_modal_button(
    painter: &Painter,
    rect: Rect,
    label: &str,
    primary: bool,
    hover: f32,
) {
    if primary {
        fill_r(painter, rect, 2, mix_color(BUTTON_BG, BUTTON_HOVER, hover));
        painter.text(
            pos(rect.x + rect.w / 2.0, rect.y + rect.h / 2.0),
            Align2::CENTER_CENTER,
            label,
            font_ui(13.0),
            col(BUTTON_FG),
        );
    } else {
        fill_r(
            painter,
            rect,
            2,
            mix_color(BUTTON_SECONDARY_BG, BUTTON_SECONDARY_HOVER, hover),
        );
        painter.text(
            pos(rect.x + rect.w / 2.0, rect.y + rect.h / 2.0),
            Align2::CENTER_CENTER,
            label,
            font_ui(13.0),
            col(PALETTE_FG),
        );
    }
}

fn draw_explorer_prompt(painter: &Painter, app: &IdeApp, prompt: &wencode_ide_core::app::ExplorerPrompt) {
    let mut scrim = painter.clone();
    scrim.set_opacity(scrim.opacity() * 0.96);
    fill(
        &scrim,
        Rect::new(0.0, 0.0, app.width, app.height),
        MODAL_SCRIM,
    );
    let (panel, input, confirm, cancel) = app.explorer_prompt_rects();
    soft_shadow(painter, panel, 6);
    fill_r(painter, panel, 6, PALETTE_BG);
    stroke_r(painter, panel, 6, MENU_BORDER, 1.0);
    let (title, hint, placeholder) = match &prompt.kind {
        ExplorerPromptKind::NewFile { .. } => ("新建文件", "输入文件名", "例如 main.rs"),
        ExplorerPromptKind::NewFolder { .. } => ("新建文件夹", "输入文件夹名称", "例如 src"),
        ExplorerPromptKind::Rename { .. } => ("重命名", "输入新名称", "新名称"),
    };
    painter.text(
        pos(panel.x + 18.0, panel.y + 24.0),
        Align2::LEFT_CENTER,
        title,
        font_bold(14.0),
        col(PALETTE_FG),
    );
    painter.text(
        pos(panel.x + 18.0, panel.y + 44.0),
        Align2::LEFT_CENTER,
        hint,
        font_ui(11.0),
        col(TEXT_MUTED),
    );
    fill_r(painter, input, 2, INPUT_BG);
    let focus_t = active_t(painter, "explorer-prompt-focus", true, 0.12);
    stroke_r(
        painter,
        input,
        2,
        mix_color(INPUT_BORDER, INPUT_FOCUS_BORDER, focus_t),
        1.0,
    );
    let cy = input.y + input.h / 2.0;
    let clip = painter.with_clip_rect(er(Rect::new(
        input.x + 4.0,
        input.y + 2.0,
        input.w - 8.0,
        input.h - 4.0,
    )));
    if prompt.value.is_empty() {
        clip.text(
            pos(input.x + 8.0, cy),
            Align2::LEFT_CENTER,
            placeholder,
            font_ui(13.0),
            col(INPUT_PLACEHOLDER),
        );
    } else {
        let galley =
            clip.layout_no_wrap(prompt.value.clone(), font_ui(13.0), col(INPUT_FG));
        let w = galley.size().x;
        let gh = galley.size().y;
        clip.galley(pos(input.x + 8.0, cy - gh / 2.0), galley, col(INPUT_FG));
        if app.blink_on {
            fill(
                &clip,
                Rect::new(input.x + 9.0 + w, cy - 8.0, 1.5, 16.0),
                INPUT_FG,
            );
        }
    }
    let confirm_hover = hover_t(painter, app, &Hit::ExplorerPromptConfirm);
    draw_modal_button(painter, confirm, "确定", true, confirm_hover);
    let cancel_hover = hover_t(painter, app, &Hit::ExplorerPromptCancel);
    draw_modal_button(painter, cancel, "取消", false, cancel_hover);
}

fn draw_explorer_delete(painter: &Painter, app: &IdeApp) {
    let mut scrim = painter.clone();
    scrim.set_opacity(scrim.opacity() * 0.96);
    fill(
        &scrim,
        Rect::new(0.0, 0.0, app.width, app.height),
        MODAL_SCRIM,
    );
    let (panel, confirm, cancel) = app.explorer_delete_rects();
    soft_shadow(painter, panel, 6);
    fill_r(painter, panel, 6, PALETTE_BG);
    stroke_r(painter, panel, 6, MENU_BORDER, 1.0);
    let name = app
        .explorer_delete
        .as_ref()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "该项目".to_string());
    painter.text(
        pos(panel.x + 18.0, panel.y + 26.0),
        Align2::LEFT_CENTER,
        "确认删除",
        font_bold(14.0),
        col(PALETTE_FG),
    );
    painter.text(
        pos(panel.x + 18.0, panel.y + 56.0),
        Align2::LEFT_CENTER,
        format!("确定要删除“{name}”吗？此操作不可撤销。"),
        font_ui(13.0),
        col(PALETTE_FG),
    );
    let hover_confirm = hover_t(painter, app, &Hit::ExplorerDeleteConfirm);
    fill_r(
        painter,
        confirm,
        2,
        mix_color(rgb(0xC4, 0x2B, 0x1C), rgb(0xE8, 0x4A, 0x3A), hover_confirm),
    );
    painter.text(
        pos(confirm.x + confirm.w / 2.0, confirm.y + confirm.h / 2.0),
        Align2::CENTER_CENTER,
        "删除",
        font_ui(13.0),
        col(rgb(0xFF, 0xFF, 0xFF)),
    );
    let hover_cancel = hover_t(painter, app, &Hit::ExplorerDeleteCancel);
    draw_modal_button(painter, cancel, "取消", false, hover_cancel);
}

fn draw_confirm(painter: &Painter, app: &IdeApp, confirm: &ConfirmState, appear: f32) {
    if appear <= 0.001 {
        return;
    }
    let mut scrim = painter.clone();
    scrim.set_opacity(scrim.opacity() * appear);
    fill(
        &scrim,
        Rect::new(0.0, 0.0, app.width, app.height),
        MODAL_SCRIM,
    );
    let rect = confirm_rect(&app.layout);
    let popup = overlay_painter(
        painter,
        "confirm",
        pos(rect.x, rect.y),
        appear,
        0.96,
        -6.0,
    );
    let painter = &popup;
    soft_shadow(painter, rect, 6);
    fill_r(painter, rect, 6, PALETTE_BG);
    stroke_r(painter, rect, 6, MENU_BORDER, 1.0);
    let msg_clip = painter.with_clip_rect(er(Rect::new(
        rect.x + 24.0,
        rect.y + 24.0,
        rect.w - 48.0,
        72.0,
    )));
    msg_clip.text(
        pos(rect.x + 24.0, rect.y + 44.0),
        Align2::LEFT_CENTER,
        &confirm.message,
        font_ui(13.0),
        col(PALETTE_FG),
    );
    for (choice, r) in app.confirm_button_rects() {
        let t = hover_t(painter, app, &Hit::ConfirmButton(choice));
        let (label, primary) = match choice {
            wencode_ide_core::app::ConfirmChoice::Save => ("保存", true),
            wencode_ide_core::app::ConfirmChoice::DontSave => ("不保存", false),
            wencode_ide_core::app::ConfirmChoice::Cancel => ("取消", false),
        };
        if primary {
            fill_r(painter, r, 2, mix_color(BUTTON_BG, BUTTON_HOVER, t));
            painter.text(
                pos(r.x + r.w / 2.0, r.y + r.h / 2.0),
                Align2::CENTER_CENTER,
                label,
                font_ui(13.0),
                col(BUTTON_FG),
            );
        } else {
            fill_r(
                painter,
                r,
                2,
                mix_color(BUTTON_SECONDARY_BG, BUTTON_SECONDARY_HOVER, t),
            );
            painter.text(
                pos(r.x + r.w / 2.0, r.y + r.h / 2.0),
                Align2::CENTER_CENTER,
                label,
                font_ui(13.0),
                col(PALETTE_FG),
            );
        }
    }
}
fn draw_about(painter: &Painter, app: &IdeApp, appear: f32) {
    if appear <= 0.001 {
        return;
    }
    let mut scrim = painter.clone();
    scrim.set_opacity(scrim.opacity() * appear);
    fill(
        &scrim,
        Rect::new(0.0, 0.0, app.width, app.height),
        MODAL_SCRIM,
    );
    let rect = about_rect(&app.layout);
    let popup = overlay_painter(
        painter,
        "about",
        pos(rect.x, rect.y),
        appear,
        0.96,
        -6.0,
    );
    let painter = &popup;
    soft_shadow(painter, rect, 6);
    fill_r(painter, rect, 6, PALETTE_BG);
    stroke_r(painter, rect, 6, MENU_BORDER, 1.0);
    painter.text(
        pos(rect.x + 28.0, rect.y + 38.0),
        Align2::LEFT_CENTER,
        "WenCode",
        font_ui(20.0),
        col(SIDEBAR_HEADER_FG),
    );
    painter.text(
        pos(rect.x + 28.0, rect.y + 62.0),
        Align2::LEFT_CENTER,
        "版本 0.1.0 · 原生跨平台 IDE 主界面",
        font_ui(12.0),
        col(TEXT_MUTED),
    );
    let lines = [
        ("界面", "Rust + eframe/egui（GPU 自绘，Windows / Linux / macOS 同一套代码）"),
        ("高亮", "syntect（TextMate 语法 + VS Code Dark Modern 配色）"),
        ("图标", "VS Code Codicon 图标字体（MIT）"),
        ("Webview", "crates/webview-*（WebView2 / WebKitGTK / WKWebView / CEF）"),
    ];
    let mut y = rect.y + 98.0;
    for (key, value) in lines {
        icons::draw(
            painter,
            IconKind::Check,
            Rect::new(rect.x + 28.0, y - 7.0, 14.0, 14.0),
            col(ACCENT),
            col(PALETTE_BG),
        );
        painter.text(
            pos(rect.x + 50.0, y),
            Align2::LEFT_CENTER,
            key,
            font_bold(12.0),
            col(rgb(0xE0, 0xE0, 0xE0)),
        );
        let clip = painter.with_clip_rect(er(Rect::new(
            rect.x + 104.0,
            y - 10.0,
            rect.w - 104.0 - 24.0,
            20.0,
        )));
        clip.text(
            pos(rect.x + 104.0, y),
            Align2::LEFT_CENTER,
            value,
            font_ui(12.0),
            col(PALETTE_FG),
        );
        y += 26.0;
    }
    fill(
        painter,
        Rect::new(rect.x + 20.0, rect.bottom() - 44.0, rect.w - 40.0, 1.0),
        MENU_SEPARATOR,
    );
    painter.text(
        pos(rect.x + 28.0, rect.bottom() - 22.0),
        Align2::LEFT_CENTER,
        "点击任意位置或按 Esc 关闭",
        font_ui(11.0),
        col(TEXT_MUTED),
    );
}

/// 编辑器内查找 / 替换浮层。`appear` 为淡入进度（0..=1）。
fn draw_find_widget(painter: &Painter, app: &IdeApp, appear: f32) {
    // 关闭时 `app.find.open` 立即变为 false，但仍需在“退场”动画期间继续绘制，
    // 否则浮层会瞬间消失，淡出过程不可见。
    if app.active_tab.is_none() || appear <= 0.001 {
        return;
    }
    let mut faded = painter.clone();
    faded.set_opacity(faded.opacity() * appear);
    let painter = &faded;
    let f = &app.find;
    let fl = find_layout(app.layout.editor, f.show_replace);
    let panel_bg = PANEL_BG;
    soft_shadow(painter, fl.rect, 4);
    fill_r(painter, fl.rect, 4, panel_bg);
    stroke_r(painter, fl.rect, 4, MENU_BORDER, 1.0);

    // 展开 / 收起替换行
    let toggle_hover = hover_t(painter, app, &Hit::FindToggleReplace);
    fill_r_t(painter, fl.toggle_replace, 4, SECTION_HOVER, toggle_hover);
    icons::draw(
        painter,
        if f.show_replace {
            IconKind::ChevronDown
        } else {
            IconKind::ChevronRight
        },
        icon_rect(fl.toggle_replace, 14.0),
        col(mix_color(SIDEBAR_FG, rgb(0xE0, 0xE0, 0xE0), toggle_hover)),
        col(panel_bg),
    );

    // 查找输入框 + 右侧匹配计数
    let count = if f.query.is_empty() {
        None
    } else if f.matches.is_empty() {
        Some(("无结果".to_string(), TEXT_MUTED))
    } else {
        let cur = f.current.unwrap_or(0) + 1;
        Some((format!("{cur} / {}", f.matches.len()), TEXT_MUTED))
    };
    draw_find_input(
        painter,
        fl.find_input,
        &f.query,
        "查找",
        f.focus == FindFocus::Query,
        app.blink_on,
        count,
    );

    // 区分大小写 / 全词匹配
    draw_find_toggle(
        painter,
        fl.case_toggle,
        "Aa",
        f.case_sensitive,
        hover_t(painter, app, &Hit::FindCaseToggle),
    );
    draw_find_toggle(
        painter,
        fl.word_toggle,
        "ab",
        f.whole_word,
        hover_t(painter, app, &Hit::FindWordToggle),
    );

    // 上一个 / 下一个 / 关闭
    let prev_hover = hover_t(painter, app, &Hit::FindPrev);
    fill_r_t(painter, fl.prev, 4, SECTION_HOVER, prev_hover);
    icons::draw(
        painter,
        IconKind::ChevronUp,
        icon_rect(fl.prev, 15.0),
        col(mix_color(SIDEBAR_FG, rgb(0xE0, 0xE0, 0xE0), prev_hover)),
        col(panel_bg),
    );
    let next_hover = hover_t(painter, app, &Hit::FindNext);
    fill_r_t(painter, fl.next, 4, SECTION_HOVER, next_hover);
    icons::draw(
        painter,
        IconKind::ChevronDown,
        icon_rect(fl.next, 15.0),
        col(mix_color(SIDEBAR_FG, rgb(0xE0, 0xE0, 0xE0), next_hover)),
        col(panel_bg),
    );
    let close_hover = hover_t(painter, app, &Hit::FindClose);
    fill_r_t(painter, fl.close, 4, SECTION_HOVER, close_hover);
    icons::draw(
        painter,
        IconKind::Close,
        icon_rect(fl.close, 14.0),
        col(mix_color(SIDEBAR_FG, rgb(0xE0, 0xE0, 0xE0), close_hover)),
        col(panel_bg),
    );

    // 替换行
    if let Some(replace_input) = fl.replace_input {
        draw_find_input(
            painter,
            replace_input,
            &f.replacement,
            "替换",
            f.focus == FindFocus::Replace,
            app.blink_on,
            None,
        );
        let enabled = !f.matches.is_empty();
        if let Some(r) = fl.replace_one {
            draw_find_button(
                painter,
                r,
                "替换",
                hovered(app, &Hit::FindReplaceOne),
                enabled,
            );
        }
        if let Some(r) = fl.replace_all {
            draw_find_button(
                painter,
                r,
                "全部替换",
                hovered(app, &Hit::FindReplaceAll),
                enabled,
            );
        }
    }
}

/// 查找 / 替换输入框（带占位文字、闪烁光标与右侧提示文本）。
#[allow(clippy::too_many_arguments)]
fn draw_find_input(
    painter: &Painter,
    rect: Rect,
    value: &str,
    placeholder: &str,
    focused: bool,
    blink_on: bool,
    right_text: Option<(String, u32)>,
) {
    fill_r(painter, rect, 2, INPUT_BG);
    let focus_t = painter.ctx().animate_bool_with_time(
        egui::Id::new((
            "wv-find-input-focus",
            rect.x.to_bits(),
            rect.y.to_bits(),
            rect.w.to_bits(),
        )),
        focused,
        0.12,
    );
    stroke_r(
        painter,
        rect,
        2,
        mix_color(INPUT_BORDER, INPUT_FOCUS_BORDER, focus_t),
        1.0,
    );
    let cy = rect.y + rect.h / 2.0;
    let text_x = rect.x + 8.0;
    let right_w = right_text
        .as_ref()
        .map(|(t, _)| estimate_text_width(t, 11.0) + 14.0)
        .unwrap_or(4.0);
    let text_right = rect.right() - right_w;
    let view_w = (text_right - text_x - 2.0).max(0.0);
    let caret = caret_alpha(
        painter,
        ("find-input", rect.x.to_bits(), rect.y.to_bits()),
        focused && blink_on,
    );
    if value.is_empty() {
        if caret > 0.001 {
            fill_t(painter, Rect::new(text_x, cy - 8.0, 1.5, 16.0), INPUT_FG, caret);
        }
        let clip = painter.with_clip_rect(er(Rect::new(
            rect.x + 4.0,
            rect.y,
            view_w + 6.0,
            rect.h,
        )));
        clip.text(
            pos(text_x + 2.0, cy),
            Align2::LEFT_CENTER,
            placeholder,
            font_ui(12.0),
            col(INPUT_PLACEHOLDER),
        );
    } else {
        let clip = painter.with_clip_rect(er(Rect::new(
            rect.x + 4.0,
            rect.y + 2.0,
            view_w + 2.0,
            rect.h - 4.0,
        )));
        let galley = clip.layout_no_wrap(value.to_string(), font_ui(12.5), col(INPUT_FG));
        let w = galley.size().x;
        let gh = galley.size().y;
        let overflow = w > view_w;
        let x = if overflow && focused {
            text_x - (w - view_w)
        } else {
            text_x
        };
        clip.galley(pos(x, cy - gh / 2.0), galley, col(INPUT_FG));
        if caret > 0.001 {
            let cx = if overflow { text_x + view_w } else { text_x + w };
            fill_t(
                &clip,
                Rect::new(cx + 1.0, cy - 8.0, 1.5, 16.0),
                INPUT_FG,
                caret,
            );
        }
    }
    if let Some((label, color)) = right_text {
        let w = estimate_text_width(&label, 11.0);
        painter.text(
            pos(rect.right() - w - 8.0, cy),
            Align2::LEFT_CENTER,
            label,
            font_ui(11.0),
            col(color),
        );
    }
}

/// 查找选项开关（Aa / ab）。
fn draw_find_toggle(painter: &Painter, rect: Rect, label: &str, active: bool, hover: f32) {
    let a = active_t(painter, ("find-toggle", label), active, 0.12);
    fill_r_t(painter, rect, 2, LIST_FOCUSED, a);
    fill_r_t(painter, rect, 2, LIST_HOVER, hover * (1.0 - a));
    stroke_r_t(painter, rect, 2, INPUT_FOCUS_BORDER, 1.0, a);
    let cy = rect.y + rect.h / 2.0;
    painter.text(
        pos(rect.x + rect.w / 2.0, cy - 0.5),
        Align2::CENTER_CENTER,
        label,
        font_bold(11.0),
        col(mix_color(SIDEBAR_FG, BUTTON_FG, a)),
    );
    if label == "ab" {
        fill(
            painter,
            Rect::new(rect.x + 5.0, cy + 6.0, rect.w - 10.0, 1.0),
            mix_color(SIDEBAR_FG, BUTTON_FG, a),
        );
    }
}

/// 替换 / 全部替换按钮。
fn draw_find_button(painter: &Painter, rect: Rect, label: &str, hover: bool, enabled: bool) {
    let t = painter.ctx().animate_bool_with_time(
        egui::Id::new((
            "wv-find-button",
            rect.x.to_bits(),
            rect.y.to_bits(),
            label,
        )),
        hover && enabled,
        0.10,
    );
    let bg = if !enabled {
        WIDGET_BG
    } else {
        mix_color(BUTTON_SECONDARY_BG, BUTTON_HOVER, t)
    };
    fill_r(painter, rect, 2, bg);
    painter.text(
        pos(rect.x + rect.w / 2.0, rect.y + rect.h / 2.0),
        Align2::CENTER_CENTER,
        label,
        font_ui(12.0),
        col(if enabled { BUTTON_FG } else { TEXT_DIM }),
    );
}
