//! # wencode-ide-core
//!
//! WenCode IDE 主界面的**平台无关核心逻辑**（零 GUI 依赖，`#![forbid(unsafe_code)]`）：
//!
//! * [`document`]：文本文档模型（多行编辑、选区、自动缩进、撤销重做、编码 / 行尾识别）；
//! * [`syntax`]：基于 `syntect` 的语法高亮与 VS Code Dark+ 配色主题、逐行增量缓存；
//! * [`workspace`]：文件夹树懒加载、Git 分支读取、快速打开文件列表、全文搜索；
//! * [`commands`]：命令表、菜单定义与模糊匹配；
//! * [`layout`]：布局划分、标签页 / 菜单 / 命令面板 / 对话框几何；
//! * [`theme`]：VS Code Dark+ 色板、尺寸常量与文件图标映射；
//! * [`app`]：IDE 状态机（标签页、资源管理器、搜索、命令面板、菜单、面板、输入事件与副作用）。
//! * [`host_link`]：与 `webview-host` / 扩展宿主之间的 JSON-RPC 2.0 桥接（分帧、请求序号、能力缓存）。
//!
//! GUI 层（`wencode-ide`，基于 `eframe/egui`，跨 Windows / Linux / macOS）只需把平台输入
//! 翻译为 [`app::InputEvent`]、执行返回的 [`app::Effect`]，再按 [`app::IdeApp`] 的公开状态绘制。

#![forbid(unsafe_code)]
#![warn(rust_2018_idioms)]

pub mod app;
pub mod app_find;
pub mod commands;
pub mod document;
pub mod extensions;
pub mod host_link;
pub mod layout;
pub mod syntax;
pub mod terminal;
pub mod theme;
pub mod workspace;

pub use app::{
    ConfirmChoice, CursorKind, DragState, Effect, FindFocus, FindMatch, FindState, Hit, IdeApp,
    InputEvent, Key, Modifiers, MouseButton, PanelTab, SidebarView, StatusItem, TitleAction,
    ToastKind, WelcomeAction, WindowControl,
};
pub use commands::{CommandId, MenuEntry};
pub use document::{Cursor, Document, Eol, Language, Selection};
pub use extensions::{
    ExtensionCommand, ExtensionHostStatus, ExtensionInfo, ExtensionStatus, ExtensionsState,
};
pub use host_link::{HostIn, HostLink};
pub use layout::{Layout, Rect};
pub use terminal::{Terminal, TerminalSelection, TerminalState, TerminalStatus};
pub use theme::Color;
