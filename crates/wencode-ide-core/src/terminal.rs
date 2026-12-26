//! 终端模拟器与终端状态。
//!
//! 这里实现一个纯安全 Rust 的 ANSI / VT 终端内核：
//! - 主屏 / 备用屏、滚动区域、滚动历史与视口回滚；
//! - 增量 UTF-8 解码（多字节字符可跨 `feed` 分片）；
//! - 常用 CSI / SGR / OSC / 私有模式序列；
//! - 宽字符（CJK / Emoji）占两格，第二格用 `'\0'` 作为延续标记；
//! - 生成 DSR / DA 等需要回写给 PTY 的应答字节。

use std::collections::VecDeque;

use crate::theme::{self, Color};

/// 主屏最多保留的历史行数。
pub const MAX_SCROLLBACK: usize = 5000;

/// 终端颜色（SGR 解析结果）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TermColor {
    /// 使用主题默认前景 / 背景色。
    #[default]
    Default,
    /// ANSI 256 色索引。
    Indexed(u8),
    /// 24 位真彩色。
    Rgb(u8, u8, u8),
}

/// 单元格样式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellStyle {
    /// 前景色。
    pub fg: TermColor,
    /// 背景色。
    pub bg: TermColor,
    /// 加粗。
    pub bold: bool,
    /// 淡化。
    pub dim: bool,
    /// 斜体。
    pub italic: bool,
    /// 下划线。
    pub underline: bool,
    /// 反色（交换前景 / 背景）。
    pub inverse: bool,
    /// 删除线。
    pub strikethrough: bool,
}

impl Default for CellStyle {
    fn default() -> Self {
        Self {
            fg: TermColor::Default,
            bg: TermColor::Default,
            bold: false,
            dim: false,
            italic: false,
            underline: false,
            inverse: false,
            strikethrough: false,
        }
    }
}

/// 终端单元格。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cell {
    /// 字符。宽字符的第二个单元格为 `'\0'`。
    pub ch: char,
    /// 样式。
    pub style: CellStyle,
}

impl Cell {
    fn blank(style: CellStyle) -> Self {
        Self { ch: ' ', style }
    }
}

/// VS Code Dark 风格的 16 色 ANSI 调色板。
const ANSI_16: [Color; 16] = [
    theme::rgb(0x00, 0x00, 0x00),
    theme::rgb(0xCD, 0x31, 0x31),
    theme::rgb(0x0D, 0xBC, 0x79),
    theme::rgb(0xE5, 0xE5, 0x10),
    theme::rgb(0x24, 0x72, 0xC8),
    theme::rgb(0xBC, 0x3F, 0xBC),
    theme::rgb(0x11, 0xA8, 0xCD),
    theme::rgb(0xE5, 0xE5, 0xE5),
    theme::rgb(0x66, 0x66, 0x66),
    theme::rgb(0xF1, 0x4C, 0x4C),
    theme::rgb(0x23, 0xD1, 0x8B),
    theme::rgb(0xF5, 0xF5, 0x43),
    theme::rgb(0x3B, 0x8E, 0xEA),
    theme::rgb(0xD6, 0x70, 0xD6),
    theme::rgb(0x29, 0xB8, 0xDB),
    theme::rgb(0xFF, 0xFF, 0xFF),
];

/// 把 ANSI 256 色索引解析为主题色。
pub fn ansi_color(index: u8) -> Color {
    if index < 16 {
        return ANSI_16[index as usize];
    }
    if index < 232 {
        const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
        let i = (index - 16) as usize;
        let r = LEVELS[i / 36];
        let g = LEVELS[(i / 6) % 6];
        let b = LEVELS[i % 6];
        return theme::rgb(r, g, b);
    }
    let v = 8u8.saturating_add(10u8.saturating_mul(index - 232));
    theme::rgb(v, v, v)
}

/// 把单元格样式解析成实际前景 / 背景颜色（已处理反色）。
pub fn resolve_colors(style: CellStyle, default_fg: Color, default_bg: Color) -> (Color, Color) {
    let mut fg = match style.fg {
        TermColor::Default => default_fg,
        TermColor::Indexed(i) => ansi_color(i),
        TermColor::Rgb(r, g, b) => theme::rgb(r, g, b),
    };
    let mut bg = match style.bg {
        TermColor::Default => default_bg,
        TermColor::Indexed(i) => ansi_color(i),
        TermColor::Rgb(r, g, b) => theme::rgb(r, g, b),
    };
    if style.inverse {
        std::mem::swap(&mut fg, &mut bg);
    }
    (fg, bg)
}

/// 估算一个字符占用的终端列数。
pub fn char_width(ch: char) -> usize {
    let cp = ch as u32;
    if cp == 0 {
        return 0;
    }
    if cp < 0x20 || (0x7F..0xA0).contains(&cp) {
        return 0;
    }
    // 组合记号、零宽字符不占列。
    if matches!(
        cp,
        0x0300..=0x036F
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x20D0..=0x20FF
            | 0xFE20..=0xFE2F
            | 0x200B..=0x200F
            | 0xFEFF
    ) {
        return 0;
    }
    if matches!(
        cp,
        0x1100..=0x115F
            | 0x2E80..=0x303E
            | 0x3041..=0x33FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xA000..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE6F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1F300..=0x1FAFF
            | 0x20000..=0x3FFFD
    ) {
        return 2;
    }
    1
}

fn erased_cell(style: CellStyle) -> Cell {
    Cell {
        ch: ' ',
        style: CellStyle {
            bg: style.bg,
            ..CellStyle::default()
        },
    }
}

fn blank_row(cols: usize, style: CellStyle) -> Vec<Cell> {
    let cell = erased_cell(style);
    vec![cell; cols.max(1)]
}

/// 单块屏幕（主屏或备用屏）。
struct Screen {
    grid: Vec<Vec<Cell>>,
    cursor_row: usize,
    cursor_col: usize,
    scroll_top: usize,
    scroll_bottom: usize,
    wrap_pending: bool,
    cursor_visible: bool,
    auto_wrap: bool,
    insert_mode: bool,
    saved_cursor: Option<(usize, usize)>,
}

impl Screen {
    fn new(cols: usize, rows: usize) -> Self {
        let cols = cols.max(2);
        let rows = rows.max(1);
        let grid = (0..rows)
            .map(|_| blank_row(cols, CellStyle::default()))
            .collect();
        Self {
            grid,
            cursor_row: 0,
            cursor_col: 0,
            scroll_top: 0,
            scroll_bottom: rows - 1,
            wrap_pending: false,
            cursor_visible: true,
            auto_wrap: true,
            insert_mode: false,
            saved_cursor: None,
        }
    }

    fn rows(&self) -> usize {
        self.grid.len().max(1)
    }

