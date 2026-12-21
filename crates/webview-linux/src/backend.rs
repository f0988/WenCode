//! Linux 后端入口：运行时探测、GTK 线程管理、创建与关闭。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crossbeam_channel::{unbounded, Sender};
use parking_lot::Mutex;
use tokio::sync::oneshot;

use webview_core::backend::{
    Availability, BackendCapabilities, BackendDescriptor, Webview, WebviewBackend,
};
use webview_core::dispatch::{Command, Envelope, Reply};
use webview_core::error::{Result, WebviewError};
use webview_core::types::{BackendKind, Bounds, HtmlPayload, WebviewId, WebviewOptions};
use webview_core::{NewWebview, WebviewMessage};

use crate::thread::{self, ThreadHandle, ThreadMsg};
use crate::util;

/// Linux 平台后端（WebKitGTK）。
///
/// 整个后端只启动一个专用 GTK 主线程和一个共享的 `WebContext`，
/// 多个 Webview 实例共享浏览器上下文但拥有各自的消息通道与内容管理器。
pub struct LinuxBackend {
    thread: Mutex<Option<ThreadHandle>>,
}

impl Default for LinuxBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl LinuxBackend {
    /// 创建后端实例；平台线程在第一次创建 Webview 时才启动（按需创建）。
    pub fn new() -> Self {
        Self {
            thread: Mutex::new(None),
        }
    }

    /// 确保平台线程已启动，返回命令发送端。
    fn ensure_thread(&self) -> Result<Sender<ThreadMsg>> {
        let mut guard = self.thread.lock();
        if let Some(handle) = guard.as_ref() {
            return Ok(handle.tx.clone());
        }

        let (tx, rx) = unbounded::<ThreadMsg>();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<std::result::Result<(), String>>();
        let join = std::thread::Builder::new()
            .name("wencode-webkitgtk".into())
            .spawn(move || thread::run_platform_thread(ready_tx, rx))
            .map_err(|err| WebviewError::Platform(format!("启动 WebKitGTK 平台线程失败：{err}")))?;

        match ready_rx.recv_timeout(Duration::from_secs(10)) {
            Ok(Ok(())) => {
                *guard = Some(ThreadHandle {
                    tx: tx.clone(),
                    join: Some(join),
                });
                Ok(tx)
            }
            Ok(Err(reason)) => {
                let _ = join.join();
                Err(WebviewError::BackendUnavailable(reason))
            }
            Err(_) => {
                // 超时：放弃等待，JoinHandle 被丢弃（线程自行退出）。
                Err(WebviewError::Timeout(Duration::from_secs(10)))
            }
        }
    }
}

impl Drop for LinuxBackend {
    fn drop(&mut self) {
        if let Some(handle) = self.thread.lock().take() {
            let (reply, _rx) = oneshot::channel();
            let _ = handle.tx.send(ThreadMsg::Shutdown { reply });
            // JoinHandle 随 handle 被丢弃，平台线程在收到 Shutdown 后自行退出。
        }
    }
}

#[async_trait::async_trait]
impl WebviewBackend for LinuxBackend {
    fn descriptor(&self) -> BackendDescriptor {
        BackendDescriptor {
            kind: BackendKind::Linux,
            name: "WebKitGTK",
            capabilities: BackendCapabilities {
                custom_scheme: true,
                script_message: true,
                suspend: true,
                zoom: true,
                transparent: true,
                devtools: true,
                screenshot: false,
                csp: true,
            },
        }
    }

    async fn probe(&self) -> Availability {
        util::detect_webkitgtk()
    }

    async fn create(&self, request: NewWebview) -> Result<Arc<dyn Webview>> {
        if !request.parent.matches(BackendKind::Linux) {
            return Err(WebviewError::InvalidArgument(format!(
                "Linux 后端不支持该宿主类型：{:?}",
                request.parent
            )));
        }

        let config = request.config.clone();

        // 最低运行时版本检查（仅在检测到明确版本号时进行）。
        if let Some(min_version) = config.runtime.min_version.as_deref() {
            if let Some(version) = util::runtime_version() {
                if version != "unknown" && util::version_less(&version, min_version) {
                    return Err(WebviewError::BackendUnavailable(format!(
                        "WebKitGTK 版本过低（{version}，需要至少 {min_version}）"
                    )));
                }
            }
        }

        let timeout = config.create_timeout;
        let tx = self.ensure_thread()?;
        let (reply_tx, reply_rx) = oneshot::channel();
        tx.send(ThreadMsg::Create {
            request,
            tx: tx.clone(),
            reply: reply_tx,
        })
        .map_err(|_| WebviewError::ChannelClosed)?;

        match tokio::time::timeout(timeout, reply_rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(WebviewError::ChannelClosed),
            Err(_) => Err(WebviewError::Timeout(timeout)),
        }
    }

