//! 图标：使用 VS Code 官方 **Codicon** 图标字体（MIT 许可，已内嵌到二进制），
//! 在 Windows / Linux / macOS 上风格统一、任意 DPI 下都清晰锐利。

use eframe::egui::{Align2, Color32, Painter, Pos2};
use wencode_ide_core::layout::Rect;

use crate::fonts::font_icon;

/// 图标种类（对应 Codicon 字形）。
///
/// 保留完整图标集，部分图标预留给后续视图，因此允许未使用变体。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum IconKind {
    /// 资源管理器（文件）。
    Explorer,
    /// 搜索（放大镜）。
    Search,
    /// 源代码管理（分支）。
    SourceControl,
    /// 运行和调试。
    RunDebug,
    /// 扩展。
    Extensions,
    /// 账户。
    Account,
    /// 设置（齿轮）。
    Settings,
    /// 右箭头。
    ChevronRight,
    /// 下箭头。
    ChevronDown,
    /// 上箭头。
    ChevronUp,
    /// 左箭头。
    ChevronLeft,
    /// 关闭叉号。
    Close,
    /// 最小化。
    Minimize,
    /// 最大化。
    Maximize,
    /// 还原。
    Restore,
    /// 切换侧边栏。
    ToggleSidebar,
    /// 切换底部面板。
    TogglePanel,
    /// 文件夹。
    Folder,
    /// 打开的文件夹。
    FolderOpen,
    /// 默认文件。
    File,
    /// 更多（三个点）。
    More,
    /// 拆分编辑器。
    SplitEditor,
    /// 错误。
    Error,
    /// 警告。
    Warning,
    /// 通知铃铛。
    Bell,
    /// 远程指示。
    Remote,
    /// Git 分支（小尺寸）。
    Branch,
    /// 播放。
    Play,
    /// 终端。
    Terminal,
    /// 对勾。
    Check,
    /// 新建文件。
    NewFile,
    /// 转到文件。
    GoToFile,
    /// 区分大小写。
    CaseSensitive,
    /// 刷新。
    Refresh,
    /// 信息。
    Info,
    /// 全屏。
    ScreenFull,
    /// 输出面板。
    Output,
    /// 调试控制台。
    DebugConsole,
    /// 实心圆点。
    CircleFilled,
    /// 清除全部。
    ClearAll,
    /// 代码文件（`file-code`）。
    FileCode,
    /// JSON 文件（`json`）。
    FileJson,
    /// Markdown 文件（`markdown`）。
    FileMarkdown,
    /// 媒体文件（`file-media`）。
    FileMedia,
    /// PDF 文件（`file-pdf`）。
    FilePdf,
    /// 压缩包（`file-zip`）。
    FileZip,
    /// 二进制文件（`file-binary`）。
    FileBinary,
    /// 包 / 依赖清单（`package`）。
    Package,
    /// 锁文件（`lock`）。
    Lock,
    /// 密钥 / 环境变量（`key`）。
    Key,
    /// 数据库（`database`）。
    Database,
    /// 颜色 / 样式（`symbol-color`）。
    SymbolColor,
    /// 标记语言（`code`）。
    Code,
}

impl IconKind {
    /// 对应的 Codicon 字形。
    pub fn glyph(self) -> char {
        match self {
            IconKind::Explorer => '\u{eaf0}',
            IconKind::Search => '\u{ea6d}',
            IconKind::SourceControl | IconKind::Branch => '\u{ea68}',
            IconKind::RunDebug => '\u{eb91}',
            IconKind::Extensions => '\u{eae6}',
            IconKind::Account => '\u{eb99}',
            IconKind::Settings => '\u{eb51}',
            IconKind::ChevronRight => '\u{eab6}',
            IconKind::ChevronDown => '\u{eab4}',
            IconKind::ChevronUp => '\u{eab7}',
            IconKind::ChevronLeft => '\u{eab5}',
            IconKind::Close => '\u{ea76}',
            IconKind::Minimize => '\u{eaba}',
            IconKind::Maximize => '\u{eab9}',
            IconKind::Restore => '\u{eabb}',
            IconKind::ToggleSidebar => '\u{ebf3}',
            IconKind::TogglePanel => '\u{ebf2}',
            IconKind::Folder => '\u{ea83}',
            IconKind::FolderOpen => '\u{eaf7}',
            IconKind::File => '\u{ea7b}',
            IconKind::More => '\u{ea7c}',
            IconKind::SplitEditor => '\u{eae3}',
            IconKind::Error => '\u{ea87}',
            IconKind::Warning => '\u{ea6c}',
            IconKind::Bell => '\u{eaa2}',
            IconKind::Remote => '\u{eb39}',
            IconKind::Play => '\u{eb2c}',
            IconKind::Terminal => '\u{ea85}',
            IconKind::Check => '\u{eab2}',
            IconKind::NewFile => '\u{ea7f}',
            IconKind::GoToFile => '\u{ea94}',
            IconKind::CaseSensitive => '\u{eab1}',
            IconKind::Refresh => '\u{eb37}',
            IconKind::Info => '\u{ea74}',
            IconKind::ScreenFull => '\u{eb4c}',
            IconKind::Output => '\u{eb9d}',
            IconKind::DebugConsole => '\u{eb9b}',
            IconKind::CircleFilled => '\u{ea71}',
            IconKind::ClearAll => '\u{eabf}',
            IconKind::FileCode => '\u{eae9}',
            IconKind::FileJson => '\u{eb0f}',
            IconKind::FileMarkdown => '\u{eb1d}',
            IconKind::FileMedia => '\u{eaea}',
            IconKind::FilePdf => '\u{eaeb}',
            IconKind::FileZip => '\u{eaef}',
            IconKind::FileBinary => '\u{eae8}',
            IconKind::Package => '\u{eb29}',
            IconKind::Lock => '\u{ea75}',
            IconKind::Key => '\u{eb11}',
            IconKind::Database => '\u{eace}',
            IconKind::SymbolColor => '\u{eb5c}',
            IconKind::Code => '\u{eac4}',
        }
    }
}

/// 在 `rect` 中居中绘制图标。`_bg` 参数保留以兼容旧调用（Codicon 无需挖空背景）。
pub fn draw(painter: &Painter, kind: IconKind, rect: Rect, color: Color32, _bg: Color32) {
    if rect.w <= 0.0 || rect.h <= 0.0 {
        return;
    }
    let size = rect.w.min(rect.h);
    let center = Pos2::new(rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
    painter.text(
        center,
        Align2::CENTER_CENTER,
        kind.glyph().to_string(),
        font_icon(size),
        color,
    );
}
