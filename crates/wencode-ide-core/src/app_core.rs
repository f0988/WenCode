impl IdeApp {
    /// 喂入从扩展宿主（`webview-host`）读到的字节，并把消息反映到界面状态。
    pub fn on_host_bytes(&mut self, chunk: &[u8], effects: &mut Vec<Effect>) {
        match self.host.feed(chunk) {
            Ok(inbox) => self.on_host_in(inbox, effects),
            Err(err) => self.log(format!("[扩展宿主] 帧解码失败：{err}")),
        }
    }

    /// 处理从扩展宿主收到的消息。
    pub fn on_host_in(&mut self, inbox: Vec<HostIn>, _effects: &mut Vec<Effect>) {
        for message in inbox {
            match message {
                HostIn::Response { id, result, error } => {
                    if let Some(err) = error {
                        self.log(format!("[扩展宿主] 请求 {id} 失败：{err}"));
                    } else if let Some(text) = result {
                        self.log(format!("[扩展宿主] 请求 {id} 结果：{text}"));
                    }
                }
                HostIn::Notification { method, params } => {
                    self.log(format!("[扩展宿主] 通知 {method}：{params}"));
                }
                HostIn::Unknown => {
                    self.log("[扩展宿主] 收到无法归类的消息".to_string());
                }
            }
        }
    }

    /// 扩展宿主是否已连接（收到过响应）。
    pub fn host_is_connected(&self) -> bool {
        self.host.is_connected()
    }

    /// 扩展宿主能力摘要（收到 `host/capabilities` 响应后可用）。
    pub fn host_capabilities(&self) -> Option<&str> {
        self.host.capabilities()
    }

    /// 尚未得到响应的宿主请求数。
    pub fn host_pending(&self) -> usize {
        self.host.pending()
    }

    /// 构造 `host/capabilities` 请求帧（会登记为待响应请求）。
    pub fn frame_host_capabilities(&mut self) -> Vec<u8> {
        self.host.frame_capabilities()
    }

    /// 构造 `host/shutdown` 请求帧（会登记为待响应请求）。
    pub fn frame_host_shutdown(&mut self) -> Vec<u8> {
        self.host.frame_shutdown()
    }

    /// 刷新已安装扩展列表（用户目录 + 当前工作区目录）。
    pub fn refresh_extensions(&mut self) {
        let mut roots = Vec::new();
        if let Some(dir) = crate::extensions::default_user_extensions_dir() {
            roots.push(dir);
        }
        if let Some(ws) = &self.workspace {
            roots.push(crate::extensions::workspace_extensions_dir(&ws.root));
        }
        self.extensions.scan(roots);
    }

    /// 写入渲染层测量的字体度量（等宽字符宽度与行高）。
    pub fn set_metrics(&mut self, char_width: f32, line_height: f32) {
        if char_width.is_finite() && (2.0..64.0).contains(&char_width) {
            self.base_char_width = char_width;
        }
        if line_height.is_finite() && (6.0..128.0).contains(&line_height) {
            self.base_line_height = line_height;
        }
        self.metrics_ready = true;
        self.apply_zoom();
    }

    /// 当前编辑器字号（已应用缩放）。
    pub fn editor_font_size(&self) -> f32 {
        EDITOR_FONT_SIZE * self.zoom
    }

    /// 缩放编辑器字体（`delta` 为倍率增量）。
    pub fn zoom_editor(&mut self, delta: f32) {
        self.zoom = (self.zoom + delta).clamp(0.6, 2.4);
        self.apply_zoom();
    }

    fn apply_zoom(&mut self) {
        self.char_width = self.base_char_width * self.zoom;
        self.line_height = self.base_line_height * self.zoom;
        self.relayout();
        self.clamp_scrolls();
    }

    /// 当前活动标签。
    pub fn active_tab(&self) -> Option<&EditorTab> {
        self.active_tab.and_then(|i| self.tabs.get(i))
    }

    /// 当前活动标签（可变）。
    pub fn active_tab_mut(&mut self) -> Option<&mut EditorTab> {
        self.active_tab.and_then(move |i| self.tabs.get_mut(i))
    }

    /// 重新计算布局并约束尺寸。
    pub fn relayout(&mut self) {
        let max_sidebar = (self.width - ACTIVITY_BAR_WIDTH - 320.0).max(SIDEBAR_MIN_WIDTH);
        self.sidebar_width = self
            .sidebar_width
            .clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH.min(max_sidebar));
        let max_panel = (self.height - TITLE_BAR_HEIGHT - STATUS_BAR_HEIGHT - 140.0).max(PANEL_MIN_HEIGHT);
        self.panel_height = self
            .panel_height
            .clamp(PANEL_MIN_HEIGHT, PANEL_MAX_HEIGHT.min(max_panel));
        self.layout = Layout::compute(
            self.width,
            self.height,
            self.sidebar_visible,
            self.sidebar_width,
            self.panel_visible,
            self.panel_height,
        );
    }

    /// 把各处滚动偏移约束在合法范围内。
    pub fn clamp_scrolls(&mut self) {
        let geo = self.editor_geometry();
        if let Some(idx) = self.active_tab {
            if let Some(tab) = self.tabs.get_mut(idx) {
                tab.scroll_y = tab.scroll_y.clamp(0.0, geo.max_scroll_y);
                tab.scroll_x = tab.scroll_x.clamp(0.0, geo.max_scroll_x);
            }
        }
        let max_explorer = self.max_explorer_scroll();
        self.explorer.scroll_y = self.explorer.scroll_y.clamp(0.0, max_explorer);
        let max_search = self.max_search_scroll();
        self.search.scroll_y = self.search.scroll_y.clamp(0.0, max_search);
    }

    // ------------------------------------------------------------ 日志与通知

    /// 追加一条输出日志。
    pub fn log(&mut self, line: String) {
        self.output_log.push(line);
        if self.output_log.len() > MAX_OUTPUT_LINES {
            let overflow = self.output_log.len() - MAX_OUTPUT_LINES;
            self.output_log.drain(0..overflow);
        }
    }

    /// 弹出普通通知。
    pub fn toast_info(&mut self, text: impl Into<String>) {
        self.push_toast(text.into(), ToastKind::Info);
    }

    /// 弹出错误通知。
    pub fn toast_error(&mut self, text: impl Into<String>) {
        let text = text.into();
        self.log(format!("错误：{text}"));
        self.push_toast(text, ToastKind::Error);
    }

    fn push_toast(&mut self, text: String, kind: ToastKind) {
        self.pending_toasts.push(PendingToast { text, kind });
        if self.pending_toasts.len() > MAX_TOASTS {
            let overflow = self.pending_toasts.len() - MAX_TOASTS;
            self.pending_toasts.drain(0..overflow);
        }
    }

    /// 取走待展示的通知（由平台层在每帧绘制前调用）。
    pub fn take_pending_toasts(&mut self) -> Vec<PendingToast> {
        std::mem::take(&mut self.pending_toasts)
    }

    fn push_recent(&mut self, path: &Path) {
        self.recent_files.retain(|p| p != path);
        self.recent_files.insert(0, path.to_path_buf());
        self.recent_files.truncate(MAX_RECENT_FILES);
    }

    fn reset_blink(&mut self) {
        self.blink_on = true;
        self.blink_epoch_ms = self.now_ms;
    }

    /// 距离下一次需要重绘的时间（毫秒），用于光标闪烁。
    pub fn ms_until_next_tick(&self) -> u64 {
        let blink = BLINK_INTERVAL_MS - (self.now_ms % BLINK_INTERVAL_MS);
        blink.clamp(16, BLINK_INTERVAL_MS)
    }

    /// 时钟推进：切换光标闪烁。返回 `(副作用, 是否需要重绘)`。
    pub fn tick(&mut self, now_ms: u64) -> (Vec<Effect>, bool) {
        self.now_ms = now_ms;
        let mut dirty = false;
        if now_ms / BLINK_INTERVAL_MS != self.blink_epoch_ms / BLINK_INTERVAL_MS {
            self.blink_on = !self.blink_on;
            self.blink_epoch_ms = now_ms;
            dirty = true;
        }
        (Vec::new(), dirty)
    }

    // ------------------------------------------------------------ 编辑器几何

    /// 计算当前活动标签的编辑器几何信息。
    pub fn editor_geometry(&self) -> EditorGeometry {
        let area = self.layout.editor;
        let tab = self.active_tab();
        let total_lines = tab.map(|t| t.doc.line_count()).unwrap_or(1).max(1);
        let digits = total_lines.to_string().len().max(2) as f32;
        let gutter_w = (digits * self.char_width + 26.0).max(46.0);
        let scrollbar = Rect::new(area.right() - SCROLLBAR_WIDTH, area.y, SCROLLBAR_WIDTH, area.h);
        let minimap = if area.w > 520.0 {
            Some(Rect::new(
                scrollbar.x - 4.0 - MINIMAP_WIDTH,
                area.y,
                MINIMAP_WIDTH,
                area.h,
            ))
        } else {
            None
        };
        let text_right = minimap.map(|m| m.x - 4.0).unwrap_or(scrollbar.x - 2.0);
        let text_left_base = area.x + gutter_w + 12.0;
        let visible_lines = ((area.h / self.line_height).ceil() as usize + 1).max(1);
        let (scroll_y, scroll_x) = tab.map(|t| (t.scroll_y, t.scroll_x)).unwrap_or((0.0, 0.0));
        let first_line = if scroll_y <= 0.0 {
            0
        } else {
            (scroll_y / self.line_height).floor() as usize
        };
        let content_h = total_lines as f32 * self.line_height + 8.0;
        let max_scroll_y = (content_h - area.h).max(0.0);
        let max_units = tab.map(|t| t.doc.max_line_units()).unwrap_or(0.0);
        let text_w = (text_right - text_left_base).max(50.0);
        let max_scroll_x = (max_units * self.char_width + 24.0 - text_w).max(0.0);
        EditorGeometry {
            area,
            gutter_w,
            text_left: text_left_base - scroll_x,
            text_right,
            minimap,
            scrollbar,
            first_line,
            visible_lines,
            line_height: self.line_height,
            char_width: self.char_width,
            max_scroll_y,
            max_scroll_x,
            total_lines,
        }
    }

    fn editor_pos_from_point(&self, geo: &EditorGeometry, x: f32, y: f32) -> Cursor {
        let Some(tab) = self.active_tab() else {
            return Cursor::default();
        };
        let line = ((y - geo.area.y + tab.scroll_y) / geo.line_height)
            .floor()
            .max(0.0) as usize;
        let line = line.min(tab.doc.line_count().saturating_sub(1));
        let units = (x - geo.text_left) / geo.char_width;
        let prefix = prefix_units(&tab.doc.line(line), TAB_SIZE);
        Cursor::new(line, col_at_units(&prefix, units))
    }

    // ------------------------------------------------------------ 资源管理器

    /// 重新生成可见树行缓存。
    fn refresh_rows(&mut self) {
        self.explorer.rows = self
            .workspace
            .as_ref()
            .map(|w| w.visible_rows())
            .unwrap_or_default();
    }

    /// 资源管理器布局（侧边栏可见时）。
    pub fn explorer_layout(&self) -> Option<ExplorerLayout> {
        let sidebar = self.layout.sidebar?;
        if self.sidebar_view != SidebarView::Explorer {
            return None;
        }
        let header = Rect::new(sidebar.x, sidebar.y, sidebar.w, SIDEBAR_HEADER_HEIGHT);
        let mut y = sidebar.y + SIDEBAR_HEADER_HEIGHT;
        let folder_header = Rect::new(sidebar.x, y, sidebar.w, SECTION_HEADER_HEIGHT);
        y += SECTION_HEADER_HEIGHT;
        let rows_visible_h = (sidebar.bottom() - y).max(0.0);
        let open_folder_button = if self.workspace.is_none() {
            Some(open_folder_button_rect(sidebar))
        } else {
            None
        };
        Some(ExplorerLayout {
            header,
            folder_header,
            rows_origin_y: y,
            rows_visible_h,
            open_folder_button,
        })
    }

    fn max_explorer_scroll(&self) -> f32 {
        let Some(el) = self.explorer_layout() else {
            return 0.0;
        };
        let content = if self.explorer.folder_expanded {
            self.explorer.rows.len() as f32 * ROW_HEIGHT
        } else {
            0.0
        };
        (content - el.rows_visible_h).max(0.0)
    }

    /// 搜索视图的行矩形（含滚动偏移）。
    pub fn search_row_rects(&self) -> Vec<SearchRowHit> {
        let Some(sidebar) = self.layout.sidebar else {
            return Vec::new();
        };
        if self.sidebar_view != SidebarView::Search {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut y = search_input_rect(sidebar).bottom() + SEARCH_RESULTS_OFFSET - self.search.scroll_y;
        for (gi, group) in self.search.groups.iter().enumerate() {
            out.push(SearchRowHit {
                group: gi,
                matcher: None,
                rect: Rect::new(sidebar.x, y, sidebar.w, ROW_HEIGHT),
            });
            y += ROW_HEIGHT;
            if !group.collapsed {
                for mi in 0..group.matches.len() {
                    out.push(SearchRowHit {
                        group: gi,
                        matcher: Some(mi),
                        rect: Rect::new(sidebar.x, y, sidebar.w, ROW_HEIGHT),
                    });
                    y += ROW_HEIGHT;
                }
            }
        }
        out
    }

    fn max_search_scroll(&self) -> f32 {
        let Some(sidebar) = self.layout.sidebar else {
            return 0.0;
        };
        if self.sidebar_view != SidebarView::Search {
            return 0.0;
        }
        let mut total = 0.0;
        for group in &self.search.groups {
            total += ROW_HEIGHT;
            if !group.collapsed {
                total += group.matches.len() as f32 * ROW_HEIGHT;
            }
        }
        let top = search_input_rect(sidebar).bottom() + SEARCH_RESULTS_OFFSET;
        let visible = (sidebar.bottom() - top).max(0.0);
        (total - visible).max(0.0)
    }

    // ------------------------------------------------------------ 状态栏 / 通知 / 欢迎页

    /// 状态栏左右两侧条目的矩形（从左到右）。
    pub fn status_item_rects(&self) -> (Vec<(StatusItem, Rect)>, Vec<(StatusItem, Rect)>) {
        let bar = self.layout.status_bar;
        let h = bar.h;
        let mut left = Vec::new();
        let mut x = bar.x + 2.0;
        left.push((StatusItem::Remote, Rect::new(x, bar.y, 26.0, h)));
        x += 26.0;
        if let Some(branch) = self.workspace.as_ref().and_then(|w| w.git_branch.clone()) {
            let w = 24.0 + estimate_text_width(&branch, 12.0) + 10.0;
            left.push((StatusItem::Branch, Rect::new(x, bar.y, w, h)));
            x += w;
        }
        left.push((StatusItem::Problems, Rect::new(x, bar.y, 58.0, h)));

        let mut right_rev: Vec<(StatusItem, Rect)> = Vec::new();
        let mut rx = bar.right() - 4.0;
        let push_right = |item: StatusItem, w: f32, rx: &mut f32, out: &mut Vec<(StatusItem, Rect)>| {
            *rx -= w;
            out.push((item, Rect::new(*rx, bar.y, w, h)));
        };
        push_right(StatusItem::Bell, 24.0, &mut rx, &mut right_rev);
        if let Some(tab) = self.active_tab() {
            let w = estimate_text_width(tab.doc.language.display_name(), 12.0) + 18.0;
            push_right(StatusItem::Language, w, &mut rx, &mut right_rev);
            let w = estimate_text_width(tab.doc.eol.as_str(), 12.0) + 18.0;
            push_right(StatusItem::Eol, w, &mut rx, &mut right_rev);
        } else {
            let w = estimate_text_width("LF", 12.0) + 18.0;
            push_right(StatusItem::Eol, w, &mut rx, &mut right_rev);
        }
        push_right(StatusItem::Encoding, estimate_text_width("UTF-8", 12.0) + 18.0, &mut rx, &mut right_rev);
        push_right(StatusItem::Indent, estimate_text_width("空格: 4", 12.0) + 18.0, &mut rx, &mut right_rev);
        if let Some(tab) = self.active_tab() {
            let text = format!("行 {}, 列 {}", tab.doc.cursor.line + 1, tab.doc.cursor.col + 1);
            let w = estimate_text_width(&text, 12.0) + 20.0;
            push_right(StatusItem::Cursor, w, &mut rx, &mut right_rev);
        }
        right_rev.reverse();
        (left, right_rev)
    }

    /// 欢迎页布局（无活动标签时）。
    pub fn welcome_layout(&self) -> WelcomeLayout {
        let area = self.layout.editor;
        let col_w = 440.0_f32.min((area.w - 64.0).max(240.0));
        let col_x = area.x + (area.w - col_w) / 2.0;
        let mut y = area.y + (area.h * 0.07).max(16.0);
        let title = Rect::new(col_x, y, col_w, 30.0);
        let subtitle = Rect::new(col_x, y + 34.0, col_w, 18.0);
        y += 34.0 + 18.0 + 22.0;
        let start_header = Rect::new(col_x, y, col_w, 22.0);
        y += 28.0;
        let btn_w = 320.0_f32.min(col_w);
        let mut buttons = Vec::new();
        for action in [WelcomeAction::NewFile, WelcomeAction::OpenFile, WelcomeAction::OpenFolder] {
            buttons.push((Rect::new(col_x, y, btn_w, 24.0), action));
            y += 26.0;
        }
        y += 14.0;
        let mut recent_header = None;
        let mut recents = Vec::new();
        if !self.recent_files.is_empty() {
            recent_header = Some(Rect::new(col_x, y, col_w, 22.0));
            y += 26.0;
            for i in 0..self.recent_files.len().min(8) {
                recents.push((Rect::new(col_x, y, col_w, 22.0), i));
                y += 24.0;
            }
            y += 12.0;
        }
        let shortcuts_header = Rect::new(col_x, y, col_w, 22.0);
        y += 26.0;
        let mut shortcuts = Vec::new();
        for (label, keys) in [
            ("显示所有命令", "Ctrl+Shift+P"),
            ("转到文件", "Ctrl+P"),
            ("打开文件", "Ctrl+O"),
            ("保存", "Ctrl+S"),
            ("切换侧边栏", "Ctrl+B"),
            ("切换面板", "Ctrl+J"),
        ] {
            shortcuts.push((Rect::new(col_x, y, col_w, 24.0), label, keys));
            y += 24.0;
        }
        WelcomeLayout {
            col_x,
            col_w,
            title,
            subtitle,
            start_header,
            buttons,
            recent_header,
            recents,
            shortcuts_header,
            shortcuts,
        }
    }

    /// 关闭确认对话框的三个按钮。
    pub fn confirm_button_rects(&self) -> Vec<(ConfirmChoice, Rect)> {
        let rect = confirm_rect(&self.layout);
        let h = 28.0;
        let y = rect.bottom() - 16.0 - h;
        let save = Rect::new(rect.right() - 16.0 - 76.0, y, 76.0, h);
        let dont = Rect::new(save.x - 8.0 - 88.0, y, 88.0, h);
        let cancel = Rect::new(dont.x - 8.0 - 68.0, y, 68.0, h);
        vec![
            (ConfirmChoice::Save, save),
            (ConfirmChoice::DontSave, dont),
            (ConfirmChoice::Cancel, cancel),
        ]
    }

    // ------------------------------------------------------------ 命中测试

    /// 计算某点命中的界面元素。
    pub fn hit_test(&self, x: f32, y: f32) -> Hit {
        // 1) 模态层
        if self.about_visible {
            return Hit::Overlay;
        }
        if self.confirm.is_some() {
            for (choice, rect) in self.confirm_button_rects() {
                if rect.contains(x, y) {
                    return Hit::ConfirmButton(choice);
                }
            }
            return Hit::Overlay;
        }
        if let Some(p) = &self.palette {
            let rows = p.items.len().min(PALETTE_MAX_VISIBLE).max(1);
            let prect = palette_rect(&self.layout, rows);
            if prect.contains(x, y) {
                if palette_input_rect(prect).contains(x, y) {
                    return Hit::PaletteInput;
                }
                for i in 0..rows {
                    if palette_item_rect(prect, i).contains(x, y) {
                        let index = p.scroll + i;
                        if index < p.items.len() {
                            return Hit::PaletteItem { index };
                        }
                        return Hit::Overlay;
                    }
                }
                return Hit::Overlay;
            }
            return Hit::Overlay;
        }
        if let Some(open) = self.menu_open {
            let menus = menus();
            if let Some(menu) = menus.get(open) {
                let titles: Vec<&str> = menus.iter().map(|m| m.title).collect();
                let title_rects = menu_title_rects(self.layout.title_bar, &titles);
                if let Some(anchor) = title_rects.get(open) {
                    let drop = menu_dropdown_rect(anchor.x, anchor.bottom(), &self.layout, &menu.entries);
                    let rects = menu_entry_rects(drop, &menu.entries);
                    for (i, r) in rects.iter().enumerate() {
                        if let Some(r) = r {
                            if r.contains(x, y) {
                                return Hit::MenuItem { menu: open, item: i };
                            }
                        }
                    }
                }
            }
            for (i, r) in menu_title_rects(self.layout.title_bar, &menus.iter().map(|m| m.title).collect::<Vec<_>>()).iter().enumerate() {
                if r.contains(x, y) {
                    return Hit::MenuBarItem(i);
                }
            }
            return Hit::Overlay;
        }
        // 终端右键菜单（模态）：命中菜单项或遮罩。
        if self.terminal_menu.is_some() {
            for (action, r) in self.terminal_menu_items() {
                if r.contains(x, y) {
                    return Hit::TerminalMenuItem(action);
                }
            }
            return Hit::Overlay;
        }

        // 2) 标题栏
        let tb = self.layout.title_bar;
        if tb.contains(x, y) {
            let (sb, pb, min, max, close) = title_bar_controls(tb);
            if sb.contains(x, y) {
                return Hit::TitleAction(TitleAction::ToggleSidebar);
            }
            if pb.contains(x, y) {
                return Hit::TitleAction(TitleAction::TogglePanel);
            }
            if min.contains(x, y) {
                return Hit::WindowControl(WindowControl::Minimize);
            }
            if max.contains(x, y) {
                return Hit::WindowControl(WindowControl::Maximize);
            }
            if close.contains(x, y) {
                return Hit::WindowControl(WindowControl::Close);
            }
            let menus = menus();
            let titles: Vec<&str> = menus.iter().map(|m| m.title).collect();
            for (i, r) in menu_title_rects(tb, &titles).iter().enumerate() {
                if r.contains(x, y) {
                    return Hit::MenuBarItem(i);
                }
            }
            return Hit::TitleBar;
        }

        // 4) 状态栏
        let (left, right) = self.status_item_rects();
        for (item, rect) in left.iter().chain(right.iter()) {
            if rect.contains(x, y) {
                return Hit::StatusBar(*item);
            }
        }

        // 5) 活动栏
        let ab = self.layout.activity_bar;
        if ab.contains(x, y) {
            let item_h = 48.0;
            let top_start = ab.y + 4.0;
            for (i, view) in SidebarView::ALL.iter().enumerate() {
                let r = Rect::new(ab.x, top_start + i as f32 * item_h, ab.w, item_h);
                if r.contains(x, y) {
                    return Hit::ActivityBarItem(*view);
                }
            }
            let settings = Rect::new(ab.x, ab.bottom() - 48.0, ab.w, 48.0);
            if settings.contains(x, y) {
                return Hit::ActivityBarSettings;
            }
            let account = Rect::new(ab.x, ab.bottom() - 96.0, ab.w, 48.0);
            if account.contains(x, y) {
                return Hit::ActivityBarAccount;
            }
            return Hit::None;
        }

        // 6) 侧边栏
        if let Some(sidebar) = self.layout.sidebar {
            if self.layout.sidebar_resize.contains(x, y) {
                return Hit::SidebarResize;
            }
            if sidebar.contains(x, y) {
                if y < sidebar.y + SIDEBAR_HEADER_HEIGHT {
                    return Hit::SidebarBody;
                }
                match self.sidebar_view {
                    SidebarView::Explorer => {
                        if let Some(el) = self.explorer_layout() {
                            if el.folder_header.contains(x, y) {
                                return Hit::SidebarSection(SidebarSection::Folder);
                            }
                            if let Some(btn) = el.open_folder_button {
                                if btn.contains(x, y) {
                                    return Hit::ExplorerOpenFolderButton;
                                }
                            }
                            if self.workspace.is_some()
                                && self.explorer.folder_expanded
                                && y >= el.rows_origin_y
                                && y < el.rows_origin_y + el.rows_visible_h
                            {
                                let rel = y - el.rows_origin_y + self.explorer.scroll_y;
                                let idx = (rel / ROW_HEIGHT).floor().max(0.0) as usize;
                                if idx < self.explorer.rows.len() {
                                    return Hit::ExplorerRow(idx);
                                }
                            }
                        }
                        return Hit::SidebarBody;
                    }
                    SidebarView::Search => {
                        if !self.search.query.is_empty() && search_clear_rect(sidebar).contains(x, y) {
                            return Hit::SearchClear;
                        }
                        if search_input_rect(sidebar).contains(x, y) {
                            return Hit::SearchInput;
                        }
                        if search_case_toggle_rect(sidebar).contains(x, y) {
                            return Hit::SearchCaseToggle;
                        }
                        for row in self.search_row_rects() {
                            if row.rect.contains(x, y) {
                                return match row.matcher {
                                    None => Hit::SearchFileRow(row.group),
                                    Some(m) => Hit::SearchMatchRow {
                                        file: row.group,
                                        matcher: m,
                                    },
                                };
                            }
                        }
                        return Hit::SidebarBody;
                    }
                    _ => return Hit::SidebarBody,
                }
            }
        }

        // 7) 底部面板
        if let Some(panel) = self.layout.panel {
            if self.layout.panel_resize.contains(x, y) {
                return Hit::PanelResize;
            }
            if panel.contains(x, y) {
                let header = self.layout.panel_header;
                if header.contains(x, y) {
                    let titles: Vec<&str> = PanelTab::ALL.iter().map(|t| t.title()).collect();
                    for (i, r) in panel_tab_rects(header, &titles).iter().enumerate() {
                        if r.contains(x, y) {
                            return Hit::PanelTab(PanelTab::ALL[i]);
                        }
                    }
                    if panel_close_rect(header).contains(x, y) {
                        return Hit::PanelClose;
                    }
                    if panel_maximize_rect(header).contains(x, y) {
                        return Hit::PanelMaximize;
                    }
                    return Hit::PanelBody;
                }
                return Hit::PanelBody;
            }
        }

        // 8) 编辑器区域
        let area = self.layout.editor_area;
        if area.contains(x, y) {
            let tab_bar = self.layout.tab_bar;
            if tab_bar.contains(x, y) {
                let titles: Vec<String> = self.tabs.iter().map(|t| t.doc.title.clone()).collect();
                let refs: Vec<&str> = titles.iter().map(String::as_str).collect();
                let limit = tab_bar.right() - TAB_ACTIONS_WIDTH;
                for (i, tr) in tab_rects(tab_bar, &refs).iter().enumerate() {
                    if tr.rect.x >= limit {
                        break;
                    }
                    if tr.close.contains(x, y) {
                        return Hit::TabClose { index: i };
                    }
                    if tr.rect.contains(x, y) {
                        return Hit::Tab { index: i };
                    }
                }
                let more = Rect::new(limit, tab_bar.y, TAB_ACTIONS_WIDTH, tab_bar.h);
                if more.contains(x, y) {
                    return Hit::EditorMore;
                }
                return Hit::TabBar;
            }
            if self.layout.breadcrumb.contains(x, y) {
                return Hit::Breadcrumb;
            }
            // 编辑器内查找 / 替换浮层（覆盖在编辑器右上角，优先于编辑器命中）
            if self.find.open && self.active_tab.is_some() {
                let fl = find_layout(self.layout.editor, self.find.show_replace);
                if fl.rect.contains(x, y) {
                    if fl.close.contains(x, y) {
                        return Hit::FindClose;
                    }
                    if fl.toggle_replace.contains(x, y) {
                        return Hit::FindToggleReplace;
                    }
                    if fl.find_input.contains(x, y) {
                        return Hit::FindInput;
                    }
                    if fl.case_toggle.contains(x, y) {
                        return Hit::FindCaseToggle;
                    }
                    if fl.word_toggle.contains(x, y) {
                        return Hit::FindWordToggle;
                    }
                    if fl.prev.contains(x, y) {
                        return Hit::FindPrev;
                    }
                    if fl.next.contains(x, y) {
                        return Hit::FindNext;
                    }
                    if let Some(r) = fl.replace_input {
                        if r.contains(x, y) {
                            return Hit::ReplaceInput;
                        }
                    }
                    if let Some(r) = fl.replace_one {
                        if r.contains(x, y) {
                            return Hit::FindReplaceOne;
                        }
                    }
                    if let Some(r) = fl.replace_all {
                        if r.contains(x, y) {
                            return Hit::FindReplaceAll;
                        }
                    }
                    return Hit::FindPanel;
                }
            }
            if self.layout.editor.contains(x, y) {
                if self.active_tab.is_none() {
                    let wl = self.welcome_layout();
                    for (rect, action) in &wl.buttons {
                        if rect.contains(x, y) {
                            return Hit::WelcomeAction(*action);
                        }
                    }
                    for (rect, idx) in &wl.recents {
                        if rect.contains(x, y) {
                            return Hit::WelcomeAction(WelcomeAction::Recent(*idx));
                        }
                    }
                    return Hit::None;
                }
                let geo = self.editor_geometry();
                if let Some(m) = geo.minimap {
                    if m.contains(x, y) {
                        return Hit::Minimap;
                    }
                }
                if geo.scrollbar.contains(x, y) {
                    return Hit::Scrollbar;
                }
                return Hit::Editor;
            }
            return Hit::None;
        }

        Hit::None
    }

}
