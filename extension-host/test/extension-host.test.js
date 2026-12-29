'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const Module = require('node:module');
const { spawn } = require('node:child_process');
const { once } = require('node:events');
const { createRpcPair } = require('./helpers');
const { ExtensionHost } = require('../src/extension-host');
const { RpcConnection, RPC_CODES } = require('../src/rpc');

function makeRoot(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'wencode-extension-host-test-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  return root;
}

function writeExtension(root, directory, manifest, source) {
  const folder = path.join(root, directory);
  fs.mkdirSync(folder, { recursive: true });
  fs.writeFileSync(path.join(folder, 'package.json'), JSON.stringify(manifest, null, 2));
  if (source !== undefined) fs.writeFileSync(path.join(folder, manifest.main || 'extension.js'), source);
  return folder;
}

function startHarness(t, root) {
  const pair = createRpcPair();
  const notifications = [];
  pair.client.onNotification((notification) => notifications.push(notification));
  const host = new ExtensionHost({ connection: pair.server, roots: [root], onLog: () => {} });
  host.start();
  t.after(async () => {
    await host.dispose();
    pair.client.close();
    pair.server.close();
  });
  return { client: pair.client, host, notifications };
}

const HELLO_SOURCE = [
  "'use strict';",
  "const vscode = require('vscode');",
  'const state = globalThis.__wencodeHello;',
  'exports.activate = async function (context) {',
  "  const before = context.globalState.get('count', 0);",
  "  await context.globalState.update('count', before + 1);",
  '  state.activations += 1;',
  '  state.counts.push(before);',
  '  state.extensionPathMatches = context.extensionPath === context.asAbsolutePath(\'.\');',
  '  state.hasWorkspaceFolder = vscode.workspace.workspaceFolders.length === 0;',
  "  context.subscriptions.push(vscode.commands.registerCommand('test.hello.say', async (name) => {",
  "    vscode.window.showInformationMessage('Hello, ' + name + '!');",
  "    return 'echo:' + name;",
  '  }));',
  "  context.subscriptions.push(vscode.commands.registerCommand('test.hello.insert', async () => {",
  "    await vscode.editor.insertText('from-extension');",
  '    state.inserts += 1;',
  '  }));',
  "  context.subscriptions.push(vscode.commands.registerCommand('test.hello.fail', () => {",
  "    throw new Error('boom');",
  '  }));',
  '};',
  'exports.deactivate = function () { state.deactivated += 1; };',
].join('\n');

test('扩展宿主通过 JSON-RPC 发现、惰性激活并执行贡献命令', async (t) => {
  const root = makeRoot(t);
  globalThis.__wencodeHello = { activations: 0, deactivated: 0, inserts: 0, counts: [] };
  t.after(() => { delete globalThis.__wencodeHello; });
  writeExtension(root, 'hello', {
    name: 'hello', publisher: 'test', version: '1.2.3', displayName: 'Hello 扩展',
    description: '用于端到端测试', main: './main.js',
    activationEvents: ['onCommand:test.hello.say'],
    contributes: { commands: [
      { command: 'test.hello.say', title: '打个招呼', category: 'Hello' },
      { command: 'test.hello.insert', title: '插入一段文本' },
      { command: 'test.hello.fail', title: '故意失败' },
    ] },
  }, HELLO_SOURCE);

  const { client, notifications, host } = startHarness(t, root);
  const capabilities = await client.request('host/capabilities', {});
  assert.equal(capabilities.protocolVersion, 1);
  assert.equal(capabilities.capabilities.extensions, true);
  assert.equal(capabilities.capabilities.commands, true);

  const listed = await client.request('extensions/list', {});
  assert.equal(listed.extensions.length, 1);
  assert.deepEqual(
    { id: listed.extensions[0].id, status: listed.extensions[0].status, commands: listed.extensions[0].commands.length },
    { id: 'test.hello', status: 'inactive', commands: 3 },
  );
  assert.equal(listed.extensions[0].displayName, 'Hello 扩展');
  assert.equal(globalThis.__wencodeHello.activations, 0, '列出扩展不能提前激活');

  const result = await client.request('command/execute', { command: 'test.hello.say', args: ['Ada'] });
  assert.deepEqual(result, { ok: true, result: 'echo:Ada' });
  assert.equal(globalThis.__wencodeHello.activations, 1);
  assert.deepEqual(globalThis.__wencodeHello.counts, [0]);
  assert.equal(globalThis.__wencodeHello.extensionPathMatches, true);
  assert.equal(globalThis.__wencodeHello.hasWorkspaceFolder, true);
  const info = notifications.find((entry) => entry.method === 'host/notify' && entry.params.message === 'Hello, Ada!');
  assert.ok(info, '命令内的 showInformationMessage 应作为通知送到 IDE');
  assert.equal(info.params.level, 'info');
  assert.deepEqual(
    notifications.filter((entry) => entry.method === 'extension/didChange').map((entry) => entry.params.extension.status),
    ['activating', 'active'],
  );

  await client.request('command/execute', { command: 'test.hello.say', args: ['again'] });
  assert.equal(globalThis.__wencodeHello.activations, 1, '后续命令不能再次执行 activate');
  const active = await client.request('extensions/list', {});
  assert.equal(active.extensions[0].status, 'active');

  await client.request('command/execute', { command: 'test.hello.insert' });
  assert.deepEqual(
    notifications.find((entry) => entry.method === 'editor/insertText')?.params,
    { text: 'from-extension' },
  );
  assert.equal(globalThis.__wencodeHello.inserts, 1);

  await assert.rejects(
    client.request('command/execute', { command: 'test.hello.fail' }),
    (error) => error.code === RPC_CODES.INTERNAL_ERROR && /执行命令 test\.hello\.fail 失败：boom/.test(error.message),
  );
  await assert.rejects(
    client.request('command/execute', { command: 'missing.command' }),
    (error) => error.code === RPC_CODES.METHOD_NOT_FOUND && /未注册的命令/.test(error.message),
  );

  assert.deepEqual(await client.request('host/shutdown', {}), { ok: true });
  assert.equal(globalThis.__wencodeHello.deactivated, 1);
  assert.deepEqual(host.registeredCommandIds(), []);
  const afterShutdown = await client.request('extensions/list', {});
  assert.equal(afterShutdown.extensions[0].status, 'inactive');
});

