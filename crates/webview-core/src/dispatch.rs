//! 核心层与平台线程之间的命令通道。
//!
//! 平台后端（Win32 消息泵 / GTK 主循环 / macOS 主线程）不能被 tokio 直接驱动，
//! 因此采用「命令 + 完成通知」模型：
//!
//! * 核心层通过 [`PlatformLink::call`] 发送 [`Command`]，得到一个 `Future`；
//! * 平台线程在自己的事件循环里取命令、执行原生 API；
//! * 完成后通过 `oneshot` 唤醒调用方。
//!
//! 通道本身使用 `crossbeam-channel`（可在任意线程 `recv`），完成通知使用
//! `tokio::sync::oneshot`（可从任意线程 `send`），两者组合既满足线程亲和性，
//! 又保持异步调用体验。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender};
use tokio::sync::oneshot;

use crate::error::{Result, WebviewError};
use crate::message::WebviewMessage;
use crate::types::{Bounds, HtmlPayload, WebviewOptions};

/// 发送给平台线程的命令。
#[derive(Debug)]
pub enum Command {
    /// 用新文档替换页面内容。
    LoadHtml(HtmlPayload),
    /// 导航到指定 URL（已在核心层通过导航策略校验）。
    Navigate(String),
    /// 向页面投递消息。
    PostMessage(WebviewMessage),
    /// 显示/隐藏。
    SetVisible(bool),
    /// 修改位置与尺寸。
    SetBounds(Bounds),
    /// 更新选项（缩放、背景、开发者工具等可热更新的部分）。
    SetOptions(Box<WebviewOptions>),
    /// 设置缩放。
    SetZoom(f64),
    /// 获取焦点。
    Focus,
    /// 重新加载。
    Reload {
        /// 是否忽略缓存。
        ignore_cache: bool,
    },
    /// 在页面中执行脚本，可选返回结果。
    Evaluate {
        /// 脚本源码。
        script: String,
    },
    /// 挂起渲染器以降低内存占用（隐藏且不保留上下文时使用）。
    Suspend,
    /// 从挂起状态恢复。
    Resume,
    /// 关闭并释放原生资源。
    Close,
}

impl Command {
    /// 命令名，用于日志与错误信息。
    pub fn name(&self) -> &'static str {
        match self {
            Command::LoadHtml(_) => "load_html",
            Command::Navigate(_) => "navigate",
            Command::PostMessage(_) => "post_message",
            Command::SetVisible(_) => "set_visible",
            Command::SetBounds(_) => "set_bounds",
            Command::SetOptions(_) => "set_options",
            Command::SetZoom(_) => "set_zoom",
            Command::Focus => "focus",
            Command::Reload { .. } => "reload",
            Command::Evaluate { .. } => "evaluate",
            Command::Suspend => "suspend",
            Command::Resume => "resume",
            Command::Close => "close",
        }
    }
}

/// 命令执行结果。
#[derive(Debug, Clone, Default)]
pub enum Reply {
    /// 无返回值。
    #[default]
    Done,
    /// JSON 返回值（例如 `evaluate` 的结果）。
    Value(serde_json::Value),
    /// 文本返回值。
    Text(String),
}

impl Reply {
    /// 取出文本，非文本返回 `None`。
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Reply::Text(s) => Some(s),
            _ => None,
        }
    }
}

/// 一条命令及其完成通知。
#[derive(Debug)]
pub struct Envelope {
    /// 命令本体。
    pub command: Command,
    /// 完成通知；`None` 表示调用方不关心结果。
    pub reply: Option<oneshot::Sender<Result<Reply>>>,
}

impl Envelope {
    /// 回复执行结果。
    pub fn respond(self, result: Result<Reply>) {
        if let Some(tx) = self.reply {
            // 调用方可能已经超时放弃，忽略发送失败。
            let _ = tx.send(result);
        }
    }

    /// 回复成功。
    pub fn done(self) {
        self.respond(Ok(Reply::Done));
    }

    /// 回复错误。
    pub fn fail(self, error: WebviewError) {
        self.respond(Err(error));
    }
}

/// 核心层持有的发送端。
#[derive(Clone)]
pub struct PlatformLink {
    tx: Sender<Envelope>,
    closed: Arc<AtomicBool>,
}

impl std::fmt::Debug for PlatformLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlatformLink")
            .field("closed", &self.is_closed())
            .finish()
    }
}

/// 平台线程持有的接收端。
pub struct PlatformPort {
    rx: Receiver<Envelope>,
    closed: Arc<AtomicBool>,
}

