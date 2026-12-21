'use strict';

const { PassThrough } = require('node:stream');
const { RpcConnection } = require('../src/rpc');
const { Disposable } = require('../src/event');

/** 创建一对通过内存流相连的 RpcConnection（client ↔ server）。 */
function createRpcPair(options = {}) {
  const clientToServer = new PassThrough();
  const serverToClient = new PassThrough();
  const client = new RpcConnection(serverToClient, clientToServer, options);
  const server = new RpcConnection(clientToServer, serverToClient, options);
  return { client, server, clientToServer, serverToClient };
}

/** 记录调用并模拟 WebviewHostClient 协议方法的测试宿主。 */
class FakeHost {
  constructor({ scheme = 'wencode-webview', delivered = true } = {}) {
    this.scheme = scheme;
    this.extensionId = 'ext.fake';
    this.delivered = delivered;
    this.calls = [];
    this._listeners = new Set();
  }

  _record(name, ...args) {
    this.calls.push({ name, args });
  }

  callsOf(name) {
    return this.calls.filter((call) => call.name === name).map((call) => call.args);
  }

  async createWebview(params) {
    this._record('createWebview', params);
    return { id: params.id };
  }

  async setHtml(id, html, base) {
    this._record('setHtml', id, html, base);
  }

  async postMessage(id, message) {
    this._record('postMessage', id, message);
    return { delivered: this.delivered };
  }

  async setOptions(id, options) {
    this._record('setOptions', id, options);
  }

  async disposeWebview(id) {
    this._record('disposeWebview', id);
  }

  async updatePanel(id, changes) {
    this._record('updatePanel', id, changes);
    return {};
  }

  async revealPanel(id, preserveFocus) {
    this._record('revealPanel', id, preserveFocus);
  }

  async setViewVisibility(id, visible) {
    this._record('setViewVisibility', id, visible);
  }

  async focus(id) {
    this._record('focus', id);
  }

  async disposeExtension() {
    this._record('disposeExtension');
    return { disposed: 0 };
  }

  onNotification(listener) {
    this._listeners.add(listener);
    return new Disposable(() => {
      this._listeners.delete(listener);
    });
  }

  emit(method, params) {
    for (const listener of Array.from(this._listeners)) {
      listener({ method, params });
    }
  }
}

module.exports = { createRpcPair, FakeHost };
