'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const path = require('node:path');

const { WebviewApi, Uri } = require('../src');
const { FakeHost } = require('./helpers');

const extRoot = path.resolve('virtual-extension');

function makeApi(hostOptions = {}) {
  const host = new FakeHost(hostOptions);
  const api = new WebviewApi(host, {
    extensionId: 'ext.demo',
    extensionPath: extRoot,
  });
  return { host, api };
}

test('createWebviewPanel 同步返回面板并按 VS Code 语义归一化选项', async () => {
  const { host, api } = makeApi();
  const panel = api.window.createWebviewPanel('demo', 'Demo', 1, {
    enableScripts: true,
    retainContextWhenHidden: true,
    localResourceRoots: [Uri.file(extRoot)],
  });
  assert.match(panel.webview.id, /^wv-[0-9a-f]{32}$/);
  assert.equal(panel.viewType, 'demo');
  assert.equal(panel.title, 'Demo');
  assert.equal(panel.viewColumn, 1);
  assert.equal(panel.visible, true);
  assert.equal(panel.active, true);
  await panel.webview.whenReady();

  const creates = host.callsOf('createWebview');
  assert.equal(creates.length, 1);
  const params = creates[0][0];
  assert.equal(params.extensionId, 'ext.demo');
  assert.equal(params.id, panel.webview.id);
  assert.equal(params.label, 'Demo');
  assert.equal(params.visible, true);
  assert.deepEqual(params.options, {
    enableScripts: true,
    enableForms: false,
    enableCommandUris: false,
    retainContextWhenHidden: true,
    localResourceRoots: [extRoot],
    portMapping: [],
    csp: null,
    allowNetwork: true,
    devtools: false,
    zoom: 1,
    transparent: false,
  });
  assert.equal(panel.webview.options.enableScripts, true);
  assert.equal(panel.webview.options.localResourceRoots[0].fsPath, extRoot);
  assert.equal(panel.options.retainContextWhenHidden, true);
  assert.equal(panel.options.enableFindWidget, false);
  await api.dispose();
});

test('默认 enableScripts=false，localResourceRoots 默认为扩展目录', async () => {
  const { host, api } = makeApi();
  const panel = api.window.createWebviewPanel(
    'demo',
    'Demo',
    { viewColumn: 2, preserveFocus: true },
    {},
  );
  assert.equal(panel.viewColumn, 2);
  assert.equal(panel.visible, true);
  await panel.webview.whenReady();
  const params = host.callsOf('createWebview')[0][0];
  assert.equal(params.options.enableScripts, false);
  assert.equal(params.options.enableForms, false);
  assert.equal(params.options.retainContextWhenHidden, false);
  assert.deepEqual(params.options.localResourceRoots, [extRoot]);
  assert.equal(panel.webview.options.enableScripts, false);
  await api.dispose();
});

test('html / options / postMessage 按顺序发送', async () => {
  const { host, api } = makeApi();
  const panel = api.window.createWebviewPanel('demo', 'Demo', 1, { enableScripts: false });
  panel.webview.html = '<h1>first</h1>';
  panel.webview.options = {
    enableScripts: true,
    enableForms: true,
    localResourceRoots: [Uri.file(extRoot)],
  };
  panel.options = { enableFindWidget: true, retainContextWhenHidden: true };
  const delivered = await panel.webview.postMessage({ type: 'ready', n: 1 });
  assert.equal(delivered, true);
  await panel.webview.whenIdle();

  const names = host.calls.map((call) => call.name);
  assert.deepEqual(names, ['createWebview', 'setHtml', 'setOptions', 'setOptions', 'postMessage']);
  assert.equal(host.callsOf('setHtml')[0][1], '<h1>first</h1>');
  const lastOptions = host.callsOf('setOptions')[1][1];
  assert.equal(lastOptions.enableScripts, true);
  assert.equal(lastOptions.enableForms, true);
  assert.equal(lastOptions.retainContextWhenHidden, true);
  assert.equal('enableFindWidget' in lastOptions, false);
  assert.deepEqual(host.callsOf('postMessage')[0][1], { type: 'ready', n: 1 });
  assert.equal(panel.webview.options.enableForms, true);
  assert.equal(panel.options.enableFindWidget, true);
  assert.equal(panel.options.retainContextWhenHidden, true);
  await api.dispose();
});

