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

/// 在测试中同步处理工作区后台任务，模拟平台层把结果回传给应用。
fn pump_workspace_effects(app: &mut IdeApp, mut effects: Vec<Effect>) -> Vec<Effect> {
    let mut rest = Vec::new();
    loop {
        let mut next = Vec::new();
        for effect in effects.drain(..) {
            match effect {
                Effect::WorkspaceOpen { path, request_id } => {
                    let result = crate::workspace::Workspace::open(&path);
                    next.extend(app.handle(InputEvent::WorkspaceOpened {
                        request_id,
                        path,
                        result,
                    }));
                }
                Effect::WorkspaceSearch {
                    root,
                    query,
                    case_sensitive,
                    max_matches,
                    request_id,
                } => {
                    let outcome = crate::workspace::search_workspace(
                        &root,
                        &query,
                        case_sensitive,
                        max_matches,
                    );
                    next.extend(app.handle(InputEvent::WorkspaceSearchDone {
                        request_id,
                        query,
                        case_sensitive,
                        outcome,
                    }));
                }
                Effect::WorkspaceRefresh {
                    root,
                    expanded,
                    request_id,
                } => {
                    let result = crate::workspace::Workspace::open(&root).map(|mut ws| {
                        for path in expanded {
                            ws.expand_dir(&path);
                        }
                        ws
                    });
                    next.extend(app.handle(InputEvent::WorkspaceRefreshed { request_id, result }));
                }
                other => rest.push(other),
            }
        }
        if next.is_empty() {
            break;
        }
        effects = next;
    }
    rest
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
    let effects = app.open_folder(root);
    pump_workspace_effects(&mut app, effects);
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
    let effects = app.open_folder(root);
    pump_workspace_effects(&mut app, effects);
    key(&mut app, Key::Letter('F'), true, true);
    assert_eq!(app.sidebar_view, SidebarView::Search);
    assert!(app.search.focused);
    let effects = app.handle(InputEvent::Text("hello".into()));
    pump_workspace_effects(&mut app, effects);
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
    assert_eq!(app.terminal_menu_items().len(), TERMINAL_MENU_ACTIONS.len());
    assert!(app.terminal_menu_enabled(TerminalMenuAction::Copy));
    assert!(app.terminal_menu_enabled(TerminalMenuAction::Paste));
    assert!(app.terminal_menu_enabled(TerminalMenuAction::SelectAll));
    assert!(app.terminal_menu_enabled(TerminalMenuAction::ClearSelection));
    assert!(app.terminal_menu_enabled(TerminalMenuAction::ClearTerminal));
    assert!(app.terminal_menu_enabled(TerminalMenuAction::RestartTerminal));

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
