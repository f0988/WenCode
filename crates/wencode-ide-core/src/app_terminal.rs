impl IdeApp {
    /// 终端正文字号（随编辑器缩放）。
    pub fn terminal_font_size(&self) -> f32 {
        TERMINAL_FONT_SIZE * self.zoom
    }

    /// 终端行高（随编辑器缩放）。
    pub fn terminal_line_height(&self) -> f32 {
        TERMINAL_LINE_HEIGHT * self.zoom
    }

    /// 终端等宽字符宽度（按字号比例换算）。
    pub fn terminal_char_width(&self) -> f32 {
        self.char_width * (TERMINAL_FONT_SIZE / EDITOR_FONT_SIZE)
    }

    /// 终端正文矩形（仅当底部面板显示终端标签时）。
    pub fn terminal_body_rect(&self) -> Option<Rect> {
        if !self.panel_visible || self.panel_tab != PanelTab::Terminal {
            return None;
        }
        let panel = self.layout.panel?;
        let header = self.layout.panel_header;
        let body = Rect::new(
            panel.x,
            header.bottom(),
            panel.w,
            (panel.bottom() - header.bottom()).max(0.0),
        );
        if body.w < 40.0 || body.h < 20.0 {
            None
        } else {
            Some(body)
        }
    }

    fn terminal_grid_for_body(&self, body: Rect) -> (u16, u16) {
        let char_w = self.terminal_char_width().max(1.0);
        let line_h = self.terminal_line_height().max(1.0);
        let usable_w = (body.w - TERMINAL_PAD_X * 2.0).max(char_w);
        let usable_h = (body.h - TERMINAL_PAD_Y * 2.0).max(line_h);
        let cols = (usable_w / char_w).floor().clamp(20.0, 400.0) as u16;
        let rows = (usable_h / line_h).floor().clamp(3.0, 200.0) as u16;
        (cols, rows)
    }

    /// 把屏幕坐标换算为终端视口内的单元格 `(行, 列)`；超出网格时夹取到边缘。
    fn terminal_cell_at(&self, x: f32, y: f32) -> Option<(usize, usize)> {
        let body = self.terminal_body_rect()?;
        let rows = self.terminal.emulator.visible_rows();
        if rows.is_empty() {
            return None;
        }
        let char_w = self.terminal_char_width().max(1.0);
        let line_h = self.terminal_line_height().max(1.0);
        let ox = body.x + TERMINAL_PAD_X;
        let oy = body.y + TERMINAL_PAD_Y;
        let row = ((y - oy) / line_h).floor();
        let row = row.clamp(0.0, (rows.len() - 1) as f32) as usize;
        let cols = rows[row].len().max(1);
        let col = ((x - ox) / char_w).floor();
        let col = col.clamp(0.0, (cols - 1) as f32) as usize;
        Some((row, col))
    }

    /// 终端右键菜单的矩形与各菜单项矩形（已夹取在窗口范围内）。
    fn terminal_menu_layout(
        &self,
    ) -> Option<(
        Rect,
        [(TerminalMenuAction, Rect); TERMINAL_MENU_ACTIONS.len()],
    )> {
        let menu = self.terminal_menu?;
        let height = TERMINAL_MENU_PADDING * 2.0
            + TERMINAL_MENU_ACTIONS.len() as f32 * TERMINAL_MENU_ITEM_HEIGHT;
        let x = menu.x.clamp(0.0, (self.width - TERMINAL_MENU_WIDTH).max(0.0));
        let y = menu.y.clamp(0.0, (self.height - height).max(0.0));
        let rect = Rect::new(x, y, TERMINAL_MENU_WIDTH, height);
        let items = std::array::from_fn(|i| {
            let r = Rect::new(
                x + TERMINAL_MENU_PADDING,
                y + TERMINAL_MENU_PADDING + i as f32 * TERMINAL_MENU_ITEM_HEIGHT,
                TERMINAL_MENU_WIDTH - TERMINAL_MENU_PADDING * 2.0,
                TERMINAL_MENU_ITEM_HEIGHT,
            );
            (TERMINAL_MENU_ACTIONS[i], r)
        });
        Some((rect, items))
    }

    /// 当前终端右键菜单的外框矩形（未打开时为 None）。
    pub fn terminal_menu_rect(&self) -> Option<Rect> {
        self.terminal_menu_layout().map(|(rect, _)| rect)
    }

    /// 当前终端右键菜单各项的矩形（未打开时为空）。
    pub fn terminal_menu_items(&self) -> Vec<(TerminalMenuAction, Rect)> {
        self.terminal_menu_layout()
            .map(|(_, items)| items.to_vec())
            .unwrap_or_default()
    }

    /// 指定菜单动作当前是否可用。
    pub fn terminal_menu_enabled(&self, action: TerminalMenuAction) -> bool {
        match action {
            TerminalMenuAction::Copy | TerminalMenuAction::ClearSelection => {
                !self.terminal.selected_text.is_empty()
            }
            TerminalMenuAction::Paste => self.terminal.is_running(),
            TerminalMenuAction::SelectAll => self
                .terminal
                .emulator
                .visible_rows()
                .iter()
                .any(|row| row.iter().any(|cell| cell.ch != ' ' && cell.ch != '\0')),
            TerminalMenuAction::ClearTerminal | TerminalMenuAction::RestartTerminal => true,
        }
    }

    /// 执行终端右键菜单动作；副作用写入 `effects`。
    fn apply_terminal_menu_action(
        &mut self,
        action: TerminalMenuAction,
        effects: &mut Vec<Effect>,
    ) {
        match action {
            TerminalMenuAction::Copy => {
                if !self.terminal.selected_text.is_empty() {
                    effects.push(Effect::SetClipboard(self.terminal.selected_text.clone()));
                }
            }
            TerminalMenuAction::Paste => {
                if self.terminal.is_running() {
                    effects.push(Effect::RequestPaste);
                }
            }
            TerminalMenuAction::SelectAll => {
                let rows = self.terminal.emulator.visible_rows();
                if let Some(last_row) = rows
                    .iter()
                    .rposition(|row| row.iter().any(|cell| cell.ch != ' ' && cell.ch != '\0'))
                {
                    let last_col = rows[last_row].len().saturating_sub(1);
                    self.terminal.set_selection((0, 0), (last_row, last_col));
                }
            }
            TerminalMenuAction::ClearSelection => {
                self.terminal.clear_selection();
            }
            TerminalMenuAction::ClearTerminal => {
                if self.terminal.is_running() {
                    // 发送 Ctrl+L 给 shell；同时清理本地选区与回滚视图。
                    self.terminal.emulator.scroll_to_bottom();
                    self.terminal.clear_selection();
                    effects.push(Effect::TerminalWrite(vec![0x0c]));
                } else {
                    self.terminal.emulator.reset();
                    self.terminal.clear_selection();
                }
            }
            TerminalMenuAction::RestartTerminal => {
                self.terminal.emulator.reset();
                self.terminal.clear_selection();
                self.terminal.status = TerminalStatus::NotStarted;
                self.terminal.focused = true;
                self.sync_terminal(effects);
            }
        }
    }

    /// 终端当前是否应独占键盘输入。
    fn terminal_captures_keyboard(&self) -> bool {
        self.terminal.focused && self.terminal_body_rect().is_some()
    }

    /// 根据当前面板布局同步终端尺寸；首次显示终端时请求平台层启动 PTY。
    fn sync_terminal(&mut self, effects: &mut Vec<Effect>) {
        let Some(body) = self.terminal_body_rect() else {
            self.terminal.focused = false;
            self.terminal_menu = None;
            return;
        };
        let (cols, rows) = self.terminal_grid_for_body(body);
        match self.terminal.status {
            TerminalStatus::NotStarted => {
                self.terminal.cols = cols;
                self.terminal.rows = rows;
                self.terminal
                    .emulator
                    .resize(cols as usize, rows as usize);
                self.terminal.status = TerminalStatus::Running;
                let cwd = self.workspace.as_ref().map(|w| w.root.clone());
                effects.push(Effect::TerminalSpawn { cols, rows, cwd });
            }
            TerminalStatus::Running => {
                if cols != self.terminal.cols || rows != self.terminal.rows {
                    self.terminal.cols = cols;
                    self.terminal.rows = rows;
                    self.terminal
                        .emulator
                        .resize(cols as usize, rows as usize);
                    self.terminal.clear_selection();
                    effects.push(Effect::TerminalResize { cols, rows });
                }
            }
            TerminalStatus::Exited(_) | TerminalStatus::Failed(_) => {}
        }
    }

    fn handle_terminal_key(&mut self, key: Key, modifiers: Modifiers) -> Vec<Effect> {
        let mut effects = Vec::new();
        // 终端聚焦时仍保留少数全局快捷键。
        if modifiers.ctrl && !modifiers.alt && key == Key::Backquote {
            return self.execute_command(CommandId::ToggleTerminal);
        }
        if key == Key::F11 {
            return self.execute_command(CommandId::ToggleFullScreen);
        }
        if key == Key::F1
            || (modifiers.ctrl
                && modifiers.shift
                && matches!(key, Key::Letter('P')))
        {
            self.open_palette(PaletteMode::Commands);
            return effects;
        }

        // 进程未运行：Enter 重新启动终端，其余按键消费掉。
        if !self.terminal.is_running() {
            if key == Key::Enter {
                self.terminal.emulator.reset();
                self.terminal.status = TerminalStatus::NotStarted;
                self.terminal.focused = true;
                self.terminal.clear_selection();
            }
            return effects;
        }

        // Ctrl+C / Ctrl+Shift+C：有选区时复制，无选区时 Ctrl+C 仍发送中断信号。
        if modifiers.ctrl && !modifiers.alt && key == Key::Letter('C') {
            if !self.terminal.selected_text.is_empty() {
                let text = self.terminal.selected_text.clone();
                effects.push(Effect::SetClipboard(text));
                return effects;
            }
            if modifiers.shift {
                // Ctrl+Shift+C 在无选区时保持静默，避免向 shell 发送 SIGINT。
                return effects;
            }
        }

        // Shift+PageUp / PageDown 浏览滚动历史，不发给 shell。
        if modifiers.shift && matches!(key, Key::PageUp | Key::PageDown) {
            let step = (self.terminal.rows as usize / 2).max(1);
            if key == Key::PageUp {
                self.terminal.emulator.scroll_view_up(step);
            } else {
                self.terminal.emulator.scroll_view_down(step);
            }
            self.terminal.clear_selection();
            return effects;
        }

        let ctrl = modifiers.ctrl;
        let shift = modifiers.shift;
        let alt = modifiers.alt;
        let app_cursor = self.terminal.emulator.app_cursor_keys();
        let mod_code = 1 + (shift as u8) + ((alt as u8) << 1) + ((ctrl as u8) << 2);

        let mut out: Vec<u8> = Vec::new();
        match key {
            Key::Left | Key::Right | Key::Up | Key::Down | Key::Home | Key::End => {
                let final_byte = match key {
                    Key::Up => b'A',
                    Key::Down => b'B',
                    Key::Right => b'C',
                    Key::Left => b'D',
                    Key::Home => b'H',
                    _ => b'F',
                };
                if ctrl || shift || alt {
                    let seq = format!("\x1b[1;{}{}", mod_code, final_byte as char);
                    out.extend_from_slice(seq.as_bytes());
                } else if app_cursor {
                    out.extend_from_slice(&[0x1b, b'O', final_byte]);
                } else {
                    out.extend_from_slice(&[0x1b, b'[', final_byte]);
                }
            }
            Key::Enter => {
                if alt {
                    out.push(0x1b);
                }
                out.push(b'\r');
            }
            Key::Backspace => {
                if alt {
                    out.push(0x1b);
                }
                out.push(0x7f);
            }
            Key::Tab => {
                if shift {
                    out.extend_from_slice(b"\x1b[Z");
                } else {
                    if alt {
                        out.push(0x1b);
                    }
                    out.push(b'\t');
                }
            }
            Key::Escape => out.push(0x1b),
            Key::Delete => {
                if ctrl || shift || alt {
                    let seq = format!("\x1b[3;{}~", mod_code);
                    out.extend_from_slice(seq.as_bytes());
                } else {
                    out.extend_from_slice(b"\x1b[3~");
                }
            }
            Key::PageUp => {
                if ctrl || alt {
                    let seq = format!("\x1b[5;{}~", mod_code);
                    out.extend_from_slice(seq.as_bytes());
                } else {
                    out.extend_from_slice(b"\x1b[5~");
                }
            }
            Key::PageDown => {
                if ctrl || alt {
                    let seq = format!("\x1b[6;{}~", mod_code);
                    out.extend_from_slice(seq.as_bytes());
                } else {
                    out.extend_from_slice(b"\x1b[6~");
                }
            }
            Key::F3 => out.extend_from_slice(b"\x1bOR"),
            Key::F5 => out.extend_from_slice(b"\x1b[15~"),
            Key::Letter(ch) => {
                if ctrl {
                    if alt {
                        out.push(0x1b);
                    }
                    let code = (ch.to_ascii_uppercase() as u8) & 0x1f;
                    out.push(code);
                } else if alt {
                    out.push(0x1b);
                    out.push(ch.to_ascii_lowercase() as u8);
                } else {
                    out.push(ch as u8);
                }
            }
            Key::Slash if ctrl && !alt => out.push(0x1f),
            _ => {}
        }
        if !out.is_empty() {
            self.terminal.emulator.scroll_to_bottom();
            self.terminal.clear_selection();
            effects.push(Effect::TerminalWrite(out));
        }
        effects
    }

}
