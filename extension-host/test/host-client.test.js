'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');

const { WebviewHostClient } = require('../src/host-client');
const { RpcError } = require('../src/rpc');
const { createRpcPair } = require('./helpers');

function setup(t, { extensionId = 'ext.a', scheme = 'wencode-webview' } = {}) {
  const { client: clientConn, server: serverConn } = createRpcPair();
  const handlers = new Map();
  const notifications = [];
  serverConn.onRequest(async (method, params) => {
    const handler = handlers.get(method);
    if (!handler) throw new RpcError({ code: -32601, message: `未知方法：${method}` });
    return handler(params);
  });
  serverConn.onNotification((message) => notifications.push(message));
  t.after(() => {
    clientConn.close();
    serverConn.close();
  });
  const host = new WebviewHostClient(clientConn, { extensionId, scheme });
  return { host, handlers, notifications, serverConn };
}

test('Webview 级请求自动附带 extensionId', async (t) => {
  const { host, handlers } = setup(t);
  handlers.set('webview/create', (params) => {
    assert.equal(params.extensionId, 'ext.a');
    assert.equal(params.label, 'Demo');
    assert.equal(params.id, 'wv-1');
    assert.equal(params.visible, true);
    return { id: params.id };
  });
  const created = await host.createWebview({
    id: 'wv-1',
    label: 'Demo',
    visible: true,
    options: { enableScripts: true },
  });
  assert.deepEqual(created, { id: 'wv-1' });

  handlers.set('webview/setHtml', (params) => {
    assert.equal(params.extensionId, 'ext.a');
    assert.equal(params.id, 'wv-1');
    assert.equal(params.html, '<h1>hi</h1>');
    return null;
  });
  await host.setHtml('wv-1', '<h1>hi</h1>');

  handlers.set('webview/setHtml', (params) => {
    assert.deepEqual(params.html, { html: '<p/>', base: 'wencode-webview://wv-1/' });
    return null;
  });
  await host.setHtml('wv-1', '<p/>', 'wencode-webview://wv-1/');

  handlers.set('webview/postMessage', (params) => {
    assert.deepEqual(params.message, { type: 'ping', value: [1, 2] });
    return { delivered: true };
  });
  assert.deepEqual(await host.postMessage('wv-1', { type: 'ping', value: [1, 2] }), {
    delivered: true,
  });
});

test('listWebviews 默认只列当前扩展，传 null 列全部', async (t) => {
  const { host, handlers } = setup(t);
  const seen = [];
  handlers.set('webview/list', (params) => {
    seen.push(params);
    return { webviews: [{ id: 'wv-1' }] };
  });
  assert.deepEqual(await host.listWebviews(), [{ id: 'wv-1' }]);
  assert.deepEqual(seen[0], { extensionId: 'ext.a' });
  await host.listWebviews(null);
  assert.deepEqual(seen[1], {});
  await host.listWebviews('ext.b');
  assert.deepEqual(seen[2], { extensionId: 'ext.b' });
});

test('updatePanel 只发送给出的字段', async (t) => {
  const { host, handlers } = setup(t);
  const seen = [];
  handlers.set('panel/update', (params) => {
    seen.push(params);
    return { panel: { title: params.title } };
  });
  await host.updatePanel('wv-1', { title: '新标题' });
  assert.deepEqual(seen[0], { extensionId: 'ext.a', id: 'wv-1', title: '新标题' });
  await host.updatePanel('wv-1', { iconPath: '/x/icon.png', active: true });
  assert.deepEqual(seen[1], {
    extensionId: 'ext.a',
    id: 'wv-1',
    iconPath: '/x/icon.png',
    active: true,
  });
});

test('capabilities 会同步 config.scheme', async (t) => {
  const { host, handlers } = setup(t);
  assert.equal(host.scheme, 'wencode-webview');
  handlers.set('host/capabilities', () => ({
    protocol: '2.0',
    config: { scheme: 'custom-webview' },
    methods: [],
  }));
  const caps = await host.capabilities();
  assert.equal(caps.config.scheme, 'custom-webview');
  assert.equal(host.scheme, 'custom-webview');
});

test('通知监听的注册与释放', async (t) => {
  const { host, serverConn } = setup(t);
  const seen = [];
  const disposable = host.onNotification((message) => seen.push(message));
  serverConn.notify('webview/message', { id: 'wv-1', data: 1 });
  await new Promise((resolve) => setTimeout(resolve, 10));
  assert.deepEqual(seen, [{ method: 'webview/message', params: { id: 'wv-1', data: 1 } }]);
  disposable.dispose();
  serverConn.notify('webview/message', { id: 'wv-1', data: 2 });
  await new Promise((resolve) => setTimeout(resolve, 10));
  assert.equal(seen.length, 1);
});

test('close 发送 host/shutdown 并关闭连接', async (t) => {
  const { host, handlers } = setup(t);
  let shutdownCalls = 0;
  handlers.set('host/shutdown', () => {
    shutdownCalls += 1;
    return { ok: true };
  });
  await host.close();
  assert.equal(shutdownCalls, 1);
  assert.equal(host.closed, true);
});
