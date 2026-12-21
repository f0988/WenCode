'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');

const {
  RpcConnection,
  RpcError,
  ConnectionClosedError,
  RPC_CODES,
} = require('../src/rpc');
const { createRpcPair } = require('./helpers');

test('请求/响应往返与 param 传递', async (t) => {
  const { client, server } = createRpcPair();
  t.after(() => {
    client.close();
    server.close();
  });
  server.onRequest(async (method, params) => {
    if (method === 'echo') return params;
    if (method === 'add') return { sum: params.a + params.b };
    throw new RpcError({ code: RPC_CODES.METHOD_NOT_FOUND, message: `未知：${method}` });
  });

  assert.deepEqual(await client.request('echo', { ok: true }), { ok: true });
  assert.deepEqual(await client.request('add', { a: 2, b: 3 }), { sum: 5 });
  await assert.rejects(
    client.request('nope', {}),
    (error) => error instanceof RpcError && error.code === RPC_CODES.METHOD_NOT_FOUND,
  );
});

test('处理端抛出的 RpcError 会带回 code/data', async (t) => {
  const { client, server } = createRpcPair();
  t.after(() => {
    client.close();
    server.close();
  });
  server.onRequest(() => {
    throw new RpcError({ code: -32010, message: 'boom', data: { detail: 'x' } });
  });
  await assert.rejects(client.request('fail'), (error) => {
    assert.ok(error instanceof RpcError);
    assert.equal(error.code, -32010);
    assert.equal(error.message, 'boom');
    assert.deepEqual(error.data, { detail: 'x' });
    return true;
  });
});

test('通知双向传递', async (t) => {
  const { client, server } = createRpcPair();
  t.after(() => {
    client.close();
    server.close();
  });
  const clientSeen = [];
  const serverSeen = [];
  const d1 = client.onNotification((message) => clientSeen.push(message));
  const d2 = server.onNotification((message) => serverSeen.push(message));
  server.notify('webview/message', { id: 'wv-1', data: { type: 'hello' } });
  client.notify('client/ping', { n: 1 });
  await new Promise((resolve) => setTimeout(resolve, 10));
  assert.deepEqual(clientSeen, [
    { method: 'webview/message', params: { id: 'wv-1', data: { type: 'hello' } } },
  ]);
  assert.deepEqual(serverSeen, [{ method: 'client/ping', params: { n: 1 } }]);
  d1.dispose();
  d2.dispose();
  server.notify('webview/message', { id: 'wv-1', data: 2 });
  await new Promise((resolve) => setTimeout(resolve, 10));
  assert.equal(clientSeen.length, 1);
});

test('客户端未注册处理器时对端请求返回 METHOD_NOT_FOUND', async (t) => {
  const { client, server } = createRpcPair();
  t.after(() => {
    client.close();
    server.close();
  });
  await assert.rejects(
    server.request('anything', {}),
    (error) => error instanceof RpcError && error.code === RPC_CODES.METHOD_NOT_FOUND,
  );
});

test('请求超时', async (t) => {
  const { client, server } = createRpcPair();
  t.after(() => {
    client.close();
    server.close();
  });
  server.onRequest(() => new Promise(() => {}));
  await assert.rejects(
    client.request('slow', {}, { timeoutMs: 20 }),
    (error) => error instanceof RpcError && error.code === RPC_CODES.TIMEOUT,
  );
  assert.equal(client.pendingCount, 0);
});

test('关闭后未完成的请求被拒绝', async (t) => {
  const { client, server } = createRpcPair();
  t.after(() => {
    client.close();
    server.close();
  });
  server.onRequest(() => new Promise(() => {}));
  const pending = client.request('hang');
  client.close();
  await assert.rejects(pending, ConnectionClosedError);
  assert.equal(client.closed, true);
  await assert.rejects(client.request('after-close'), ConnectionClosedError);
});

test('对端关闭时拒绝未完成请求并触发 onClose', async (t) => {
  const { client, server } = createRpcPair();
  t.after(() => {
    client.close();
    server.close();
  });
  server.onRequest(() => new Promise(() => {}));
  const pending = client.request('hang');
  const closed = new Promise((resolve) => {
    client.onClose((error) => resolve(error ?? 'closed-without-error'));
  });
  server.close();
  await assert.rejects(pending, ConnectionClosedError);
  assert.equal(await closed, 'closed-without-error');
});
