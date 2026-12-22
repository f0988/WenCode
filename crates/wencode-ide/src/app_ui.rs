//! eframe 应用外壳：窗口输入 → 核心 [`InputEvent`] → 执行 [`Effect`] → 绘制界面。

use std::path::PathBuf;
use std::time::Duration;

use eframe::egui::{
    self, CursorIcon, PointerButton, Pos2, ResizeDirection, ViewportCommand,
};
use egui_notify::{Anchor, Toasts};
use notify::Watcher as _;
use wencode_ide_core::app::{
    CursorKind, DragState, Effect, IdeApp, InputEvent, Key, Modifiers, MouseButton, ToastKind,
    TOAST_DURATION_MS,
};
use wencode_ide_core::commands::menus;
use wencode_ide_core::layout::{menu_title_rects, title_bar_controls};
use wencode_ide_core::theme::{EDITOR_FONT_SIZE, EDITOR_LINE_HEIGHT};

use crate::fonts;
use crate::render;

/// 工作区文件监视句柄（`notify` 跨平台文件监视）。
struct WatchHandle {
    _watcher: notify::RecommendedWatcher,
    rx: std::sync::mpsc::Receiver<()>,
}

/// WenCode 主窗口应用。
pub struct WenCodeApp {
    app: IdeApp,
    metrics_initialized: bool,
    last_mouse: Option<(f32, f32)>,
    last_click: Option<(f32, f32, u64, u8, MouseButton)>,
    toasts: Toasts,
    watcher: Option<WatchHandle>,
    watched_root: Option<PathBuf>,
    last_fs_refresh_ms: u64,
    /// 待发给扩展宿主的 JSON-RPC 帧（平台层接入 stdio 后直接冲刷）。
    host_outbox: Vec<Vec<u8>>,
}

impl WenCodeApp {
    /// 创建应用：安装字体、测量等宽字符宽度、按需打开初始文件夹 / 文件。
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        workspace: Option<PathBuf>,
        file: Option<PathBuf>,
    ) -> Self {
        fonts::install(&cc.egui_ctx);
        cc.egui_ctx.set_visuals(egui::Visuals::dark());
        let mut app = IdeApp::new(1440.0, 900.0);
        if let Some(ws) = workspace {
            let _ = app.open_folder(&ws);
        }
        if let Some(file) = file {
            let _ = app.open_file(&file, None, None);
        }
        let toasts = Toasts::default()
            .with_anchor(Anchor::BottomRight)
            .with_margin(egui::vec2(16.0, 34.0))
            .with_spacing(8.0)
            .with_padding(egui::vec2(12.0, 10.0))
            .with_default_font(fonts::font_ui(12.5));
        Self {
            app,
            metrics_initialized: false,
            last_mouse: None,
            last_click: None,
            toasts,
            watcher: None,
            watched_root: None,
            last_fs_refresh_ms: 0,
            host_outbox: Vec::new(),
        }
    }

    /// 供平台层（宿主管道读取线程）喂入扩展宿主发来的字节。
    pub fn on_host_bytes(&mut self, ctx: &egui::Context, chunk: &[u8]) {
        let mut effects = Vec::new();
        self.app.on_host_bytes(chunk, &mut effects);
        self.apply_effects(ctx, effects);
    }

    /// 根据当前工作区创建 / 重建文件监视器（`notify` 库）。
    fn sync_watcher(&mut self) {
        let root = self.app.workspace.as_ref().map(|w| w.root.clone());
        if self.watched_root == root {
            return;
        }
        self.watcher = None;
        self.watched_root = root.clone();
        let Some(root) = root else {
            return;
        };
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let handler = move |res: notify::Result<notify::Event>| {
            if let Ok(event) = res {
                if !matches!(event.kind, notify::EventKind::Access(_)) {
                    let _ = tx.send(());
                }
            }
        };
        if let Ok(mut watcher) = notify::recommended_watcher(handler) {
            if watcher.watch(&root, notify::RecursiveMode::Recursive).is_ok() {
                self.watcher = Some(WatchHandle {
                    _watcher: watcher,
                    rx,
                });
            }
        }
    }

    fn next_click_count(&mut self, pos: Pos2, now_ms: u64, button: MouseButton) -> u8 {
        let clicks = match self.last_click {
            Some((lx, ly, t, count, btn))
                if btn == button
                    && now_ms.saturating_sub(t) < 500
                    && (pos.x - lx).abs() < 5.0
                    && (pos.y - ly).abs() < 5.0 =>
            {
                (count % 3) + 1
            }
            _ => 1,
        };
        self.last_click = Some((pos.x, pos.y, now_ms, clicks, button));
        clicks
    }

    fn apply_effects(&mut self, ctx: &egui::Context, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                Effect::SetClipboard(text) => ctx.copy_text(text),
                Effect::RequestOpenFile => {
                    if let Some(path) = rfd::FileDialog::new().set_title("打开文件").pick_file() {
                        let fx = self.app.open_file(&path, None, None);
                        self.apply_effects(ctx, fx);
                    }
                    ctx.request_repaint();
                }
                Effect::RequestOpenFolder => {
                    if let Some(dir) = rfd::FileDialog::new().set_title("打开文件夹").pick_folder() {
                        let fx = self.app.open_folder(&dir);
                        self.apply_effects(ctx, fx);
                    }
                    ctx.request_repaint();
                }
                Effect::RequestSaveAs(default_name) => {
                    if let Some(path) = rfd::FileDialog::new()
                        .set_title("另存为")
                        .set_file_name(&default_name)
                        .save_file()
                    {
                        let fx = self.app.save_active_as(&path);
                        self.apply_effects(ctx, fx);
                    }
                    ctx.request_repaint();
                }
                Effect::ToggleFullScreen => {
                    let cur = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                    ctx.send_viewport_cmd(ViewportCommand::Fullscreen(!cur));
                }
                Effect::MinimizeWindow => {
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                }
                Effect::ToggleMaximizeWindow => {
                    let cur = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                    ctx.send_viewport_cmd(ViewportCommand::Maximized(!cur));
                }
                Effect::HostSend(frame) => {
                    // 扩展宿主（webview-host）的标准输入管道尚未由平台层接入：
                    // 先缓存在发件箱中，传输层接好后直接冲刷 [`WenCodeApp::host_outbox`]。
                    self.host_outbox.push(frame);
                    ctx.request_repaint();
                }
                Effect::Exit => {
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
        }
    }
}

