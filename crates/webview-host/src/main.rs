//! WenCode Webview 宿主进程。
//!
//! 架构（见 `webview-core` crate 文档）：
//!
//! ```text
//! Extension Host (Node.js) ──JSON-RPC/stdio──▶ webview-host
//!                                               │
//!                                               ▼
//!                                    WebviewManager + 平台后端
//! ```
//!
//! 用法：
//!
//! ```text
//! webview-host [--backend auto|windows|linux|macos|cef|mock] [--config <path>]
//! ```
//!
//! 协议帧走 stdout，日志与错误信息走 stderr。扩展宿主应保持本进程 stdio 管道独占，
//! 不要混入子进程输出。
//!
//! 平台差异：
//! * Windows / Linux：Tokio 多线程运行时直接在主线程驱动，平台后端使用自己的
//!   专用 UI 线程（Win32 消息泵 / GTK 主循环）。
//! * macOS：AppKit 要求 UI 在主线程，因此主线程运行 `NSApplication` 事件循环
//!   （`webview_macos::run_main_loop_with`），Tokio 运行时与 JSON-RPC 服务在后台
//!   线程中运行，服务结束时请求主循环停止。

mod backend;
mod server;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use tracing_subscriber::EnvFilter;

use webview_core::backend::BackendPreference;
use webview_core::{WebviewConfig, WebviewManager};

const USAGE: &str = "\
WenCode Webview 宿主进程（JSON-RPC over stdio）

用法:
    webview-host [--backend <后端>] [--config <配置文件>]

选项:
    -b, --backend <后端>    后端选择：auto | windows | linux | macos | cef | mock
                            （默认读取环境变量 WENCODE_WEBVIEW_BACKEND，未设置时为 auto）
    -c, --config <路径>     WebviewConfig JSON 配置文件
    -h, --help              显示本帮助

说明:
    协议帧（Content-Length 分帧的 JSON-RPC 2.0）写入 stdout，日志写入 stderr。
    auto 模式只探测真实平台后端与 CEF，不会回退到 mock 后端。
";

struct Args {
    backend: String,
    config: Option<PathBuf>,
    help: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        backend: std::env::var("WENCODE_WEBVIEW_BACKEND").unwrap_or_else(|_| "auto".to_string()),
        config: None,
        help: false,
    };
    let mut iter = std::env::args().skip(1);
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-b" | "--backend" => {
                args.backend = iter
                    .next()
                    .ok_or_else(|| "--backend 需要一个值".to_string())?;
            }
            "-c" | "--config" => {
                args.config = Some(PathBuf::from(
                    iter.next()
                        .ok_or_else(|| "--config 需要一个路径".to_string())?,
                ));
            }
            "-h" | "--help" => args.help = true,
            other => return Err(format!("未知参数：{other}")),
        }
    }
    Ok(args)
}

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("warn,webview_host=info,webview_core=info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .try_init();
}

fn load_config(path: Option<&PathBuf>) -> Result<WebviewConfig, String> {
    let Some(path) = path else {
        return Ok(WebviewConfig::default());
    };
    let raw = std::fs::read_to_string(path)
        .map_err(|err| format!("无法读取配置文件 {}：{err}", path.display()))?;
    let config: WebviewConfig =
        serde_json::from_str(&raw).map_err(|err| format!("配置文件 JSON 无效：{err}"))?;
    config
        .validate()
        .map_err(|err| format!("配置校验失败：{err}"))?;
    Ok(config)
}

/// 运行宿主服务（后端选择、管理器创建、JSON-RPC 循环）。
async fn run_host(config: WebviewConfig, preference: BackendPreference) -> ExitCode {
    let backend = match backend::select_backend(preference).await {
        Ok(backend) => backend,
        Err(err) => {
            eprintln!("无法启动 Webview 后端：{err}");
            return ExitCode::from(3);
        }
    };

    let inject_shim = config.inject_vscode_shim;
    let manager = match WebviewManager::new(backend.clone(), config) {
        Ok(manager) => Arc::new(manager),
        Err(err) => {
            eprintln!("初始化 Webview 管理器失败：{err}");
            return ExitCode::from(3);
        }
    };

    // `inject_vscode_shim` 默认开启：注入页面侧 `acquireVsCodeApi` 兼容脚本，
    // 使扩展页面的 `postMessage` 与消息事件无需额外配置即可工作。
    // 通过配置显式关闭后页面只保留平台后端自带的消息通道。
    if inject_shim {
        manager.set_script_injector(webview_vscode::vscode_script_injector());
    }

    tracing::info!(
        backend = backend.descriptor().kind.as_str(),
        name = backend.descriptor().name,
        "webview-host 已启动，等待 JSON-RPC 请求"
    );

    match server::run(manager, backend).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("webview-host 异常退出：{err}");
            ExitCode::from(1)
        }
    }
}

/// 在独立 Tokio 运行时上执行 [`run_host`]。
fn run_with_runtime(config: WebviewConfig, preference: BackendPreference) -> ExitCode {
    match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime.block_on(run_host(config, preference)),
        Err(err) => {
            eprintln!("初始化 Tokio 运行时失败：{err}");
            ExitCode::from(3)
        }
    }
}

/// 平台驱动入口。
///
/// * 非 macOS：直接在当前线程运行 Tokio 运行时。
/// * macOS：当前线程必须是主线程，运行 `NSApplication` 事件循环；Tokio 运行时与
///   服务放到后台线程。后台线程完成后先发送退出码，再请求主循环停止。
#[cfg(not(target_os = "macos"))]
fn run_platform(config: WebviewConfig, preference: BackendPreference) -> ExitCode {
    run_with_runtime(config, preference)
}

#[cfg(target_os = "macos")]
fn run_platform(config: WebviewConfig, preference: BackendPreference) -> ExitCode {
    let (exit_tx, exit_rx) = std::sync::mpsc::channel::<ExitCode>();
    let fallback_tx = exit_tx.clone();

    webview_macos::run_main_loop_with(move || {
        let spawn = std::thread::Builder::new()
            .name("wencode-host-runtime".into())
            .spawn(move || {
                let code = run_with_runtime(config, preference);
                // 把退出码交给主线程，再通知主循环停止。
                let _ = exit_tx.send(code);
                webview_macos::stop_main_loop();
            });
        if let Err(err) = spawn {
            eprintln!("启动宿主运行时线程失败：{err}");
            let _ = fallback_tx.send(ExitCode::from(3));
            webview_macos::stop_main_loop();
        }
    });

    match exit_rx.recv() {
        Ok(code) => code,
        Err(_) => ExitCode::from(1),
    }
}

fn main() -> ExitCode {
    init_tracing();

    let args = match parse_args() {
        Ok(args) => args,
        Err(message) => {
            eprintln!("参数错误：{message}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    if args.help {
        print!("{USAGE}");
        return ExitCode::SUCCESS;
    }

    let config = match load_config(args.config.as_ref()) {
        Ok(config) => config,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(2);
        }
    };

    let preference = match backend::parse_preference(&args.backend) {
        Ok(preference) => preference,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::from(2);
        }
    };

    run_platform(config, preference)
}