    async fn shutdown(&self) -> Result<()> {
        let handle = self.thread.lock().take();
        let Some(handle) = handle else {
            return Ok(());
        };

        let (reply_tx, reply_rx) = oneshot::channel();
        if handle.tx.send(ThreadMsg::Shutdown { reply: reply_tx }).is_ok() {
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

/// 单个 Linux Webview 的异步句柄。
///
/// 所有方法都把 [`Command`] 投递到 GTK 平台线程并异步等待结果。
pub(crate) struct LinuxWebview {
    id: WebviewId,
    tx: Sender<ThreadMsg>,
    closed: Arc<AtomicBool>,
}

impl LinuxWebview {
    pub(crate) fn new(id: WebviewId, tx: Sender<ThreadMsg>, closed: Arc<AtomicBool>) -> Self {
        Self { id, tx, closed }
    }

    async fn call(&self, command: Command) -> Result<Reply> {
        if self.closed.load(Ordering::Acquire) {
            return Err(WebviewError::Disposed(format!("Webview {} 已关闭", self.id)));
        }
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .send(ThreadMsg::Command {
                id: self.id.clone(),
                envelope: Envelope {
                    command,
                    reply: Some(reply_tx),
                },
            })
            .map_err(|_| WebviewError::ChannelClosed)?;
        reply_rx.await.map_err(|_| WebviewError::ChannelClosed)?
    }
}

#[async_trait::async_trait]
impl Webview for LinuxWebview {
    fn id(&self) -> &WebviewId {
        &self.id
    }

    fn kind(&self) -> BackendKind {
        BackendKind::Linux
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    async fn load_html(&self, payload: HtmlPayload) -> Result<()> {
        self.call(Command::LoadHtml(payload)).await.map(|_| ())
    }

    async fn navigate(&self, url: &str) -> Result<()> {
        self.call(Command::Navigate(url.to_string())).await.map(|_| ())
    }

    async fn post_message(&self, message: WebviewMessage) -> Result<()> {
        self.call(Command::PostMessage(message)).await.map(|_| ())
    }

    async fn set_visible(&self, visible: bool) -> Result<()> {
        self.call(Command::SetVisible(visible)).await.map(|_| ())
    }

    async fn set_bounds(&self, bounds: Bounds) -> Result<()> {
        self.call(Command::SetBounds(bounds)).await.map(|_| ())
    }

    async fn set_options(&self, options: WebviewOptions) -> Result<()> {
        self.call(Command::SetOptions(Box::new(options)))
            .await
            .map(|_| ())
    }

    async fn set_zoom(&self, zoom: f64) -> Result<()> {
        self.call(Command::SetZoom(zoom)).await.map(|_| ())
    }

    async fn focus(&self) -> Result<()> {
        self.call(Command::Focus).await.map(|_| ())
    }

    async fn reload(&self, ignore_cache: bool) -> Result<()> {
        self.call(Command::Reload { ignore_cache }).await.map(|_| ())
    }

    async fn evaluate(&self, script: &str) -> Result<Option<String>> {
        match self
            .call(Command::Evaluate {
                script: script.to_string(),
            })
            .await?
        {
            Reply::Text(text) => Ok(Some(text)),
            Reply::Value(value) => Ok(Some(value.to_string())),
            Reply::Done => Ok(None),
        }
    }

    async fn suspend(&self) -> Result<()> {
        self.call(Command::Suspend).await.map(|_| ())
    }

    async fn resume(&self) -> Result<()> {
        self.call(Command::Resume).await.map(|_| ())
    }

    async fn close(&self) -> Result<()> {
        match self.call(Command::Close).await {
            Ok(_) => {
                self.closed.store(true, Ordering::Release);
                Ok(())
            }
            // 已被后端关闭或尚未登记：视为幂等成功。
            Err(WebviewError::Disposed(_)) | Err(WebviewError::NotFound(_)) => Ok(()),
            Err(err) => Err(err),
        }
    }
}