test('postMessage 对不可序列化消息与已销毁 Webview 返回 false', async () => {
  const { host, api } = makeApi();
  const panel = api.window.createWebviewPanel('demo', 'Demo', 1, { enableScripts: true });
  const circular = {};
  circular.self = circular;
  assert.equal(await panel.webview.postMessage(circular), false);
  assert.equal(await panel.webview.postMessage(undefined), false);
  await panel.webview.whenReady();

  let disposeEvents = 0;
  panel.onDidDispose(() => {
    disposeEvents += 1;
  });
  await panel.dispose();
  host.emit('webview/didDispose', { id: panel.webview.id, reason: 'host' });
  assert.equal(disposeEvents, 1);
  assert.equal(host.callsOf('disposeWebview').length, 1);
  assert.equal(api.panels.length, 0);

  assert.equal(await panel.webview.postMessage({ type: 'x' }), false);
  assert.throws(() => {
    panel.webview.html = '<p/>';
  }, /已销毁/);
  await api.dispose();
});

test('asWebviewUri 与 Rust 路径编码一致', async () => {
  const { api } = makeApi();
  const panel = api.window.createWebviewPanel('demo', 'Demo', 1, { enableScripts: true });
  await panel.webview.whenReady();
  const uri = panel.webview.asWebviewUri(Uri.file('/home/ext/a b#c?%20图.png'));
  assert.equal(uri.scheme, 'wencode-webview');
  assert.equal(uri.authority, panel.webview.id);
  assert.equal(
    uri.toString(),
    `wencode-webview://${panel.webview.id}/home/ext/a%20b%23c%3F%2520%E5%9B%BE.png`,
  );
  assert.equal(panel.webview.cspSource, `wencode-webview://${panel.webview.id}`);
  assert.throws(() => panel.webview.asWebviewUri('relative/a.png'), /绝对路径/);
  await api.dispose();
});

test('消息与视图状态通知路由到对应面板', async () => {
  const { host, api } = makeApi();
  const panel = api.window.createWebviewPanel('demo', 'Demo', 1, { enableScripts: true });
  await panel.webview.whenReady();

  const messages = [];
  panel.webview.onDidReceiveMessage((message) => messages.push(message));
  host.emit('webview/message', { id: panel.webview.id, data: { type: 'ping' }, origin: 'wencode-webview://x' });
  host.emit('webview/message', { id: 'wv-unknown', data: { type: 'ignored' } });
  assert.deepEqual(messages, [{ type: 'ping' }]);

  const states = [];
  panel.onDidChangeViewState((event) => states.push(event));
  host.emit('webview/didChangeViewState', { id: panel.webview.id, visible: false, active: false });
  assert.equal(panel.visible, false);
  assert.equal(panel.active, false);
  assert.equal(states.length, 1);
  assert.equal(states[0].webviewPanel, panel);
  assert.equal(states[0].active, false);
  host.emit('webview/didChangeViewState', { id: panel.webview.id, visible: false, active: false });
  assert.equal(states.length, 1);
  host.emit('webview/didChangeViewState', { id: panel.webview.id, focused: true });
  assert.equal(panel.active, true);
  assert.equal(states.length, 2);

  const loads = [];
  panel.webview.onDidChangeLoadState((state) => loads.push(state));
  host.emit('webview/loadState', {
    id: panel.webview.id,
    state: 'failed',
    url: 'https://example.test/',
    error: 'boom',
  });
  assert.deepEqual(loads, [{ state: 'failed', url: 'https://example.test/', error: 'boom' }]);
  assert.equal(panel.webview.loadState.state, 'failed');
  await api.dispose();
});

test('title / iconPath / reveal 更新宿主并维护视图状态', async () => {
  const { host, api } = makeApi();
  const panel = api.window.createWebviewPanel('demo', 'Old', { viewColumn: 1 }, { enableScripts: true });
  panel.title = 'New';
  panel.iconPath = Uri.file('/ext/icon.png');
  await panel.reveal(2, true);
  await panel.webview.whenIdle();

  const updates = host.callsOf('updatePanel');
  assert.deepEqual(updates[0][1], { title: 'New' });
  assert.equal(updates[1][1].iconPath, Uri.file('/ext/icon.png').fsPath);
  assert.deepEqual(host.callsOf('revealPanel')[0], [panel.webview.id, true]);
  assert.equal(panel.viewColumn, 2);
  await api.dispose();
});

