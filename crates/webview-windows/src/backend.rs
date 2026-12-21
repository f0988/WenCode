//! Windows 后端入口：运行时探测、平台线程管理、创建与关闭。

use std::sync::Arc;
use std::time::Duration;

use crossbeam_channel::{unbounded, Sender};
use parking_lot::Mutex;
use tokio::sync::oneshot;

use webview_core::backend::{Availability, BackendCapabilities, BackendDescriptor, Webview, WebviewBackend};
use webview_core::{BackendKind, NewWebview, WebviewError};

use crate::thread::{run_platform_thread, wake_thread, Shared, ThreadMsg};
use crate::util::{detect_runtime, version_less};

/// WebView2 最低可用版本（低于该版本的部分 API 不可用）。
const MIN_SUPPORTED_VERSION: &str = "110.0.0.0";

/// 平台线程句柄。
struct ThreadHandle {
    tx: Sender<ThreadMsg>,
    wake: isize,
    join: Option<std::thread::JoinHandle<()>>,
}

/// Windows 平台后端（Microsoft WebView2）。
///
/// 整个后端只启动一个专用 STA 线程和一个 WebView2 环境（浏览器进程），
/// 多个 Webview 实例共享环境但拥有各自的控制器与消息通道。
pub struct WindowsBackend {
    thread: Mutex<Option<ThreadHandle>>,
}

impl Default for WindowsBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl WindowsBackend {
    /// 创建后端实例；平台线程在第一次创建 Webview 时才启动（按需创建）。
    pub fn new() -> Self {
        Self {
            thread: Mutex::new(None),
        }
    }

    /// 确保平台线程已启动，返回发送端与唤醒窗口句柄。
    fn ensure_thread(&self) -> webview_core::Result<(Sender<ThreadMsg>, isize)> {
        let mut guard = self.thread.lock();
        if let Some(handle) = guard.as_ref() {
            return Ok((handle.tx.clone(), handle.wake));
        }

        let (tx, rx) = unbounded::<ThreadMsg>();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<isize, String>>();
        let shared = Arc::new(Mutex::new(Shared::new(tx.clone())));
        let shared_for_thread = shared.clone();
        let tx_for_thread = tx.clone();
        let join = std::thread::Builder::new()
            .name("wencode-webview2".into())
            .spawn(move || run_platform_thread(ready_tx, rx, tx_for_thread, shared_for_thread))
            .map_err(|err| WebviewError::Platform(format!("启动 WebView2 平台线程失败：{err}")))?;

        match ready_rx.recv_timeout(Duration::from_secs(10)) {
            Ok(Ok(wake)) => {
                *guard = Some(ThreadHandle {
                    tx: tx.clone(),
                    wake,
                    join: Some(join),
                });
                Ok((tx, wake))
            }
            Ok(Err(reason)) => {
                let _ = join.join();
                Err(WebviewError::BackendUnavailable(reason))
            }
            Err(_) => Err(WebviewError::Timeout(Duration::from_secs(10))),
        }
    }
}

#[async_trait::async_trait]
impl WebviewBackend for WindowsBackend {
    fn descriptor(&self) -> BackendDescriptor {
        BackendDescriptor {
            kind: BackendKind::Windows,
            name: "WebView2",
            capabilities: BackendCapabilities::default(),
        }
    }

    async fn probe(&self) -> Availability {
        match detect_runtime(None) {
            Ok(version) => {
                if version_less(&version, MIN_SUPPORTED_VERSION) {
                    Availability::MissingRuntime {
                        reason: format!(
                            "WebView2 Runtime 版本过低（{version}，至少需要 {MIN_SUPPORTED_VERSION}）"
                        ),
                        hint: "请通过 Windows Update 或 Microsoft 官网更新 Microsoft Edge WebView2 Runtime"
                            .into(),
                    }
                } else {
                    Availability::Available {
                        version: Some(version.clone()),
                        detail: format!("Microsoft Edge WebView2 Runtime {version}"),
                    }
                }
            }
            Err(reason) => Availability::MissingRuntime {
                reason,
                hint: "安装 Microsoft Edge WebView2 Runtime（Evergreen），或随应用分发 Fixed Version Runtime 并在配置中设置 runtimePath"
                    .into(),
            },
        }
    }

    async fn create(&self, request: NewWebview) -> webview_core::Result<Arc<dyn Webview>> {
        let config = request.config.clone();

        // 创建前再次校验运行时（probe 之后环境可能变化）。
        if let Some(min_version) = config.runtime.min_version.as_deref() {
            match detect_runtime(config.runtime.runtime_path.as_deref()) {
                Ok(version) => {
                    if version_less(&version, min_version) {
                        return Err(WebviewError::BackendUnavailable(format!(
                            "WebView2 Runtime 版本过低（{version}，需要至少 {min_version}）"
                        )));
                    }
                }
                Err(reason) if config.runtime.require_runtime => {
                    return Err(WebviewError::BackendUnavailable(reason));
                }
                Err(reason) => {
                    tracing::warn!("{reason}");
                }
            }
        }

        let timeout = config.create_timeout;
        let (tx, wake) = self.ensure_thread()?;
        let (reply_tx, reply_rx) = oneshot::channel();
        tx.send(ThreadMsg::Create {
            request,
            reply: reply_tx,
        })
        .map_err(|_| WebviewError::ChannelClosed)?;
        wake_thread(wake);

        match tokio::time::timeout(timeout, reply_rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(WebviewError::ChannelClosed),
            Err(_) => Err(WebviewError::Timeout(timeout)),
        }
    }

    async fn shutdown(&self) -> webview_core::Result<()> {
        let handle = self.thread.lock().take();
        let Some(handle) = handle else {
            return Ok(());
        };

        let (reply_tx, reply_rx) = oneshot::channel();
        if handle.tx.send(ThreadMsg::Shutdown { reply: reply_tx }).is_ok() {
            wake_thread(handle.wake);
            let _ = tokio::time::timeout(Duration::from_secs(5), reply_rx).await;
        }

        if let Some(join) = handle.join {
            let _ = tokio::task::spawn_blocking(move || {
                let _ = join.join();
            })
            .await;
        }
        Ok(())
    }
}
