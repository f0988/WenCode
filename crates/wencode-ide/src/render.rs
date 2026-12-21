//! 界面绘制：把 [`IdeApp`] 的公开状态按 VS Code Dark Modern 风格逐区域画出来。
//!
//! 所有坐标都来自 `wencode-ide-core` 的布局函数（与命中测试共用同一套几何），
//! 因此“画在哪里”和“点在哪里”严格一致。

use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, Painter, Pos2, Rect as ERect, Stroke, StrokeKind,
};

use wencode_ide_core::app::{
    ConfirmState, DragState, EditorGeometry, EditorTab, FindFocus, Hit, IdeApp, PaletteMode,
    PaletteState, PanelTab, SidebarView, StatusItem, TitleAction, WelcomeAction, WindowControl,
};
use wencode_ide_core::commands::{menus, MenuEntry};
use wencode_ide_core::document::prefix_units;
use wencode_ide_core::layout::*;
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

/// 圆角悬停背景：命中时填充，否则不画。
fn hover_bg(p: &Painter, rect: Rect, radius: u8, active: bool, color: u32) {
    if active {
        fill_r(p, rect, radius, color);
    }
}

// ------------------------------------------------------------------ 入口

/// 绘制整个界面。
pub fn draw(painter: &Painter, app: &IdeApp, maximized: bool) {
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
        draw_menu(painter, app, open);
    }
    if let Some(palette) = &app.palette {
        draw_palette(painter, app, palette);
    }
    if let Some(confirm) = &app.confirm {
        draw_confirm(painter, app, confirm);
    }
    if app.about_visible {
        draw_about(painter, app);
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
        let is_hover = hovered(app, &Hit::MenuBarItem(i));
        let item_rect = Rect::new(r.x, r.y + 4.0, r.w, r.h - 8.0);
        if is_open {
            fill_r(painter, item_rect, 4, TITLE_BAR_ACTIVE);
        } else if is_hover {
            fill_r(painter, item_rect, 4, TITLE_BAR_HOVER);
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
        let is_hover = hovered(app, &Hit::TitleAction(action));
        let hit_rect = Rect::new(rect.x + 2.0, rect.y + 4.0, rect.w - 4.0, rect.h - 8.0);
        hover_bg(painter, hit_rect, 4, is_hover, TITLE_BAR_HOVER);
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
        let is_hover = hovered(app, &Hit::WindowControl(control));
        let is_close = control == WindowControl::Close;
        if is_hover {
            if is_close {
                fill(painter, rect, CLOSE_HOVER_BG);
            } else {
                fill(painter, rect, TITLE_BAR_HOVER);
            }
        }
        let fg = if is_close && is_hover {
            CLOSE_HOVER_FG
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
        let is_hover = hovered(app, &Hit::ActivityBarItem(*view));
        if active {
            // 左侧通高指示条（与 VS Code 一致，无圆角）
            fill(painter, Rect::new(ab.x, r.y, 2.0, r.h), ACTIVITY_BAR_INDICATOR);
        }
        let color = if active || is_hover {
            ACTIVITY_BAR_ACTIVE
        } else {
            ACTIVITY_BAR_FG
        };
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
        let is_hover = hovered(app, &hit);
        let color = if is_hover {
            ACTIVITY_BAR_ACTIVE
        } else {
            ACTIVITY_BAR_FG
        };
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
    if hovered(app, &Hit::ExplorerAction) {
        fill_r(painter, more, 4, SECTION_HOVER);
    }
    icons::draw(
        painter,
        IconKind::More,
        icon_rect(more, 16.0),
        col(SIDEBAR_HEADER_FG),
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
    if is_hover {
        fill(painter, rect, SECTION_HOVER);
    }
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
    // “打开的编辑器”
    if el.open_header.h > 0.0 {
        draw_section_header(
            painter,
            el.open_header,
            "打开的编辑器",
            app.explorer.open_editors_expanded,
            hovered(app, &Hit::SidebarSection(wencode_ide_core::app::SidebarSection::OpenEditors)),
        );
    }
    let clip = painter.with_clip_rect(er(Rect::new(
        sidebar.x,
        el.open_header.bottom(),
        sidebar.w,
        (sidebar.bottom() - el.open_header.bottom()).max(0.0),
    )));
    for (i, r) in el.open_rows.iter().enumerate() {
        if r.bottom() > sidebar.bottom() + 1.0 {
            break;
        }
        let Some(tab) = app.tabs.get(i) else {
            break;
        };
        let active = app.active_tab == Some(i);
        let row_hover = hovered(app, &Hit::OpenEditorsRow(i));
        let close_hover = hovered(app, &Hit::OpenEditorsClose(i));
        let row_rect = r;
        if active {
            fill(&clip, *row_rect, LIST_FOCUSED);
        } else if row_hover {
            fill(&clip, *row_rect, LIST_HOVER);
        }
        draw_file_icon(
            &clip,
            tab.doc.path.as_deref(),
            Rect::new(r.x + 12.0, r.y + 3.0, 16.0, 16.0),
            SIDEBAR_FG,
        );
        let label_clip = clip.with_clip_rect(er(Rect::new(
            r.x + 32.0,
            r.y,
            (r.w - 60.0).max(0.0),
            r.h,
        )));
        label_clip.text(
            pos(r.x + 32.0, r.y + r.h / 2.0),
            Align2::LEFT_CENTER,
            &tab.doc.title,
            font_ui(13.0),
            col(SIDEBAR_FG),
        );
        let close = Rect::new(r.right() - 26.0, r.y + 3.0, 18.0, 18.0);
        if close_hover {
            fill_r(&clip, close, 4, SECTION_HOVER);
        }
        if tab.doc.modified && !close_hover {
            clip.circle_filled(
                pos(close.x + close.w / 2.0, close.y + close.h / 2.0),
                3.5,
                col(SIDEBAR_FG),
            );
        } else if close_hover || row_hover || active {
            icons::draw(
                &clip,
                IconKind::Close,
                icon_rect(close, 13.0),
                col(SIDEBAR_FG),
                col(LIST_ACTIVE),
            );
        }
    }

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
            let is_hover = hovered(app, &Hit::ExplorerOpenFolderButton);
            fill_r(
                painter,
                btn,
                2,
                if is_hover { BUTTON_HOVER } else { BUTTON_BG },
            );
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
        let row_hover = hovered(app, &Hit::ExplorerRow(i));
        let selected = app.explorer.selected.as_deref() == Some(row.path.as_path());
        let row_rect = r;
        if selected {
            fill(&rows_clip, row_rect, LIST_FOCUSED);
        } else if row_hover {
            fill(&rows_clip, row_rect, LIST_HOVER);
        }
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
    let color = if active { SCROLLBAR_HOVER } else { SCROLLBAR };
    fill_r(
        painter,
        Rect::new(track.right() - 9.0, ty, 6.0, thumb_h),
        0,
        color,
    );
}

fn draw_search(painter: &Painter, app: &IdeApp, sidebar: Rect) {
    let input = search_input_rect(sidebar);
    fill_r(painter, input, 2, INPUT_BG);
    if app.search.focused {
        stroke_r(painter, input, 2, INPUT_FOCUS_BORDER, 1.0);
    } else {
        stroke_r(painter, input, 2, INPUT_BORDER, 1.0);
    }
    let cy = input.y + input.h / 2.0;
    let text_x = input.x + 10.0;
    let has_query = !app.search.query.is_empty();
    let text_right = if has_query { input.right() - 28.0 } else { input.right() - 8.0 };
    if !has_query {
        painter.text(
            pos(text_x, cy),
            Align2::LEFT_CENTER,
            "搜索",
            font_ui(13.0),
            col(INPUT_PLACEHOLDER),
        );
    } else {
        let clip = painter.with_clip_rect(er(Rect::new(
            input.x + 6.0,
            input.y + 2.0,
            (text_right - input.x - 6.0).max(0.0),
            input.h - 4.0,
        )));
        let galley = clip.layout_no_wrap(app.search.query.clone(), font_ui(13.0), col(INPUT_FG));
        let w = galley.size().x;
        let gh = galley.size().y;
        clip.galley(pos(text_x, cy - gh / 2.0), galley, col(INPUT_FG));
        if app.search.focused && app.blink_on {
            fill(&clip, Rect::new(text_x + w + 1.0, cy - 8.0, 1.5, 16.0), INPUT_FG);
        }
        let clear = search_clear_rect(sidebar);
        let clear_hover = hovered(app, &Hit::SearchClear);
        if clear_hover {
            fill_r(painter, clear, 4, SECTION_HOVER);
        }
        icons::draw(
            painter,
            IconKind::Close,
            icon_rect(clear, 13.0),
            col(if clear_hover { rgb(0xE0, 0xE0, 0xE0) } else { TEXT_MUTED }),
            col(INPUT_BG),
        );
    }

    // 区分大小写切换按钮 + 结果统计
    let toggle = search_case_toggle_rect(sidebar);
    let toggle_hover = hovered(app, &Hit::SearchCaseToggle);
    if app.search.case_sensitive {
        fill_r(painter, toggle, 2, LIST_FOCUSED);
        stroke_r(painter, toggle, 2, INPUT_FOCUS_BORDER, 1.0);
    } else if toggle_hover {
        fill_r(painter, toggle, 2, LIST_HOVER);
    }
    painter.text(
        pos(toggle.x + toggle.w / 2.0, toggle.y + toggle.h / 2.0),
        Align2::CENTER_CENTER,
        "Aa",
        font_bold(11.0),
        col(if app.search.case_sensitive { BUTTON_FG } else { SIDEBAR_FG }),
    );
    let summary = if !has_query {
        "输入以在工作区中搜索".to_string()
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
        let sx = toggle.right() + 8.0;
        let clip = painter.with_clip_rect(er(Rect::new(
            sx,
            toggle.y,
            (sidebar.right() - 8.0 - sx).max(0.0),
            toggle.h,
        )));
        clip.text(
            pos(sx, toggle.y + toggle.h / 2.0),
            Align2::LEFT_CENTER,
            summary,
            font_ui(11.0),
            col(TEXT_MUTED),
        );
    }

    let rows_top = input.bottom() + SEARCH_RESULTS_OFFSET;
    if app.search.searched && app.search.groups.is_empty() && has_query {
        painter.text(
            pos(sidebar.x + 16.0, rows_top + 12.0),
            Align2::LEFT_CENTER,
            "未找到结果",
            font_ui(13.0),
            col(TEXT_MUTED),
        );
        return;
    }
    if !has_query || !app.search.searched {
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
                let is_hover = hovered(app, &Hit::SearchFileRow(row.group));
                if is_hover {
                    fill(&rows_clip, row.rect, LIST_HOVER);
                }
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
                let is_hover = hovered(
                    app,
                    &Hit::SearchMatchRow {
                        file: row.group,
                        matcher: mi,
                    },
                );
                if is_hover {
                    fill(&rows_clip, row.rect, LIST_HOVER);
                }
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
    let _ = app;
    let items = [
        ("Rust 语言基础", "内置 · 语法高亮由 syntect 提供", "R", rgb(0xDE, 0xA5, 0x84)),
        ("中文语言包", "内置 · 界面文案与输入法支持", "中", rgb(0x4E, 0xC9, 0xB0)),
        ("Webview 兼容层", "内置 · 与 webview-* 子系统对接", "W", rgb(0x37, 0x94, 0xFF)),
    ];
    let clip = painter.with_clip_rect(er(sidebar));
    let mut y = sidebar.y + SIDEBAR_HEADER_HEIGHT + 10.0;
    for (name, desc, glyph, color) in items {
        let icon = Rect::new(sidebar.x + 14.0, y + 8.0, 36.0, 36.0);
        fill_r(&clip, icon, 2, ICON_TILE_BG);
        clip.text(
            pos(icon.x + icon.w / 2.0, icon.y + icon.h / 2.0),
            Align2::CENTER_CENTER,
            glyph,
            font_bold(15.0),
            col(color),
        );
        let text_clip = clip.with_clip_rect(er(Rect::new(
            icon.right() + 10.0,
            y + 4.0,
            (sidebar.right() - 12.0 - (icon.right() + 10.0)).max(0.0),
            44.0,
        )));
        text_clip.text(
            pos(icon.right() + 10.0, y + 14.0),
            Align2::LEFT_CENTER,
            name,
            font_bold(13.0),
            col(SIDEBAR_FG),
        );
        text_clip.text(
            pos(icon.right() + 10.0, y + 32.0),
            Align2::LEFT_CENTER,
            desc,
            font_ui(12.0),
            col(TEXT_MUTED),
        );
        y += 58.0;
    }
}

// ------------------------------------------------------------------ 编辑器区域

fn draw_editor_area(painter: &Painter, app: &IdeApp) {
    let area = app.layout.editor_area;
    fill(painter, area, EDITOR_BG);
    draw_tab_bar(painter, app);
    draw_breadcrumb(painter, app);
    draw_editor_content(painter, app);
    draw_find_widget(painter, app);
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
        let tab_hover = hovered(app, &Hit::Tab { index: i });
        let close_hover = hovered(app, &Hit::TabClose { index: i });
        let tab_rect = tr.rect;
        let bg = if active {
            TAB_ACTIVE_BG
        } else if tab_hover {
            TAB_HOVER_BG
        } else {
            TAB_INACTIVE_BG
        };
        fill(&tabs_clip, tab_rect, bg);
        if active {
            fill(
                &tabs_clip,
                Rect::new(tab_rect.x, tab_rect.y, tab_rect.w, 2.0),
                TAB_ACTIVE_BORDER_TOP,
            );
        } else {
            fill(
                &tabs_clip,
                Rect::new(tab_rect.right() - 1.0, tab_rect.y + 5.0, 1.0, tab_rect.h - 10.0),
                TAB_SEPARATOR,
            );
        }
        let fg = if active {
            TAB_ACTIVE_FG
        } else {
            TAB_INACTIVE_FG
        };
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
        if close_hover {
            fill_r(&tabs_clip, close, 4, TITLE_BAR_HOVER);
        }
        if tab.doc.modified && !close_hover {
            tabs_clip.circle_filled(
                pos(close.x + close.w / 2.0, close.y + close.h / 2.0),
                3.5,
                col(fg),
            );
        } else if active || tab_hover || close_hover {
            icons::draw(
                &tabs_clip,
                IconKind::Close,
                icon_rect(close, 14.0),
                col(fg),
                col(bg),
            );
        }
    }
    // 右侧更多操作
    let more = Rect::new(limit, tab_bar.y, TAB_ACTIONS_WIDTH, tab_bar.h);
    if hovered(app, &Hit::EditorMore) {
        fill_r(
            painter,
            Rect::new(more.x + 4.0, more.y + 6.0, more.w - 8.0, more.h - 12.0),
            4,
            TITLE_BAR_HOVER,
        );
    }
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
    let total = tab.doc.lines.len();
    let first = geo.first_line.min(total.saturating_sub(1));
    let last = (first + geo.visible_lines + 1).min(total);
    let selection = tab.doc.selection_range();
    let show_caret = app.blink_on;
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
        let prefix = prefix_units(line_text, TAB_SIZE);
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
            font_mono(EDITOR_FONT_SIZE),
            col(ln_color),
        );

        // 文本
        draw_editor_line(painter, &clip, &geo, tab, line_idx, y, line_text, &prefix);

        // 光标
        if show_caret && line_idx == tab.doc.cursor.line {
            let col = tab.doc.cursor.col.min(char_count);
            let cx = geo.text_left + prefix[col] * geo.char_width;
            if cx >= geo.text_left - 1.0 && cx <= geo.text_right {
                fill(
                    &clip,
                    Rect::new(cx, y + 2.0, 2.0, geo.line_height - 4.0),
                    CURSOR,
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
        let color = if active { SCROLLBAR_HOVER } else { SCROLLBAR };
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
    let font = font_mono(EDITOR_FONT_SIZE);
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
    let total = tab.doc.lines.len();
    if total == 0 || m.h < 8.0 {
        return;
    }
    let line_step = (m.h / total as f32).min(3.0);
    let draw_every = if line_step < 0.75 {
        (0.75 / line_step).ceil() as usize
    } else {
        1
    };
    let effective_step = (line_step * draw_every as f32).max(1.0).min(3.0);
    let mm_cw = (m.w - 12.0) / 92.0;
    let mut y = m.y + 2.0;
    let mut li = 0usize;
    while li < total && y < m.bottom() {
        let line_text = tab.doc.line(li);
        let chars: Vec<char> = line_text.chars().take(92).collect();
        if !chars.is_empty() {
            let tokens = tab.highlight.tokens(li);
            let mut col_idx = 0usize;
            let run = |from: usize, to: usize, color: Color32, out: &Painter| {
                if to <= from {
                    return;
                }
                let x0 = m.x + 6.0 + from as f32 * mm_cw;
                let x1 = (m.x + 6.0 + to as f32 * mm_cw).min(m.right() - 2.0);
                if x1 > x0 {
                    out.rect_filled(
                        ERect::from_min_max(pos(x0, y), pos(x1, y + effective_step.min(2.0))),
                        0.0,
                        color,
                    );
                }
            };
            for tok in tokens {
                let ts = tok.start.min(chars.len());
                let te = (tok.start + tok.len).min(chars.len());
                if ts > col_idx {
                    run(col_idx, ts, Color32::from_rgba_unmultiplied(0xD4, 0xD4, 0xD4, 140), &clip);
                }
                let from = ts.max(col_idx);
                if te > from {
                    let color = Color32::from_rgba_unmultiplied(
                        ((tok.color >> 16) & 0xFF) as u8,
                        ((tok.color >> 8) & 0xFF) as u8,
                        (tok.color & 0xFF) as u8,
                        190,
                    );
                    run(from, te, color, &clip);
                }
                col_idx = col_idx.max(te);
            }
            if col_idx < chars.len() {
                run(
                    col_idx,
                    chars.len(),
                    Color32::from_rgba_unmultiplied(0xD4, 0xD4, 0xD4, 140),
                    &clip,
                );
            }
        }
        li += draw_every;
        y += effective_step;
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
        let is_hover = hovered(app, &Hit::WelcomeAction(*action));
        let (label, icon) = match action {
            WelcomeAction::NewFile => ("新建文件", IconKind::NewFile),
            WelcomeAction::OpenFile => ("打开文件...", IconKind::GoToFile),
            WelcomeAction::OpenFolder => ("打开文件夹...", IconKind::FolderOpen),
            WelcomeAction::Recent(_) => continue,
        };
        if is_hover {
            fill_r(&clip, *rect, 2, LIST_HOVER);
        }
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
        let is_hover = hovered(app, &Hit::WelcomeAction(WelcomeAction::Recent(*idx)));
        if is_hover {
            fill_r(&clip, *rect, 2, LIST_HOVER);
        }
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
        let is_hover = hovered(app, &Hit::PanelTab(tab));
        let fg = if active {
            PANEL_TAB_ACTIVE_FG
        } else if is_hover {
            PANEL_TAB_ACTIVE_FG
        } else {
            PANEL_TAB_FG
        };
        if is_hover && !active {
            fill(painter, *r, SECTION_HOVER);
        }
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
        if active {
            fill(
                painter,
                Rect::new(r.x, r.bottom() - 1.0, r.w, 1.0),
                PANEL_TAB_ACTIVE_BORDER,
            );
        }
    }
    let close = panel_close_rect(header);
    let maximize = panel_maximize_rect(header);
    for (rect, hit, icon) in [
        (maximize, Hit::PanelMaximize, IconKind::ChevronUp),
        (close, Hit::PanelClose, IconKind::Close),
    ] {
        if hovered(app, &hit) {
            fill_r(painter, rect, 4, TITLE_BAR_HOVER);
        }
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
        PanelTab::Terminal => {
            let mut y = body.y + 10.0;
            let lines: [(&str, u32); 3] = [
                ("WenCode 集成终端（占位）", TERMINAL_FG),
                (
                    "当前版本优先实现主界面外壳；终端进程接入将在后续版本提供。",
                    TEXT_MUTED,
                ),
                (
                    "提示：在资源管理器中打开文件夹，在编辑器中按 Ctrl+` 切换本面板。",
                    TEXT_MUTED,
                ),
            ];
            for (line, color) in lines {
                clip.text(
                    pos(body.x + 16.0, y + 9.0),
                    Align2::LEFT_CENTER,
                    line,
                    font_mono(13.0),
                    col(color),
                );
                y += 22.0;
            }
            let prompt = match &app.workspace {
                Some(ws) => format!("PS {}>", ws.root.display()),
                None => "PS>".to_string(),
            };
            clip.text(
                pos(body.x + 16.0, y + 9.0),
                Align2::LEFT_CENTER,
                prompt,
                font_mono(13.0),
                col(TERMINAL_PROMPT),
            );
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
        let is_hover = hovered(app, &Hit::StatusBar(*item));
        if is_hover {
            fill(painter, *r, STATUS_BAR_HOVER);
        }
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

fn draw_menu(painter: &Painter, app: &IdeApp, open: usize) {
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
                let is_hover = hovered(app, &Hit::MenuItem { menu: open, item: i });
                if is_hover {
                    fill(painter, r, MENU_SELECTION);
                }
                painter.text(
                    pos(r.x + 12.0, r.y + r.h / 2.0),
                    Align2::LEFT_CENTER,
                    *label,
                    font_ui(13.0),
                    col(if is_hover {
                        rgb(0xFF, 0xFF, 0xFF)
                    } else {
                        MENU_FG
                    }),
                );
                if !shortcut.is_empty() {
                    painter.text(
                        pos(r.right() - 12.0, r.y + r.h / 2.0),
                        Align2::RIGHT_CENTER,
                        *shortcut,
                        font_ui(12.0),
                        col(if is_hover {
                            rgb(0xFF, 0xFF, 0xFF)
                        } else {
                            MENU_SHORTCUT_FG
                        }),
                    );
                }
                y += MENU_ITEM_HEIGHT;
            }
        }
    }
}
fn draw_palette(painter: &Painter, app: &IdeApp, p: &PaletteState) {
    let rows = p.items.len().min(PALETTE_MAX_VISIBLE).max(1);
    let rect = palette_rect(&app.layout, rows);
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
    if p.mode == PaletteMode::Commands {
        painter.text(
            pos(text_x, cy),
            Align2::LEFT_CENTER,
            ">",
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
        let placeholder = if p.mode == PaletteMode::Commands {
            "输入命令名称进行搜索"
        } else {
            "按文件名搜索"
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
        if app.blink_on {
            fill(
                &clip,
                Rect::new(text_x + w + 1.0, cy - 8.0, 1.5, 16.0),
                PALETTE_FG,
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
        let is_hover = hovered(app, &Hit::PaletteItem { index: idx });
        if selected {
            fill(painter, r, PALETTE_SELECTION);
        } else if is_hover {
            fill(painter, r, LIST_HOVER);
        }
        let mut x = r.x + 12.0;
        if p.mode == PaletteMode::Files {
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
fn draw_confirm(painter: &Painter, app: &IdeApp, confirm: &ConfirmState) {
    fill(
        painter,
        Rect::new(0.0, 0.0, app.width, app.height),
        MODAL_SCRIM,
    );
    let rect = confirm_rect(&app.layout);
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
        let is_hover = hovered(app, &Hit::ConfirmButton(choice));
        let (label, primary) = match choice {
            wencode_ide_core::app::ConfirmChoice::Save => ("保存", true),
            wencode_ide_core::app::ConfirmChoice::DontSave => ("不保存", false),
            wencode_ide_core::app::ConfirmChoice::Cancel => ("取消", false),
        };
        if primary {
            fill_r(painter, r, 2, if is_hover { BUTTON_HOVER } else { BUTTON_BG });
            painter.text(
                pos(r.x + r.w / 2.0, r.y + r.h / 2.0),
                Align2::CENTER_CENTER,
                label,
                font_ui(13.0),
                col(BUTTON_FG),
            );
        } else {
            fill_r(painter, r, 2, if is_hover { BUTTON_SECONDARY_HOVER } else { BUTTON_SECONDARY_BG });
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
fn draw_about(painter: &Painter, app: &IdeApp) {
    fill(
        painter,
        Rect::new(0.0, 0.0, app.width, app.height),
        MODAL_SCRIM,
    );
    let rect = about_rect(&app.layout);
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

/// 编辑器内查找 / 替换浮层。
fn draw_find_widget(painter: &Painter, app: &IdeApp) {
    if !app.find.open || app.active_tab.is_none() {
        return;
    }
    let f = &app.find;
    let fl = find_layout(app.layout.editor, f.show_replace);
    let panel_bg = PANEL_BG;
    soft_shadow(painter, fl.rect, 4);
    fill_r(painter, fl.rect, 4, panel_bg);
    stroke_r(painter, fl.rect, 4, MENU_BORDER, 1.0);

    // 展开 / 收起替换行
    let toggle_hover = hovered(app, &Hit::FindToggleReplace);
    if toggle_hover {
        fill_r(painter, fl.toggle_replace, 4, SECTION_HOVER);
    }
    icons::draw(
        painter,
        if f.show_replace {
            IconKind::ChevronDown
        } else {
            IconKind::ChevronRight
        },
        icon_rect(fl.toggle_replace, 14.0),
        col(if toggle_hover { rgb(0xE0, 0xE0, 0xE0) } else { SIDEBAR_FG }),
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
        hovered(app, &Hit::FindCaseToggle),
    );
    draw_find_toggle(
        painter,
        fl.word_toggle,
        "ab",
        f.whole_word,
        hovered(app, &Hit::FindWordToggle),
    );

    // 上一个 / 下一个 / 关闭
    let prev_hover = hovered(app, &Hit::FindPrev);
    if prev_hover {
        fill_r(painter, fl.prev, 4, SECTION_HOVER);
    }
    icons::draw(
        painter,
        IconKind::ChevronUp,
        icon_rect(fl.prev, 15.0),
        col(if prev_hover { rgb(0xE0, 0xE0, 0xE0) } else { SIDEBAR_FG }),
        col(panel_bg),
    );
    let next_hover = hovered(app, &Hit::FindNext);
    if next_hover {
        fill_r(painter, fl.next, 4, SECTION_HOVER);
    }
    icons::draw(
        painter,
        IconKind::ChevronDown,
        icon_rect(fl.next, 15.0),
        col(if next_hover { rgb(0xE0, 0xE0, 0xE0) } else { SIDEBAR_FG }),
        col(panel_bg),
    );
    let close_hover = hovered(app, &Hit::FindClose);
    if close_hover {
        fill_r(painter, fl.close, 4, SECTION_HOVER);
    }
    icons::draw(
        painter,
        IconKind::Close,
        icon_rect(fl.close, 14.0),
        col(if close_hover { rgb(0xE0, 0xE0, 0xE0) } else { SIDEBAR_FG }),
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
    if focused {
        stroke_r(painter, rect, 2, INPUT_FOCUS_BORDER, 1.0);
    } else {
        stroke_r(painter, rect, 2, INPUT_BORDER, 1.0);
    }
    let cy = rect.y + rect.h / 2.0;
    let text_x = rect.x + 8.0;
    let right_w = right_text
        .as_ref()
        .map(|(t, _)| estimate_text_width(t, 11.0) + 14.0)
        .unwrap_or(4.0);
    let text_right = rect.right() - right_w;
    let view_w = (text_right - text_x - 2.0).max(0.0);
    if value.is_empty() {
        if focused && blink_on {
            fill(painter, Rect::new(text_x, cy - 8.0, 1.5, 16.0), INPUT_FG);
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
        if focused && blink_on {
            let cx = if overflow { text_x + view_w } else { text_x + w };
            fill(&clip, Rect::new(cx + 1.0, cy - 8.0, 1.5, 16.0), INPUT_FG);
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
fn draw_find_toggle(painter: &Painter, rect: Rect, label: &str, active: bool, hover: bool) {
    if active {
        fill_r(painter, rect, 2, LIST_FOCUSED);
        stroke_r(painter, rect, 2, INPUT_FOCUS_BORDER, 1.0);
    } else if hover {
        fill_r(painter, rect, 2, LIST_HOVER);
    }
    let cy = rect.y + rect.h / 2.0;
    painter.text(
        pos(rect.x + rect.w / 2.0, cy - 0.5),
        Align2::CENTER_CENTER,
        label,
        font_bold(11.0),
        col(if active { BUTTON_FG } else { SIDEBAR_FG }),
    );
    if label == "ab" {
        fill(
            painter,
            Rect::new(rect.x + 5.0, cy + 6.0, rect.w - 10.0, 1.0),
            if active { BUTTON_FG } else { SIDEBAR_FG },
        );
    }
}

/// 替换 / 全部替换按钮。
fn draw_find_button(painter: &Painter, rect: Rect, label: &str, hover: bool, enabled: bool) {
    let bg = if !enabled {
        WIDGET_BG
    } else if hover {
        BUTTON_HOVER
    } else {
        BUTTON_SECONDARY_BG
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
