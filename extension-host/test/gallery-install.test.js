'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const zlib = require('node:zlib');

const { createRpcPair } = require('./helpers');
const { ExtensionHost } = require('../src/extension-host');
const { GalleryClient } = require('../src/gallery');
const { extractZip } = require('../src/zip');

function makeTemp(t, prefix) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return dir;
}

function writeExtension(root, dir, manifest, source) {
  const extensionDir = path.join(root, dir);
  fs.mkdirSync(extensionDir, { recursive: true });
  fs.writeFileSync(path.join(extensionDir, 'package.json'), JSON.stringify(manifest, null, 2));
  if (typeof manifest.main === 'string') {
    fs.writeFileSync(path.join(extensionDir, manifest.main), source);
  }
  return extensionDir;
}

function makeZip(entries) {
  // entries: [{name, data(Buffer|string)}]
  const localParts = [];
  const centralParts = [];
  let offset = 0;
  for (const entry of entries) {
    const name = Buffer.from(entry.name, 'utf8');
    const data = Buffer.isBuffer(entry.data) ? entry.data : Buffer.from(entry.data);
    const compressed = zlib.deflateRawSync(data);
    const useDeflate = compressed.length < data.length;
    const method = useDeflate ? 8 : 0;
    const payload = useDeflate ? compressed : data;
    const crc = crc32(data);
    const localHeader = Buffer.alloc(30);
    localHeader.writeUInt32LE(0x04034b50, 0);
    localHeader.writeUInt16LE(20, 4);
    localHeader.writeUInt16LE(0, 6);
    localHeader.writeUInt16LE(method, 8);
    localHeader.writeUInt16LE(0, 10);
    localHeader.writeUInt16LE(0, 12);
    localHeader.writeUInt32LE(crc >>> 0, 14);
    localHeader.writeUInt32LE(payload.length, 18);
    localHeader.writeUInt32LE(data.length, 22);
    localHeader.writeUInt16LE(name.length, 26);
    localHeader.writeUInt16LE(0, 28);
    localParts.push(localHeader, name, payload);

    const central = Buffer.alloc(46);
    central.writeUInt32LE(0x02014b50, 0);
    central.writeUInt16LE(20, 4);
    central.writeUInt16LE(20, 6);
    central.writeUInt16LE(0, 8);
    central.writeUInt16LE(method, 10);
    central.writeUInt16LE(0, 12);
    central.writeUInt16LE(0, 14);
    central.writeUInt32LE(crc >>> 0, 16);
    central.writeUInt32LE(payload.length, 20);
    central.writeUInt32LE(data.length, 24);
    central.writeUInt16LE(name.length, 28);
    central.writeUInt16LE(0, 30);
    central.writeUInt16LE(0, 32);
    central.writeUInt16LE(0, 34);
    central.writeUInt16LE(0, 36);
    central.writeUInt32LE(0, 38);
    central.writeUInt32LE(offset, 42);
    centralParts.push(central, name);
    offset += localHeader.length + name.length + payload.length;
  }
  const centralBuffer = Buffer.concat(centralParts);
  const localBuffer = Buffer.concat(localParts);
  const eocd = Buffer.alloc(22);
  eocd.writeUInt32LE(0x06054b50, 0);
  eocd.writeUInt16LE(0, 4);
  eocd.writeUInt16LE(0, 6);
  eocd.writeUInt16LE(entries.length, 8);
  eocd.writeUInt16LE(entries.length, 10);
  eocd.writeUInt32LE(centralBuffer.length, 12);
  eocd.writeUInt32LE(localBuffer.length, 16);
  eocd.writeUInt16LE(0, 20);
  return Buffer.concat([localBuffer, centralBuffer, eocd]);
}

function crc32(buffer) {
  let crc = 0xffffffff;
  for (let i = 0; i < buffer.length; i += 1) {
    crc ^= buffer[i];
    for (let j = 0; j < 8; j += 1) {
      const mask = -(crc & 1);
      crc = (crc >>> 1) ^ (0xedb88320 & mask);
    }
  }
  return (crc ^ 0xffffffff) >>> 0;
}

function makeVsix(manifest, source) {
  return makeZip([
    { name: 'extension/package.json', data: JSON.stringify(manifest, null, 2) },
    { name: 'extension/main.js', data: source },
  ]);
}