impl eframe::App for WenCodeApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // 首帧才能安全访问字体系统（egui 在第一次 run 之后才加载字体）。
        if !self.metrics_initialized {
            let char_width = fonts::measure_char_width(ctx, EDITOR_FONT_SIZE);
            self.app.set_metrics(char_width, EDITOR_LINE_HEIGHT);
            self.metrics_initialized = true;
        }
        let screen = ctx.screen_rect();
        let now_ms = (ctx.input(|i| i.time) * 1000.0).max(0.0) as u64;
        if (screen.width() - self.app.width).abs() > 0.01
            || (screen.height() - self.app.height).abs() > 0.01
        {
            let fx = self.app.handle(InputEvent::Resize {
                width: screen.width(),
                height: screen.height(),
            });
            self.apply_effects(ctx, fx);
        }

        let pointer_pos = ctx.input(|i| i.pointer.latest_pos());
        let (primary_pressed, primary_released, middle_pressed, middle_released, mods_now) =
            ctx.input(|i| {
                (
                    i.pointer.primary_pressed(),
                    i.pointer.primary_released(),
                    i.pointer.button_pressed(PointerButton::Middle),
                    i.pointer.button_released(PointerButton::Middle),
                    i.modifiers,
                )
            });
        let (maximized, fullscreen) = ctx.input(|i| {
            let vp = i.viewport();
            (
                vp.maximized.unwrap_or(false),
                vp.fullscreen.unwrap_or(false),
            )
        });

        // 窗口边缘拖拽调整大小（无边框窗口）
        let mut edge_resizing = false;
        if primary_pressed && !maximized && !fullscreen {
            if let Some(pos) = pointer_pos {
                if let Some(dir) = edge_resize_dir(pos, screen, 4.0) {
                    ctx.send_viewport_cmd(ViewportCommand::BeginResize(dir));
                    edge_resizing = true;
                }
            }
        }

        let mut events: Vec<InputEvent> = Vec::new();

        // 鼠标移动 / 离开
        if let Some(pos) = pointer_pos {
            if self.last_mouse != Some((pos.x, pos.y)) {
                self.last_mouse = Some((pos.x, pos.y));
                events.push(InputEvent::MouseMove {
                    x: pos.x,
                    y: pos.y,
                });
            }
        } else if self.last_mouse.is_some() {
            self.last_mouse = None;
            events.push(InputEvent::MouseLeave);
        }

        // 滚轮
        let scroll = ctx.input(|i| i.raw_scroll_delta);
        if scroll != egui::Vec2::ZERO && !edge_resizing {
            if let Some(pos) = pointer_pos {
                events.push(InputEvent::MouseWheel {
                    x: pos.x,
                    y: pos.y,
                    delta_y: scroll.y,
                    delta_x: scroll.x,
                    modifiers: convert_mods(mods_now),
                });
            }
        }

        // 鼠标按下 / 抬起
        if !edge_resizing && (primary_pressed || middle_pressed) {
            if let Some(pos) = pointer_pos {
                let button = if primary_pressed {
                    MouseButton::Left
                } else {
                    MouseButton::Middle
                };
                let clicks = self.next_click_count(pos, now_ms, button);
                events.push(InputEvent::MouseDown {
                    x: pos.x,
                    y: pos.y,
                    button,
                    modifiers: convert_mods(mods_now),
                    clicks,
                });
            }
        }
        if primary_released || middle_released {
            if let Some(pos) = pointer_pos {
                let button = if primary_released {
                    MouseButton::Left
                } else {
                    MouseButton::Middle
                };
                events.push(InputEvent::MouseUp {
                    x: pos.x,
                    y: pos.y,
                    button,
                    modifiers: convert_mods(mods_now),
                });
            }
        }

        // 键盘与文本
        let raw_events = ctx.input(|i| i.events.clone());
        for ev in &raw_events {
            match ev {
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => {
                    if let Some(k) = map_key(*key, modifiers) {
                        events.push(InputEvent::Key {
                            key: k,
                            modifiers: convert_mods(*modifiers),
                        });
                    }
                }
                egui::Event::Text(text) => {
                    if !mods_now.command && !mods_now.alt && !mods_now.ctrl {
                        events.push(InputEvent::Text(text.clone()));
                    }
                }
                egui::Event::Paste(text) => {
                    events.push(InputEvent::Paste(text.clone()));
                }
                egui::Event::Ime(egui::ImeEvent::Commit(text)) => {
                    events.push(InputEvent::Text(text.clone()));
                }
                _ => {}
            }
        }

        // 时钟
        events.push(InputEvent::Tick { now_ms });

        for ev in events {
            let fx = self.app.handle(ev);
            self.apply_effects(ctx, fx);
        }

        // 文件监视：磁盘变化后刷新工作区树与未修改的打开文件（节流 350ms）
        self.sync_watcher();
        let mut fs_changed = false;
        if let Some(watcher) = &self.watcher {
            while watcher.rx.try_recv().is_ok() {
                fs_changed = true;
            }
        }
        if fs_changed && now_ms.saturating_sub(self.last_fs_refresh_ms) > 350 {
            self.last_fs_refresh_ms = now_ms;
            self.app.refresh_from_disk();
        }

        // 待展示通知交给 egui-notify 渲染
        for toast in self.app.take_pending_toasts() {
            let t = match toast.kind {
                ToastKind::Error => self.toasts.error(toast.text),
                ToastKind::Info => self.toasts.info(toast.text),
            };
            t.duration(Some(Duration::from_millis(TOAST_DURATION_MS)));
            t.show_progress_bar(false);
            t.width(340.0);
        }

        // 光标形状
        let cursor = if let Some(drag) = &self.app.drag {
            match drag {
                DragState::SidebarResize => CursorKind::ResizeHorizontal,
                DragState::PanelResize => CursorKind::ResizeVertical,
                DragState::Select { .. } => CursorKind::Text,
                _ => CursorKind::Default,
            }
        } else if let Some(pos) = pointer_pos {
            self.app.hit_test(pos.x, pos.y).cursor()
        } else {
            CursorKind::Default
        };
        ctx.set_cursor_icon(map_cursor(cursor));

        // 绘制
        let app = &self.app;
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                // 标题栏拖拽区：菜单末尾到布局按钮之间
                let tb = app.layout.title_bar;
                let menus = menus();
                let titles: Vec<&str> = menus.iter().map(|m| m.title).collect();
                let menu_rects = menu_title_rects(tb, &titles);
                let (sb, _, _, _, _) = title_bar_controls(tb);
                let drag_left = menu_rects
                    .last()
                    .map(|r| r.right())
                    .unwrap_or(tb.x + 36.0)
                    + 6.0;
                let drag_right = sb.x - 6.0;
                if drag_right - drag_left > 20.0 && !maximized && !fullscreen {
                    let drag_rect = egui::Rect::from_min_max(
                        egui::pos2(drag_left, tb.y),
                        egui::pos2(drag_right, tb.bottom()),
                    );
                    let resp = ui.interact(
                        drag_rect,
                        egui::Id::new("wencode-title-drag"),
                        egui::Sense::click_and_drag(),
                    );
                    if resp.drag_started() {
                        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                    }
                    if resp.double_clicked() {
                        ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
                    }
                }
                render::draw(ui.painter(), app, maximized);
            });

        // 通知浮层（egui-notify）
        self.toasts.show(ctx);

        // 定时唤醒：光标闪烁
        let wait = self.app.ms_until_next_tick();
        ctx.request_repaint_after(Duration::from_millis(wait));
    }
}