test('激活入口缺失或激活抛错时上报 failed 并清理已登记命令，可修复后重试', async (t) => {
  const root = makeRoot(t);
  writeExtension(root, 'missing', {
    name: 'bad', publisher: 'test', version: '0.0.1', main: './missing.js',
    contributes: { commands: [{ command: 'test.bad.run', title: '运行缺失入口' }] },
  });
  writeExtension(root, 'broken', {
    name: 'broken', publisher: 'test', version: '0.0.1', main: './main.js',
    contributes: { commands: [{ command: 'test.broken.run', title: '会抛错的激活' }] },
  }, [
    "const vscode = require('vscode');",
    'exports.activate = function (context) {',
    "  context.subscriptions.push(vscode.commands.registerCommand('test.broken.run', () => 'never'));",
    "  throw new Error('activation exploded');",
    '};',
  ].join('\n'));
  writeExtension(root, 'duplicate', {
    name: 'duplicate', publisher: 'test', version: '0.0.1', main: './main.js',
    contributes: { commands: [{ command: 'test.duplicate.run', title: '重复注册' }] },
  }, [
    "const vscode = require('vscode');",
    'exports.activate = function (context) {',
    "  context.subscriptions.push(vscode.commands.registerCommand('test.duplicate.run', () => 1));",
    "  vscode.commands.registerCommand('test.duplicate.run', () => 2);",
    '};',
  ].join('\n'));

  const { client, host } = startHarness(t, root);
  const list = async () => (await client.request('extensions/list', {})).extensions;
  const byId = async (id) => (await list()).find((extension) => extension.id === id);

  await assert.rejects(
    client.request('command/execute', { command: 'test.bad.run' }),
    (error) => error.code === RPC_CODES.INTERNAL_ERROR && /入口模块不存在/.test(error.message),
  );
  let bad = await byId('test.bad');
  assert.equal(bad.status, 'failed');
  assert.match(bad.error, /入口模块不存在/);

  await assert.rejects(
    client.request('command/execute', { command: 'test.broken.run' }),
    (error) => error.code === RPC_CODES.INTERNAL_ERROR && /activation exploded/.test(error.message),
  );
  const broken = await byId('test.broken');
  assert.equal(broken.status, 'failed');
  assert.match(broken.error, /activation exploded/);
  assert.equal(host.registeredCommandIds().includes('test.broken.run'), false, '失败激活登记的命令必须回滚');

  await assert.rejects(
    client.request('command/execute', { command: 'test.duplicate.run' }),
    (error) => /命令已注册：test\.duplicate\.run/.test(error.message),
  );
  assert.equal((await byId('test.duplicate')).status, 'failed');
  assert.equal(host.registeredCommandIds().length, 0);

  await assert.rejects(
    client.request('extension/activate', { extensionId: 'test.unknown' }),
    (error) => error.code === RPC_CODES.INVALID_PARAMS && /未知扩展/.test(error.message),
  );

  // 补上缺失的入口后重试：失败状态不是终点，下一次命令执行可以重新激活。
  fs.writeFileSync(path.join(root, 'missing', 'missing.js'), [
    "const vscode = require('vscode');",
    'exports.activate = function (context) {',
    "  context.subscriptions.push(vscode.commands.registerCommand('test.bad.run', () => 'recovered'));",
    '};',
  ].join('\n'));
  assert.deepEqual(
    await client.request('command/execute', { command: 'test.bad.run' }),
    { ok: true, result: 'recovered' },
  );
  bad = await byId('test.bad');
  assert.equal(bad.status, 'active');
  assert.equal(bad.error, null);
  const activated = await client.request('extension/activate', { extensionId: 'test.bad' });
  assert.equal(activated.extension.status, 'active');
});