    fn cols(&self) -> usize {
        self.grid.first().map(|r| r.len()).unwrap_or(2).max(1)
    }

    fn reset(&mut self, cols: usize, rows: usize) {
        *self = Self::new(cols, rows);
    }

    fn resize(&mut self, cols: usize, rows: usize) {
        let cols = cols.max(2);
        let rows = rows.max(1);
        let mut new_grid = vec![blank_row(cols, CellStyle::default()); rows];
        for r in 0..rows.min(self.grid.len()) {
            for c in 0..cols.min(self.grid[r].len()) {
                new_grid[r][c] = self.grid[r][c].clone();
            }
            // 截断宽字符时不要把孤立的前导格或延续格留在右边界。
            if cols < self.grid[r].len() && new_grid[r][cols - 1].ch != '\0' {
                let ch = new_grid[r][cols - 1].ch;
                if char_width(ch) == 2 {
                    new_grid[r][cols - 1] = Cell::blank(CellStyle::default());
                }
            }
        }
        self.grid = new_grid;
        self.cursor_row = self.cursor_row.min(rows - 1);
        self.cursor_col = self.cursor_col.min(cols - 1);
        self.scroll_top = 0;
        self.scroll_bottom = rows - 1;
        self.wrap_pending = false;
    }

    /// 换行（索引）。若滚动区域整体上卷，返回被移出的行以及它是否来自主屏顶部。
    fn line_feed(&mut self, erase_style: CellStyle) -> Option<(bool, Vec<Cell>)> {
        self.wrap_pending = false;
        if self.cursor_row == self.scroll_bottom {
            let cols = self.cols();
            let removed = self.grid.remove(self.scroll_top);
            let blank = blank_row(cols, erase_style);
            let insert_at = self.scroll_bottom.min(self.grid.len());
            self.grid.insert(insert_at, blank);
            if self.scroll_top == 0 {
                Some((true, removed))
            } else {
                Some((false, removed))
            }
        } else if self.cursor_row + 1 < self.rows() {
            self.cursor_row += 1;
            None
        } else {
            None
        }
    }

    /// 反向索引（ESC M）。
    fn reverse_index(&mut self, erase_style: CellStyle) {
        self.wrap_pending = false;
        if self.cursor_row == self.scroll_top {
            let cols = self.cols();
            let bottom = self.scroll_bottom.min(self.grid.len().saturating_sub(1));
            if bottom < self.grid.len() {
                self.grid.remove(bottom);
            }
            self.grid.insert(self.scroll_top.min(self.grid.len()), blank_row(cols, erase_style));
        } else if self.cursor_row > 0 {
            self.cursor_row -= 1;
        }
    }

    fn erase_line(&mut self, mode: usize, style: CellStyle) {
        let cols = self.cols();
        let row = self.cursor_row.min(self.rows() - 1);
        let col = self.cursor_col.min(cols - 1);
        let cell = erased_cell(style);
        let line = &mut self.grid[row];
        match mode {
            0 => {
                for c in col..cols {
                    line[c] = cell.clone();
                }
            }
            1 => {
                for c in 0..=col {
                    line[c] = cell.clone();
                }
            }
            2 => {
                for c in 0..cols {
                    line[c] = cell.clone();
                }
            }
            _ => {}
        }
    }

    fn erase_display(&mut self, mode: usize, style: CellStyle) {
        let cols = self.cols();
        let rows = self.rows();
        let row = self.cursor_row.min(rows - 1);
        let col = self.cursor_col.min(cols - 1);
        let cell = erased_cell(style);
        match mode {
            0 => {
                for c in col..cols {
                    self.grid[row][c] = cell.clone();
                }
                for r in row + 1..rows {
                    for c in 0..cols {
                        self.grid[r][c] = cell.clone();
                    }
                }
            }
            1 => {
                for r in 0..row {
                    for c in 0..cols {
                        self.grid[r][c] = cell.clone();
                    }
                }
                for c in 0..=col {
                    self.grid[row][c] = cell.clone();
                }
            }
            2 => {
                for r in 0..rows {
                    for c in 0..cols {
                        self.grid[r][c] = cell.clone();
                    }
                }
            }
            _ => {}
        }
    }

    fn insert_lines(&mut self, n: usize, style: CellStyle) {
        let cols = self.cols();
        let row = self.cursor_row.min(self.rows() - 1);
        if row < self.scroll_top || row > self.scroll_bottom {
            return;
        }
        for _ in 0..n.max(1) {
            let bottom = self.scroll_bottom.min(self.grid.len() - 1);
            self.grid.remove(bottom);
            self.grid
                .insert(row.min(self.grid.len()), blank_row(cols, style));
        }
    }

    fn delete_lines(&mut self, n: usize, style: CellStyle) {
        let cols = self.cols();
        let row = self.cursor_row.min(self.rows() - 1);
        if row < self.scroll_top || row > self.scroll_bottom {
            return;
        }
        for _ in 0..n.max(1) {
            if row < self.grid.len() {
                self.grid.remove(row);
            }
            let at = self.scroll_bottom.min(self.grid.len());
            self.grid.insert(at, blank_row(cols, style));
        }
    }

    fn scroll_region_up(&mut self, n: usize, style: CellStyle) {
        let cols = self.cols();
        for _ in 0..n.max(1) {
            if self.scroll_top < self.grid.len() {
                self.grid.remove(self.scroll_top);
                let at = self.scroll_bottom.min(self.grid.len());
                self.grid.insert(at, blank_row(cols, style));
            }
        }
    }

    fn scroll_region_down(&mut self, n: usize, style: CellStyle) {
        let cols = self.cols();
        for _ in 0..n.max(1) {
            let bottom = self.scroll_bottom.min(self.grid.len().saturating_sub(1));
            if bottom < self.grid.len() {
                self.grid.remove(bottom);
                let at = self.scroll_top.min(self.grid.len());
                self.grid.insert(at, blank_row(cols, style));
            }
        }
    }

    fn delete_chars(&mut self, n: usize, style: CellStyle) {
        let cols = self.cols();
        let row = self.cursor_row.min(self.rows() - 1);
        let col = self.cursor_col.min(cols - 1);
        let line = &mut self.grid[row];
        let n = n.min(cols.saturating_sub(col));
        for _ in 0..n {
            line.remove(col);
        }
        let cell = erased_cell(style);
        line.resize(cols, cell);
    }

    fn insert_chars(&mut self, n: usize, style: CellStyle) {
        let cols = self.cols();
        let row = self.cursor_row.min(self.rows() - 1);
        let col = self.cursor_col.min(cols - 1);
        let line = &mut self.grid[row];
        let cell = erased_cell(style);
        for _ in 0..n.min(cols.saturating_sub(col)) {
            line.insert(col, cell.clone());
        }
        line.truncate(cols);
    }

