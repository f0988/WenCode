//! 跨平台字体加载：优先使用各平台系统界面字体与等宽字体，并追加中文字体回退。
//!
//! * Windows：Segoe UI / Segoe UI Semibold / Consolas + 微软雅黑；
//! * macOS：SF / Helvetica / Menlo + PingFang；
//! * Linux：Noto Sans / DejaVu Sans / Liberation Sans + Noto Sans CJK / 文泉驿。
//!
//! 找不到系统字体时保留 egui 自带字体（`Ubuntu-Light` / `Hack`），保证任何环境都能运行。

use std::sync::Arc;

use eframe::egui::{self, FontData, FontDefinitions, FontFamily};

/// 粗体（半粗）字体族名称。
pub const BOLD_FAMILY: &str = "wencode-bold";
/// 图标字体族名称（Codicon）。
pub const ICON_FAMILY: &str = "wencode-icons";

/// VS Code 官方 Codicon 图标字体（MIT 许可），内嵌于二进制。
const CODICON_BYTES: &[u8] = include_bytes!("../assets/codicon.ttf");

/// 图标字体（Codicon）。
pub fn font_icon(size: f32) -> egui::FontId {
    egui::FontId::new(size, FontFamily::Name(ICON_FAMILY.into()))
}

/// 界面常规字体。
pub fn font_ui(size: f32) -> egui::FontId {
    egui::FontId::new(size, FontFamily::Proportional)
}

/// 界面粗体 / 半粗体。
pub fn font_bold(size: f32) -> egui::FontId {
    egui::FontId::new(size, FontFamily::Name(BOLD_FAMILY.into()))
}

/// 等宽字体（编辑器 / 终端）。
pub fn font_mono(size: f32) -> egui::FontId {
    egui::FontId::new(size, FontFamily::Monospace)
}

fn first_existing(paths: &[String]) -> Option<Vec<u8>> {
    for path in paths {
        if let Ok(bytes) = std::fs::read(path) {
            if bytes.len() > 1024 {
                return Some(bytes);
            }
        }
    }
    None
}

#[cfg(target_os = "windows")]
fn ui_regular_paths() -> Vec<String> {
    let dir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    vec![
        format!("{dir}\\Fonts\\segoeui.ttf"),
        format!("{dir}\\Fonts\\arial.ttf"),
    ]
}

#[cfg(target_os = "windows")]
fn ui_bold_paths() -> Vec<String> {
    let dir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    vec![
        format!("{dir}\\Fonts\\seguisb.ttf"),
        format!("{dir}\\Fonts\\segoeuib.ttf"),
        format!("{dir}\\Fonts\\arialbd.ttf"),
    ]
}

#[cfg(target_os = "windows")]
fn mono_paths() -> Vec<String> {
    let dir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    vec![
        format!("{dir}\\Fonts\\consola.ttf"),
        format!("{dir}\\Fonts\\cour.ttf"),
    ]
}

#[cfg(target_os = "windows")]
fn cjk_paths() -> Vec<String> {
    let dir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    vec![
        format!("{dir}\\Fonts\\msyh.ttc"),
        format!("{dir}\\Fonts\\msyh.ttf"),
        format!("{dir}\\Fonts\\simhei.ttf"),
        format!("{dir}\\Fonts\\simsun.ttc"),
    ]
}

#[cfg(target_os = "macos")]
fn ui_regular_paths() -> Vec<String> {
    vec![
        "/System/Library/Fonts/SFNS.ttf".into(),
        "/System/Library/Fonts/Helvetica.ttc".into(),
        "/System/Library/Fonts/Supplemental/Arial.ttf".into(),
    ]
}

#[cfg(target_os = "macos")]
fn ui_bold_paths() -> Vec<String> {
    vec![
        "/System/Library/Fonts/Supplemental/Arial Bold.ttf".into(),
        "/System/Library/Fonts/Helvetica.ttc".into(),
        "/System/Library/Fonts/SFNS.ttf".into(),
    ]
}

#[cfg(target_os = "macos")]
fn mono_paths() -> Vec<String> {
    vec![
        "/System/Library/Fonts/Menlo.ttc".into(),
        "/System/Library/Fonts/Supplemental/Courier New.ttf".into(),
    ]
}

#[cfg(target_os = "macos")]
fn cjk_paths() -> Vec<String> {
    vec![
        "/System/Library/Fonts/PingFang.ttc".into(),
        "/System/Library/Fonts/STHeiti Light.ttc".into(),
        "/System/Library/Fonts/Hiragino Sans GB.ttc".into(),
    ]
}

