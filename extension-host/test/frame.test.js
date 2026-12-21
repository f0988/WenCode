'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');

const { FrameDecoder, FrameError, encodeFrame } = require('../src/frame');

test('encodeFrame 使用 UTF-8 字节长度', () => {
  const frame = encodeFrame('{"text":"你好"}');
  const headerEnd = frame.indexOf('\r\n\r\n');
  const header = frame.subarray(0, headerEnd).toString('ascii');
  const body = frame.subarray(headerEnd + 4);
  assert.equal(header, `Content-Length: ${body.length}`);
  // 中文字符在 UTF-8 中占 3 字节，引用字符串长度不等于字节长度。
  assert.ok(body.length > '{"text":"你好"}'.length);
});

test('逐字节喂入也能解码，且支持一帧包含多帧', () => {
  const decoder = new FrameDecoder();
  const frames = [encodeFrame('{"a":1}'), encodeFrame('{"b":"二"}'), encodeFrame('third')];
  const merged = Buffer.concat(frames);
  const out = [];
  for (let i = 0; i < merged.length; i += 1) {
    out.push(...decoder.push(merged.subarray(i, i + 1)));
  }
  assert.deepEqual(out, ['{"a":1}', '{"b":"二"}', 'third']);
  decoder.finish();
  assert.equal(decoder.buffered, 0);
});

test('多次喂入半帧后能解码', () => {
  const decoder = new FrameDecoder();
  const frame = encodeFrame('hello world');
  assert.deepEqual(decoder.push(frame.subarray(0, 10)), []);
  assert.deepEqual(decoder.push(frame.subarray(10, 17)), []);
  assert.deepEqual(decoder.push(frame.subarray(17)), ['hello world']);
});

test('Content-Length 头大小写不敏感', () => {
  const decoder = new FrameDecoder();
  const frames = decoder.push(Buffer.from('content-length: 2\r\n\r\n{}', 'utf8'));
  assert.deepEqual(frames, ['{}']);
});

test('缺少 Content-Length 报错', () => {
  const decoder = new FrameDecoder();
  assert.throws(() => decoder.push(Buffer.from('\r\n\r\n', 'utf8')), FrameError);
});

test('非法 Content-Length 报错', () => {
  const decoder = new FrameDecoder();
  assert.throws(() => decoder.push(Buffer.from('Content-Length: abc\r\n\r\n', 'utf8')), FrameError);
  assert.throws(() => decoder.push(Buffer.from('Content-Length: -1\r\n\r\n', 'utf8')), FrameError);
});

test('帧超过上限报错', () => {
  const decoder = new FrameDecoder({ maxFrameBytes: 4 });
  assert.throws(() => decoder.push(Buffer.from('Content-Length: 5\r\n\r\n', 'utf8')), FrameError);
});

test('帧头超过上限报错', () => {
  const decoder = new FrameDecoder({ maxHeaderBytes: 8 });
  assert.throws(() => decoder.push(Buffer.from('Content-Length: 1', 'utf8')), FrameError);
});

test('finish 检测未完成帧', () => {
  const decoder = new FrameDecoder();
  decoder.push(Buffer.from('Content-Length: 5\r\n\r\nabc', 'utf8'));
  assert.throws(() => decoder.finish(), FrameError);
  decoder.reset();
  decoder.finish();
});

test('非法 UTF-8 帧体报错', () => {
  const decoder = new FrameDecoder();
  const body = Buffer.from([0xff, 0xfe]);
  const frame = Buffer.concat([Buffer.from('Content-Length: 2\r\n\r\n', 'ascii'), body]);
  assert.throws(() => decoder.push(frame), FrameError);
});
