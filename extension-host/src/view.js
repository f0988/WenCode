'use strict';

const { createEvent } = require('./event');

/** 极简 CancellationToken，供 `resolveWebviewView` 使用。 */
function createCancellationToken() {
  const event = createEvent();
  const token = {
    isCancellationRequested: false,
    onCancellationRequested: event,
    _cancel() {
      if (this.isCancellationRequested) return;
      this.isCancellationRequested = true;
      event.fire();
    },
  };
  return token;
}

/**
 * VS Code `WebviewView`（侧边栏等视图容器中的 Webview）。
 *
 * `visible` 由宿主 `webview/didChangeViewState` 通知驱动；
 * `show()` 调用 `view/setVisibility`，并在不保留焦点时调用 `webview/focus`。
 */
class WebviewView {
  constructor({
    api,
    webview,
    viewType,
    title,
    state,
    visible = false,
    token,
  }) {
    this._api = api;
    this._webview = webview;
    this.viewType = viewType;
    this._title = title ?? viewType;
    this.description = undefined;
    this._state = state;
    this._visible = Boolean(visible);
    this._disposed = false;
    this._disposeReason = undefined;
    this._documentTitle = undefined;
    this._token = token ?? createCancellationToken();
    this._visibilityEvent = createEvent();
    this._disposeEvent = createEvent();
    this.onDidChangeVisibility = this._visibilityEvent;
    this.onDidDispose = this._disposeEvent;
  }

  get webview() {
    return this._webview;
  }

  get title() {
    return this._title;
  }

  set title(value) {
    if (typeof value !== 'string') throw new TypeError('view.title 必须是字符串');
    this._title = value;
  }

  get visible() {
    return this._visible;
  }

  /** 非 VS Code 标准：当前序列化状态。 */
  get state() {
    return this._state;
  }

  set state(value) {
    this._state = value;
  }

  get documentTitle() {
    return this._documentTitle;
  }

  get disposed() {
    return this._disposed;
  }

  show(preserveFocus = false) {
    if (this._disposed) return Promise.resolve();
    this._setVisible(true);
    return this._webview
      ._schedule(async () => {
        await this._api._host.setViewVisibility(this._webview.id, true);
        if (!preserveFocus) await this._api._host.focus(this._webview.id);
      })
      .catch(() => undefined);
  }

  /** 非 VS Code 标准：关闭该视图并销毁对应 Webview。 */
  dispose() {
    if (this._disposed) return Promise.resolve();
    this._markDisposed('disposed');
    return this._webview
      ._schedule(() => this._api._host.disposeWebview(this._webview.id))
      .catch(() => undefined);
  }

  // ---- 内部接口 ----

  _setVisible(visible) {
    const next = Boolean(visible);
    if (next === this._visible) return;
    this._visible = next;
    this._visibilityEvent.fire();
  }

  _handleViewState(params) {
    if (this._disposed) return;
    if (typeof params.visible === 'boolean') this._setVisible(params.visible);
  }

  _handleHostDispose(reason) {
    if (this._disposed) return;
    this._markDisposed(reason);
  }

  _markDisposed(reason) {
    if (this._disposed) return;
    this._disposed = true;
    this._disposeReason = reason;
    this._token._cancel();
    this._webview._markDisposed(reason);
    this._api._removeView(this);
    this._disposeEvent.fire();
  }
}

module.exports = { WebviewView, createCancellationToken };
