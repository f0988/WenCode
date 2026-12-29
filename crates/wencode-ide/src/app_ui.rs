//! eframe 应用外壳：窗口输入 → 核心 [`InputEvent`] → 执行 [`Effect`] → 绘制界面。

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use eframe::egui::{
    self, CursorIcon, PointerButton, Pos2, ResizeDirection, ViewportCommand,
};
use egui_notify::{Anchor, Toasts};
use notify::Watcher as _;
use portable_pty::{
    native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtyPair, PtySize,
};
use wencode_ide_core::app::{
    CursorKind, DragState, Effect, IdeApp, InputEvent, Key, Modifiers, MouseButton, ToastKind,
    TOAST_DURATION_MS,
};
use wencode_ide_core::commands::menus;
use wencode_ide_core::layout::{menu_title_rects, title_bar_controls};
use wencode_ide_core::theme::{EDITOR_FONT_SIZE, EDITOR_LINE_HEIGHT};
use wencode_ide_core::workspace::{search_workspace_with_options, SearchOutcome};

use crate::fonts;
use crate::render;

/// 终端后台线程发回 UI 线程的事件。
enum TerminalEvent {
    /// PTY 输出字节。
    Output(Vec<u8>),
    /// 子进程退出（退出码）。
    Exited(Option<i32>),
    /// 读写 / 启动错误。
    Error(String),
}

/// 终端 PTY 运行时（仅存在于 egui 平台层）。
struct TerminalRuntime {
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    rx: Receiver<TerminalEvent>,
    killer: Box<dyn ChildKiller + Send + Sync>,
}

impl Drop for TerminalRuntime {
    fn drop(&mut self) {
        // 面板重建 / 关闭终端时结束后台 shell，避免残留孤儿进程。
        let _ = self.killer.kill();
    }
}

/// Node 扩展宿主发回 UI 线程的事件。
enum ExtensionEvent {
    /// 标准输出字节（JSON-RPC 帧的任意分片）。
    Output(Vec<u8>),
    /// 标准错误字节；Node 宿主把 console 日志也写到这里。
    Stderr(Vec<u8>),
    /// 读写管道等传输错误。
    Error(String),
    /// 标准输出已到 EOF；待进程退出后用 try_wait 收取状态。
    Eof,
}

/// 扩展宿主子进程与它的 stdio 后台线程。
struct ExtensionRuntime {
    child: Child,
    stdin_tx: mpsc::Sender<Vec<u8>>,
    rx: Receiver<ExtensionEvent>,
    stdout_closed: bool,
}

