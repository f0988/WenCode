impl IdeApp {
    /// 执行命令。
    pub fn execute_command(&mut self, cmd: CommandId) -> Vec<Effect> {
        let mut effects = Vec::new();
        match cmd {
            CommandId::NewFile => self.new_file(),
            CommandId::OpenFile => effects.push(Effect::RequestOpenFile),
            CommandId::OpenFolder => effects.push(Effect::RequestOpenFolder),
            CommandId::Save => effects.extend(self.save_active()),
            CommandId::SaveAs => {
                if let Some(idx) = self.active_tab {
                    let name = self.tabs[idx].doc.title.clone();
                    effects.push(Effect::RequestSaveAs(name));
                }
            }
            CommandId::CloseTab => {
                if let Some(idx) = self.active_tab {
                    effects.extend(self.close_tab(idx));
                }
            }
            CommandId::Quit => effects.push(Effect::Exit),
            CommandId::Undo => {
                if let Some(idx) = self.active_tab {
                    if self.tabs[idx].doc.undo() {
                        self.after_undo_redo(idx);
                    }
                }
            }
            CommandId::Redo => {
                if let Some(idx) = self.active_tab {
                    if self.tabs[idx].doc.redo() {
                        self.after_undo_redo(idx);
                    }
                }
            }
            CommandId::Cut => {
                if let Some(idx) = self.active_tab {
                    if let Some(text) = self.tabs[idx].doc.cut() {
                        effects.push(Effect::SetClipboard(text));
                        self.after_edit(idx);
                    }
                }
            }
            CommandId::Copy => {
                if let Some(idx) = self.active_tab {
                    if let Some(text) = self.tabs[idx].doc.selected_text() {
                        effects.push(Effect::SetClipboard(text));
                    }
                }
            }
            CommandId::Paste => {}
            CommandId::SelectAll => {
                if let Some(idx) = self.active_tab {
                    self.tabs[idx].doc.select_all();
                    self.ensure_cursor_visible();
                }
            }
            CommandId::DeleteLine => {
                if let Some(idx) = self.active_tab {
                    if !self.tabs[idx].doc.read_only {
                        self.tabs[idx].doc.delete_line();
                        self.after_edit(idx);
                    }
                }
            }
            CommandId::Find => self.open_find(false),
            CommandId::Replace => self.open_find(true),
            CommandId::ShowCommands => self.open_palette(PaletteMode::Commands),
            CommandId::ShowFiles => self.open_palette(PaletteMode::Files),
            CommandId::FocusExplorer => {
                self.sidebar_visible = true;
                self.sidebar_view = SidebarView::Explorer;
                self.search.focused = false;
                self.terminal.focused = false;
            }
            CommandId::FocusSearch => {
                self.sidebar_visible = true;
                self.sidebar_view = SidebarView::Search;
                self.search.focused = true;
                self.terminal.focused = false;
                self.reset_blink();
            }
            CommandId::FocusSourceControl => {
                self.sidebar_visible = true;
                self.sidebar_view = SidebarView::SourceControl;
                self.search.focused = false;
                self.terminal.focused = false;
            }
            CommandId::FocusRunDebug => {
                self.sidebar_visible = true;
                self.sidebar_view = SidebarView::RunDebug;
                self.search.focused = false;
                self.terminal.focused = false;
            }
            CommandId::FocusExtensions => {
                self.sidebar_visible = true;
                self.sidebar_view = SidebarView::Extensions;
                self.search.focused = false;
                self.terminal.focused = false;
                self.refresh_extensions();
                // 第一次打开扩展侧边栏时向宿主询问能力，打通 IDE ⇄ 扩展宿主的通路。
                if !self.host.is_connected() {
                    effects.push(Effect::HostSend(self.host.frame_capabilities()));
                }
            }
            CommandId::RefreshExtensions => {
                self.refresh_extensions();
                self.toast_info(format!("已刷新扩展（{} 个）", self.extensions.installed.len()));
            }
            CommandId::ToggleSidebar => {
                self.sidebar_visible = !self.sidebar_visible;
            }
            CommandId::TogglePanel => {
                self.terminal_menu = None;
                self.panel_visible = !self.panel_visible;
                if self.panel_visible && self.panel_tab == PanelTab::Terminal {
                    self.terminal.focused = true;
                    self.search.focused = false;
                    self.find.focus = FindFocus::None;
                } else if !self.panel_visible {
                    self.terminal.focused = false;
                }
            }
            CommandId::ToggleTerminal => {
                self.terminal_menu = None;
                if self.panel_visible && self.panel_tab == PanelTab::Terminal {
                    self.panel_visible = false;
                    self.terminal.focused = false;
                } else {
                    self.panel_visible = true;
                    self.panel_tab = PanelTab::Terminal;
                    self.terminal.focused = true;
                    self.search.focused = false;
                    self.find.focus = FindFocus::None;
                }
            }
            CommandId::ToggleFullScreen => effects.push(Effect::ToggleFullScreen),
            CommandId::StartDebug => {
                self.toast_info("尚未配置调试器：当前版本聚焦主界面外壳，调试器将在后续版本接入");
            }
            CommandId::About => {
                self.about_visible = true;
                self.palette = None;
                self.menu_open = None;
            }
            CommandId::ShowWelcome => {
                self.active_tab = None;
                self.close_find();
            }
            CommandId::SaveAll => {
                let mut untitled: Option<usize> = None;
                for i in 0..self.tabs.len() {
                    if self.tabs[i].doc.path.is_some() {
                        effects.extend(self.save_tab(i));
                    } else if untitled.is_none() {
                        untitled = Some(i);
                    }
                }
                match untitled {
                    Some(i) => {
                        self.active_tab = Some(i);
                        effects.extend(self.save_tab(i));
                    }
                    None => self.toast_info("已保存所有文件"),
                }
            }
            CommandId::ReopenClosedEditor => {
                if let Some(closed) = self.closed_tabs.pop() {
                    let highlight = HighlightCache::new(closed.doc.language, &closed.doc.lines());
                    self.tabs.push(EditorTab {
                        doc: closed.doc,
                        highlight,
                        scroll_y: closed.scroll_y,
                        scroll_x: closed.scroll_x,
                    });
                    self.active_tab = Some(self.tabs.len() - 1);
                    self.search.focused = false;
                    let title = self.tabs[self.tabs.len() - 1].doc.title.clone();
                    self.log(format!("已重新打开：{title}"));
                }
            }
            CommandId::CloseOtherEditors => {
                let mut i = self.tabs.len();
                while i > 0 {
                    i -= 1;
                    if Some(i) != self.active_tab && !self.is_tab_dirty(i) {
                        self.close_tab_inner(i);
                    }
                }
                let kept_dirty = (0..self.tabs.len())
                    .any(|i| Some(i) != self.active_tab && self.is_tab_dirty(i));
                if kept_dirty {
                    self.toast_info("已保留有未保存更改的编辑器");
                }
            }
            CommandId::CloseAllEditors => {
                let mut i = self.tabs.len();
                while i > 0 {
                    i -= 1;
                    if !self.is_tab_dirty(i) {
                        self.close_tab_inner(i);
                    }
                }
                if !self.tabs.is_empty() {
                    self.toast_info("已保留有未保存更改的编辑器");
                }
            }
            CommandId::CloseSavedEditors => {
                let mut i = self.tabs.len();
                while i > 0 {
                    i -= 1;
                    if !self.is_tab_dirty(i) {
                        self.close_tab_inner(i);
                    }
                }
            }
            CommandId::GotoLine => self.open_palette(PaletteMode::GotoLine),
            CommandId::ChangeLanguage => self.open_palette(PaletteMode::Languages),
            CommandId::ToggleLineComment => {
                if let Some(idx) = self.active_tab {
                    if self.tabs[idx].doc.toggle_line_comment() {
                        self.after_edit(idx);
                    }
                }
            }
            CommandId::DuplicateLine => {
                if let Some(idx) = self.active_tab {
                    if self.tabs[idx].doc.duplicate_lines() {
                        self.after_edit(idx);
                    }
                }
            }
            CommandId::MoveLineUp => {
                if let Some(idx) = self.active_tab {
                    if self.tabs[idx].doc.move_lines(-1) {
                        self.after_edit(idx);
                    }
                }
            }
            CommandId::MoveLineDown => {
                if let Some(idx) = self.active_tab {
                    if self.tabs[idx].doc.move_lines(1) {
                        self.after_edit(idx);
                    }
                }
            }
            CommandId::ZoomIn => self.zoom_editor(0.1),
            CommandId::ZoomOut => self.zoom_editor(-0.1),
            CommandId::ZoomReset => {
                self.zoom = 1.0;
                self.apply_zoom();
            }
            CommandId::ToggleEol => {
                if let Some(idx) = self.active_tab {
                    let eol = match self.tabs[idx].doc.eol {
                        Eol::Lf => Eol::CrLf,
                        Eol::CrLf => Eol::Lf,
                    };
                    self.tabs[idx].doc.eol = eol;
                    self.tabs[idx].doc.modified = true;
                    self.log(format!(
                        "已将行尾序列切换为 {}",
                        match eol {
                            Eol::Lf => "LF",
                            Eol::CrLf => "CRLF",
                        }
                    ));
                }
            }
        }
        effects
    }

    fn new_file(&mut self) {
        self.untitled_counter += 1;
        let title = format!("Untitled-{}", self.untitled_counter);
        let doc = Document::empty(title, Language::PlainText);
        let highlight = HighlightCache::new(doc.language, &doc.lines());
        self.tabs.push(EditorTab {
            doc,
            highlight,
            scroll_y: 0.0,
            scroll_x: 0.0,
        });
        self.active_tab = Some(self.tabs.len() - 1);
        self.search.focused = false;
        self.log(format!("已新建文件：Untitled-{}", self.untitled_counter));
    }

    /// 打开文件（可跳转到指定行 / 列，0 起始）。已打开则直接激活。
    pub fn open_file(&mut self, path: &Path, line: Option<usize>, col: Option<usize>) -> Vec<Effect> {
        let canonical = std::fs::canonicalize(path)
            .map(|p| strip_verbatim(&p))
            .unwrap_or_else(|_| path.to_path_buf());
        if let Some(idx) = self
            .tabs
            .iter()
            .position(|t| t.doc.path.as_deref() == Some(canonical.as_path()))
        {
            self.active_tab = Some(idx);
            self.search.focused = false;
            self.jump_to(idx, line, col);
            return Vec::new();
        }
        match Document::load(&canonical) {
            Ok(doc) => {
                let highlight = HighlightCache::new(doc.language, &doc.lines());
                self.tabs.push(EditorTab {
                    doc,
                    highlight,
                    scroll_y: 0.0,
                    scroll_x: 0.0,
                });
                let idx = self.tabs.len() - 1;
                self.active_tab = Some(idx);
                self.search.focused = false;
                self.push_recent(&canonical);
                self.log(format!("已打开文件：{}", canonical.display()));
                self.relayout();
                self.jump_to(idx, line, col);
            }
            Err(err) => self.toast_error(err),
        }
        Vec::new()
    }

    fn jump_to(&mut self, idx: usize, line: Option<usize>, col: Option<usize>) {
        if idx >= self.tabs.len() {
            return;
        }
        let area_h = self.layout.editor.h;
        let line_height = self.line_height;
        {
            let tab = &mut self.tabs[idx];
            let max_line = tab.doc.line_count().saturating_sub(1);
            let l = line.unwrap_or(0).min(max_line);
            let c = col.unwrap_or(0).min(tab.doc.line_len(l));
            tab.doc.cursor = Cursor::new(l, c);
            tab.doc.selection = None;
            if line.is_some() {
                tab.scroll_y = (l as f32 * line_height - area_h * 0.35).max(0.0);
                tab.scroll_x = 0.0;
            }
        }
        self.clamp_scrolls();
        if self.find.open {
            self.refresh_find_matches();
        }
    }

    /// 打开文件夹作为工作区。
    pub fn open_folder(&mut self, path: &Path) -> Vec<Effect> {
        self.workspace_open_request = self.workspace_open_request.wrapping_add(1);
        self.log(format!("正在打开文件夹：{}", path.display()));
        vec![Effect::WorkspaceOpen {
            path: path.to_path_buf(),
            request_id: self.workspace_open_request,
        }]
    }

    /// 磁盘内容变化后刷新：后台重读工作区目录（保留展开状态），
    /// 并立即重载磁盘上已修改且当前没有未保存改动的打开文件。
    pub fn refresh_from_disk(&mut self) -> Vec<Effect> {
        self.reload_open_files_from_disk();
        self.schedule_workspace_refresh();
        let effects = std::mem::take(&mut self.pending_bg_effects);
        self.relayout();
        self.clamp_scrolls();
        effects
    }

    /// 重载磁盘上已变更且无未保存修改的已打开文件（同步，小量 IO）。
    fn reload_open_files_from_disk(&mut self) {
        let mut reloaded: Vec<String> = Vec::new();
        for i in 0..self.tabs.len() {
            if self.tabs[i].doc.modified || self.tabs[i].doc.read_only {
                continue;
            }
            let Some(path) = self.tabs[i].doc.path.clone() else {
                continue;
            };
            let Ok(meta) = std::fs::metadata(&path) else {
                continue;
            };
            if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
                continue;
            }
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            if bytes.iter().take(8192).any(|b| *b == 0) {
                continue;
            }
            let text = String::from_utf8_lossy(&bytes);
            let current = self.tabs[i].doc.to_text().replace("\r\n", "\n");
            let new_text = text.replace("\r\n", "\n");
            if current == new_text {
                continue;
            }
            let cursor = self.tabs[i].doc.cursor;
            let selection = self.tabs[i].doc.selection;
            let title = self.tabs[i].doc.title.clone();
            let language = self.tabs[i].doc.language;
            let mut doc = Document::from_text(Some(path.clone()), title.clone(), language, &text);
            doc.cursor = doc.clamp_pos(cursor);
            doc.selection = selection;
            self.tabs[i].doc = doc;
            let tab = &mut self.tabs[i];
            tab.highlight.rebuild(&tab.doc.lines());
            reloaded.push(title);
        }
        for name in reloaded {
            self.log(format!("文件已在磁盘上更改，已重新加载：{name}"));
        }
        if self.find.open {
            self.refresh_find_matches();
        }
    }

    fn schedule_search(&mut self) {
        let query = self.search.query.clone();
        if query.is_empty() {
            self.search.groups.clear();
            self.search.searched = false;
            self.search.truncated = false;
            self.search.total_matches = 0;
            self.search.scroll_y = 0.0;
            self.search.pending = false;
            return;
        }
        let Some(root) = self.workspace.as_ref().map(|w| w.root.clone()) else {
            self.search.groups.clear();
            self.search.searched = true;
            self.search.truncated = false;
            self.search.total_matches = 0;
            self.search.pending = false;
            return;
        };
        self.search.request_id = self.search.request_id.wrapping_add(1);
        self.search.pending = true;
        self.pending_bg_effects.push(Effect::WorkspaceSearch {
            root,
            query,
            case_sensitive: self.search.case_sensitive,
            max_matches: 200,
            request_id: self.search.request_id,
        });
    }

    fn schedule_workspace_refresh(&mut self) {
        let Some(ws) = self.workspace.as_ref() else {
            return;
        };
        let mut expanded = Vec::new();
        crate::workspace::collect_expanded(&ws.root_node, &mut expanded);
        self.workspace_refresh_request = self.workspace_refresh_request.wrapping_add(1);
        self.pending_bg_effects.push(Effect::WorkspaceRefresh {
            root: ws.root.clone(),
            expanded,
            request_id: self.workspace_refresh_request,
        });
    }

    fn toggle_dir(&mut self, path: &Path) {
        if let Some(ws) = self.workspace.as_mut() {
            ws.toggle_dir(path);
        }
        self.refresh_rows();
        self.clamp_scrolls();
    }

    fn save_active(&mut self) -> Vec<Effect> {
        match self.active_tab {
            Some(idx) => self.save_tab(idx),
            None => Vec::new(),
        }
    }

    fn save_tab(&mut self, idx: usize) -> Vec<Effect> {
        if idx >= self.tabs.len() {
            return Vec::new();
        }
        if self.tabs[idx].doc.path.is_some() {
            let display = self.tabs[idx]
                .doc
                .path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            match self.tabs[idx].doc.save() {
                Ok(()) => self.log(format!("已保存：{display}")),
                Err(err) => self.toast_error(err),
            }
            Vec::new()
        } else {
            vec![Effect::RequestSaveAs(self.tabs[idx].doc.title.clone())]
        }
    }

    /// 另存为指定路径（平台层在对话框确认后调用）。
    pub fn save_active_as(&mut self, path: &Path) -> Vec<Effect> {
        let Some(idx) = self.active_tab else {
            return Vec::new();
        };
        let path = strip_verbatim(&std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()));
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("untitled")
            .to_string();
        let language = Language::from_path(&path);
        {
            let tab = &mut self.tabs[idx];
            tab.doc.path = Some(path.clone());
            tab.doc.title = name;
            tab.doc.language = language;
            tab.doc.read_only = false;
            tab.doc.message = None;
            tab.highlight = HighlightCache::new(language, &tab.doc.lines());
        }
        match self.tabs[idx].doc.save() {
            Ok(()) => {
                self.log(format!("已保存：{}", path.display()));
                self.push_recent(&path);
            }
            Err(err) => self.toast_error(err),
        }
        Vec::new()
    }

    fn is_tab_dirty(&self, idx: usize) -> bool {
        self.tabs
            .get(idx)
            .map(|t| t.doc.modified && !t.doc.read_only)
            .unwrap_or(false)
    }

    fn set_tab_language(&mut self, idx: usize, language: Language) {
        if idx >= self.tabs.len() {
            return;
        }
        let tab = &mut self.tabs[idx];
        tab.doc.language = language;
        tab.highlight = HighlightCache::new(language, &tab.doc.lines());
        let title = tab.doc.title.clone();
        self.log(format!(
            "已更改语言模式：{title} → {}",
            language.display_name()
        ));
    }

    /// 关闭标签：有未保存修改时弹出确认对话框。
    pub fn close_tab(&mut self, index: usize) -> Vec<Effect> {
        if index >= self.tabs.len() {
            return Vec::new();
        }
        let tab = &self.tabs[index];
        if tab.doc.modified && !tab.doc.read_only {
            let message = format!("是否保存对“{}”的更改？", tab.doc.title);
            self.confirm = Some(ConfirmState {
                tab_index: index,
                message,
            });
            return Vec::new();
        }
        self.close_tab_inner(index);
        Vec::new()
    }

    fn close_tab_inner(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        let tab = self.tabs.remove(index);
        self.closed_tabs.push(ClosedTab {
            doc: tab.doc,
            scroll_y: tab.scroll_y,
            scroll_x: tab.scroll_x,
        });
        if self.closed_tabs.len() > 20 {
            self.closed_tabs.remove(0);
        }
        if self.tabs.is_empty() {
            self.active_tab = None;
        } else {
            self.active_tab = match self.active_tab {
                Some(a) if a == index => Some(index.min(self.tabs.len() - 1)),
                Some(a) if a > index => Some(a - 1),
                other => other,
            };
        }
        self.relayout();
        self.clamp_scrolls();
        if self.find.open {
            if self.tabs.is_empty() {
                self.close_find();
            } else {
                self.refresh_find_matches();
            }
        }
    }

    // ------------------------------------------------------------ 编辑器内查找 / 替换

    /// 打开编辑器内查找（`replace` 为真时同时展开替换行）。Ctrl+F / Ctrl+H。
    pub fn open_find(&mut self, replace: bool) {
        let Some(idx) = self.active_tab else {
            return;
        };
        self.search.focused = false;
        self.terminal.focused = false;
        self.menu_open = None;
        self.find.open = true;
        self.find.show_replace = replace;
        self.find.focus = FindFocus::Query;
        // 用当前单行选区预填查找内容（与 VS Code 行为一致）
        let selected = self.tabs[idx].doc.selection_range().and_then(|(start, end)| {
            if start.line == end.line && start != end {
                let line = self.tabs[idx].doc.line(start.line);
                let a = char_to_byte(&line, start.col);
                let b = char_to_byte(&line, end.col);
                Some((start, end, line[a..b].to_string()))
            } else {
                None
            }
        });
        if let Some((_, _, text)) = &selected {
            if !text.is_empty() && text.chars().count() <= 200 {
                self.find.query = text.clone();
            }
        }
        self.refresh_find_matches();
        if let Some((start, end, _)) = selected {
            if let Some(i) = self.find.matches.iter().position(|m| {
                m.line == start.line && m.start == start.col && m.end == end.col
            }) {
                self.find.current = Some(i);
            }
        }
        self.jump_to_current_find();
        self.reset_blink();
    }

    /// 关闭编辑器内查找 / 替换浮层（保留当前选区）。
    pub fn close_find(&mut self) {
        self.find.open = false;
        self.find.focus = FindFocus::None;
        self.find.matches.clear();
        self.find.current = None;
    }

    /// 重新计算当前标签页的查找匹配；保留仍然有效的当前项，
    /// 否则选择光标所在（或其后最近）的匹配。
    fn refresh_find_matches(&mut self) {
        let Some(idx) = self.active_tab else {
            self.find.matches.clear();
            self.find.current = None;
            return;
        };
        let prev = self
            .find
            .current
            .and_then(|i| self.find.matches.get(i).copied());
        let doc = &self.tabs[idx].doc;
        let matches = compute_find_matches(
            &doc.lines(),
            &self.find.query,
            self.find.case_sensitive,
            self.find.whole_word,
        );
        self.find.matches = matches;
        if self.find.matches.is_empty() {
            self.find.current = None;
            return;
        }
        if let Some(prev) = prev {
            if let Some(i) = self.find.matches.iter().position(|m| *m == prev) {
                self.find.current = Some(i);
                return;
            }
        }
        let cur = doc.cursor;
        let pos = self
            .find
            .matches
            .iter()
            .position(|m| m.line > cur.line || (m.line == cur.line && m.end > cur.col))
            .unwrap_or(0);
        self.find.current = Some(pos);
    }

    /// 选中当前匹配并滚动到可见位置。
    fn jump_to_current_find(&mut self) {
        let Some(idx) = self.active_tab else {
            return;
        };
        let Some(m) = self
            .find
            .current
            .and_then(|i| self.find.matches.get(i).copied())
        else {
            return;
        };
        {
            let doc = &mut self.tabs[idx].doc;
            let start = Cursor::new(m.line, m.start);
            let end = Cursor::new(m.line, m.end);
            doc.cursor = end;
            doc.selection = Some(Selection::new(start, end));
        }
        self.reset_blink();
        self.ensure_cursor_visible();
    }

    /// 跳到下一个 / 上一个匹配（循环）。
    fn find_step(&mut self, forward: bool) {
        if !self.find.open {
            return;
        }
        let n = self.find.matches.len();
        if n == 0 {
            return;
        }
        let cur = self.find.current.unwrap_or(0) as i32;
        let next = if forward {
            (cur + 1).rem_euclid(n as i32)
        } else {
            (cur - 1).rem_euclid(n as i32)
        };
        self.find.current = Some(next as usize);
        self.jump_to_current_find();
    }

    /// 替换当前匹配，并跳到下一个匹配。
    fn find_replace_one(&mut self) {
        let Some(idx) = self.active_tab else {
            return;
        };
        let Some(m) = self
            .find
            .current
            .and_then(|i| self.find.matches.get(i).copied())
        else {
            return;
        };
        if self.tabs[idx].doc.read_only {
            return;
        }
        let replacement = self.find.replacement.clone();
        let start = Cursor::new(m.line, m.start);
        let end = Cursor::new(m.line, m.end);
        let changed = self.tabs[idx].doc.replace_range(start, end, &replacement);
        if changed {
            self.after_edit(idx);
            self.jump_to_current_find();
        }
    }

    /// 替换当前标签页中的全部匹配（单次撤销快照）。
    fn find_replace_all(&mut self) {
        let Some(idx) = self.active_tab else {
            return;
        };
        if self.tabs[idx].doc.read_only || self.find.matches.is_empty() {
            return;
        }
        let replacement = self.find.replacement.clone();
        let matches = self.find.matches.clone();
        let mut count = 0usize;
        let changed = {
            let doc = &mut self.tabs[idx].doc;
            let lines = doc.lines();
            let mut new_lines = lines.clone();
            for (li, line) in lines.iter().enumerate() {
                let mut out = String::with_capacity(line.len());
                let mut last = 0usize;
                let mut touched = false;
                for m in matches.iter().filter(|m| m.line == li) {
                    let a = char_to_byte(line, m.start);
                    let b = char_to_byte(line, m.end);
                    if a < last {
                        continue;
                    }
                    out.push_str(&line[last..a]);
                    out.push_str(&replacement);
                    last = b;
                    count += 1;
                    touched = true;
                }
                if touched {
                    out.push_str(&line[last..]);
                    new_lines[li] = out;
                }
            }
            let cursor = doc.cursor;
            doc.replace_lines(new_lines, cursor, None)
        };
        if changed {
            self.after_edit(idx);
            self.toast_info(format!("已替换 {count} 处匹配"));
        }
    }

    /// 循环切换标签页（Ctrl+Tab / Ctrl+PageDown 等）。
    fn cycle_tab(&mut self, delta: i32) {
        let n = self.tabs.len();
        if n == 0 {
            return;
        }
        let cur = self.active_tab.unwrap_or(0) as i32;
        let next = (cur + delta).rem_euclid(n as i32) as usize;
        self.active_tab = Some(next);
        self.find.focus = FindFocus::None;
        if self.find.open {
            self.refresh_find_matches();
        }
    }

    // ------------------------------------------------------------ 命令面板

    fn open_palette(&mut self, mode: PaletteMode) {
        self.chord_k = false;
        self.menu_open = None;
        self.terminal_menu = None;
        self.about_visible = false;
        self.search.focused = false;
        self.terminal.focused = false;
        let all_files: Vec<PathBuf> = if mode == PaletteMode::Files {
            self.workspace
                .as_ref()
                .map(|w| w.list_files(MAX_QUICK_OPEN_FILES))
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        self.palette = Some(PaletteState {
            mode,
            query: String::new(),
            items: Vec::new(),
            all_files,
            selected: 0,
            scroll: 0,
        });
        self.refresh_palette();
    }

    fn refresh_palette(&mut self) {
        let Some((mode, query, all_files)) = self
            .palette
            .as_ref()
            .map(|p| (p.mode, p.query.clone(), p.all_files.clone()))
        else {
            return;
        };
        let items: Vec<PaletteItem> = match mode {
            PaletteMode::Commands => filter_commands(&query)
                .into_iter()
                .map(|def| PaletteItem {
                    label: def.title.to_string(),
                    detail: String::new(),
                    keybinding: if def.keybinding.is_empty() {
                        None
                    } else {
                        Some(def.keybinding.to_string())
                    },
                    command: Some(def.id),
                    path: None,
                    line: None,
                    col: None,
                    language: None,
                })
                .collect(),
            PaletteMode::Files => {
                let trimmed = query.trim();
                let mut scored: Vec<(i32, &PathBuf)> = all_files
                    .iter()
                    .filter_map(|path| {
                        let rel = self
                            .workspace
                            .as_ref()
                            .map(|w| w.relative(path))
                            .unwrap_or_else(|| path.to_string_lossy().to_string());
                        if trimmed.is_empty() {
                            return Some((0, path));
                        }
                        let name = path
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or_default();
                        let name_score = fuzzy_match(trimmed, name);
                        let rel_score = fuzzy_match(trimmed, &rel);
                        match (name_score, rel_score) {
                            (Some(n), Some(r)) => Some((n.max(r) + 10, path)),
                            (Some(n), None) => Some((n + 10, path)),
                            (None, Some(r)) => Some((r, path)),
                            (None, None) => None,
                        }
                    })
                    .collect();
                if !trimmed.is_empty() {
                    scored.sort_by(|a, b| b.0.cmp(&a.0));
                }
                scored
                    .into_iter()
                    .map(|(_, path)| {
                        let name = path
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or_default()
                            .to_string();
                        let rel = self
                            .workspace
                            .as_ref()
                            .map(|w| w.relative(path))
                            .unwrap_or_default();
                        let detail = match rel.rfind('/') {
                            Some(idx) => rel[..idx].to_string(),
                            None => String::new(),
                        };
                        PaletteItem {
                            label: name,
                            detail,
                            keybinding: None,
                            command: None,
                            path: Some(path.clone()),
                            line: None,
                            col: None,
                            language: None,
                        }
                    })
                    .collect()
            }
            PaletteMode::GotoLine => {
                let trimmed = query.trim();
                let label = match parse_goto(trimmed) {
                    Some((line, col)) => format!("转到第 {line} 行，第 {col} 列"),
                    None if trimmed.is_empty() => "输入行号或 行:列，按 Enter 跳转".to_string(),
                    None => "无法识别，请输入例如 12 或 12:5".to_string(),
                };
                vec![PaletteItem {
                    label,
                    detail: String::new(),
                    keybinding: None,
                    command: None,
                    path: None,
                    line: None,
                    col: None,
                    language: None,
                }]
            }
            PaletteMode::Languages => {
                let trimmed = query.trim();
                let mut langs: Vec<Language> = Language::ALL.to_vec();
                if !trimmed.is_empty() {
                    let mut scored: Vec<(i32, Language)> = langs
                        .iter()
                        .filter_map(|lang| {
                            fuzzy_match(trimmed, lang.display_name()).map(|score| (score, *lang))
                        })
                        .collect();
                    scored.sort_by(|a, b| b.0.cmp(&a.0));
                    langs = scored.into_iter().map(|(_, lang)| lang).collect();
                }
                langs
                    .into_iter()
                    .map(|lang| PaletteItem {
                        label: lang.display_name().to_string(),
                        detail: String::new(),
                        keybinding: None,
                        command: None,
                        path: None,
                        line: None,
                        col: None,
                        language: Some(lang),
                    })
                    .collect()
            }
        };
        if let Some(p) = self.palette.as_mut() {
            p.items = items;
            p.selected = 0;
            p.scroll = 0;
        }
    }

    fn palette_move(&mut self, delta: i32) {
        let Some(p) = self.palette.as_mut() else {
            return;
        };
        if p.items.is_empty() {
            p.selected = 0;
            p.scroll = 0;
            return;
        }
        let last = p.items.len() - 1;
        let next = (p.selected as i32 + delta).clamp(0, last as i32) as usize;
        p.selected = next;
        if next < p.scroll {
            p.scroll = next;
        }
        if next >= p.scroll + PALETTE_MAX_VISIBLE {
            p.scroll = next + 1 - PALETTE_MAX_VISIBLE;
        }
    }

    fn palette_backspace(&mut self) {
        if let Some(p) = self.palette.as_mut() {
            p.query.pop();
        }
        self.refresh_palette();
    }

    fn palette_activate(&mut self) -> Vec<Effect> {
        let Some(p) = self.palette.take() else {
            return Vec::new();
        };
        if p.mode == PaletteMode::GotoLine {
            if let Some((line, col)) = parse_goto(&p.query) {
                if let Some(idx) = self.active_tab {
                    self.jump_to(idx, Some(line - 1), Some(col - 1));
                    self.reset_blink();
                }
            }
            return Vec::new();
        }
        let Some(item) = p.items.get(p.selected).cloned() else {
            return Vec::new();
        };
        if let Some(lang) = item.language {
            if let Some(idx) = self.active_tab {
                self.set_tab_language(idx, lang);
            }
            return Vec::new();
        }
        if let Some(cmd) = item.command {
            return self.execute_command(cmd);
        }
        if let Some(path) = item.path {
            return self.open_file(&path, item.line, item.col);
        }
        Vec::new()
    }

}