    fn erase_chars(&mut self, n: usize, style: CellStyle) {
        let cols = self.cols();
        let row = self.cursor_row.min(self.rows() - 1);
        let col = self.cursor_col.min(cols - 1);
        let cell = erased_cell(style);
        let line = &mut self.grid[row];
        for c in col..(col + n).min(cols) {
            line[c] = cell.clone();
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ParserState {
    Ground,
    Escape,
    Csi,
    Osc,
    OscEsc,
    Dcs,
    DcsEsc,
    Charset,
}

/// 终端姿态：把不可变状态（grid/cursor）和解析器状态分离管理，便于测试与平台层读取。
pub struct Terminal {
    cols: usize,
    rows: usize,
    primary: Screen,
    alt: Screen,
    alt_active: bool,
    scrollback: VecDeque<Vec<Cell>>,
    view_offset: usize,
    current_style: CellStyle,
    app_cursor_keys: bool,
    bracketed_paste: bool,
    auto_wrap: bool,
    title: Option<String>,
    state: ParserState,
    csi_buf: Vec<u8>,
    osc_buf: Vec<u8>,
    utf8_buf: [u8; 4],
    utf8_len: usize,
    utf8_expected: usize,
}

impl Terminal {
    /// 创建指定尺寸的终端模拟器。
    pub fn new(cols: usize, rows: usize) -> Self {
        let cols = cols.max(2);
        let rows = rows.max(1);
        Self {
            cols,
            rows,
            primary: Screen::new(cols, rows),
            alt: Screen::new(cols, rows),
            alt_active: false,
            scrollback: VecDeque::new(),
            view_offset: 0,
            current_style: CellStyle::default(),
            app_cursor_keys: false,
            bracketed_paste: false,
            auto_wrap: true,
            title: None,
            state: ParserState::Ground,
            csi_buf: Vec::new(),
            osc_buf: Vec::new(),
            utf8_buf: [0; 4],
            utf8_len: 0,
            utf8_expected: 0,
        }
    }

    /// 列数。
    pub fn cols(&self) -> usize {
        self.cols
    }

    /// 行数。
    pub fn rows(&self) -> usize {
        self.rows
    }

    /// 当前是否处于备用屏。
    pub fn is_alt_screen(&self) -> bool {
        self.alt_active
    }

    /// 是否启用 bracketed paste 模式。
    pub fn bracketed_paste(&self) -> bool {
        self.bracketed_paste
    }

    /// 方向键是否使用应用光标键模式（SS3）。
    pub fn app_cursor_keys(&self) -> bool {
        self.app_cursor_keys
    }

    /// 窗口标题（OSC 0 / 2 设置）。
    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    /// 滚动历史行数。
    pub fn scrollback_len(&self) -> usize {
        self.scrollback.len()
    }

    /// 当前视口相对底部的回滚行数。
    pub fn view_offset(&self) -> usize {
        self.view_offset
    }

    /// 向上回滚历史，返回实际滚动的行数。
    pub fn scroll_view_up(&mut self, lines: usize) -> usize {
        if self.alt_active {
            return 0;
        }
        let old = self.view_offset;
        self.view_offset = (self.view_offset + lines).min(self.scrollback.len());
        self.view_offset - old
    }

    /// 向下回滚历史，返回实际滚动的行数。
    pub fn scroll_view_down(&mut self, lines: usize) -> usize {
        if self.alt_active {
            return 0;
        }
        let old = self.view_offset;
        self.view_offset = self.view_offset.saturating_sub(lines);
        old - self.view_offset
    }

    /// 回到实时输出底部。
    pub fn scroll_to_bottom(&mut self) {
        self.view_offset = 0;
    }

    /// 当前可见的 `rows` 行（包含回滚历史；备用屏只看备用屏网格）。
    pub fn visible_rows(&self) -> Vec<&[Cell]> {
        if self.alt_active {
            return (0..self.rows)
                .map(|r| self.alt.grid[r].as_slice())
                .collect();
        }
        let sb = self.scrollback.len();
        let offset = self.view_offset.min(sb);
        let start = sb - offset;
        let mut out = Vec::with_capacity(self.rows);
        for i in 0..self.rows {
            let gi = start + i;
            if gi < sb {
                out.push(self.scrollback[gi].as_slice());
            } else {
                let r = (gi - sb).min(self.rows - 1);
                out.push(self.primary.grid[r].as_slice());
            }
        }
        out
    }

    /// 光标在当前可见视口中的 `(行, 列)`；不可见（隐藏 / 回滚历史中）时返回 `None`。
    pub fn cursor_view_pos(&self) -> Option<(usize, usize)> {
        let screen = if self.alt_active {
            &self.alt
        } else {
            &self.primary
        };
        if !screen.cursor_visible {
            return None;
        }
        if !self.alt_active && self.view_offset > 0 {
            return None;
        }
        Some((
            screen.cursor_row.min(self.rows - 1),
            screen.cursor_col.min(self.cols - 1),
        ))
    }

    /// 重置终端到初始状态（保留当前尺寸）。
    pub fn reset(&mut self) {
        self.primary.reset(self.cols, self.rows);
        self.alt.reset(self.cols, self.rows);
        self.alt_active = false;
        self.scrollback.clear();
        self.view_offset = 0;
        self.current_style = CellStyle::default();
        self.app_cursor_keys = false;
        self.bracketed_paste = false;
        self.auto_wrap = true;
        self.title = None;
        self.state = ParserState::Ground;
        self.csi_buf.clear();
        self.osc_buf.clear();
        self.utf8_len = 0;
        self.utf8_expected = 0;
    }

    /// 调整终端尺寸。
    pub fn resize(&mut self, cols: usize, rows: usize) {
        let cols = cols.max(2);
        let rows = rows.max(1);
        if cols == self.cols && rows == self.rows {
            return;
        }
        self.cols = cols;
        self.rows = rows;
        self.primary.resize(cols, rows);
        self.alt.resize(cols, rows);
        let filler = erased_cell(self.current_style);
        for line in self.scrollback.iter_mut() {
            line.resize(cols, filler.clone());
        }
        self.view_offset = self.view_offset.min(self.scrollback.len());
    }

    fn active(&self) -> &Screen {
        if self.alt_active {
            &self.alt
        } else {
            &self.primary
        }
    }

    fn active_mut(&mut self) -> &mut Screen {
        if self.alt_active {
            &mut self.alt
        } else {
            &mut self.primary
        }
    }

    /// 喂入 PTY 输出字节，返回需要写回 PTY 的应答字节（DSR / DA 等）。
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut replies = Vec::new();
        for &b in bytes {
            self.feed_byte(b, &mut replies);
        }
        replies
    }

    fn feed_byte(&mut self, b: u8, replies: &mut Vec<u8>) {
        // 只有在 Ground 状态下才累积 UTF-8，ESC 序列本身全部是 ASCII。
        if self.state == ParserState::Ground && self.utf8_expected > 0 {
            if b & 0xC0 == 0x80 {
                self.utf8_buf[self.utf8_len] = b;
                self.utf8_len += 1;
                if self.utf8_len == self.utf8_expected {
                    let ch = std::str::from_utf8(&self.utf8_buf[..self.utf8_len])
                        .ok()
                        .and_then(|s| s.chars().next());
                    self.utf8_expected = 0;
                    self.utf8_len = 0;
                    self.print_char(ch.unwrap_or('\u{FFFD}'));
                }
                return;
            }
            // 非续字节：丢弃残缺序列，继续把当前字节当作新输入处理。
            self.utf8_expected = 0;
            self.utf8_len = 0;
        }

        match self.state {
            ParserState::Ground => match b {
                0x1b => self.state = ParserState::Escape,
                0x00..=0x1f => self.handle_control(b),
                0x7f => {}
                0x20..=0x7e => self.print_char(b as char),
                0xc2..=0xdf => {
                    self.utf8_buf[0] = b;
                    self.utf8_len = 1;
                    self.utf8_expected = 2;
                }
                0xe0..=0xef => {
                    self.utf8_buf[0] = b;
                    self.utf8_len = 1;
                    self.utf8_expected = 3;
                }
                0xf0..=0xf4 => {
                    self.utf8_buf[0] = b;
                    self.utf8_len = 1;
                    self.utf8_expected = 4;
                }
                _ => self.print_char('\u{FFFD}'),
            },
            ParserState::Escape => match b {
                b'[' => {
                    self.state = ParserState::Csi;
                    self.csi_buf.clear();
                }
                b']' => {
                    self.state = ParserState::Osc;
                    self.osc_buf.clear();
                }
                b'P' | b'X' | b'^' | b'_' => self.state = ParserState::Dcs,
                b'(' | b')' | b'*' | b'+' | b'#' | b'%' => {
                    self.state = ParserState::Charset
                }
                b'c' => self.reset(),
                b'7' => {
                    let screen = self.active_mut();
                    screen.saved_cursor = Some((screen.cursor_row, screen.cursor_col));
                    self.state = ParserState::Ground;
                }
                b'8' => {
                    self.restore_cursor();
                    self.state = ParserState::Ground;
                }
                b'D' => {
                    self.line_feed_active();
                    self.state = ParserState::Ground;
                }
                b'E' => {
                    self.active_mut().cursor_col = 0;
                    self.line_feed_active();
                    self.state = ParserState::Ground;
                }
                b'M' => {
                    self.reverse_index_active();
                    self.state = ParserState::Ground;
                }
                0x18 | 0x1a => self.state = ParserState::Ground,
                0x1b => {}
                _ => self.state = ParserState::Ground,
            },
            ParserState::Csi => {
                if (0x40..=0x7e).contains(&b) {
                    self.state = ParserState::Ground;
                    self.execute_csi(b, replies);
                } else if b == 0x1b {
                    self.state = ParserState::Escape;
                } else if b == 0x18 || b == 0x1a {
                    self.state = ParserState::Ground;
                } else if (0x20..=0x3f).contains(&b) && self.csi_buf.len() < 256 {
                    self.csi_buf.push(b);
                }
            }
            ParserState::Osc => {
                if b == 0x07 {
                    self.finish_osc();
                    self.state = ParserState::Ground;
                } else if b == 0x1b {
                    self.state = ParserState::OscEsc;
                } else if b == 0x18 || b == 0x1a {
                    self.osc_buf.clear();
                    self.state = ParserState::Ground;
                } else if self.osc_buf.len() < 4096 {
                    self.osc_buf.push(b);
                }
            }
            ParserState::OscEsc => {
                if b == b'\\' {
                    self.finish_osc();
                    self.state = ParserState::Ground;
                } else if b == 0x1b {
                    // 继续等待 ST。
                } else {
                    self.osc_buf.clear();
                    self.state = ParserState::Dcs;
                }
            }
            ParserState::Dcs => {
                if b == 0x1b {
                    self.state = ParserState::DcsEsc;
                } else if b == 0x18 || b == 0x1a {
                    self.state = ParserState::Ground;
                }
            }
            ParserState::DcsEsc => {
                if b == b'\\' {
                    self.state = ParserState::Ground;
                } else if b != 0x1b {
                    self.state = ParserState::Dcs;
                }
            }
            ParserState::Charset => {
                if b == 0x1b {
                    self.state = ParserState::Escape;
                } else {
                    self.state = ParserState::Ground;
                }
            }
        }
    }

    fn finish_osc(&mut self) {
        let raw = std::mem::take(&mut self.osc_buf);
        let text = String::from_utf8_lossy(&raw);
        if let Some((kind, rest)) = text.split_once(';') {
            if kind.trim() == "0" || kind.trim() == "2" {
                let title = rest.trim();
                if !title.is_empty() {
                    self.title = Some(title.to_string());
                }
            }
        }
    }

    fn handle_control(&mut self, b: u8) {
        match b {
            0x08 => {
                let screen = self.active_mut();
                screen.wrap_pending = false;
                if screen.cursor_col > 0 {
                    screen.cursor_col -= 1;
                }
            }
            0x09 => {
                let cols = self.cols;
                let screen = self.active_mut();
                screen.wrap_pending = false;
                let mut c = screen.cursor_col + 1;
                while c < cols && c % 8 != 0 {
                    c += 1;
                }
                screen.cursor_col = c.min(cols - 1);
            }
            0x0a | 0x0b | 0x0c => self.line_feed_active(),
            0x0d => {
                let screen = self.active_mut();
                screen.cursor_col = 0;
                screen.wrap_pending = false;
            }
            _ => {}
        }
    }

    fn line_feed_active(&mut self) {
        let style = self.current_style;
        if self.alt_active {
            let _ = self.alt.line_feed(style);
        } else if let Some((from_top, line)) = self.primary.line_feed(style) {
            if from_top {
                self.scrollback.push_back(line);
                while self.scrollback.len() > MAX_SCROLLBACK {
                    self.scrollback.pop_front();
                }
                if self.view_offset > 0 {
                    self.view_offset = (self.view_offset + 1).min(self.scrollback.len());
                }
            }
            self.view_offset = self.view_offset.min(self.scrollback.len());
        }
    }

    fn reverse_index_active(&mut self) {
        let style = self.current_style;
        self.active_mut().reverse_index(style);
    }

    fn save_cursor(&mut self) {
        let screen = self.active_mut();
        screen.saved_cursor = Some((screen.cursor_row, screen.cursor_col));
    }

    fn restore_cursor(&mut self) {
        let rows = self.rows;
        let cols = self.cols;
        let screen = self.active_mut();
        if let Some((r, c)) = screen.saved_cursor {
            screen.cursor_row = r.min(rows - 1);
            screen.cursor_col = c.min(cols - 1);
        } else {
            screen.cursor_row = 0;
            screen.cursor_col = 0;
        }
        screen.wrap_pending = false;
    }

    fn print_char(&mut self, ch: char) {
        let width = char_width(ch);
        if width == 0 {
            // 组合记号在简化终端中忽略（不改变列）。
            return;
        }
        let cols = self.cols;
        let style = self.current_style;

        // 处理前一个字符留下的待换行状态。
        let wrap_pending = self.active().wrap_pending;
        if wrap_pending {
            self.active_mut().wrap_pending = false;
            self.active_mut().cursor_col = 0;
            self.line_feed_active();
        }

        // 当前行剩余列不足以放下字符时自动换行。
        if self.active().cursor_col + width > cols {
            if self.active().auto_wrap {
                self.active_mut().cursor_col = 0;
                self.line_feed_active();
            } else {
                self.active_mut().cursor_col = cols.saturating_sub(width);
            }
        }

        let rows = self.rows;
        let screen = self.active_mut();
        let row = screen.cursor_row.min(rows - 1);
        let col = screen.cursor_col.min(cols - 1);

        if screen.insert_mode {
            let line = &mut screen.grid[row];
            for _ in 0..width.min(cols.saturating_sub(col)) {
                line.insert(col, erased_cell(style));
            }
            line.truncate(cols);
        }

        let line = &mut screen.grid[row];
        // 覆盖宽字符的一半时，把另一格还原为空格，避免残留半个字。
        if col > 0 && line[col].ch == '\0' {
            line[col - 1].ch = ' ';
        }
        if col + width < cols && line[col + width].ch == '\0' {
            line[col + width].ch = ' ';
        }
        line[col] = Cell { ch, style };
        if width == 2 && col + 1 < cols {
            line[col + 1] = Cell { ch: '\0', style };
        }

        if col + width >= cols {
            screen.cursor_col = cols - 1;
            screen.wrap_pending = screen.auto_wrap;
        } else {
            screen.cursor_col = col + width;
            screen.wrap_pending = false;
        }
    }

    fn execute_csi(&mut self, final_byte: u8, replies: &mut Vec<u8>) {
        let raw = std::mem::take(&mut self.csi_buf);
        let text = String::from_utf8_lossy(&raw).into_owned();
        let (private, rest) = match text.chars().next() {
            Some(c @ ('?' | '>' | '<' | '=')) => (Some(c), &text[c.len_utf8()..]),
            _ => (None, text.as_str()),
        };
        let params = parse_params(rest);
        let p1 = csi_param(&params, 0, 1);
        let p2 = csi_param(&params, 1, 1);
        let cols = self.cols;
        let rows = self.rows;
        let style = self.current_style;

        match final_byte {
            b'A' => {
                let screen = self.active_mut();
                let inside =
                    screen.cursor_row >= screen.scroll_top && screen.cursor_row <= screen.scroll_bottom;
                let top = if inside { screen.scroll_top } else { 0 };
                screen.cursor_row = screen.cursor_row.saturating_sub(p1.max(1)).max(top);
                screen.wrap_pending = false;
            }
            b'B' => {
                let screen = self.active_mut();
                let inside =
                    screen.cursor_row >= screen.scroll_top && screen.cursor_row <= screen.scroll_bottom;
                let bottom = if inside {
                    screen.scroll_bottom
                } else {
                    rows - 1
                };
                screen.cursor_row = (screen.cursor_row + p1.max(1)).min(bottom);
                screen.wrap_pending = false;
            }
            b'C' => {
                let screen = self.active_mut();
                screen.cursor_col = (screen.cursor_col + p1.max(1)).min(cols - 1);
                screen.wrap_pending = false;
            }
            b'D' => {
                let screen = self.active_mut();
                screen.cursor_col = screen.cursor_col.saturating_sub(p1.max(1));
                screen.wrap_pending = false;
            }
            b'E' => {
                let screen = self.active_mut();
                screen.cursor_row = (screen.cursor_row + p1.max(1)).min(rows - 1);
                screen.cursor_col = 0;
                screen.wrap_pending = false;
            }
            b'F' => {
                let screen = self.active_mut();
                screen.cursor_row = screen.cursor_row.saturating_sub(p1.max(1));
                screen.cursor_col = 0;
                screen.wrap_pending = false;
            }
            b'G' | b'`' => {
                let screen = self.active_mut();
                screen.cursor_col = p1.max(1).saturating_sub(1).min(cols - 1);
                screen.wrap_pending = false;
            }
            b'H' | b'f' => {
                let screen = self.active_mut();
                screen.cursor_row = p1.max(1).saturating_sub(1).min(rows - 1);
                screen.cursor_col = p2.max(1).saturating_sub(1).min(cols - 1);
                screen.wrap_pending = false;
            }
            b'd' => {
                let screen = self.active_mut();
                screen.cursor_row = p1.max(1).saturating_sub(1).min(rows - 1);
                screen.wrap_pending = false;
            }
            b'I' => {
                let screen = self.active_mut();
                for _ in 0..p1.max(1) {
                    let mut c = screen.cursor_col + 1;
                    while c < cols && c % 8 != 0 {
                        c += 1;
                    }
                    screen.cursor_col = c.min(cols - 1);
                }
            }
            b'Z' => {
                let screen = self.active_mut();
                for _ in 0..p1.max(1) {
                    if screen.cursor_col == 0 {
                        break;
                    }
                    let mut c = screen.cursor_col - 1;
                    while c > 0 && c % 8 != 0 {
                        c -= 1;
                    }
                    screen.cursor_col = c;
                }
            }
            b'J' => {
                let mode = params.first().copied().unwrap_or(0);
                if mode == 3 {
                    if !self.alt_active {
                        self.scrollback.clear();
                        self.view_offset = 0;
                    }
                } else {
                    self.active_mut().erase_display(mode, style);
                }
            }
            b'K' => {
                let mode = params.first().copied().unwrap_or(0);
                self.active_mut().erase_line(mode, style);
            }
            b'm' => {
                if rest.is_empty() {
                    self.current_style = CellStyle::default();
                } else {
                    self.apply_sgr(rest);
                }
            }
            b'r' => {
                let top = csi_param(&params, 0, 1).max(1).min(rows);
                let bottom = csi_param(&params, 1, rows).max(1).min(rows);
                if top < bottom {
                    let screen = self.active_mut();
                    screen.scroll_top = top - 1;
                    screen.scroll_bottom = bottom - 1;
                    screen.cursor_row = 0;
                    screen.cursor_col = 0;
                    screen.wrap_pending = false;
                }
            }
            b'L' => self.active_mut().insert_lines(p1, style),
            b'M' => self.active_mut().delete_lines(p1, style),
            b'P' => self.active_mut().delete_chars(p1, style),
            b'@' => self.active_mut().insert_chars(p1, style),
            b'X' => self.active_mut().erase_chars(p1, style),
            b'S' => self.active_mut().scroll_region_up(p1, style),
            b'T' => self.active_mut().scroll_region_down(p1, style),
            b'n' => {
                let mode = params.first().copied().unwrap_or(0);
                match mode {
                    5 => replies.extend_from_slice(b"\x1b[0n"),
                    6 => {
                        let screen = self.active();
                        let text = format!(
                            "\x1b[{};{}R",
                            screen.cursor_row.min(rows - 1) + 1,
                            screen.cursor_col.min(cols - 1) + 1
                        );
                        replies.extend_from_slice(text.as_bytes());
                    }
                    _ => {}
                }
            }
            b'c' => {
                if private == Some('>') {
                    replies.extend_from_slice(b"\x1b[>0;10;1c");
                } else {
                    replies.extend_from_slice(b"\x1b[?1;2c");
                }
            }
            b'h' | b'l' => {
                let on = final_byte == b'h';
                self.set_modes(private, &params, on);
            }
            b's' if private.is_none() => self.save_cursor(),
            b'u' if private.is_none() => self.restore_cursor(),
            _ => {}
        }
    }

    fn set_modes(&mut self, private: Option<char>, params: &[usize], on: bool) {
        for &mode in params {
            match private {
                Some('?') => match mode {
                    1 => self.app_cursor_keys = on,
                    7 => {
                        self.auto_wrap = on;
                        self.primary.auto_wrap = on;
                        self.alt.auto_wrap = on;
                    }
                    25 => self.active_mut().cursor_visible = on,
                    2004 => self.bracketed_paste = on,
                    47 | 1047 => {
                        if on {
                            self.enter_alt(false);
                        } else {
                            self.leave_alt(false);
                        }
                    }
                    1048 => {
                        if on {
                            self.save_cursor();
                        } else {
                            self.restore_cursor();
                        }
                    }
                    1049 => {
                        if on {
                            self.enter_alt(true);
                        } else {
                            self.leave_alt(true);
                        }
                    }
                    _ => {}
                },
                None => {
                    if mode == 4 {
                        self.active_mut().insert_mode = on;
                    }
                }
                _ => {}
            }
        }
    }

    fn enter_alt(&mut self, save_cursor: bool) {
        if self.alt_active {
            return;
        }
        if save_cursor {
            let p = &mut self.primary;
            p.saved_cursor = Some((p.cursor_row, p.cursor_col));
        }
        let cursor_visible = self.primary.cursor_visible;
        let auto_wrap = self.primary.auto_wrap;
        self.alt.reset(self.cols, self.rows);
        self.alt.cursor_visible = cursor_visible;
        self.alt.auto_wrap = auto_wrap;
        self.alt_active = true;
        self.view_offset = 0;
    }

    fn leave_alt(&mut self, restore: bool) {
        if !self.alt_active {
            return;
        }
        self.alt_active = false;
        if restore {
            if let Some((r, c)) = self.primary.saved_cursor.take() {
                let rows = self.rows;
                let cols = self.cols;
                let p = &mut self.primary;
                p.cursor_row = r.min(rows - 1);
                p.cursor_col = c.min(cols - 1);
                p.wrap_pending = false;
            }
        }
    }

    fn apply_sgr(&mut self, body: &str) {
        let tokens: Vec<&str> = body.split(';').collect();
        let mut i = 0usize;
        while i < tokens.len() {
            let token = tokens[i];
            if token.is_empty() {
                self.current_style = CellStyle::default();
                i += 1;
                continue;
            }
            if token.contains(':') {
                let parts: Vec<usize> = token
                    .split(':')
                    .map(|p| p.parse::<usize>().unwrap_or(0))
                    .collect();
                self.apply_sgr_colon(&parts);
                i += 1;
                continue;
            }
            let Ok(code) = token.parse::<usize>() else {
                i += 1;
                continue;
            };
            match code {
                0 => self.current_style = CellStyle::default(),
                1 => self.current_style.bold = true,
                2 => self.current_style.dim = true,
                3 => self.current_style.italic = true,
                4 => self.current_style.underline = true,
                7 => self.current_style.inverse = true,
                9 => self.current_style.strikethrough = true,
                21 | 22 => {
                    self.current_style.bold = false;
                    self.current_style.dim = false;
                }
                23 => self.current_style.italic = false,
                24 => self.current_style.underline = false,
                27 => self.current_style.inverse = false,
                29 => self.current_style.strikethrough = false,
                30..=37 => {
                    self.current_style.fg = TermColor::Indexed((code - 30) as u8);
                }
                38 => {
                    i = self.parse_extended_color(tokens.as_slice(), i, true);
                }
                39 => self.current_style.fg = TermColor::Default,
                40..=47 => {
                    self.current_style.bg = TermColor::Indexed((code - 40) as u8);
                }
                48 => {
                    i = self.parse_extended_color(tokens.as_slice(), i, false);
                }
                49 => self.current_style.bg = TermColor::Default,
                90..=97 => {
                    self.current_style.fg = TermColor::Indexed((code - 90 + 8) as u8);
                }
                100..=107 => {
                    self.current_style.bg = TermColor::Indexed((code - 100 + 8) as u8);
                }
                _ => {}
            }
            i += 1;
        }
    }

    /// 解析 `38;5;n` / `38;2;r;g;b`（以及 48 的同类形式），返回最后一个已消费 token 的索引。
    fn parse_extended_color(&mut self, tokens: &[&str], start: usize, is_fg: bool) -> usize {
        let Some(mode) = tokens.get(start + 1).and_then(|s| s.parse::<usize>().ok()) else {
            return start;
        };
        match mode {
            5 => {
                if let Some(idx) = tokens.get(start + 2).and_then(|s| s.parse::<usize>().ok()) {
                    let color = TermColor::Indexed(idx.min(255) as u8);
                    if is_fg {
                        self.current_style.fg = color;
                    } else {
                        self.current_style.bg = color;
                    }
                    start + 2
                } else {
                    start + 1
                }
            }
            2 => {
                if start + 4 < tokens.len() {
                    let r = tokens[start + 2].parse::<usize>().unwrap_or(0).min(255) as u8;
                    let g = tokens[start + 3].parse::<usize>().unwrap_or(0).min(255) as u8;
                    let b = tokens[start + 4].parse::<usize>().unwrap_or(0).min(255) as u8;
                    let color = TermColor::Rgb(r, g, b);
                    if is_fg {
                        self.current_style.fg = color;
                    } else {
                        self.current_style.bg = color;
                    }
                    start + 4
                } else {
                    start + 1
                }
            }
            _ => start + 1,
        }
    }

    fn apply_sgr_colon(&mut self, parts: &[usize]) {
        let Some(&code) = parts.first() else {
            return;
        };
        let is_fg = match code {
            38 => true,
            48 => false,
            _ => {
                if parts.len() == 1 {
                    match code {
                        0 => self.current_style = CellStyle::default(),
                        1 => self.current_style.bold = true,
                        2 => self.current_style.dim = true,
                        3 => self.current_style.italic = true,
                        4 => self.current_style.underline = true,
                        7 => self.current_style.inverse = true,
                        9 => self.current_style.strikethrough = true,
                        _ => {}
                    }
                }
                return;
            }
        };
        let color = match parts.get(1).copied() {
            Some(5) => parts
                .get(2)
                .map(|v| TermColor::Indexed((*v).min(255) as u8)),
            Some(2) => {
                if parts.len() >= 6 {
                    let n = parts.len();
                    Some(TermColor::Rgb(
                        parts[n - 3].min(255) as u8,
                        parts[n - 2].min(255) as u8,
                        parts[n - 1].min(255) as u8,
                    ))
                } else if parts.len() >= 5 {
                    Some(TermColor::Rgb(
                        parts[2].min(255) as u8,
                        parts[3].min(255) as u8,
                        parts[4].min(255) as u8,
                    ))
                } else {
                    None
                }
            }
            _ => None,
        };
        if let Some(color) = color {
            if is_fg {
                self.current_style.fg = color;
            } else {
                self.current_style.bg = color;
            }
        }
    }
}

fn parse_params(body: &str) -> Vec<usize> {
    if body.is_empty() {
        return Vec::new();
    }
    body.split(';')
        .map(|part| {
            let digits: String = part.chars().take_while(|c| c.is_ascii_digit()).collect();
            digits.parse::<usize>().unwrap_or(0)
        })
        .collect()
}

fn csi_param(params: &[usize], idx: usize, default: usize) -> usize {
    match params.get(idx).copied() {
        None | Some(0) => default,
        Some(v) => v,
    }
}

/// 终端会话生命周期状态。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalStatus {
    /// 尚未启动 PTY 进程。
    NotStarted,
    /// 正在运行。
    Running,
    /// 进程已退出（可选退出码）。
    Exited(Option<i32>),
    /// 启动 / 通信失败。
    Failed(String),
}

/// 终端文本选区（以当前可见视口的单元格坐标表示，两端均为闭区间）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalSelection {
    /// 鼠标按下时的锚点 `(行, 列)`。
    pub anchor: (usize, usize),
    /// 鼠标拖动时的活动端 `(行, 列)`。
    pub focus: (usize, usize),
}

