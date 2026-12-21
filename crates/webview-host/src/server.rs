//! Webview 宿主进程的 stdio JSON-RPC 服务。
//!
//! 传输：stdin/stdout 上的 `Content-Length` 分帧 JSON-RPC 2.0，日志一律写 stderr，
//! 保证 stdout 只有协议帧。
//!
//! ## 参数约定（对象字段均为 camelCase）
//!
//! 所有操作 Webview 的请求都必须提供 `extensionId` 与 `id`，宿主用它们做归属校验
//! （由 [`WebviewManager`] 强制执行），避免扩展之间互相操作对方的实例。
//!
//! | 方法 | params | result |
//! |---|---|---|
//! | `webview/create` | `extensionId, label, parent?, bounds?, options?, html?, visible?, id?` | `{ id }` |
//! | `webview/setHtml` | `extensionId, id, html`（字符串或 `{ html, base? }`） | `null` |
//! | `webview/postMessage` | `extensionId, id, message` | `{ delivered }` |
//! | `webview/show` / `webview/hide` | `extensionId, id` | `null` |
//! | `webview/setBounds` | `extensionId, id, bounds` | `null` |
//! | `webview/setOptions` | `extensionId, id, options` | `null` |
//! | `webview/navigate` | `extensionId, id, url` | `{ outcome: "allowed" \\| "openExternal" \\| "command", url? }` |
//! | `webview/focus` | `extensionId, id` | `null` |
//! | `webview/reload` | `extensionId, id, ignoreCache?` | `null` |
//! | `webview/evaluate` | `extensionId, id, script` | `{ result }` |
//! | `webview/dispose` | `extensionId, id` | `null` |
//! | `webview/list` | `extensionId?` | `{ webviews }` |
//! | `webview/info` | `extensionId, id` | `{ webview, panel }` |
//! | `panel/update` | `extensionId, id, title?, iconPath?, active?` | `{ panel }` |
//! | `panel/reveal` | `extensionId, id, preserveFocus?` | `null` |
//! | `view/setVisibility` | `extensionId, id, visible` | `null` |
//! | `extension/dispose` | `extensionId` | `{ disposed }` |
//! | `host/capabilities` | 无 | `{ protocol, backend, config, methods }` |
//! | `host/shutdown` | 无 | `{ ok: true }`，随后进程退出 |
//!
//! 管理器 → 宿主的事件以通知推送（无 `id`）：
//!
//! * `webview/message`：`{ id, data, origin }`
//! * `loadState`：`{ id, state: "loading" \\| "loaded" \\| "failed", url?, error? }`
//! * `didDispose`：`{ id, reason }`
//! * `didChangeViewState`：`{ id, visible?, active? }` 或 `{ id, focused? }`
//! * `documentTitle`：`{ id, title }`
//! * `navigationBlocked`：`{ id, url, reason }`
//! * `openExternal`：`{ id, url }`
//! * `processFailed`：`{ id, kind, detail }`

use std::collections::HashMap;
use std::sync::Arc;

use parking_lot::Mutex;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{broadcast, mpsc, oneshot, watch};

use webview_core::backend::{
    Availability, BackendCapabilities, ProcessFailure, WebviewBackend, WebviewEvent,
};
use webview_core::error::WebviewError;
use webview_core::manager::{
    CreateWebview, NavigationOutcome, WebviewInfo, WebviewManager,
};
use webview_core::message::WebviewMessage;
use webview_core::protocol::{
    codes, encode_frame, FrameDecoder, Method, RequestId, RpcError, RpcMessage, RpcNotification,
    RpcRequest, RpcResponse, JSONRPC_VERSION, MAX_FRAME_BYTES,
};
use webview_core::types::{
    Bounds, ExtensionId, HtmlPayload, ParentWindow, WebviewId, WebviewOptions,
};

/// 宿主附加在 Webview 之上的面板元数据（对应 VS Code WebviewPanel 的标题/图标/激活态）。
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct PanelMeta {
    title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    icon_path: Option<String>,
    active: bool,
}

/// 写出任务的消息。
enum OutMsg {
    Frame {
        frame: Vec<u8>,
        ack: Option<oneshot::Sender<()>>,
    },
    Close {
        ack: oneshot::Sender<()>,
    },
}

struct HostState {
    manager: Arc<WebviewManager>,
    backend: Arc<dyn WebviewBackend>,
    outbox: mpsc::UnboundedSender<OutMsg>,
    panels: Mutex<HashMap<WebviewId, PanelMeta>>,
    shutdown_requested: watch::Sender<bool>,
    shutdown_responded: tokio::sync::Notify,
}

