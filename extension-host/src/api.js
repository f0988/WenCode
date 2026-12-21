'use strict';

const crypto = require('node:crypto');

const { Disposable } = require('./event');
const { Webview } = require('./webview');
const { WebviewPanel } = require('./panel');
const { WebviewView, createCancellationToken } = require('./view');

const WEBVIEW_ID_PATTERN = /^[A-Za-z0-9_-]{1,64}$/;

function generateWebviewId() {
  return `wv-${crypto.randomBytes(16).toString('hex')}`;
}

function validateWebviewId(id) {
  if (typeof id !== 'string' || !WEBVIEW_ID_PATTERN.test(id)) {
    throw new TypeError(`Webview id 无效：${String(id)}（需匹配 [A-Za-z0-9_-]{1,64}）`);
  }
}

/**
 * VS Code Webview API 的 Node.js 兼容层。
 *
 * `window` 属性提供：
 * - `createWebviewPanel(viewType, title, showOptions, options)`
 * - `registerWebviewPanelSerializer(viewType, serializer)`
 * - `registerWebviewViewProvider(viewType, provider, options)`
 * - `createWebviewView(viewType, options)`（WenCode 扩展：触发 WebviewView 解析）
 * - `restoreWebviewPanel(serialized)` / `restoreWebviewPanels(list)`
 */
class WebviewApi {
  constructor(host, { extensionId, extensionPath, scheme = 'wencode-webview' } = {}) {
    if (!host || typeof host.onNotification !== 'function') {
      throw new TypeError('WebviewApi 需要 WebviewHostClient 风格的 host');
    }
    this._host = host;
    this._extensionId = extensionId ?? host.extensionId ?? 'unknown';
    this._extensionPath = extensionPath;
    this._scheme = scheme;
    this._panels = new Map();
    this._views = new Map();
    this._viewsByType = new Map();
    this._viewProviders = new Map();
    this._serializers = new Map();
    this._disposed = false;
    this._notifications = host.onNotification((message) => this._dispatchNotification(message));
    this.window = {
      createWebviewPanel: (...args) => this.createWebviewPanel(...args),
      registerWebviewPanelSerializer: (...args) => this.registerWebviewPanelSerializer(...args),
      registerWebviewViewProvider: (...args) => this.registerWebviewViewProvider(...args),
      createWebviewView: (...args) => this.resolveWebviewView(...args),
      restoreWebviewPanel: (...args) => this.restoreWebviewPanel(...args),
      restoreWebviewPanels: (...args) => this.restoreWebviewPanels(...args),
    };
  }

  get extensionId() {
    return this._extensionId;
  }

  get extensionPath() {
    return this._extensionPath;
  }

  get scheme() {
    return this._host.scheme ?? this._scheme;
  }

  get disposed() {
    return this._disposed;
  }

  /** 当前存活的面板（非 VS Code 标准，便于调试）。 */
  get panels() {
    return Array.from(this._panels.values());
  }

  /** 当前存活的视图（非 VS Code 标准，便于调试）。 */
  get views() {
    return Array.from(this._viewsByType.values());
  }

  /**
   * 创建 WebviewPanel。同步返回面板对象，创建 RPC 在后台完成。
   * @param {string} viewType
   * @param {string} title
   * @param {number|{viewColumn?:number,preserveFocus?:boolean}} [showOptions]
   * @param {object} [options]
   */
  createWebviewPanel(viewType, title, showOptions, options = {}) {
    if (this._disposed) throw new Error('WebviewApi 已释放');
    if (typeof viewType !== 'string' || viewType.length === 0) {
      throw new TypeError('viewType 必须是非空字符串');
    }
    if (typeof title !== 'string') throw new TypeError('title 必须是字符串');
    if (options === null || typeof options !== 'object') {
      throw new TypeError('options 必须是对象');
    }
    return this._createPanel({ viewType, title, showOptions, options });
  }