test('实际 Node 子进程使用 stdio 走通主通路，console.log 不污染协议', { timeout: 15000 }, async (t) => {
  const root = makeRoot(t);
  writeExtension(root, 'cli', {
    name: 'echo', publisher: 'cli', version: '0.1.0', main: './main.js',
    contributes: { commands: [{ command: 'cli.echo.run', title: '回显参数' }] },
  }, [
    "const vscode = require('vscode');",
    'exports.activate = function (context) {',
    "  context.subscriptions.push(vscode.commands.registerCommand('cli.echo.run', (value) => {",
    "    console.log('extension-debug-line');",
    "    vscode.window.showInformationMessage('cli:' + value);",
    "    return 'ok:' + value;",
    '  }));',
    '};',
  ].join('\n'));
  let child;
  try {
    child = spawn(process.execPath, [
      path.resolve(__dirname, '../src/extension-host.js'),
      '--builtin-dir', root, '--no-user-extensions',
    ], { stdio: ['pipe', 'pipe', 'pipe'], windowsHide: true });
  } catch (error) {
    if (error.code === 'EPERM' || error.code === 'EACCES') {
      t.skip('当前沙箱不允许创建带管道的子进程；CI 会运行这项集成测试');
      return;
    }
    throw error;
  }
  let stderr = '';
  child.stderr.setEncoding('utf8');
  child.stderr.on('data', (chunk) => { stderr += chunk; });
  const client = new RpcConnection(child.stdout, child.stdin);
  const notifications = [];
  client.onNotification((entry) => notifications.push(entry));
  t.after(() => {
    client.close();
    if (child.exitCode === null) child.kill();
  });
  try {
    const capabilities = await client.request('host/capabilities', {});
    assert.equal(capabilities.protocolVersion, 1);
    const listed = await client.request('extensions/list', {});
    assert.deepEqual(listed.extensions.map((entry) => [entry.id, entry.status]), [['cli.echo', 'inactive']]);
    const result = await client.request('command/execute', { command: 'cli.echo.run', args: ['42'] });
    assert.deepEqual(result, { ok: true, result: 'ok:42' });
    assert.ok(notifications.some((entry) => entry.method === 'host/notify' && entry.params.message === 'cli:42'));
    assert.match(stderr, /extension-debug-line/);
    const exited = once(child, 'exit');
    assert.deepEqual(await client.request('host/shutdown', {}), { ok: true });
    const [code] = await exited;
    assert.equal(code, 0);
  } finally {
    client.close();
    if (child.exitCode === null) child.kill();
  }
});

test('内置样例扩展可发现并在激活后登记两个命令', async (t) => {
  const pair = createRpcPair();
  const host = new ExtensionHost({ connection: pair.server, includeUserExtensions: false, onLog: () => {} });
  host.start();
  t.after(async () => { await host.dispose(); pair.client.close(); pair.server.close(); });
  const listed = await pair.client.request('extensions/list', {});
  const sample = listed.extensions.find((entry) => entry.id === 'wencode.sample-tools');
  assert.ok(sample, '仓库内置样例应被默认内置根目录发现');
  assert.equal(sample.status, 'inactive');
  assert.deepEqual(sample.commands.map((entry) => entry.command), ['wencode.sample.insertTimestamp', 'wencode.sample.showWelcome']);
  const activated = await pair.client.request('extension/activate', { extensionId: 'wencode.sample-tools' });
  assert.equal(activated.extension.status, 'active');
  assert.equal(new Set(host.registeredCommandIds()).size, 2);
});

test('释放宿主后恢复 Module._load', async () => {
  const originalLoad = Module._load;
  const pair = createRpcPair();
  const host = new ExtensionHost({ connection: pair.server, roots: [], onLog: () => {} });
  host.start();
  assert.notEqual(Module._load, originalLoad);
  await host.dispose();
  pair.client.close();
  pair.server.close();
  assert.equal(Module._load, originalLoad);
});
