'use strict';

/**
 * JSON-RPC over stdio 分帧实现。
 *
 * 与 `crates/webview-core/src/protocol.rs` 保持一致：
 *   Content-Length: <UTF-8 字节数>\r\n\r\n<JSON 正文>
 */

const { TextDecoder } = require('node:util');

const MAX_FRAME_BYTES = 32 * 1024 * 1024;
const MAX_HEADER_BYTES = 16 * 1024;
const utf8Decoder = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true });

class FrameError extends Error {
  constructor(message) {
    super(message);
    this.name = 'FrameError';
  }
}

/**
 * 把 JSON 文本编码为一帧。Content-Length 是 UTF-8 字节数，不是字符数。
 * @param {string|Buffer} payload
 * @returns {Buffer}
 */
function encodeFrame(payload) {
  const body = Buffer.isBuffer(payload) ? payload : Buffer.from(String(payload), 'utf8');
  const header = Buffer.from(`Content-Length: ${body.length}\r\n\r\n`, 'ascii');
  return Buffer.concat([header, body]);
}

function parseContentLength(header) {
  let found = -1;
  for (const line of header.split('\r\n')) {
    const index = line.indexOf(':');
    if (index === -1) continue;
    const name = line.slice(0, index).trim();
    if (name.toLowerCase() !== 'content-length') continue;
    const value = line.slice(index + 1).trim();
    if (!/^\d+$/.test(value)) throw new FrameError(`Content-Length 无效：${value}`);
    const parsed = Number(value);
    if (!Number.isSafeInteger(parsed)) throw new FrameError(`Content-Length 过大：${value}`);
    found = parsed;
  }
  if (found < 0) throw new FrameError('缺少 Content-Length 头');
  return found;
}

/** 增量帧解码器，对应 Rust 侧 `FrameDecoder`。 */
class FrameDecoder {
  constructor({ maxFrameBytes = MAX_FRAME_BYTES, maxHeaderBytes = MAX_HEADER_BYTES } = {}) {
    this.maxFrameBytes = maxFrameBytes;
    this.maxHeaderBytes = maxHeaderBytes;
    this.buffer = Buffer.alloc(0);
  }

  get buffered() {
    return this.buffer.length;
  }

  /**
   * 喂入新数据，返回已完整解码的帧（可能为空）。
   * @param {Buffer|Uint8Array|string} chunk
   * @returns {string[]}
   */
  push(chunk) {
    if (chunk === undefined || chunk === null) return [];
    const data = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
    if (data.length === 0) return [];
    this.buffer = this.buffer.length === 0 ? Buffer.from(data) : Buffer.concat([this.buffer, data]);
    const frames = [];
    for (;;) {
      const headerEnd = this.buffer.indexOf('\r\n\r\n');
      if (headerEnd === -1) {
        if (this.buffer.length > this.maxHeaderBytes) {
          throw new FrameError(`帧头超过上限 ${this.maxHeaderBytes}`);
        }
        break;
      }
      const header = this.buffer.subarray(0, headerEnd).toString('utf8');
      const contentLength = parseContentLength(header);
      if (contentLength > this.maxFrameBytes) {
        throw new FrameError(`帧长度 ${contentLength} 超过上限 ${this.maxFrameBytes}`);
      }
      const bodyStart = headerEnd + 4;
      const frameEnd = bodyStart + contentLength;
      if (this.buffer.length < frameEnd) break;
      const body = this.buffer.subarray(bodyStart, frameEnd);
      let text;
      try {
        text = utf8Decoder.decode(body);
      } catch {
        throw new FrameError('帧体不是合法 UTF-8');
      }
      frames.push(text);
      this.buffer = this.buffer.subarray(frameEnd);
    }
    return frames;
  }

  /** 流结束时检查是否有残留字节。 */
  finish() {
    if (this.buffer.length !== 0) {
      throw new FrameError(`流结束时仍有 ${this.buffer.length} 字节未完成的帧`);
    }
  }

  reset() {
    this.buffer = Buffer.alloc(0);
  }
}

module.exports = {
  FrameDecoder,
  FrameError,
  encodeFrame,
  parseContentLength,
  MAX_FRAME_BYTES,
  MAX_HEADER_BYTES,
};