#[cfg(all(unix, not(target_os = "macos")))]
fn ui_regular_paths() -> Vec<String> {
    vec![
        "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf".into(),
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf".into(),
        "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf".into(),
        "/usr/share/fonts/truetype/ubuntu/Ubuntu-R.ttf".into(),
        "/usr/share/fonts/TTF/DejaVuSans.ttf".into(),
    ]
}

#[cfg(all(unix, not(target_os = "macos")))]
fn ui_bold_paths() -> Vec<String> {
    vec![
        "/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf".into(),
        "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf".into(),
        "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf".into(),
        "/usr/share/fonts/truetype/ubuntu/Ubuntu-B.ttf".into(),
        "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf".into(),
    ]
}

#[cfg(all(unix, not(target_os = "macos")))]
fn mono_paths() -> Vec<String> {
    vec![
        "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf".into(),
        "/usr/share/fonts/truetype/noto/NotoSansMono-Regular.ttf".into(),
        "/usr/share/fonts/truetype/liberation/LiberationMono-Regular.ttf".into(),
        "/usr/share/fonts/truetype/ubuntu/UbuntuMono-R.ttf".into(),
    ]
}

#[cfg(all(unix, not(target_os = "macos")))]
fn cjk_paths() -> Vec<String> {
    vec![
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc".into(),
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into(),
        "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc".into(),
        "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc".into(),
        "/usr/share/fonts/truetype/arphic/uming.ttc".into(),
        "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf".into(),
    ]
}

/// 安装字体到 egui 上下文。
pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();

    let mut ui_list: Vec<String> = Vec::new();
    let mut bold_list: Vec<String> = Vec::new();
    let mut mono_list: Vec<String> = Vec::new();

    if let Some(bytes) = first_existing(&ui_regular_paths()) {
        fonts
            .font_data
            .insert("wencode-ui".into(), Arc::new(FontData::from_owned(bytes)));
        ui_list.push("wencode-ui".into());
    }
    if let Some(bytes) = first_existing(&ui_bold_paths()) {
        fonts
            .font_data
            .insert("wencode-ui-bold".into(), Arc::new(FontData::from_owned(bytes)));
        bold_list.push("wencode-ui-bold".into());
    }
    if let Some(bytes) = first_existing(&mono_paths()) {
        fonts
            .font_data
            .insert("wencode-mono".into(), Arc::new(FontData::from_owned(bytes)));
        mono_list.push("wencode-mono".into());
    }
    if let Some(bytes) = first_existing(&cjk_paths()) {
        fonts
            .font_data
            .insert("wencode-cjk".into(), Arc::new(FontData::from_owned(bytes)));
        ui_list.push("wencode-cjk".into());
        bold_list.push("wencode-cjk".into());
        mono_list.push("wencode-cjk".into());
    }

    // egui 自带字体作为最后回退（emoji、符号等）。
    let default_prop = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let default_mono = fonts
        .families
        .get(&FontFamily::Monospace)
        .cloned()
        .unwrap_or_default();

    let mut prop = ui_list.clone();
    prop.extend(default_prop.iter().cloned());
    let mut mono = mono_list;
    mono.extend(default_mono.iter().cloned());
    let mut bold = if bold_list.is_empty() {
        prop.clone()
    } else {
        let mut list = bold_list;
        list.extend(default_prop.iter().cloned());
        list
    };
    if bold.is_empty() {
        bold = prop.clone();
    }

    fonts.families.insert(FontFamily::Proportional, prop);
    fonts.families.insert(FontFamily::Monospace, mono);
    fonts
        .families
        .insert(FontFamily::Name(BOLD_FAMILY.into()), bold);

    // 图标字体（Codicon）
    fonts.font_data.insert(
        "wencode-codicon".into(),
        Arc::new(FontData::from_static(CODICON_BYTES)),
    );
    fonts.families.insert(
        FontFamily::Name(ICON_FAMILY.into()),
        vec!["wencode-codicon".into()],
    );

    ctx.set_fonts(fonts);
}

/// 测量等宽字体（编辑器字号）的单字符宽度。
pub fn measure_char_width(ctx: &egui::Context, font_size: f32) -> f32 {
    let width = ctx.fonts(|f| {
        f.layout_no_wrap(
            "0000000000".to_owned(),
            font_mono(font_size),
            egui::Color32::WHITE,
        )
        .size()
        .x
    });
    let cw = width / 10.0;
    if cw.is_finite() && (2.0..64.0).contains(&cw) {
        cw
    } else {
        8.0
    }
}
