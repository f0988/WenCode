'use strict';

const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawn } = require('node:child_process');

const { RpcConnection } = require('./rpc');
const { Disposable } = require('./event');

/**
 * `webview-host` 进程的 Node.js 客户端。
 *
 * 负责 stdio 分帧、JSON-RPC 请求/通知，以及把宿主协议封装成带类型的方法。
 * 所有 Webview 级请求都会自动附带 `extensionId`，宿主据此做归属校验。
 */
class WebviewHostClient {
  constructor(
    connection,
    {
      extensionId = 'unknown',
      scheme = 'wencode-webview',
      child = null,
      tmpDir = null,
      getStderr = null,
    } = {},
  ) {
    if (!connection || typeof connection.request !== 'function') {
      throw new TypeError('connection 必须提供 request 方法');
    }
    this._connection = connection;
    this.extensionId = extensionId;
    this._scheme = scheme;
    this._child = child;
    this._tmpDir = tmpDir;
    this._getStderr = getStderr;
    this._closed = false;
    this._closePromise = null;
    this._notificationListeners = new Set();
    this._closeListeners = new Set();
    this._notifDisposable =
      typeof connection.onNotification === 'function'
        ? connection.onNotification((message) => {
            for (const listener of Array.from(this._notificationListeners)) {
              try {
                listener(message);
              } catch (error) {
                console.error('[wencode] 宿主通知监听器异常：', error);
              }
            }
          })
        : null;
    this._closeDisposable =
      typeof connection.onClose === 'function'
        ? connection.onClose((error) => {
            this._closed = true;
            for (const listener of Array.from(this._closeListeners)) {
              try {
                listener(error ?? null);
              } catch (err) {
                console.error('[wencode] 宿主关闭监听器异常：', err);
              }
            }
            this._closeListeners.clear();
          })
        : null;
  }

  get scheme() {
    return this._scheme;
  }

  get stderr() {
    return this._getStderr ? this._getStderr() : '';
  }

  get closed() {
    return this._closed;
  }

  get connection() {
    return this._connection;
  }

  request(method, params, options) {
    return this._connection.request(method, params, options);
  }

  notify(method, params) {
    return this._connection.notify(method, params);
  }

  onNotification(listener) {
    if (typeof listener !== 'function') throw new TypeError('listener 必须是函数');
    this._notificationListeners.add(listener);
    return new Disposable(() => {
      this._notificationListeners.delete(listener);
    });
  }

  onClose(listener) {
    if (typeof listener !== 'function') throw new TypeError('listener 必须是函数');
    this._closeListeners.add(listener);
    return new Disposable(() => {
      this._closeListeners.delete(listener);
    });
  }