test('gallery 搜索可解析 Open VSX 结果', async () => {
  const client = new GalleryClient({
    provider: 'openvsx',
    baseUrl: 'https://open-vsx.example',
    fetchImpl: async (url) => {
      assert.match(String(url), /\/api\/-\/search\?query=rust/);
      return {
        ok: true,
        status: 200,
        json: async () => ({
          extensions: [{
            namespace: 'rust-lang',
            name: 'rust-analyzer',
            version: '0.4.1',
            displayName: 'rust-analyzer',
            description: 'Rust support',
            downloadCount: 123,
            files: { download: 'https://open-vsx.example/api/rust-lang/rust-analyzer/0.4.1/file/rust-lang.rust-analyzer-0.4.1.vsix' },
          }],
        }),
      };
    },
  });
  const result = await client.search('rust', { pageSize: 5 });
  assert.equal(result.gallery, 'openvsx');
  assert.equal(result.extensions.length, 1);
  assert.equal(result.extensions[0].id, 'rust-lang.rust-analyzer');
  assert.match(result.extensions[0].downloadUrl, /\.vsix$/);
});

test('zip 解压会拒绝路径穿越', () => {
  const zip = makeZip([{ name: '../evil.txt', data: 'bad' }]);
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'wencode-zip-'));
  try {
    assert.throws(() => extractZip(zip, dir), /不安全/);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('扩展宿主支持商店搜索、安装与卸载', async (t) => {
  const root = makeTemp(t, 'wencode-ext-root-');
  const installDir = makeTemp(t, 'wencode-ext-install-');
  const vsix = makeVsix(
    {
      publisher: 'acme',
      name: 'hello',
      version: '1.0.0',
      main: './main.js',
      activationEvents: ['onCommand:acme.hello.say'],
      contributes: { commands: [{ command: 'acme.hello.say', title: 'Say Hello', category: 'Acme' }] },
    },
    "const vscode = require('vscode'); module.exports.activate = (context) => { context.subscriptions.push(vscode.commands.registerCommand('acme.hello.say', () => 'ok')); };"
  );

  const { client, server } = createRpcPair();
  const host = new ExtensionHost({
    connection: server,
    roots: [root],
    installDir,
    gallery: {
      async search(query) {
        return {
          gallery: 'mock',
          query,
          extensions: [{
            id: 'acme.hello',
            publisher: 'acme',
            name: 'hello',
            version: '1.0.0',
            displayName: 'Hello',
            description: 'demo',
            downloadCount: 1,
            downloadUrl: 'https://example.test/acme.hello.vsix',
            gallery: 'mock',
          }],
        };
      },
      async resolve(extensionId) {
        return {
          id: extensionId,
          publisher: 'acme',
          name: 'hello',
          version: '1.0.0',
          displayName: 'Hello',
          description: 'demo',
          downloadUrl: 'https://example.test/acme.hello.vsix',
          gallery: 'mock',
        };
      },
    },
    fetchImpl: async () => ({ ok: true, status: 200, headers: { get: () => String(vsix.length) }, arrayBuffer: async () => vsix }),
    onLog: () => {},
  });
  t.after(() => { client.close(); server.close(); });
  host.start();

  const caps = await client.request('host/capabilities');
  assert.equal(caps.capabilities.gallery, true);
  assert.equal(caps.capabilities.install, true);

  const search = await client.request('gallery/search', { query: 'hello' });
  assert.equal(search.extensions[0].id, 'acme.hello');

  const installed = await client.request('extension/install', { extensionId: 'acme.hello' });
  assert.equal(installed.extension.id, 'acme.hello');
  assert.equal(installed.extension.status, 'inactive');

  const listed = await client.request('extensions/list');
  assert.ok(listed.extensions.some((item) => item.id === 'acme.hello'));

  const executed = await client.request('command/execute', { command: 'acme.hello.say', args: [] });
  assert.deepEqual(executed, { ok: true, result: 'ok' });

  const uninstalled = await client.request('extension/uninstall', { extensionId: 'acme.hello' });
  assert.equal(uninstalled.ok, true);
  const listedAfter = await client.request('extensions/list');
  assert.ok(!listedAfter.extensions.some((item) => item.id === 'acme.hello'));
});