impl PlatformLink {
    /// 创建一对通道。
    pub fn pair() -> (Self, PlatformPort) {
        let (tx, rx) = crossbeam_channel::unbounded();
        let closed = Arc::new(AtomicBool::new(false));
        (
            Self {
                tx,
                closed: closed.clone(),
            },
            PlatformPort { rx, closed },
        )
    }

    /// 平台线程是否已标记关闭。
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    /// 标记关闭。之后的调用会立即返回 [`WebviewError::Disposed`]。
    pub fn close(&self) {
        self.closed.store(true, Ordering::Release);
    }

    /// 异步执行命令，使用默认超时（由调用方在更外层控制）。
    pub async fn call(&self, command: Command) -> Result<Reply> {
        if self.is_closed() {
            return Err(WebviewError::Disposed(
                "平台线程已关闭，命令被丢弃".to_string(),
            ));
        }
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(Envelope {
                command,
                reply: Some(tx),
            })
            .map_err(|_| WebviewError::ChannelClosed)?;
        rx.await.map_err(|_| WebviewError::ChannelClosed)?
    }

    /// 带超时的命令执行。
    pub async fn call_timeout(&self, command: Command, timeout: Duration) -> Result<Reply> {
        let name = command.name();
        match tokio::time::timeout(timeout, self.call(command)).await {
            Ok(result) => result,
            Err(_) => {
                tracing::warn!(
                    command = name,
                    timeout_ms = timeout.as_millis() as u64,
                    "平台命令超时"
                );
                Err(WebviewError::Timeout(timeout))
            }
        }
    }

    /// 只发送不等待结果。
    pub fn send(&self, command: Command) -> Result<()> {
        if self.is_closed() {
            return Err(WebviewError::Disposed("平台线程已关闭".into()));
        }
        self.tx
            .send(Envelope {
                command,
                reply: None,
            })
            .map_err(|_| WebviewError::ChannelClosed)
    }
}

impl PlatformPort {
    /// 非阻塞取一条命令。
    pub fn try_recv(&self) -> Option<Envelope> {
        self.rx.try_recv().ok()
    }

    /// 阻塞取一条命令；通道关闭时返回 `None`。
    pub fn recv(&self) -> Option<Envelope> {
        self.rx.recv().ok()
    }

    /// 阻塞等待命令，带超时。
    pub fn recv_timeout(&self, timeout: Duration) -> Option<Envelope> {
        self.rx.recv_timeout(timeout).ok()
    }

    /// 取出当前所有待处理命令。
    pub fn drain(&self, mut handler: impl FnMut(Envelope)) {
        while let Some(envelope) = self.try_recv() {
            handler(envelope);
        }
    }

    /// 是否已被标记关闭。
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    /// 标记关闭并拒绝后续命令。
    pub fn close(&self) {
        self.closed.store(true, Ordering::Release);
        // 把仍然排队的命令全部以“已销毁”结束，避免调用方永久挂起。
        while let Some(envelope) = self.try_recv() {
            envelope.fail(WebviewError::Disposed("平台线程已退出".into()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn 命令往返() {
        let (link, port) = PlatformLink::pair();
        let worker = std::thread::spawn(move || {
            while let Some(envelope) = port.recv() {
                let Envelope { command, reply } = envelope;
                match command {
                    Command::Evaluate { script } => {
                        if let Some(tx) = reply {
                            let _ = tx.send(Ok(Reply::Text(script)));
                        }
                    }
                    Command::Close => {
                        if let Some(tx) = reply {
                            let _ = tx.send(Ok(Reply::Done));
                        }
                        port.close();
                        break;
                    }
                    _ => {
                        if let Some(tx) = reply {
                            let _ = tx.send(Ok(Reply::Done));
                        }
                    }
                }
            }
        });

        let reply = link
            .call(Command::Evaluate {
                script: "1+1".into(),
            })
            .await
            .unwrap();
        assert_eq!(reply.as_text(), Some("1+1"));
        link.call(Command::Close).await.unwrap();
        worker.join().unwrap();
        assert!(link.is_closed());
        assert!(matches!(
            link.call(Command::Focus).await,
            Err(WebviewError::Disposed(_))
        ));
    }

    #[tokio::test]
    async fn 超时返回_timeout() {
        let (link, _port) = PlatformLink::pair();
        let err = link
            .call_timeout(Command::Focus, Duration::from_millis(20))
            .await
            .unwrap_err();
        assert!(matches!(err, WebviewError::Timeout(_)));
    }
}