impl TerminalSelection {
    /// 返回按阅读顺序排好序的 `((起始行, 起始列), (结束行, 结束列))`。
    pub fn normalized(&self) -> ((usize, usize), (usize, usize)) {
        if self.anchor <= self.focus {
            (self.anchor, self.focus)
        } else {
            (self.focus, self.anchor)
        }
    }
}

/// 核心层持有的终端状态。
pub struct TerminalState {
    /// ANSI / VT 模拟器。
    pub emulator: Terminal,
    /// 是否拥有键盘焦点。
    pub focused: bool,
    /// 进程状态。
    pub status: TerminalStatus,
    /// 最近一次同步到平台层的列数。
    pub cols: u16,
    /// 最近一次同步到平台层的行数。
    pub rows: u16,
    /// 当前文本选区（拖动选择时出现）。
    pub selection: Option<TerminalSelection>,
    /// 选区对应的纯文本快照（供复制使用）。
    pub selected_text: String,
}

impl Default for TerminalState {
    fn default() -> Self {
        Self::new()
    }
}

impl TerminalState {
    /// 初始状态：80x24 模拟器、未启动、未聚焦。
    pub fn new() -> Self {
        Self {
            emulator: Terminal::new(80, 24),
            focused: false,
            status: TerminalStatus::NotStarted,
            cols: 80,
            rows: 24,
            selection: None,
            selected_text: String::new(),
        }
    }

