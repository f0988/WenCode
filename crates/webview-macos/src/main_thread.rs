//! AppKit / WKWebView 主线程调度。
//!
//! macOS 要求 UI 操作在进程主线程执行。核心层在任意 tokio 线程上调用后端方法，
//! 这里把闭包通过 `dispatch_async_f(dispatch_get_main_queue(), ...)` 投递到主队列，
//! 再用 `tokio::sync::oneshot` 把结果异步回传给调用方。

use std::ffi::c_void;
use std::future::Future;

use tokio::sync::oneshot;

use webview_core::error::{Result, WebviewError};

use crate::ffi;

/// 主线程待执行任务。
struct MainJob {
    task: Box<dyn FnOnce() + Send>,
}

extern "C" fn run_job(ptr: *mut c_void) {
    if ptr.is_null() {
        return;
    }
    // 任务由当前主线程独占，重新装箱后在返回时释放。
    let job = unsafe { Box::from_raw(ptr as *mut MainJob) };
    (job.task)();
}

/// 把闭包投递到主线程，并返回一个等待其结果的 Future。
pub(crate) fn spawn_main<T, F>(f: F) -> impl Future<Output = Result<T>>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let (tx, rx) = oneshot::channel();
    let job = MainJob {
        task: Box::new(move || {
            let _ = tx.send(f());
        }),
    };
    let ptr = Box::into_raw(Box::new(job)) as *mut c_void;
    unsafe {
        ffi::wencode_main_async(run_job, ptr);
    }
    async move { rx.await.map_err(|_| WebviewError::ChannelClosed) }
}

/// 把闭包投递到主线程，不等待结果（用于销毁兜底）。
pub(crate) fn spawn_main_detached(f: impl FnOnce() + Send + 'static) {
    let job = MainJob {
        task: Box::new(f),
    };
    let ptr = Box::into_raw(Box::new(job)) as *mut c_void;
    unsafe {
        ffi::wencode_main_async(run_job, ptr);
    }
}
