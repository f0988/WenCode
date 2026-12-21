//! WenCode 主界面入口（跨平台，基于 eframe/egui）。
//!
//! 用法：
//! ```text
//! wencode [工作区文件夹 | 文件路径]
//! ```

mod app_ui;
mod fonts;
mod icons;
mod render;

use std::path::PathBuf;

fn print_help() {
    println!(
        "WenCode 0.1.0 — 原生跨平台 IDE 主界面（VS Code 风格）\n\
         \n\
         用法：\n\
           wencode [路径]\n\
         \n\
         参数：\n\
           路径            打开文件夹作为工作区；若为文件则打开其所在文件夹并打开该文件\n\
           -h, --help      显示帮助\n\
           -V, --version   显示版本\n\
         \n\
         常用快捷键：\n\
           Ctrl+Shift+P    命令面板        Ctrl+P          快速打开文件\n\
           Ctrl+B          切换侧边栏      Ctrl+J          切换面板\n\
           Ctrl+`          切换终端        Ctrl+S          保存\n\
           Ctrl+O          打开文件        Ctrl+W          关闭编辑器\n\
           F11             全屏            Ctrl+Shift+F    工作区搜索\n\
           Ctrl+Shift+E    资源管理器      Ctrl+Shift+G    源代码管理"
    );
}

fn main() -> eframe::Result<()> {
    let mut workspace: Option<PathBuf> = None;
    let mut file: Option<PathBuf> = None;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "-h" | "--help" => {
                print_help();
                return Ok(());
            }
            "-V" | "--version" => {
                println!("wencode {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            _ => {
                let path = PathBuf::from(&arg);
                if path.is_dir() {
                    workspace = Some(path);
                    file = None;
                } else if path.is_file() {
                    workspace = path.parent().map(|p| p.to_path_buf());
                    file = Some(path);
                } else {
                    eprintln!("wencode: 路径不存在：{arg}");
                    std::process::exit(2);
                }
            }
        }
    }

    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("WenCode")
            .with_decorations(false)
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([900.0, 600.0])
            .with_app_id("wencode"),
        vsync: true,
        ..Default::default()
    };

    eframe::run_native(
        "WenCode",
        options,
        Box::new(move |cc| Ok(Box::new(app_ui::WenCodeApp::new(cc, workspace, file)))),
    )
}