fn convert_mods(m: egui::Modifiers) -> Modifiers {
    Modifiers {
        ctrl: m.command || m.ctrl,
        shift: m.shift,
        alt: m.alt,
    }
}

fn map_cursor(c: CursorKind) -> CursorIcon {
    match c {
        CursorKind::Text => CursorIcon::Text,
        CursorKind::ResizeHorizontal => CursorIcon::ResizeHorizontal,
        CursorKind::ResizeVertical => CursorIcon::ResizeVertical,
        CursorKind::PointingHand => CursorIcon::PointingHand,
        CursorKind::Default => CursorIcon::Default,
    }
}

fn map_key(key: egui::Key, m: &egui::Modifiers) -> Option<Key> {
    use egui::Key as K;
    let cmd = m.command || m.ctrl || m.alt;
    let mapped = match key {
        K::ArrowLeft => Key::Left,
        K::ArrowRight => Key::Right,
        K::ArrowUp => Key::Up,
        K::ArrowDown => Key::Down,
        K::Home => Key::Home,
        K::End => Key::End,
        K::PageUp => Key::PageUp,
        K::PageDown => Key::PageDown,
        K::Backspace => Key::Backspace,
        K::Delete => Key::Delete,
        K::Enter => Key::Enter,
        K::Tab => Key::Tab,
        K::Escape => Key::Escape,
        K::F1 => Key::F1,
        K::F3 => Key::F3,
        K::F5 => Key::F5,
        K::F11 => Key::F11,
        K::Backtick if m.command || m.ctrl => Key::Backquote,
        K::Slash if m.command || m.ctrl => Key::Slash,
        K::Equals if m.command || m.ctrl => Key::Equals,
        K::Minus if m.command || m.ctrl => Key::Minus,
        K::Num0 if m.command || m.ctrl => Key::Num0,
        K::A if cmd => Key::Letter('A'),
        K::B if cmd => Key::Letter('B'),
        K::C if cmd => Key::Letter('C'),
        K::D if cmd => Key::Letter('D'),
        K::E if cmd => Key::Letter('E'),
        K::F if cmd => Key::Letter('F'),
        K::G if cmd => Key::Letter('G'),
        K::H if cmd => Key::Letter('H'),
        K::I if cmd => Key::Letter('I'),
        K::J if cmd => Key::Letter('J'),
        K::K if cmd => Key::Letter('K'),
        K::L if cmd => Key::Letter('L'),
        K::M if cmd => Key::Letter('M'),
        K::N if cmd => Key::Letter('N'),
        K::O if cmd => Key::Letter('O'),
        K::P if cmd => Key::Letter('P'),
        K::Q if cmd => Key::Letter('Q'),
        K::R if cmd => Key::Letter('R'),
        K::S if cmd => Key::Letter('S'),
        K::T if cmd => Key::Letter('T'),
        K::U if cmd => Key::Letter('U'),
        K::V if cmd => Key::Letter('V'),
        K::W if cmd => Key::Letter('W'),
        K::X if cmd => Key::Letter('X'),
        K::Y if cmd => Key::Letter('Y'),
        K::Z if cmd => Key::Letter('Z'),
        _ => return None,
    };
    Some(mapped)
}

fn edge_resize_dir(pos: Pos2, rect: egui::Rect, margin: f32) -> Option<ResizeDirection> {
    let left = pos.x <= rect.left() + margin;
    let right = pos.x >= rect.right() - margin;
    let top = pos.y <= rect.top() + margin;
    let bottom = pos.y >= rect.bottom() - margin;
    match (left, right, top, bottom) {
        (true, _, true, _) => Some(ResizeDirection::NorthWest),
        (_, true, true, _) => Some(ResizeDirection::NorthEast),
        (true, _, _, true) => Some(ResizeDirection::SouthWest),
        (_, true, _, true) => Some(ResizeDirection::SouthEast),
        (true, _, _, _) => Some(ResizeDirection::West),
        (_, true, _, _) => Some(ResizeDirection::East),
        (_, _, true, _) => Some(ResizeDirection::North),
        (_, _, _, true) => Some(ResizeDirection::South),
        _ => None,
    }
}