impl Drop for ExtensionRuntime {
    fn drop(&mut self) {
        // 重启 / 退出时结束后台 Node 进程，避免残留孤儿进程。
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// 后台全文搜索发回 UI 线程的事件。
enum SearchEvent {
    /// 搜索完成（成功或错误）。
    Done {
        request_id: u64,
        query: String,
        outcome: Result<SearchOutcome, String>,
    },
}

/// 后台全文搜索运行时。
struct SearchRuntime {
    rx: Receiver<SearchEvent>,
    cancel: Arc<AtomicBool>,
}

impl Drop for SearchRuntime {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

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
    /// 当前 Node 扩展宿主运行时（未启动或已失败时为 None）。
    extension_runtime: Option<ExtensionRuntime>,
    /// 最近一次启动宿主时使用的工作区根目录，用于检测工作区切换。
    extension_workspace: Option<PathBuf>,
    /// 当前终端 PTY 运行时（未打开或已失败时为 None）。
    terminal_runtime: Option<TerminalRuntime>,
    /// 当前后台全文搜索运行时。
    search_runtime: Option<SearchRuntime>,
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
        let extension_workspace = app.workspace.as_ref().map(|w| w.root.clone());
        let mut ready = Self {
            app,
            metrics_initialized: false,
            last_mouse: None,
            last_click: None,
            toasts,
            watcher: None,
            watched_root: None,
            last_fs_refresh_ms: 0,
            extension_runtime: None,
            extension_workspace,
            terminal_runtime: None,
            search_runtime: None,
        };
        let mut effects = Vec::new();
        ready.app.start_extensions(&mut effects);
        ready.apply_effects(&cc.egui_ctx, effects);
        ready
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

    /// 取出后台终端线程已到达的事件并喂回核心状态机。
    fn drain_terminal_events(&mut self, ctx: &egui::Context) {
        let mut events = Vec::new();
        if let Some(rt) = &self.terminal_runtime {
            while let Ok(ev) = rt.rx.try_recv() {
                events.push(ev);
            }
        }
        if events.is_empty() {
            return;
        }
        for ev in events {
            let input = match ev {
                TerminalEvent::Output(bytes) => InputEvent::TerminalOutput(bytes),
                TerminalEvent::Exited(code) => InputEvent::TerminalExited(code),
                TerminalEvent::Error(err) => InputEvent::TerminalError(err),
            };
            let fx = self.app.handle(input);
            self.apply_effects(ctx, fx);
        }
        ctx.request_repaint();
    }


    /// 取出后台全文搜索结果并喂回核心状态机。
    fn drain_search_events(&mut self, ctx: &egui::Context) {
        let mut events = Vec::new();
        if let Some(rt) = &self.search_runtime {
            while let Ok(ev) = rt.rx.try_recv() {
                events.push(ev);
            }
        }
        if events.is_empty() {
            return;
        }
        for ev in events {
            match ev {
                SearchEvent::Done {
                    request_id,
                    query,
                    outcome,
                } => {
                    let fx = self.app.handle(InputEvent::WorkspaceSearchDone {
                        request_id,
                        query,
                        outcome,
                    });
                    self.apply_effects(ctx, fx);
                }
            }
        }
        ctx.request_repaint();
    }

    /// 收取扩展宿主 stdio 事件，并在标准输出 EOF 后确认进程退出状态。
    fn drain_extension_events(&mut self, ctx: &egui::Context) {
        let mut events = Vec::new();
        if let Some(rt) = &self.extension_runtime {
            while let Ok(ev) = rt.rx.try_recv() {
                events.push(ev);
            }
        }

        let mut transport_error: Option<String> = None;
        let mut saw_eof = false;
        for ev in events {
            match ev {
                ExtensionEvent::Output(bytes) => self.on_host_bytes(ctx, &bytes),
                ExtensionEvent::Stderr(bytes) => {
                    let text = String::from_utf8_lossy(&bytes);
                    for line in text.lines() {
                        let line = line.trim_end();
                        if !line.is_empty() {
                            self.app.log(format!("[扩展宿主 stderr] {line}"));
                        }
                    }
                }
                ExtensionEvent::Error(err) => {
                    if transport_error.is_none() {
                        transport_error = Some(err);
                    }
                }
                ExtensionEvent::Eof => saw_eof = true,
            }
        }

        if let Some(err) = transport_error {
            self.extension_runtime = None;
            let fx = self.app.handle(InputEvent::ExtensionHostError(err));
            self.apply_effects(ctx, fx);
            return;
        }
        if saw_eof {
            if let Some(rt) = &mut self.extension_runtime {
                rt.stdout_closed = true;
            }
        }

        let mut exit_code: Option<Option<i32>> = None;
        let mut wait_error: Option<String> = None;
        let mut still_running = false;
        if let Some(rt) = &mut self.extension_runtime {
            if rt.stdout_closed {
                match rt.child.try_wait() {
                    Ok(Some(status)) => exit_code = Some(status.code()),
                    Ok(None) => still_running = true,
                    Err(err) => wait_error = Some(format!("等待扩展宿主进程失败：{err}")),
                }
            }
        }
        if let Some(err) = wait_error {
            self.extension_runtime = None;
            let fx = self.app.handle(InputEvent::ExtensionHostError(err));
            self.apply_effects(ctx, fx);
        } else if let Some(code) = exit_code {
            // 先释放运行时（此时进程已经退出），再喂给核心状态机。
            self.extension_runtime = None;
            let fx = self.app.handle(InputEvent::ExtensionHostExited(code));
            self.apply_effects(ctx, fx);
        } else if still_running {
            // stdout 已关闭但进程尚未被回收；下一帧用 try_wait 再确认。
            ctx.request_repaint_after(Duration::from_millis(25));
        }
    }

    /// 工作区根目录变化后重启宿主，让它加载新工作区的扩展目录。
    fn sync_extension_workspace(&mut self, ctx: &egui::Context) {
        let root = self.app.workspace.as_ref().map(|w| w.root.clone());
        if self.extension_workspace == root {
            return;
        }
        self.extension_workspace = root;
        let mut effects = Vec::new();
        self.app.restart_extensions(&mut effects);
        self.apply_effects(ctx, effects);
    }

    fn apply_effects(&mut self, ctx: &egui::Context, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                Effect::SetClipboard(text) => ctx.copy_text(text),
                Effect::RequestPaste => {
                    // 由 egui-winit 读取系统剪贴板，下一帧作为 Event::Paste 回传。
                    ctx.send_viewport_cmd(ViewportCommand::RequestPaste);
                }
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
                Effect::ExtensionHostStart => {
                    // 重试 / 重启时先释放旧运行时（Drop 会结束旧 Node 进程）。
                    self.extension_runtime = None;
                    let workspace = self.app.workspace.as_ref().map(|w| w.root.clone());
                    match spawn_extension_host(workspace, ctx.clone()) {
                        Ok(rt) => {
                            self.extension_runtime = Some(rt);
                            ctx.request_repaint();
                        }
                        Err(err) => {
                            let fx = self.app.handle(InputEvent::ExtensionHostError(err));
                            self.apply_effects(ctx, fx);
                        }
                    }
                }
                Effect::HostSend(frame) => {
                    let mut failure: Option<String> = None;
                    if let Some(rt) = &self.extension_runtime {
                        if rt.stdin_tx.send(frame).is_err() {
                            failure = Some("扩展宿主标准输入已关闭".to_string());
                        }
                    } else {
                        // 启动失败已经通过 ExtensionHostError 报给用户；这里只记录不重复弹错。
                        self.app.log("[扩展宿主] 宿主未运行，忽略待发送请求".to_string());
                    }
                    if let Some(err) = failure {
                        self.extension_runtime = None;
                        let fx = self.app.handle(InputEvent::ExtensionHostError(err));
                        self.apply_effects(ctx, fx);
                    }
                    ctx.request_repaint();
                }
                Effect::TerminalSpawn { cols, rows, cwd } => {
                    // 先释放旧运行时（Drop 会结束旧 shell），再启动新 PTY。
                    self.terminal_runtime = None;
                    match spawn_terminal(cols, rows, cwd, ctx.clone()) {
                        Ok(rt) => {
                            self.terminal_runtime = Some(rt);
                            ctx.request_repaint();
                        }
                        Err(err) => {
                            let fx = self.app.handle(InputEvent::TerminalError(err));
                            self.apply_effects(ctx, fx);
                        }
                    }
                }
                Effect::TerminalWrite(bytes) => {
                    let mut failure: Option<String> = None;
                    if let Some(rt) = self.terminal_runtime.as_mut() {
                        if let Err(err) = rt
                            .writer
                            .write_all(&bytes)
                            .and_then(|_| rt.writer.flush())
                        {
                            failure = Some(format!("写入终端失败：{err}"));
                        }
                    } else {
                        failure = Some("终端进程尚未启动".to_string());
                    }
                    if let Some(err) = failure {
                        let fx = self.app.handle(InputEvent::TerminalError(err));
                        self.apply_effects(ctx, fx);
                    }
                }
                Effect::TerminalResize { cols, rows } => {
                    let mut failure: Option<String> = None;
                    if let Some(rt) = self.terminal_runtime.as_mut() {
                        let size = PtySize {
                            rows,
                            cols,
                            pixel_width: 0,
                            pixel_height: 0,
                        };
                        if let Err(err) = rt.master.resize(size) {
                            failure = Some(format!("调整终端尺寸失败：{err}"));
                        }
                    }
                    if let Some(err) = failure {
                        let fx = self.app.handle(InputEvent::TerminalError(err));
                        self.apply_effects(ctx, fx);
                    }
                }
                Effect::WorkspaceSearch {
                    root,
                    options,
                    request_id,
                } => {
                    // 取消上一次搜索并启动新线程，结果通过 mpsc 回到 UI 线程。
                    self.search_runtime = None;
                    let cancel = Arc::new(AtomicBool::new(false));
                    let cancel_thread = cancel.clone();
                    let (tx, rx) = mpsc::channel();
                    let query_event = options.query.clone();
                    let query_thread = options.query.clone();
                    let spawned = thread::Builder::new()
                        .name("wencode-search".to_string())
                        .spawn(move || {
                            let mut options = options;
                            options.query = query_thread;
                            let outcome =
                                search_workspace_with_options(&root, &options, &cancel_thread);
                            let _ = tx.send(SearchEvent::Done {
                                request_id,
                                query: options.query,
                                outcome,
                            });
                        });
                    match spawned {
                        Ok(_) => {
                            self.search_runtime = Some(SearchRuntime { rx, cancel });
                            ctx.request_repaint();
                        }
                        Err(err) => {
                            let fx = self.app.handle(InputEvent::WorkspaceSearchDone {
                                request_id,
                                query: query_event,
                                outcome: Err(format!("无法启动搜索线程：{err}")),
                            });
                            self.apply_effects(ctx, fx);
                        }
                    }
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
        // 先处理上一帧之后到达的终端输出 / 退出事件。
        self.drain_terminal_events(ctx);
        // 扩展宿主由后台线程推送数据；stdout 字节先送入 JSON-RPC 解码器。
        self.drain_extension_events(ctx);
        // 后台全文搜索结果。
        self.drain_search_events(ctx);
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
        let (
            primary_pressed,
            primary_released,
            middle_pressed,
            middle_released,
            secondary_pressed,
            secondary_released,
            mods_now,
        ) = ctx.input(|i| {
            (
                i.pointer.primary_pressed(),
                i.pointer.primary_released(),
                i.pointer.button_pressed(PointerButton::Middle),
                i.pointer.button_released(PointerButton::Middle),
                i.pointer.button_pressed(PointerButton::Secondary),
                i.pointer.button_released(PointerButton::Secondary),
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
        if !edge_resizing && (primary_pressed || middle_pressed || secondary_pressed) {
            if let Some(pos) = pointer_pos {
                let button = if primary_pressed {
                    MouseButton::Left
                } else if middle_pressed {
                    MouseButton::Middle
                } else {
                    MouseButton::Right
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
        if primary_released || middle_released || secondary_released {
            if let Some(pos) = pointer_pos {
                let button = if primary_released {
                    MouseButton::Left
                } else if middle_released {
                    MouseButton::Middle
                } else {
                    MouseButton::Right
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
                // egui-winit 会把 Ctrl+C / Ctrl+X（以及 Ctrl+Insert）直接拦截成 Copy / Cut，
                // 不再发出按键事件；这里还原成 Ctrl+C / Ctrl+X，供编辑器和终端统一处理。
                egui::Event::Copy => {
                    events.push(InputEvent::Key {
                        key: Key::Letter('C'),
                        modifiers: Modifiers {
                            ctrl: true,
                            shift: mods_now.shift,
                            alt: false,
                        },
                    });
                }
                egui::Event::Cut => {
                    events.push(InputEvent::Key {
                        key: Key::Letter('X'),
                        modifiers: Modifiers {
                            ctrl: true,
                            shift: false,
                            alt: false,
                        },
                    });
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

        // 本轮事件可能刚启动终端；立即再收取一次首批输出。
        self.drain_terminal_events(ctx);
        self.drain_extension_events(ctx);
        // 打开 / 切换工作区后需要带上新的 --workspace 重启宿主。
        self.sync_extension_workspace(ctx);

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
                DragState::TerminalSelect { .. } => CursorKind::Text,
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

        // 定时唤醒：终端拖选时高频驱动边缘自动滚动，其余情况按光标闪烁节奏。
        let wait = if matches!(
            self.app.drag,
            Some(DragState::TerminalSelect { .. })
        ) {
            30
        } else {
            self.app.ms_until_next_tick()
        };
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

/// 选择平台默认 shell：Windows 优先 Windows PowerShell，Unix 使用 `$SHELL`。
#[cfg(windows)]
fn default_shell() -> (String, Vec<String>) {
    if let Ok(windir) = std::env::var("WINDIR") {
        let ps = PathBuf::from(&windir)
            .join("System32")
            .join("WindowsPowerShell")
            .join("v1.0")
            .join("powershell.exe");
        if ps.is_file() {
            return (
                ps.to_string_lossy().into_owned(),
                vec!["-NoLogo".to_string()],
            );
        }
    }
    let comspec = std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".to_string());
    (comspec, Vec::new())
}

#[cfg(not(windows))]
fn default_shell() -> (String, Vec<String>) {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_string());
    (shell, Vec::new())
}

/// 启动 PTY 子进程并创建后台读取 / 等待 / 写回通道。
fn spawn_terminal(
    cols: u16,
    rows: u16,
    cwd: Option<PathBuf>,
    ctx: egui::Context,
) -> Result<TerminalRuntime, String> {
    let pty_system = native_pty_system();
    let size = PtySize {
        rows: rows.max(1),
        cols: cols.max(2),
        pixel_width: 0,
        pixel_height: 12,
    };
    let PtyPair { slave, master } = pty_system
        .openpty(size)
        .map_err(|err| format!("无法创建伪终端：{err}"))?;

    let (program, args) = default_shell();
    let mut cmd = CommandBuilder::new(program);
    for arg in args {
        cmd.arg(arg);
    }
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    if let Some(dir) = cwd {
        if dir.is_dir() {
            cmd.cwd(dir);
        }
    }

    let mut child = slave
        .spawn_command(cmd)
        .map_err(|err| format!("无法启动终端 shell：{err}"))?;
    // 子进程已继承 slave，父进程立即释放 slave，避免 PTY 永不关闭。
    drop(slave);

    let writer = master
        .take_writer()
        .map_err(|err| format!("无法获取终端写入端：{err}"))?;
    let mut reader = master
        .try_clone_reader()
        .map_err(|err| format!("无法获取终端读取端：{err}"))?;
    let killer = child.clone_killer();

    let (tx, rx) = mpsc::channel::<TerminalEvent>();

    let tx_reader = tx.clone();
    let ctx_reader = ctx.clone();
    thread::Builder::new()
        .name("wencode-terminal-reader".to_string())
        .spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if tx_reader
                            .send(TerminalEvent::Output(buf[..n].to_vec()))
                            .is_err()
                        {
                            break;
                        }
                        ctx_reader.request_repaint();
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(err) => {
                        let _ = tx_reader.send(TerminalEvent::Error(format!(
                            "读取终端输出失败：{err}"
                        )));
                        ctx_reader.request_repaint();
                        break;
                    }
                }
            }
        })
        .map_err(|err| format!("无法创建终端读取线程：{err}"))?;

    let tx_wait = tx;
    let ctx_wait = ctx;
    thread::Builder::new()
        .name("wencode-terminal-wait".to_string())
        .spawn(move || {
            match child.wait() {
                Ok(status) => {
                    let code = status.exit_code() as i32;
                    let _ = tx_wait.send(TerminalEvent::Exited(Some(code)));
                }
                Err(err) => {
                    let _ = tx_wait.send(TerminalEvent::Error(format!(
                        "等待终端进程失败：{err}"
                    )));
                }
            }
            ctx_wait.request_repaint();
        })
        .map_err(|err| format!("无法创建终端等待线程：{err}"))?;

    Ok(TerminalRuntime {
        master,
        writer,
        rx,
        killer,
    })
}

/// 查找 Node 扩展宿主脚本：显式环境变量、当前目录、可执行文件祖先、源码工作区。
fn locate_extension_host() -> Option<PathBuf> {
    let relative = PathBuf::from("extension-host").join("src").join("extension-host.js");
    if let Some(path) = std::env::var_os("WENCODE_EXTENSION_HOST") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }
    let mut candidates = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join(&relative));
    }
    if let Ok(exe) = std::env::current_exe() {
        for ancestor in exe.ancestors().skip(1).take(6) {
            candidates.push(ancestor.join(&relative));
        }
    }
    candidates.push(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(&relative),
    );
    candidates.into_iter().find(|path| path.is_file())
}

/// 启动 Node 扩展宿主：写入线程负责 stdin，两个读取线程分别处理 stdout 与 stderr。
fn spawn_extension_host(
    workspace: Option<PathBuf>,
    ctx: egui::Context,
) -> Result<ExtensionRuntime, String> {
    let script = locate_extension_host().ok_or_else(|| {
        "找不到扩展宿主脚本 extension-host/src/extension-host.js；请在工作区运行，\
         或设置 WENCODE_EXTENSION_HOST 指向脚本"
            .to_string()
    })?;
    let node = std::env::var_os("WENCODE_NODE")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("node"));
    let mut command = Command::new(&node);
    command.arg(&script);
    if let Some(root) = workspace {
        command.arg("--workspace").arg(root);
    }
    if let Some(dirs) = std::env::var_os("WENCODE_EXTENSIONS_DIRS") {
        for dir in std::env::split_paths(&dirs) {
            if !dir.as_os_str().is_empty() {
                command.arg("--extensions-dir").arg(dir);
            }
        }
    }
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command.spawn().map_err(|err| {
        format!(
            "无法启动 Node 扩展宿主（{}）：{err}",
            node.to_string_lossy()
        )
    })?;
    let Some(stdin) = child.stdin.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err("扩展宿主标准输入管道不可用".to_string());
    };
    let Some(mut stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err("扩展宿主标准输出管道不可用".to_string());
    };
    let Some(mut stderr) = child.stderr.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err("扩展宿主标准错误管道不可用".to_string());
    };

    let (tx, rx) = mpsc::channel::<ExtensionEvent>();
    let (stdin_tx, stdin_rx) = mpsc::channel::<Vec<u8>>();

    let tx_out = tx.clone();
    let ctx_out = ctx.clone();
    let out_thread = thread::Builder::new()
        .name("wencode-extension-stdout".to_string())
        .spawn(move || {
            let mut buf = [0u8; 8192];
            loop {
                match stdout.read(&mut buf) {
                    Ok(0) => {
                        let _ = tx_out.send(ExtensionEvent::Eof);
                        ctx_out.request_repaint();
                        break;
                    }
                    Ok(n) => {
                        if tx_out
                            .send(ExtensionEvent::Output(buf[..n].to_vec()))
                            .is_err()
                        {
                            break;
                        }
                        ctx_out.request_repaint();
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(err) => {
                        let _ = tx_out.send(ExtensionEvent::Error(format!(
                            "读取扩展宿主输出失败：{err}"
                        )));
                        ctx_out.request_repaint();
                        break;
                    }
                }
            }
        });
    if let Err(err) = out_thread {
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!("无法创建扩展宿主输出线程：{err}"));
    }

    let tx_err = tx.clone();
    let ctx_err = ctx.clone();
    let err_thread = thread::Builder::new()
        .name("wencode-extension-stderr".to_string())
        .spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                match stderr.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if tx_err
                            .send(ExtensionEvent::Stderr(buf[..n].to_vec()))
                            .is_err()
                        {
                            break;
                        }
                        ctx_err.request_repaint();
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
        });
    if let Err(err) = err_thread {
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!("无法创建扩展宿主错误输出线程：{err}"));
    }

    let tx_writer = tx.clone();
    let ctx_writer = ctx.clone();
    let writer_thread = thread::Builder::new()
        .name("wencode-extension-stdin".to_string())
        .spawn(move || {
            let mut stdin = stdin;
            for frame in stdin_rx {
                if let Err(err) = stdin.write_all(&frame).and_then(|_| stdin.flush()) {
                    let _ = tx_writer.send(ExtensionEvent::Error(format!(
                        "写入扩展宿主标准输入失败：{err}"
                    )));
                    ctx_writer.request_repaint();
                    break;
                }
            }
            // 发送端全部释放或写入失败后关闭管道，让 Node 进程感知 EOF 并退出。
        });
    if let Err(err) = writer_thread {
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!("无法创建扩展宿主输入线程：{err}"));
    }
    drop(tx);
    Ok(ExtensionRuntime {
        child,
        stdin_tx,
        rx,
        stdout_closed: false,
    })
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