test('registerWebviewPanelSerializer 与 restoreWebviewPanel 恢复面板', async () => {
  const { host, api } = makeApi();
  const resolved = [];
  api.window.registerWebviewPanelSerializer('demo', {
    async deserializeWebviewPanel(panel, state) {
      resolved.push({ panel, state });
      panel.webview.options = { enableScripts: true, localResourceRoots: [Uri.file(extRoot)] };
      panel.webview.html = '<h1>restored</h1>';
    },
  });

  const panel = await api.restoreWebviewPanel({
    viewType: 'demo',
    id: 'wv-restored',
    title: 'Old Title',
    state: { cursor: 3 },
    options: {
      enableScripts: false,
      retainContextWhenHidden: true,
      localResourceRoots: [Uri.file(extRoot)],
    },
    viewColumn: 2,
    visible: true,
  });
  assert.equal(panel.webview.id, 'wv-restored');
  assert.equal(panel.title, 'Old Title');
  assert.equal(panel.viewColumn, 2);
  assert.deepEqual(panel.state, { cursor: 3 });
  assert.equal(resolved.length, 1);
  assert.equal(resolved[0].panel, panel);
  assert.deepEqual(resolved[0].state, { cursor: 3 });

  await panel.webview.whenIdle();
  const create = host
    .callsOf('createWebview')
    .map((args) => args[0])
    .find((params) => params.id === 'wv-restored');
  assert.equal(create.options.localResourceRoots[0], extRoot);
  assert.equal(create.options.retainContextWhenHidden, true);
  assert.equal(panel.webview.options.enableScripts, true);

  const serialized = panel.serialize();
  assert.equal(serialized.viewType, 'demo');
  assert.equal(serialized.id, 'wv-restored');
  assert.deepEqual(serialized.state, { cursor: 3 });
  assert.equal(serialized.options.enableScripts, true);
  assert.equal(serialized.options.retainContextWhenHidden, true);

  await assert.rejects(
    () => api.restoreWebviewPanel({ viewType: 'missing-type' }),
    /没有为 missing-type 注册 WebviewPanelSerializer/,
  );

  const restoredList = await api.restoreWebviewPanels([
    { viewType: 'missing-type' },
    { ...serialized, id: 'wv-restored-2' },
  ]);
  assert.equal(restoredList.length, 1);
  assert.equal(restoredList[0].webview.id, 'wv-restored-2');
  await api.dispose();
});

test('WebviewViewProvider 解析、可见性与 show', async () => {
  const { host, api } = makeApi();
  let resolvedView;
  let resolveContext;
  let token;
  const registration = api.window.registerWebviewViewProvider(
    'sidebar',
    {
      resolveWebviewView(view, context, cancellationToken) {
        resolvedView = view;
        resolveContext = context;
        token = cancellationToken;
        view.webview.html = '<h1>view</h1>';
      },
    },
    { webviewOptions: { retainContextWhenHidden: true } },
  );

  const view = await api.resolveWebviewView('sidebar', {
    state: { active: 'x' },
    visible: false,
  });
  assert.equal(resolvedView, view);
  assert.deepEqual(resolveContext, { state: { active: 'x' } });
  assert.equal(token.isCancellationRequested, false);
  assert.equal(view.viewType, 'sidebar');

  const create = host.callsOf('createWebview').at(-1)[0];
  assert.equal(create.label, 'sidebar');
  assert.equal(create.visible, false);
  assert.equal(create.options.retainContextWhenHidden, true);

  assert.equal(view.visible, false);
  const visibilityChanges = [];
  view.onDidChangeVisibility(() => visibilityChanges.push(view.visible));
  host.emit('webview/didChangeViewState', { id: view.webview.id, visible: true, active: true });
  assert.equal(view.visible, true);
  assert.deepEqual(visibilityChanges, [true]);
  host.emit('webview/didChangeViewState', { id: view.webview.id, visible: true, active: true });
  assert.equal(visibilityChanges.length, 1);

  const second = await api.resolveWebviewView('sidebar', { visible: true });
  assert.equal(second, view);

  const visibilityBefore = host.callsOf('setViewVisibility').length;
  const focusBefore = host.callsOf('focus').length;
  await view.show(false);
  await view.webview.whenIdle();
  assert.equal(host.callsOf('setViewVisibility').length - visibilityBefore, 1);
  assert.equal(host.callsOf('focus').length - focusBefore, 1);

  let disposed = 0;
  view.onDidDispose(() => {
    disposed += 1;
  });
  registration.dispose();
  await view.webview.whenIdle();
  assert.equal(disposed, 1);
  assert.equal(token.isCancellationRequested, true);
  assert.equal(api.views.length, 0);
  assert.equal(host.callsOf('disposeWebview').length, 1);
  await api.dispose();
});

test('api.dispose 清理所有面板/视图并调用 disposeExtension', async () => {
  const { host, api } = makeApi();
  const panel = api.window.createWebviewPanel('demo', 'Demo', 1, { enableScripts: true });
  const view = await api.resolveWebviewView('sidebar', {}).catch((error) => error);
  assert.ok(view instanceof Error, '未注册 provider 时 resolveWebviewView 应拒绝');
  await panel.webview.whenReady();
  let panelDisposed = 0;
  panel.onDidDispose(() => {
    panelDisposed += 1;
  });
  await api.dispose();
  assert.equal(panelDisposed, 1);
  assert.equal(api.panels.length, 0);
  assert.equal(host.callsOf('disposeExtension').length, 1);
  // 已释放后不允许继续创建。
  assert.throws(() => api.window.createWebviewPanel('demo', 'Demo', 1, {}), /已释放/);
});