impl HostState {
    fn new(
        manager: Arc<WebviewManager>,
        backend: Arc<dyn WebviewBackend>,
        outbox: mpsc::UnboundedSender<OutMsg>,
    ) -> Self {
        let (shutdown_requested, _) = watch::channel(false);
        Self {
            manager,
            backend,
            outbox,
            panels: Mutex::new(HashMap::new()),
            shutdown_requested,
            shutdown_responded: tokio::sync::Notify::new(),
        }
    }
}

/// 运行宿主服务，直到收到 `host/shutdown`、stdin 关闭或写入失败。
pub async fn run(
    manager: Arc<WebviewManager>,
    backend: Arc<dyn WebviewBackend>,
) -> webview_core::Result<()> {
    let (out_tx, out_rx) = mpsc::unbounded_channel::<OutMsg>();
    let writer = tokio::spawn(writer_task(out_rx));

    let state = Arc::new(HostState::new(manager.clone(), backend, out_tx));
    let mut shutdown_rx = state.shutdown_requested.subscribe();

    // 事件泵：把管理器广播的 WebviewEvent 转成 JSON-RPC 通知。
    let pump_state = state.clone();
    let pump = tokio::spawn(async move {
        let mut events = pump_state.manager.subscribe();
        let mut shutdown = pump_state.shutdown_requested.subscribe();
        loop {
            tokio::select! {
                _ = shutdown.changed() => break,
                received = events.recv() => match received {
                    Ok(event) => {
                        if let WebviewEvent::Closed { id, .. } = &event {
                            pump_state.panels.lock().remove(id);
                        }
                        if let Some((method, params)) = event_to_notification(event) {
                            send_notification(&pump_state.outbox, method, params);
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(skipped)) => {
                        tracing::warn!(skipped, "Webview 事件积压，已丢弃过期事件");
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    });

    let mut stdin = tokio::io::stdin();
    let mut decoder = FrameDecoder::new(MAX_FRAME_BYTES);
    let mut buffer = vec![0u8; 64 * 1024];
    let mut graceful = false;

    loop {
        tokio::select! {
            _ = shutdown_rx.changed() => {
                graceful = true;
                break;
            }
            read = stdin.read(&mut buffer) => {
                match read {
                    Ok(0) => {
                        if decoder.buffered() > 0 {
                            tracing::warn!(bytes = decoder.buffered(), "stdin 关闭时存在未完成的帧");
                        }
                        break;
                    }
                    Ok(n) => match decoder.push(&buffer[..n]) {
                        Ok(frames) => {
                            for raw in frames {
                                dispatch_frame(&state, &raw);
                            }
                        }
                        Err(err) => {
                            tracing::error!(error = %err, "协议分帧失败，关闭连接");
                            let response = RpcResponse::err(
                                RequestId::Number(0),
                                RpcError::new(codes::PARSE_ERROR, format!("分帧失败：{err}")),
                            );
                            send_message(&state.outbox, RpcMessage::Response(response));
                            break;
                        }
                    },
                    Err(err) => {
                        tracing::error!(error = %err, "读取 stdin 失败");
                        break;
                    }
                }
            }
        }
    }

    if graceful {
        // 等 `host/shutdown` 的响应先写入 outbox，再关闭输出通道。
        state.shutdown_responded.notified().await;
    }

    manager.shutdown().await;
    let _ = pump.await;

    let (ack_tx, ack_rx) = oneshot::channel();
    if state.outbox.send(OutMsg::Close { ack: ack_tx }).is_ok() {
        let _ = ack_rx.await;
    }
    let _ = writer.await;
    Ok(())
}

async fn writer_task(mut outbox: mpsc::UnboundedReceiver<OutMsg>) {
    let mut stdout = tokio::io::stdout();
    while let Some(message) = outbox.recv().await {
        match message {
            OutMsg::Frame { frame, ack } => {
                let written = async {
                    stdout.write_all(&frame).await?;
                    stdout.flush().await
                }
                .await;
                if let Err(err) = written {
                    tracing::error!(error = %err, "写入 stdout 失败");
                    if let Some(ack) = ack {
                        let _ = ack.send(());
                    }
                    break;
                }
                if let Some(ack) = ack {
                    let _ = ack.send(());
                }
            }
            OutMsg::Close { ack } => {
                let _ = stdout.flush().await;
                let _ = ack.send(());
                break;
            }
        }
    }
}

fn dispatch_frame(state: &Arc<HostState>, raw: &str) {
    match RpcMessage::parse(raw) {
        Ok(RpcMessage::Request(request)) => {
            let state = state.clone();
            tokio::spawn(async move {
                let id = request.id.clone();
                let result = handle_request(&state, request).await;
                match result {
                    Ok((value, is_shutdown)) => {
                        send_result(&state.outbox, id, Ok(value));
                        if is_shutdown {
                            let _ = state.shutdown_requested.send(true);
                            state.shutdown_responded.notify_one();
                        }
                    }
                    Err(err) => send_result(&state.outbox, id, Err(err)),
                }
            });
        }
        Ok(RpcMessage::Notification(notification)) => handle_notification(state, notification),
        Ok(RpcMessage::Response(response)) => {
            tracing::debug!(id = %response.id, "忽略宿主侧发来的响应");
        }
        Err(err) => {
            let id = extract_id(raw).unwrap_or(RequestId::Number(0));
            send_result(&state.outbox, id, Err(err));
        }
    }
}

fn extract_id(raw: &str) -> Option<RequestId> {
    let value: Value = serde_json::from_str(raw).ok()?;
    match value.get("id")? {
        Value::Number(number) => number.as_i64().map(RequestId::Number),
        Value::String(text) => Some(RequestId::String(text.clone())),
        _ => None,
    }
}

fn handle_notification(state: &Arc<HostState>, notification: RpcNotification) {
    if notification.jsonrpc != JSONRPC_VERSION {
        tracing::warn!("忽略 jsonrpc 版本非法的通知");
        return;
    }
    match Method::parse(&notification.method) {
        Some(Method::Shutdown) => {
            let _ = state.shutdown_requested.send(true);
            state.shutdown_responded.notify_one();
        }
        Some(method) => {
            tracing::warn!(method = method.as_str(), "忽略宿主发来的通知");
        }
        None => {
            tracing::warn!(method = %notification.method, "忽略未知通知");
        }
    }
}

fn send_result(
    outbox: &mpsc::UnboundedSender<OutMsg>,
    id: RequestId,
    result: std::result::Result<Value, RpcError>,
) {
    let response = match result {
        Ok(value) => RpcResponse::ok(id, value),
        Err(err) => RpcResponse::err(id, err),
    };
    send_message(outbox, RpcMessage::Response(response));
}

fn send_notification(outbox: &mpsc::UnboundedSender<OutMsg>, method: Method, params: Value) {
    send_message(outbox, RpcMessage::Notification(RpcNotification::new(method, params)));
}

fn send_message(outbox: &mpsc::UnboundedSender<OutMsg>, message: RpcMessage) {
    match message.to_json() {
        Ok(text) => {
            let _ = outbox.send(OutMsg::Frame {
                frame: encode_frame(&text),
                ack: None,
            });
        }
        Err(err) => tracing::error!(error = %err, "序列化 JSON-RPC 消息失败"),
    }
}

fn event_to_notification(event: WebviewEvent) -> Option<(Method, Value)> {
    let notification = match event {
        WebviewEvent::Created { .. } => return None,
        WebviewEvent::LoadStarted { id, url } => (
            Method::OnLoadState,
            json!({ "id": id, "state": "loading", "url": url }),
        ),
        WebviewEvent::LoadFinished {
            id,
            url,
            ok,
            error,
        } => {
            let state = if ok { "loaded" } else { "failed" };
            (
                Method::OnLoadState,
                json!({ "id": id, "state": state, "url": url, "error": error }),
            )
        }
        WebviewEvent::Message { id, message } => (
            Method::OnMessage,
            json!({ "id": id, "data": message.data, "origin": message.origin }),
        ),
        WebviewEvent::DocumentTitle { id, title } => (
            Method::OnDocumentTitle,
            json!({ "id": id, "title": title }),
        ),
        WebviewEvent::VisibilityChanged { id, visible } => (
            Method::OnDidChangeViewState,
            json!({ "id": id, "visible": visible, "active": visible }),
        ),
        WebviewEvent::FocusChanged { id, focused } => (
            Method::OnDidChangeViewState,
            json!({ "id": id, "focused": focused }),
        ),
        WebviewEvent::NavigationBlocked { id, url, reason } => (
            Method::OnNavigationBlocked,
            json!({ "id": id, "url": url, "reason": reason }),
        ),
        WebviewEvent::OpenExternal { id, url } => (
            Method::OnOpenExternal,
            json!({ "id": id, "url": url }),
        ),
        WebviewEvent::ProcessFailed { id, kind, detail } => {
            let kind = match kind {
                ProcessFailure::Renderer => "renderer",
                ProcessFailure::Browser => "browser",
                ProcessFailure::Gpu => "gpu",
                ProcessFailure::Unknown => "unknown",
            };
            (
                Method::OnProcessFailed,
                json!({ "id": id, "kind": kind, "detail": detail }),
            )
        }
        WebviewEvent::Closed { id, reason } => (
            Method::OnDidDispose,
            json!({ "id": id, "reason": reason.as_str() }),
        ),
    };
    Some(notification)
}

fn parse_params<T: DeserializeOwned>(params: Value) -> std::result::Result<T, RpcError> {
    let value = if params.is_null() { json!({}) } else { params };
    serde_json::from_value(value)
        .map_err(|err| RpcError::new(codes::INVALID_PARAMS, format!("参数无效：{err}")))
}

fn rpc_webview(err: WebviewError) -> RpcError {
    RpcError::from_webview(&err)
}

async fn handle_request(
    state: &HostState,
    request: RpcRequest,
) -> std::result::Result<(Value, bool), RpcError> {
    if request.jsonrpc != JSONRPC_VERSION {
        return Err(RpcError::new(
            codes::INVALID_REQUEST,
            "jsonrpc 必须为 \"2.0\"",
        ));
    }
    let method = Method::parse(&request.method).ok_or_else(|| {
        RpcError::new(
            codes::METHOD_NOT_FOUND,
            format!("未知方法：{}", request.method),
        )
    })?;
    if method.direction() != webview_core::protocol::Direction::HostToCore {
        return Err(RpcError::new(
            codes::INVALID_REQUEST,
            format!("方法 {} 是管理器 → 宿主通知，不能作为请求发送", method.as_str()),
        ));
    }

    let params = request.params;
    let value = match method {
        Method::Create => {
            let p: CreateParams = parse_params(params)?;
            let mut create = CreateWebview::new(p.extension_id, p.label);
            create.parent = p.parent.unwrap_or(ParentWindow::Detached);
            create.bounds = p.bounds.unwrap_or_else(|| Bounds::size(800, 600));
            create.options = p.options;
            create.html = p.html.map(HtmlPayload::from);
            create.visible = p.visible;
            create.id = p.id;
            let id = state.manager.create(create).await.map_err(rpc_webview)?;
            state.panels.lock().insert(id.clone(), PanelMeta::default());
            json!({ "id": id })
        }
        Method::SetHtml => {
            let p: SetHtmlParams = parse_params(params)?;
            state
                .manager
                .set_html(&p.extension_id, &p.id, HtmlPayload::from(p.html))
                .await
                .map_err(rpc_webview)?;
            Value::Null
        }
        Method::PostMessage => {
            let p: PostMessageParams = parse_params(params)?;
            let delivered = state
                .manager
                .post_message(&p.extension_id, &p.id, p.message)
                .await
                .map_err(rpc_webview)?;
            json!({ "delivered": delivered })
        }
        Method::Show => {
            let p: TargetParams = parse_params(params)?;
            state
                .manager
                .set_visible(&p.extension_id, &p.id, true)
                .await
                .map_err(rpc_webview)?;
            set_panel_active(state, &p.id, true);
            Value::Null
        }
        Method::Hide => {
            let p: TargetParams = parse_params(params)?;
            state
                .manager
                .set_visible(&p.extension_id, &p.id, false)
                .await
                .map_err(rpc_webview)?;
            set_panel_active(state, &p.id, false);
            Value::Null
        }
        Method::SetBounds => {
            let p: SetBoundsParams = parse_params(params)?;
            state
                .manager
                .set_bounds(&p.extension_id, &p.id, p.bounds)
                .await
                .map_err(rpc_webview)?;
            Value::Null
        }
        Method::SetOptions => {
            let p: SetOptionsParams = parse_params(params)?;
            state
                .manager
                .set_options(&p.extension_id, &p.id, p.options)
                .await
                .map_err(rpc_webview)?;
            Value::Null
        }
        Method::Navigate => {
            let p: NavigateParams = parse_params(params)?;
            let outcome = state
                .manager
                .navigate(&p.extension_id, &p.id, &p.url)
                .await
                .map_err(rpc_webview)?;
            match outcome {
                NavigationOutcome::Allowed => json!({ "outcome": "allowed" }),
                NavigationOutcome::OpenExternal(url) => {
                    json!({ "outcome": "openExternal", "url": url })
                }
                NavigationOutcome::Command(command) => {
                    json!({ "outcome": "command", "url": command })
                }
            }
        }
        Method::Focus => {
            let p: TargetParams = parse_params(params)?;
            state
                .manager
                .focus(&p.extension_id, &p.id)
                .await
                .map_err(rpc_webview)?;
            Value::Null
        }
        Method::Reload => {
            let p: ReloadParams = parse_params(params)?;
            state
                .manager
                .reload(&p.extension_id, &p.id, p.ignore_cache)
                .await
                .map_err(rpc_webview)?;
            Value::Null
        }
        Method::Evaluate => {
            let p: EvaluateParams = parse_params(params)?;
            let result = state
                .manager
                .evaluate(&p.extension_id, &p.id, &p.script)
                .await
                .map_err(rpc_webview)?;
            json!({ "result": result })
        }
        Method::Dispose => {
            let p: TargetParams = parse_params(params)?;
            state
                .manager
                .dispose(&p.extension_id, &p.id)
                .await
                .map_err(rpc_webview)?;
            state.panels.lock().remove(&p.id);
            Value::Null
        }
        Method::List => {
            let p: ListParams = parse_params(params)?;
            let webviews: Vec<WebviewInfo> = state.manager.list(p.extension_id.as_ref());
            json!({ "webviews": webviews })
        }
        Method::Info => {
            let p: TargetParams = parse_params(params)?;
            let info = state
                .manager
                .info(&p.extension_id, &p.id)
                .map_err(rpc_webview)?;
            let panel = state
                .panels
                .lock()
                .get(&p.id)
                .cloned()
                .unwrap_or_default();
            json!({ "webview": info, "panel": panel })
        }
        Method::UpdatePanel => {
            let p: UpdatePanelParams = parse_params(params)?;
            // 先做归属与存活校验，避免给其他扩展的实例写入元数据。
            state
                .manager
                .record(&p.extension_id, &p.id)
                .map_err(rpc_webview)?;
            let panel = {
                let mut panels = state.panels.lock();
                let meta = panels.entry(p.id.clone()).or_default();
                if let Some(title) = p.title {
                    meta.title = Some(title);
                }
                if let Some(icon_path) = p.icon_path {
                    meta.icon_path = Some(icon_path);
                }
                if let Some(active) = p.active {
                    meta.active = active;
                }
                meta.clone()
            };
            json!({ "panel": panel })
        }
        Method::Reveal => {
            let p: RevealParams = parse_params(params)?;
            state
                .manager
                .record(&p.extension_id, &p.id)
                .map_err(rpc_webview)?;
            state
                .manager
                .set_visible(&p.extension_id, &p.id, true)
                .await
                .map_err(rpc_webview)?;
            set_panel_active(state, &p.id, true);
            if !p.preserve_focus {
                state
                    .manager
                    .focus(&p.extension_id, &p.id)
                    .await
                    .map_err(rpc_webview)?;
            }
            Value::Null
        }
        Method::ViewVisibility => {
            let p: ViewVisibilityParams = parse_params(params)?;
            state
                .manager
                .set_visible(&p.extension_id, &p.id, p.visible)
                .await
                .map_err(rpc_webview)?;
            set_panel_active(state, &p.id, p.visible);
            Value::Null
        }
        Method::DisposeExtension => {
            let p: DisposeExtensionParams = parse_params(params)?;
            let disposed = state.manager.list(Some(&p.extension_id)).len();
            state
                .manager
                .dispose_owner(&p.extension_id, webview_core::backend::CloseReason::OwnerShutdown)
                .await;
            json!({ "disposed": disposed })
        }
        Method::Capabilities => capabilities_value(state).await,
        Method::Shutdown => {
            return Ok((json!({ "ok": true }), true));
        }
        _ => {
            return Err(RpcError::new(
                codes::METHOD_NOT_FOUND,
                format!("不支持的方法：{}", method.as_str()),
            ));
        }
    };
    Ok((value, false))
}

fn set_panel_active(state: &HostState, id: &WebviewId, active: bool) {
    if let Some(meta) = state.panels.lock().get_mut(id) {
        meta.active = active;
    }
}

async fn capabilities_value(state: &HostState) -> Value {
    let descriptor = state.backend.descriptor();
    let availability = state.backend.probe().await;
    let capabilities = capability_json(descriptor.capabilities);
    let availability = match availability {
        Availability::Available { version, detail } => json!({
            "available": true,
            "version": version,
            "detail": detail,
        }),
        Availability::MissingRuntime { reason, hint } => json!({
            "available": false,
            "kind": "missingRuntime",
            "reason": reason,
            "hint": hint,
        }),
        Availability::Unsupported { reason } => json!({
            "available": false,
            "kind": "unsupported",
            "reason": reason,
        }),
    };
    let config = state.manager.config();
    let methods: Vec<&str> = [
        Method::Create,
        Method::SetHtml,
        Method::PostMessage,
        Method::Show,
        Method::Hide,
        Method::SetBounds,
        Method::SetOptions,
        Method::Navigate,
        Method::Focus,
        Method::Reload,
        Method::Evaluate,
        Method::Dispose,
        Method::List,
        Method::Info,
        Method::UpdatePanel,
        Method::Reveal,
        Method::ViewVisibility,
        Method::DisposeExtension,
        Method::Capabilities,
        Method::Shutdown,
    ]
    .into_iter()
    .map(|method| method.as_str())
    .collect();
    json!({
        "protocol": JSONRPC_VERSION,
        "backend": {
            "kind": descriptor.kind,
            "name": descriptor.name,
            "capabilities": capabilities,
            "availability": availability,
        },
        "config": {
            "scheme": &config.scheme,
            "security": &config.security,
            "allowNetwork": config.allow_network,
            "suspendHiddenAfterMs": config.suspend_hidden_after.map(|d| d.as_millis() as u64),
            "createTimeoutMs": config.create_timeout.as_millis() as u64,
            "commandTimeoutMs": config.command_timeout.as_millis() as u64,
        },
        "methods": methods,
    })
}

fn capability_json(capabilities: BackendCapabilities) -> Value {
    json!({
        "customScheme": capabilities.custom_scheme,
        "scriptMessage": capabilities.script_message,
        "suspend": capabilities.suspend,
        "zoom": capabilities.zoom,
        "transparent": capabilities.transparent,
        "devtools": capabilities.devtools,
        "screenshot": capabilities.screenshot,
        "csp": capabilities.csp,
    })
}

fn default_true() -> bool {
    true
}

/// `html` 字段既接受原始 HTML 字符串，也接受 `{ html, base? }` 对象。
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum HtmlParam {
    Raw(String),
    Payload(HtmlPayload),
}

impl From<HtmlParam> for HtmlPayload {
    fn from(value: HtmlParam) -> Self {
        match value {
            HtmlParam::Raw(html) => HtmlPayload::new(html),
            HtmlParam::Payload(payload) => payload,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateParams {
    extension_id: ExtensionId,
    label: String,
    #[serde(default)]
    parent: Option<ParentWindow>,
    #[serde(default)]
    bounds: Option<Bounds>,
    #[serde(default)]
    options: WebviewOptions,
    #[serde(default)]
    html: Option<HtmlParam>,
    #[serde(default = "default_true")]
    visible: bool,
    #[serde(default)]
    id: Option<WebviewId>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TargetParams {
    extension_id: ExtensionId,
    id: WebviewId,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetHtmlParams {
    extension_id: ExtensionId,
    id: WebviewId,
    html: HtmlParam,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PostMessageParams {
    extension_id: ExtensionId,
    id: WebviewId,
    message: WebviewMessage,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetBoundsParams {
    extension_id: ExtensionId,
    id: WebviewId,
    bounds: Bounds,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetOptionsParams {
    extension_id: ExtensionId,
    id: WebviewId,
    options: WebviewOptions,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NavigateParams {
    extension_id: ExtensionId,
    id: WebviewId,
    url: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReloadParams {
    extension_id: ExtensionId,
    id: WebviewId,
    #[serde(default)]
    ignore_cache: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EvaluateParams {
    extension_id: ExtensionId,
    id: WebviewId,
    script: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListParams {
    #[serde(default)]
    extension_id: Option<ExtensionId>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdatePanelParams {
    extension_id: ExtensionId,
    id: WebviewId,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    icon_path: Option<String>,
    #[serde(default)]
    active: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RevealParams {
    extension_id: ExtensionId,
    id: WebviewId,
    #[serde(default)]
    preserve_focus: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ViewVisibilityParams {
    extension_id: ExtensionId,
    id: WebviewId,
    visible: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DisposeExtensionParams {
    extension_id: ExtensionId,
}