  _createPanel({ viewType, title, showOptions, options, id, state, visible }) {
    const webviewId = id ?? generateWebviewId();
    validateWebviewId(webviewId);
    if (this._panels.has(webviewId) || this._views.has(webviewId)) {
      throw new Error(`Webview id 已存在：${webviewId}`);
    }
    const initialVisible = visible === undefined ? true : Boolean(visible);
    const webview = new Webview({
      host: this._host,
      id: webviewId,
      scheme: this.scheme,
      extensionPath: this._extensionPath,
      kind: 'panel',
      visible: initialVisible,
    });
    webview._initializeOptions(options);
    const panel = new WebviewPanel({
      api: this,
      webview,
      viewType,
      title,
      showOptions,
      state,
      initialVisible,
    });
    this._panels.set(webviewId, panel);
    const createParams = {
      extensionId: this._extensionId,
      id: webviewId,
      label: title.length > 0 ? title : viewType,
      options: webview._rustOptions(),
      visible: initialVisible,
    };
    if (options.parent !== undefined) createParams.parent = options.parent;
    if (options.bounds !== undefined) createParams.bounds = options.bounds;
    const ready = this._host.createWebview(createParams);
    webview._attachReady(ready);
    ready.catch(() => {
      if (this._panels.get(webviewId) === panel) {
        panel._markDisposed('creation-failed');
      }
    });
    return panel;
  }

  /**
   * 注册面板序列化恢复器。
   * 对应 VS Code `window.registerWebviewPanelSerializer`。
   */
  registerWebviewPanelSerializer(viewType, serializer) {
    if (typeof viewType !== 'string' || viewType.length === 0) {
      throw new TypeError('viewType 必须是非空字符串');
    }
    if (!serializer || typeof serializer.deserializeWebviewPanel !== 'function') {
      throw new TypeError('serializer 必须实现 deserializeWebviewPanel(panel, state)');
    }
    this._serializers.set(viewType, serializer);
    return new Disposable(() => {
      if (this._serializers.get(viewType) === serializer) this._serializers.delete(viewType);
    });
  }

  /**
   * 从序列化数据恢复面板（非 VS Code 标准入口，由 IDE/持久化层调用）。
   * @param {object} data `{ viewType, id?, title?, state?, options?, viewColumn?, visible? }`
   */
  async restoreWebviewPanel(data) {
    if (this._disposed) throw new Error('WebviewApi 已释放');
    if (!data || typeof data !== 'object') throw new TypeError('需要序列化的面板数据');
    const viewType = data.viewType;
    if (typeof viewType !== 'string' || viewType.length === 0) {
      throw new TypeError('序列化数据缺少 viewType');
    }
    const serializer = this._serializers.get(viewType);
    if (!serializer) {
      throw new Error(`没有为 ${viewType} 注册 WebviewPanelSerializer`);
    }
    const panel = this._createPanel({
      viewType,
      title: typeof data.title === 'string' ? data.title : viewType,
      showOptions: data.showOptions ?? data.viewColumn ?? 1,
      options: data.options ?? {},
      id: data.id,
      state: data.state,
      visible: data.visible ?? true,
    });
    try {
      await panel.webview.whenReady();
      const result = serializer.deserializeWebviewPanel(panel, data.state);
      if (result && typeof result.then === 'function') await result;
    } catch (error) {
      if (!panel.disposed) await panel.dispose();
      throw error;
    }
    return panel;
  }

  /** 批量恢复；未注册序列化器的 viewType 会被跳过（与 VS Code 行为一致）。 */
  async restoreWebviewPanels(serializedPanels = []) {
    if (!Array.isArray(serializedPanels)) throw new TypeError('serializedPanels 必须是数组');
    const restored = [];
    for (const data of serializedPanels) {
      if (!data || typeof data !== 'object') continue;
      if (!this._serializers.has(data.viewType)) continue;
      try {
        restored.push(await this.restoreWebviewPanel(data));
      } catch (error) {
        console.error(`[wencode] 恢复 WebviewPanel 失败（${data.viewType ?? 'unknown'}）：`, error);
      }
    }
    return restored;
  }

  /**
   * 注册 WebviewViewProvider。
   * @param {string} viewType
   * @param {{resolveWebviewView(view: WebviewView, context: {state: any}, token: any): any}} provider
   * @param {{webviewOptions?: object}} [options]
   */
  registerWebviewViewProvider(viewType, provider, options = {}) {
    if (typeof viewType !== 'string' || viewType.length === 0) {
      throw new TypeError('viewType 必须是非空字符串');
    }
    if (!provider || typeof provider.resolveWebviewView !== 'function') {
      throw new TypeError('provider 必须实现 resolveWebviewView(webviewView, context, token)');
    }
    this._viewProviders.set(viewType, { provider, options: options ?? {} });
    return new Disposable(() => {
      const current = this._viewProviders.get(viewType);
      if (current && current.provider === provider) {
        this._viewProviders.delete(viewType);
        const view = this._viewsByType.get(viewType);
        if (view) view.dispose();
      }
    });
  }

