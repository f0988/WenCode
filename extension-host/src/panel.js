'use strict';

const { createEvent } = require('./event');
const { Uri } = require('./uri');

function parseShowOptions(showOptions) {
  let viewColumn = 1;
  let preserveFocus = false;
  if (typeof showOptions === 'number') {
    viewColumn = showOptions;
  } else if (showOptions && typeof showOptions === 'object') {
    if (typeof showOptions.viewColumn === 'number') viewColumn = showOptions.viewColumn;
    if (showOptions.preserveFocus !== undefined) preserveFocus = Boolean(showOptions.preserveFocus);
  }
  return { viewColumn, preserveFocus };
}

/** 把 VS Code `iconPath`（Uri | {light,dark} | string）转成宿主需要的单一路径。 */
function serializeIconPath(iconPath) {
  if (iconPath === undefined || iconPath === null) return null;
  if (typeof iconPath === 'string') return iconPath;
  if (iconPath instanceof Uri) return iconPath.fsPath;
  if (typeof iconPath === 'object') {
    if (iconPath.light !== undefined) return serializeIconPath(iconPath.light);
    if (typeof iconPath.fsPath === 'string') return iconPath.fsPath;
  }
  throw new TypeError('iconPath 必须是 Uri、{light,dark} 或路径字符串');
}

/**
 * VS Code `WebviewPanel`。
 *
 * 事件语义：
 * - `onDidDispose` 在 `dispose()` 或宿主销毁通知时只触发一次；
 * - `onDidChangeViewState` 在 `active` / `visible` 变化时触发，参数为 `{ webviewPanel, active }`。
 */
class WebviewPanel {
  constructor({
    api,
    webview,
    viewType,
    title,
    showOptions,
    state,
    initialVisible = true,
  }) {
    this._api = api;
    this._webview = webview;
    this.viewType = viewType;
    this._title = title;
    this._iconPath = undefined;
    this._state = state;
    this._documentTitle = undefined;
    const { viewColumn } = parseShowOptions(showOptions);
    this._viewColumn = viewColumn;
    this._visible = Boolean(initialVisible);
    this._active = Boolean(initialVisible);
    this._disposed = false;
    this._disposeReason = undefined;
    this._disposeEvent = createEvent();
    this._viewStateEvent = createEvent();
    this.onDidDispose = this._disposeEvent;
    this.onDidChangeViewState = this._viewStateEvent;
  }

  get webview() {
    return this._webview;
  }

  get title() {
    return this._title;
  }

  set title(value) {
    if (typeof value !== 'string') throw new TypeError('panel.title 必须是字符串');
    this._title = value;
    this._schedule(() => this._host().updatePanel(this._id(), { title: value }));
  }

  get iconPath() {
    return this._iconPath;
  }

  set iconPath(value) {
    this._iconPath = value;
    const serialized = serializeIconPath(value);
    // 宿主协议无法用 null 清除图标，因此只在有值时发送更新。
    if (serialized !== null) {
      this._schedule(() => this._host().updatePanel(this._id(), { iconPath: serialized }));
    }
  }

  get options() {
    return this._webview._panelOptions();
  }

  set options(value) {
    if (value === null || typeof value !== 'object') {
      throw new TypeError('panel.options 必须是对象');
    }
    this._webview._setPanelOptions(value);
  }

  get viewColumn() {
    return this._viewColumn;
  }

  get active() {
    return this._active;
  }

  get visible() {
    return this._visible;
  }

  /** 非 VS Code 标准：当前序列化状态（配合 registerWebviewPanelSerializer 使用）。 */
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

  reveal(viewColumn, preserveFocus = false) {
    if (this._disposed) return Promise.resolve();
    if (viewColumn !== undefined) {
      if (typeof viewColumn !== 'number') throw new TypeError('reveal(viewColumn) 的 viewColumn 必须是数字');
      this._viewColumn = viewColumn;
    }
    return this._schedule(() => this._host().revealPanel(this._id(), Boolean(preserveFocus))).catch(
      () => undefined,
    );
  }

  dispose() {
    if (this._disposed) return Promise.resolve();
    this._markDisposed('disposed');
    return this._schedule(() => this._host().disposeWebview(this._id())).catch(() => undefined);
  }

  /** 生成可供 `restoreWebviewPanel` 使用的序列化对象（非 VS Code 标准）。 */
  serialize() {
    const panelOptions = this.options;
    return {
      viewType: this.viewType,
      id: this._id(),
      title: this._title,
      state: this._state,
      viewColumn: this._viewColumn,
      visible: this._visible,
      active: this._active,
      options: {
        ...this._webview._serializableWebviewOptions(),
        enableFindWidget: panelOptions.enableFindWidget,
        retainContextWhenHidden: panelOptions.retainContextWhenHidden,
      },
    };
  }

  // ---- 内部接口 ----

  _id() {
    return this._webview.id;
  }

  _host() {
    return this._api._host;
  }

  _schedule(operation) {
    return this._webview._schedule(operation);
  }

  _handleViewState(params) {
    if (this._disposed) return;
    const prevActive = this._active;
    const prevVisible = this._visible;
    if (typeof params.visible === 'boolean') this._visible = params.visible;
    if (typeof params.active === 'boolean') this._active = params.active;
    if (typeof params.focused === 'boolean') this._active = params.focused;
    if (this._active !== prevActive || this._visible !== prevVisible) {
      this._viewStateEvent.fire({ webviewPanel: this, active: this._active });
    }
  }

  _handleHostDispose(reason) {
    if (this._disposed) return;
    this._markDisposed(reason);
  }

  _markDisposed(reason) {
    if (this._disposed) return;
    this._disposed = true;
    this._disposeReason = reason;
    this._webview._markDisposed(reason);
    this._api._removePanel(this);
    this._disposeEvent.fire();
  }
}

module.exports = { WebviewPanel, parseShowOptions, serializeIconPath };
