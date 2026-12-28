impl IdeApp {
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

}