    /// 进程是否正在运行。
    pub fn is_running(&self) -> bool {
        self.status == TerminalStatus::Running
    }

    /// 清除选区与已复制的文本快照。
    pub fn clear_selection(&mut self) {
        self.selection = None;
        self.selected_text.clear();
    }

    /// 从锚点到新的活动端更新选区，并重新提取纯文本。
    pub fn set_selection(&mut self, anchor: (usize, usize), focus: (usize, usize)) {
        self.selection = Some(TerminalSelection { anchor, focus });
        self.refresh_selected_text();
    }

    /// 更新已有选区的活动端；没有选区时不做任何事。
    pub fn update_selection_focus(&mut self, focus: (usize, usize)) {
        if let Some(sel) = self.selection.as_mut() {
            sel.focus = focus;
            self.refresh_selected_text();
        }
    }

    /// 按当前视口内容重新提取选区文本：逐行裁剪尾部空格，行与行之间以 `\n` 连接。
    pub fn refresh_selected_text(&mut self) {
        let Some(sel) = self.selection else {
            self.selected_text.clear();
            return;
        };
        let rows = self.emulator.visible_rows();
        if rows.is_empty() {
            self.selected_text.clear();
            return;
        }
        let ((sr, sc), (er, ec)) = sel.normalized();
        let sr = sr.min(rows.len() - 1);
        let er = er.min(rows.len() - 1);
        let mut lines = Vec::with_capacity(er.saturating_sub(sr) + 1);
        for r in sr..=er {
            let row = rows[r];
            let cols = row.len();
            if cols == 0 {
                lines.push(String::new());
                continue;
            }
            let c0 = if r == sr { sc.min(cols - 1) } else { 0 };
            let c1 = if r == er { ec.min(cols - 1) } else { cols - 1 };
            let mut line = String::new();
            for cell in row.iter().take(c1 + 1).skip(c0) {
                // 宽字符第二格为 '\0'，跳过以免重复输出。
                if cell.ch != '\0' {
                    line.push(cell.ch);
                }
            }
            while line.ends_with(' ') {
                line.pop();
            }
            lines.push(line);
        }
        self.selected_text = lines.join("\n");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row_text(term: &Terminal, row: usize) -> String {
        let line = term.visible_rows()[row].to_vec();
        line.into_iter()
            .filter(|c| c.ch != '\0')
            .map(|c| c.ch)
            .collect::<String>()
            .trim_end()
            .to_string()
    }

    #[test]
    fn 基本文本与换行回显() {
        let mut t = Terminal::new(10, 3);
        t.feed(b"hello");
        assert_eq!(row_text(&t, 0), "hello");
        assert_eq!(t.cursor_view_pos(), Some((0, 5)));
        t.feed(b"\r\nworld");
        assert_eq!(row_text(&t, 1), "world");
        assert_eq!(t.cursor_view_pos(), Some((1, 5)));
    }

    #[test]
    fn 自动换行与回滚历史() {
        let mut t = Terminal::new(5, 2);
        t.feed(b"abcdefghij");
        // 5 列宽：ab cde / fghij
        assert_eq!(row_text(&t, 0), "abcde");
        assert_eq!(row_text(&t, 1), "fghij");
        t.feed(b"\r\n12345");
        assert!(t.scrollback_len() >= 1);
        t.scroll_view_up(1);
        assert_eq!(t.view_offset(), 1);
        assert_eq!(row_text(&t, 0), "abcde");
        assert_eq!(row_text(&t, 1), "fghij");
        assert_eq!(t.cursor_view_pos(), None);
        t.scroll_to_bottom();
        assert_eq!(row_text(&t, 1), "12345");
    }

    #[test]
    fn 光标移动与擦除() {
        let mut t = Terminal::new(10, 4);
        t.feed(b"0123456789");
        t.feed(b"\x1b[1;3H");
        assert_eq!(t.cursor_view_pos(), Some((0, 2)));
        t.feed(b"\x1b[K");
        assert_eq!(row_text(&t, 0), "01");
        t.feed(b"\x1b[2J");
        assert_eq!(row_text(&t, 0), "");
        t.feed(b"\x1b[2;4H*");
        assert_eq!(row_text(&t, 1), "   *");
    }

    #[test]
    fn sgr_颜色与样式() {
        let mut t = Terminal::new(10, 2);
        t.feed(b"\x1b[31;1;4mA\x1b[0mB\x1b[38;2;1;2;3;48;5;200mC");
        let rows = t.visible_rows();
        assert_eq!(rows[0][0].style.fg, TermColor::Indexed(1));
        assert!(rows[0][0].style.bold && rows[0][0].style.underline);
        assert_eq!(rows[0][1].style, CellStyle::default());
        assert_eq!(rows[0][2].style.fg, TermColor::Rgb(1, 2, 3));
        assert_eq!(rows[0][2].style.bg, TermColor::Indexed(200));
        assert_eq!(ansi_color(196), theme::rgb(255, 0, 0));
        assert_eq!(ansi_color(232), theme::rgb(8, 8, 8));
    }

    #[test]
    fn csi_擦除行和插入删除() {
        let mut t = Terminal::new(6, 3);
        t.feed(b"abcdef\x1b[1;3H\x1b[2@XY");
        assert_eq!(row_text(&t, 0), "abXYcd");
        t.feed(b"\x1b[2P");
        assert_eq!(row_text(&t, 0), "abXY");
        t.feed(b"\x1b[1;2H\x1b[1L");
        assert_eq!(row_text(&t, 0), "");
        assert_eq!(row_text(&t, 1), "abXY");
        t.feed(b"new");
        assert_eq!(row_text(&t, 0), " new");
    }

    #[test]
    fn 备用屏切换与恢复光标() {
        let mut t = Terminal::new(10, 3);
        t.feed(b"main");
        t.feed(b"\x1b[?1049h");
        assert!(t.is_alt_screen());
        t.feed(b"alt");
        assert_eq!(row_text(&t, 0), "alt");
        t.feed(b"\x1b[?1049l");
        assert!(!t.is_alt_screen());
        assert_eq!(row_text(&t, 0), "main");
        assert_eq!(t.cursor_view_pos(), Some((0, 4)));
    }

    #[test]
    fn 宽字符占两格() {
        let mut t = Terminal::new(6, 2);
        t.feed("你好".as_bytes());
        let rows = t.visible_rows();
        assert_eq!(rows[0][0].ch, '你');
        assert_eq!(rows[0][1].ch, '\0');
        assert_eq!(rows[0][2].ch, '好');
        assert_eq!(rows[0][3].ch, '\0');
        assert_eq!(t.cursor_view_pos(), Some((0, 4)));
        // 覆盖宽字符的前半格，后半格应恢复为空格
        t.feed(b"\x1b[1;1HX");
        assert_eq!(row_text(&t, 0), "X 好");
    }

    #[test]
    fn utf8_分片解码() {
        let mut t = Terminal::new(10, 2);
        let bytes = "终端".as_bytes();
        t.feed(&bytes[..2]);
        assert_eq!(t.cursor_view_pos(), Some((0, 0)));
        t.feed(&bytes[2..]);
        assert_eq!(row_text(&t, 0), "终端");
        assert_eq!(t.cursor_view_pos(), Some((0, 4)));
    }

    #[test]
    fn dsr_与_da_应答() {
        let mut t = Terminal::new(10, 3);
        t.feed(b"ab");
        let r = t.feed(b"\x1b[6n");
        assert_eq!(r, b"\x1b[1;3R");
        assert_eq!(t.feed(b"\x1b[5n"), b"\x1b[0n");
        assert_eq!(t.feed(b"\x1b[c"), b"\x1b[?1;2c");
    }

    #[test]
    fn osc_标题与模式() {
        let mut t = Terminal::new(10, 3);
        t.feed(b"\x1b]2;WenCode \xe7\xbb\x88\xe7\xab\xaf\x07");
        assert_eq!(t.title(), Some("WenCode 终端"));
        assert!(!t.bracketed_paste());
        t.feed(b"\x1b[?2004h\x1b[?1h");
        assert!(t.bracketed_paste());
        assert!(t.app_cursor_keys());
        t.feed(b"\x1b[?2004l\x1b[?1l");
        assert!(!t.bracketed_paste());
        assert!(!t.app_cursor_keys());
    }

    #[test]
    fn 分辨率调整与_esc_重绘清屏() {
        let mut t = Terminal::new(8, 3);
        t.feed(b"abcdef");
        t.resize(4, 2);
        assert_eq!(t.cols(), 4);
        assert_eq!(t.rows(), 2);
        assert_eq!(row_text(&t, 0), "abcd");
        t.feed(b"\x1b[2J");
        assert_eq!(row_text(&t, 0), "");
    }

    #[test]
    fn 滚动区域限制滚动() {
        let mut t = Terminal::new(6, 4);
        t.feed(b"line1\r\nline2\r\nline3\r\nline4");
        t.feed(b"\x1b[2;3r");
        t.feed(b"\x1b[3;1H\r\nnew");
        // 仅滚动区域 2..=3 内滚动，第 1 行与第 4 行保持不动
        assert_eq!(row_text(&t, 0), "line1");
        assert_eq!(row_text(&t, 1), "line3");
        assert_eq!(row_text(&t, 2), "new");
        assert_eq!(row_text(&t, 3), "line4");
    }
}
