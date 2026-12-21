'use strict';

const { createEvent } = require('./event');
const { webviewUri } = require('./uri');
const {
  extractWebviewOptions,
  extractPanelOptions,
  toRustOptions,
  publicWebviewOptions,
} = require('./options');

/**
 * VS Code `Webview` 在 Node 侧的对象。
 *
 * - `html` / `options` 采用同步属性接口，真正的 RPC 通过内部队列顺序发送；
 * - 创建 Webview 的 RPC 尚未完成时，后续操作会等待创建结果；
 * - 宿主下发的 `webview/message` 通知触发 `onDidReceiveMessage`。
 */
class Webview {
  constructor({
    host,
    id,
    scheme = 'wencode-webview',
    extensionPath,
    kind = 'panel',
    visible = true,
  }) {
    if (!host) throw new TypeError('Webview 需要 host');
    if (typeof id !== 'string' || id.length === 0) throw new TypeError('Webview 需要非空 id');
    this._host = host;
    this._id = id;
    this._scheme = scheme;
    this._extensionPath = extensionPath;
    this._kind = kind;
    this._initialVisible = Boolean(visible);
    this._html = '';
    this._webviewRaw = extractWebviewOptions({}, { extensionPath });
    this._panelRaw = { enableFindWidget: false, retainContextWhenHidden: false };
    this._disposed = false;
    this._disposeReason = undefined;
    this._ready = null;
    this._queue = Promise.resolve();
    this._lastError = null;
    this._loadState = undefined;
    this._lastHostEvent = undefined;
    this._messageEvent = createEvent();
    this._loadStateEvent = createEvent();
    this.onDidReceiveMessage = this._messageEvent;
    this.onDidChangeLoadState = this._loadStateEvent;
  }

  get id() {
    return this._id;
  }

  get kind() {
    return this._kind;
  }

  get disposed() {
    return this._disposed;
  }

  get html() {
    return this._html;
  }

  set html(value) {
    if (typeof value !== 'string') throw new TypeError('webview.html 必须是字符串');
    if (this._disposed) throw new Error('Webview 已销毁，无法设置 html');
    this._html = value;
    this._schedule(() => this._host.setHtml(this._id, value));
  }

  get options() {
    return publicWebviewOptions(this._webviewRaw);
  }

  set options(value) {
    if (value === null || typeof value !== 'object') {
      throw new TypeError('webview.options 必须是对象');
    }
    this._setWebviewOptions(value);
  }

  /** VS Code `webview.cspSource`：当前 Webview 的源（scheme://id）。 */
  get cspSource() {
    const scheme = this._host.scheme ?? this._scheme;
    return `${scheme}://${this._id}`;
  }

  /** 当前最近一次加载状态（非 VS Code 标准，便于诊断）。 */
  get loadState() {
    return this._loadState;
  }

  /** 最近一条未专门处理的宿主事件（诊断用）。 */
  get lastHostEvent() {
    return this._lastHostEvent;
  }

  /**
   * 将本地资源映射为 Webview 可访问的 URI。
   * 路径编码规则与 Rust `ResourceMapper` 保持一致，白名单由宿主在加载时强制校验。
   */
  asWebviewUri(localResource) {
    const scheme = this._host.scheme ?? this._scheme;
    return webviewUri(localResource, { scheme, webviewId: this._id });
  }

  postMessage(message) {
    if (this._disposed) return Promise.resolve(false);
    if (message === undefined) return Promise.resolve(false);
    let payload;
    try {
      payload = JSON.parse(JSON.stringify(message));
    } catch {
      // 循环引用、BigInt 等无法 JSON 序列化的值，按 VS Code 文档语义返回 false。
      return Promise.resolve(false);
    }
    return this._schedule(() => {
      if (this._disposed) return false;
      return this._host.postMessage(this._id, payload).then((result) => {
        if (result && typeof result === 'object' && 'delivered' in result) {
          return Boolean(result.delivered);
        }
        return Boolean(result);
      });
    }).catch(() => false);
  }

  /** 等待创建请求结束（成功或失败）。 */
  whenReady() {
    return this._ready ?? Promise.resolve();
  }

  /** 等待当前排队的所有操作结束；如果期间有操作失败则抛出最近一次错误。 */
  async whenIdle() {
    await this._queue;
    if (this._lastError) {
      const error = this._lastError;
      this._lastError = null;
      throw error;
    }
  }

  // ---- 内部接口 ----

  _initializeOptions(mergedOptions) {
    this._webviewRaw = extractWebviewOptions(mergedOptions, { extensionPath: this._extensionPath });
    this._panelRaw = extractPanelOptions(mergedOptions);
  }

  _initialOptions() {
    return {
      webview: this._webviewRaw,
      panel: this._panelRaw,
    };
  }

  _setWebviewOptions(value) {
    this._webviewRaw = extractWebviewOptions(value, { extensionPath: this._extensionPath });
    if (!this._disposed) this._sendOptions();
  }

  _setPanelOptions(value) {
    const prev = this._panelRaw;
    this._panelRaw = extractPanelOptions(value);
    if (
      !this._disposed &&
      (prev.retainContextWhenHidden !== this._panelRaw.retainContextWhenHidden ||
        prev.enableFindWidget !== this._panelRaw.enableFindWidget)
    ) {
      this._sendOptions();
    }
  }

  _panelOptions() {
    return { ...this._panelRaw };
  }

  _rustOptions() {
    return toRustOptions(this._webviewRaw, this._panelRaw);
  }

  _serializableWebviewOptions() {
    const out = {
      enableScripts: this._webviewRaw.enableScripts,
      enableForms: this._webviewRaw.enableForms,
      enableCommandUris: this._webviewRaw.enableCommandUris,
      localResourceRoots: Array.from(this._webviewRaw.localResourceRoots),
      portMapping: (this._webviewRaw.portMapping ?? []).map((entry) => ({ ...entry })),
      allowNetwork: this._webviewRaw.allowNetwork,
      devtools: this._webviewRaw.devtools,
      zoom: this._webviewRaw.zoom,
      transparent: this._webviewRaw.transparent,
    };
    if (this._webviewRaw.csp !== undefined) out.csp = this._webviewRaw.csp;
    if (this._webviewRaw.background) out.background = { ...this._webviewRaw.background };
    return out;
  }

  _sendOptions() {
    const options = toRustOptions(this._webviewRaw, this._panelRaw);
    this._schedule(() => this._host.setOptions(this._id, options));
  }

  _attachReady(promise) {
    this._ready = promise;
    promise.catch((error) => {
      this._lastError = error;
    });
  }

  _schedule(operation) {
    const run = this._queue.then(async () => {
      if (this._ready) await this._ready;
      return operation();
    });
    // 保证队列内部错误不会变成未处理的 Promise 拒绝；调用方仍能通过返回的 Promise 观察错误。
    run.catch((error) => {
      this._lastError = error;
    });
    this._queue = run.then(
      () => undefined,
      () => undefined,
    );
    return run;
  }

  _handleMessage(data) {
    this._messageEvent.fire(data);
  }

  _handleLoadState(params) {
    this._loadState = {
      state: params.state,
      url: params.url,
      error: params.error ?? undefined,
    };
    this._loadStateEvent.fire(this._loadState);
  }

  _handleProcessFailed(params) {
    this._loadState = {
      state: 'failed',
      url: undefined,
      error: params.detail,
      kind: params.kind,
    };
    this._loadStateEvent.fire(this._loadState);
  }

  _markDisposed(reason) {
    if (this._disposed) return;
    this._disposed = true;
    this._disposeReason = reason;
  }
}

module.exports = { Webview };