  /**
   * 解析一个 WebviewView：创建宿主侧 Webview，并调用已注册 provider 的 resolveWebviewView。
   * @param {string} viewType
   * @param {{id?:string,state?:any,visible?:boolean,bounds?:object,options?:object,title?:string}} [params]
   */
  async resolveWebviewView(viewType, params = {}) {
    if (this._disposed) throw new Error('WebviewApi 已释放');
    if (typeof viewType !== 'string' || viewType.length === 0) {
      throw new TypeError('viewType 必须是非空字符串');
    }
    const entry = this._viewProviders.get(viewType);
    if (!entry) throw new Error(`没有为 ${viewType} 注册 WebviewViewProvider`);
    const existing = this._viewsByType.get(viewType);
    if (existing) {
      if (params.visible === true) await existing.show(false);
      return existing;
    }
    const webviewId = params.id ?? generateWebviewId();
    validateWebviewId(webviewId);
    if (this._panels.has(webviewId) || this._views.has(webviewId)) {
      throw new Error(`Webview id 已存在：${webviewId}`);
    }
    const providerWebviewOptions =
      entry.options && typeof entry.options.webviewOptions === 'object'
        ? entry.options.webviewOptions
        : {};
    const mergedOptions = {
      ...providerWebviewOptions,
      ...(params.options && typeof params.options === 'object' ? params.options : {}),
    };
    const visible = Boolean(params.visible);
    const webview = new Webview({
      host: this._host,
      id: webviewId,
      scheme: this.scheme,
      extensionPath: this._extensionPath,
      kind: 'view',
      visible,
    });
    webview._initializeOptions(mergedOptions);
    const view = new WebviewView({
      api: this,
      webview,
      viewType,
      title: params.title ?? viewType,
      state: params.state,
      visible,
      token: createCancellationToken(),
    });
    this._views.set(webviewId, view);
    this._viewsByType.set(viewType, view);
    const createParams = {
      extensionId: this._extensionId,
      id: webviewId,
      label: viewType,
      options: webview._rustOptions(),
      visible,
    };
    if (params.bounds !== undefined) createParams.bounds = params.bounds;
    const ready = this._host.createWebview(createParams);
    webview._attachReady(ready);
    ready.catch(() => {
      if (this._views.get(webviewId) === view) {
        view._markDisposed('creation-failed');
      }
    });
    try {
      await ready;
      const result = entry.provider.resolveWebviewView(view, { state: params.state }, view._token);
      if (result && typeof result.then === 'function') await result;
    } catch (error) {
      if (!view.disposed) await view.dispose();
      throw error;
    }
    return view;
  }

  /** 释放该扩展的全部 Webview 与本地注册。 */
  async dispose() {
    if (this._disposed) return;
    this._disposed = true;
    if (this._notifications) {
      this._notifications.dispose();
      this._notifications = null;
    }
    for (const panel of Array.from(this._panels.values())) panel._markDisposed('api-disposed');
    for (const view of Array.from(this._views.values())) view._markDisposed('api-disposed');
    this._viewProviders.clear();
    this._serializers.clear();
    try {
      await this._host.disposeExtension();
    } catch {
      // 连接可能已经关闭；本地状态已清理。
    }
  }

  // ---- 内部接口 ----

  _dispatchNotification(message) {
    if (!message || typeof message.method !== 'string') return;
    const params =
      message.params && typeof message.params === 'object' ? message.params : {};
    const id = params.id;
    if (typeof id !== 'string') return;
    const target = this._panels.get(id) ?? this._views.get(id);
    if (!target) return;
    switch (message.method) {
      case 'webview/message':
        target.webview._handleMessage(params.data);
        break;
      case 'webview/loadState':
        target.webview._handleLoadState(params);
        break;
      case 'webview/documentTitle':
        target._documentTitle = params.title;
        break;
      case 'webview/didChangeViewState':
        target._handleViewState(params);
        break;
      case 'webview/didDispose':
        target._handleHostDispose(params.reason);
        break;
      case 'webview/processFailed':
        target.webview._handleProcessFailed(params);
        break;
      default:
        target.webview._lastHostEvent = { method: message.method, params };
        break;
    }
  }

  _removePanel(panel) {
    const id = panel.webview.id;
    if (this._panels.get(id) === panel) this._panels.delete(id);
  }

  _removeView(view) {
    const id = view.webview.id;
    if (this._views.get(id) === view) this._views.delete(id);
    if (this._viewsByType.get(view.viewType) === view) this._viewsByType.delete(view.viewType);
  }
}

module.exports = { WebviewApi, generateWebviewId, validateWebviewId };