  /**
   * 启动 `webview-host` 子进程并建立连接。
   *
   * @param {object} options
   * @param {string} options.hostPath webview-host 可执行文件路径
   * @param {'windows'|'linux'|'macos'|'cef'|'mock'|'auto'} [options.backend]
   * @param {string[]} [options.args] 追加的命令行参数
   * @param {object} [options.config] WebviewConfig JSON 对象（自动写入临时文件）
   * @param {string} [options.configPath] 已有配置文件路径
   * @param {string} [options.cwd]
   * @param {Record<string,string>} [options.env]
   * @param {string} [options.extensionId]
   * @param {string} [options.scheme]
   * @param {number} [options.maxFrameBytes]
   * @param {number} [options.defaultTimeoutMs]
   * @param {(chunk: string) => void} [options.onStderr]
   * @returns {WebviewHostClient}
   */
  static spawn(options = {}) {
    const {
      hostPath,
      backend,
      args = [],
      config,
      configPath,
      cwd,
      env,
      extensionId = 'unknown',
      scheme = 'wencode-webview',
      maxFrameBytes,
      defaultTimeoutMs,
      onStderr,
    } = options;
    if (!hostPath || typeof hostPath !== 'string') {
      throw new TypeError('WebviewHostClient.spawn 需要 hostPath');
    }
    const spawnArgs = [];
    if (backend !== undefined) spawnArgs.push('--backend', String(backend));
    if (configPath !== undefined) spawnArgs.push('--config', String(configPath));
    spawnArgs.push(...args);

    let tmpDir = null;
    if (configPath === undefined && config !== undefined) {
      tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'wencode-webview-'));
      const configFile = path.join(tmpDir, 'config.json');
      fs.writeFileSync(configFile, JSON.stringify(config ?? {}, null, 2), 'utf8');
      spawnArgs.push('--config', configFile);
    }

    const child = spawn(hostPath, spawnArgs, {
      cwd,
      env: env ? { ...process.env, ...env } : process.env,
      stdio: ['pipe', 'pipe', 'pipe'],
      windowsHide: true,
    });

    let stderrText = '';
    if (child.stderr) {
      child.stderr.on('data', (chunk) => {
        const text = chunk.toString('utf8');
        stderrText += text;
        if (stderrText.length > 8192) stderrText = stderrText.slice(-8192);
        if (typeof onStderr === 'function') onStderr(text);
      });
    }
    if (!child.stdout || !child.stdin) {
      throw new Error('webview-host 未能提供 stdio 管道');
    }
    const connection = new RpcConnection(child.stdout, child.stdin, {
      maxFrameBytes,
      defaultTimeoutMs,
    });
    const client = new WebviewHostClient(connection, {
      extensionId,
      scheme,
      child,
      tmpDir,
      getStderr: () => stderrText,
    });
    child.on('error', (error) => {
      // spawn 失败（例如 ENOENT）时不会触发 stdio 'end'。
      if (!connection.closed) connection.close(error);
    });
    return client;
  }

  // ---- 宿主协议方法 ----

  async createWebview(params = {}) {
    const { id, label, parent, bounds, options, html, visible } = params;
    const payload = { extensionId: this.extensionId, label };
    if (id !== undefined) payload.id = id;
    if (parent !== undefined) payload.parent = parent;
    if (bounds !== undefined) payload.bounds = bounds;
    if (options !== undefined) payload.options = options;
    if (html !== undefined) payload.html = html;
    if (visible !== undefined) payload.visible = visible;
    return this.request('webview/create', payload);
  }

  async setHtml(id, html, base) {
    const payload = { extensionId: this.extensionId, id };
    payload.html = base === undefined ? html : { html, base };
    return this.request('webview/setHtml', payload);
  }

  async postMessage(id, message) {
    return this.request('webview/postMessage', {
      extensionId: this.extensionId,
      id,
      message,
    });
  }

  async show(id) {
    return this.request('webview/show', { extensionId: this.extensionId, id });
  }

  async hide(id) {
    return this.request('webview/hide', { extensionId: this.extensionId, id });
  }

  async setBounds(id, bounds) {
    return this.request('webview/setBounds', {
      extensionId: this.extensionId,
      id,
      bounds,
    });
  }

  async setOptions(id, options) {
    return this.request('webview/setOptions', {
      extensionId: this.extensionId,
      id,
      options,
    });
  }

  async navigate(id, url) {
    return this.request('webview/navigate', { extensionId: this.extensionId, id, url });
  }

  async focus(id) {
    return this.request('webview/focus', { extensionId: this.extensionId, id });
  }

  async reload(id, ignoreCache = false) {
    return this.request('webview/reload', {
      extensionId: this.extensionId,
      id,
      ignoreCache: Boolean(ignoreCache),
    });
  }

  async evaluate(id, script) {
    return this.request('webview/evaluate', {
      extensionId: this.extensionId,
      id,
      script,
    });
  }

  async disposeWebview(id) {
    return this.request('webview/dispose', { extensionId: this.extensionId, id });
  }

  /**
   * @param {string|null} [extensionId] 省略或 undefined 时只列当前扩展；传 null 列全部。
   * @returns {Promise<object[]>}
   */
  async listWebviews(extensionId = undefined) {
    const payload = {};
    const filter = extensionId === undefined ? this.extensionId : extensionId;
    if (filter !== null) payload.extensionId = filter;
    const result = await this.request('webview/list', payload);
    return Array.isArray(result && result.webviews) ? result.webviews : [];
  }

  async info(id) {
    return this.request('webview/info', { extensionId: this.extensionId, id });
  }

  async updatePanel(id, changes = {}) {
    const payload = { extensionId: this.extensionId, id };
    if (changes.title !== undefined) payload.title = changes.title;
    if (changes.iconPath !== undefined) payload.iconPath = changes.iconPath;
    if (changes.active !== undefined) payload.active = Boolean(changes.active);
    const result = await this.request('panel/update', payload);
    return result && result.panel;
  }

  async revealPanel(id, preserveFocus = false) {
    return this.request('panel/reveal', {
      extensionId: this.extensionId,
      id,
      preserveFocus: Boolean(preserveFocus),
    });
  }

  async setViewVisibility(id, visible) {
    return this.request('view/setVisibility', {
      extensionId: this.extensionId,
      id,
      visible: Boolean(visible),
    });
  }

  async disposeExtension() {
    return this.request('extension/dispose', { extensionId: this.extensionId });
  }

  async capabilities() {
    const result = await this.request('host/capabilities', {});
    const scheme = result && result.config && result.config.scheme;
    if (typeof scheme === 'string' && scheme.length > 0) this._scheme = scheme;
    return result;
  }

  async shutdown() {
    return this.request('host/shutdown', {});
  }

  /** 优雅关闭：请求 host/shutdown、关闭连接、等待子进程退出并清理临时配置。 */
  close({ graceful = true, timeoutMs = 3000 } = {}) {
    if (this._closePromise) return this._closePromise;
    this._closePromise = (async () => {
      if (!this._closed) {
        if (graceful) {
          try {
            await this.request('host/shutdown', {}, { timeoutMs });
          } catch {
            // 进程可能已经退出或连接已断开，继续清理。
          }
        }
        this._connection.close();
        this._closed = true;
      }
      if (this._notifDisposable) this._notifDisposable.dispose();
      if (this._closeDisposable) this._closeDisposable.dispose();
      if (this._child && this._child.exitCode === null && !this._child.killed) {
        await new Promise((resolve) => {
          let settled = false;
          const done = () => {
            if (settled) return;
            settled = true;
            clearTimeout(timer);
            resolve();
          };
          const timer = setTimeout(() => {
            try {
              this._child.kill();
            } catch {
              // ignore
            }
            done();
          }, 1000);
          if (typeof timer.unref === 'function') timer.unref();
          this._child.once('exit', done);
        });
      }
      if (this._tmpDir) {
        try {
          fs.rmSync(this._tmpDir, { recursive: true, force: true });
        } catch {
          // ignore
        }
        this._tmpDir = null;
      }
    })();
    return this._closePromise;
  }

  dispose() {
    return this.close();
  }
}

module.exports = { WebviewHostClient };
