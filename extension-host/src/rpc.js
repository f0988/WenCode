'use strict';

const { FrameDecoder, encodeFrame } = require('./frame');
const { Disposable } = require('./event');

const RPC_CODES = Object.freeze({
  PARSE_ERROR: -32700,
  INVALID_REQUEST: -32600,
  METHOD_NOT_FOUND: -32601,
  INVALID_PARAMS: -32602,
  INTERNAL_ERROR: -32603,
  TIMEOUT: -32001,
});

class RpcError extends Error {
  constructor(error, fallbackMessage = 'JSON-RPC 错误') {
    const payload = typeof error === 'object' && error !== null ? error : {};
    super(typeof payload.message === 'string' ? payload.message : fallbackMessage);
    this.name = 'RpcError';
    this.code = typeof payload.code === 'number' ? payload.code : undefined;
    this.data = payload.data;
  }

  toJSON() {
    return { code: this.code, message: this.message, data: this.data };
  }
}

class ConnectionClosedError extends Error {
  constructor(message = '连接已关闭') {
    super(message);
    this.name = 'ConnectionClosedError';
  }
}

/**
 * 基于可读/可写流的 JSON-RPC 2.0 连接。
 *
 * - 客户端可以发请求、收通知；
 * - 可选地通过 `onRequest` 处理对端发来的请求（用于测试或宿主主动查询）。
 */
class RpcConnection {
  constructor(input, output, { maxFrameBytes, defaultTimeoutMs = 0 } = {}) {
    if (!input || typeof input.on !== 'function') throw new TypeError('input 必须是可读流');
    if (!output || typeof output.write !== 'function') throw new TypeError('output 必须是可写流');
    this._input = input;
    this._output = output;
    this._decoder = new FrameDecoder({ maxFrameBytes });
    this._defaultTimeoutMs = defaultTimeoutMs;
    this._nextId = 1;
    this._pending = new Map();
    this._requestHandlers = new Set();
    this._notificationListeners = new Set();
    this._closeListeners = new Set();
    this._outbox = [];
    this._writing = false;
    this._closed = false;
    this._closeError = null;

    this._onData = (chunk) => this._handleData(chunk);
    this._onInputError = (error) => this.close(error);
    this._onEnd = () => {
      try {
        this._decoder.finish();
      } catch (error) {
        this.close(error);
        return;
      }
      this.close();
    };
    this._onOutputError = (error) => this.close(error);

    input.on('data', this._onData);
    input.on('error', this._onInputError);
    input.on('end', this._onEnd);
    output.on('error', this._onOutputError);

    if (input.readableEnded || (input.destroyed && input.readableEnded !== false)) {
      queueMicrotask(() => this.close());
    }
  }

  get closed() {
    return this._closed;
  }

  get pendingCount() {
    return this._pending.size;
  }

  request(method, params, options = {}) {
    if (this._closed) {
      return Promise.reject(this._closeError ?? new ConnectionClosedError());
    }
    if (typeof method !== 'string' || method.length === 0) {
      return Promise.reject(new TypeError('method 必须是非空字符串'));
    }
    const id = this._nextId++;
    const message = { jsonrpc: '2.0', id, method };
    if (params !== undefined) message.params = params;
    return new Promise((resolve, reject) => {
      const timeoutMs = options.timeoutMs ?? this._defaultTimeoutMs;
      let timer = null;
      if (timeoutMs > 0) {
        timer = setTimeout(() => {
          const pending = this._pending.get(String(id));
          if (!pending) return;
          this._pending.delete(String(id));
          reject(
            new RpcError({
              code: RPC_CODES.TIMEOUT,
              message: `请求 ${method} 超时（${timeoutMs}ms）`,
            }),
          );
        }, timeoutMs);
        if (typeof timer.unref === 'function') timer.unref();
      }
      this._pending.set(String(id), { resolve, reject, method, timer });
      try {
        this._sendObject(message);
      } catch (error) {
        const pending = this._pending.get(String(id));
        this._pending.delete(String(id));
        if (pending && pending.timer) clearTimeout(pending.timer);
        reject(error);
      }
    });
  }

  notify(method, params) {
    if (this._closed) throw this._closeError ?? new ConnectionClosedError();
    if (typeof method !== 'string' || method.length === 0) {
      throw new TypeError('method 必须是非空字符串');
    }
    const message = { jsonrpc: '2.0', method };
    if (params !== undefined) message.params = params;
    this._sendObject(message);
  }

  onNotification(listener) {
    if (typeof listener !== 'function') throw new TypeError('listener 必须是函数');
    this._notificationListeners.add(listener);
    return new Disposable(() => {
      this._notificationListeners.delete(listener);
    });
  }

  /** 设置对端请求处理器；返回 Disposable 以取消注册。 */
  onRequest(handler) {
    if (typeof handler !== 'function') throw new TypeError('handler 必须是函数');
    this._requestHandlers.add(handler);
    return new Disposable(() => {
      this._requestHandlers.delete(handler);
    });
  }

  onClose(listener) {
    if (typeof listener !== 'function') throw new TypeError('listener 必须是函数');
    this._closeListeners.add(listener);
    return new Disposable(() => {
      this._closeListeners.delete(listener);
    });
  }

  close(error = null) {
    if (this._closed) return;
    this._closed = true;
    this._closeError = error ?? new ConnectionClosedError();
    this._input.off('data', this._onData);
    this._input.off('error', this._onInputError);
    this._input.off('end', this._onEnd);
    this._output.off('error', this._onOutputError);
    try {
      if (!this._output.writableEnded && !this._output.destroyed) this._output.end();
    } catch {
      // ignore
    }
    for (const pending of this._pending.values()) {
      if (pending.timer) clearTimeout(pending.timer);
      pending.reject(this._closeError);
    }
    this._pending.clear();
    this._outbox.length = 0;
    for (const listener of Array.from(this._closeListeners)) {
      try {
        listener(error);
      } catch (err) {
        console.error('[wencode] RpcConnection close 监听器异常：', err);
      }
    }
    this._closeListeners.clear();
    this._notificationListeners.clear();
    this._requestHandlers.clear();
  }

  dispose() {
    this.close();
  }

  _sendObject(message) {
    if (this._closed) throw this._closeError ?? new ConnectionClosedError();
    let frame;
    try {
      frame = encodeFrame(JSON.stringify(message));
    } catch (error) {
      throw new RpcError({
        code: RPC_CODES.INVALID_REQUEST,
        message: `消息无法序列化为 JSON：${error instanceof Error ? error.message : String(error)}`,
      });
    }
    this._outbox.push(frame);
    this._flush();
  }

  _flush() {
    if (this._writing || this._closed) return;
    while (this._outbox.length > 0) {
      const frame = this._outbox.shift();
      let ok;
      try {
        ok = this._output.write(frame);
      } catch (error) {
        this.close(error);
        return;
      }
      if (ok === false) {
        this._writing = true;
        this._output.once('drain', () => {
          this._writing = false;
          this._flush();
        });
        return;
      }
    }
  }

  _handleData(chunk) {
    let frames;
    try {
      frames = this._decoder.push(chunk);
    } catch (error) {
      this.close(error);
      return;
    }
    for (const raw of frames) {
      let message;
      try {
        message = JSON.parse(raw);
      } catch (error) {
        this.close(
          new RpcError({
            code: RPC_CODES.PARSE_ERROR,
            message: `无法解析 JSON-RPC 帧：${error instanceof Error ? error.message : String(error)}`,
          }),
        );
        return;
      }
      this._handleMessage(message);
      if (this._closed) return;
    }
  }

  _handleMessage(message) {
    if (!message || typeof message !== 'object' || Array.isArray(message)) return;
    if (message.jsonrpc !== '2.0') return;
    const hasId = message.id !== undefined && message.id !== null;
    const isResponse = ('result' in message || 'error' in message) && hasId;
    if (isResponse) {
      const pending = this._pending.get(String(message.id));
      if (!pending) return;
      this._pending.delete(String(message.id));
      if (pending.timer) clearTimeout(pending.timer);
      if (message.error !== undefined && message.error !== null) {
        pending.reject(new RpcError(message.error));
      } else {
        pending.resolve(message.result);
      }
      return;
    }
    if (typeof message.method !== 'string') return;
    if (hasId) {
      this._handleIncomingRequest(message);
      return;
    }
    for (const listener of Array.from(this._notificationListeners)) {
      try {
        listener({ method: message.method, params: message.params ?? null });
      } catch (error) {
        console.error('[wencode] 通知监听器异常：', error);
      }
    }
  }

  _handleIncomingRequest(message) {
    const handlers = Array.from(this._requestHandlers);
    if (handlers.length === 0) {
      this._sendResponse(
        {
          jsonrpc: '2.0',
          id: message.id,
          error: {
            code: RPC_CODES.METHOD_NOT_FOUND,
            message: `客户端不支持方法：${message.method}`,
          },
        },
        null,
      );
      return;
    }
    // 只让第一个 handler 接收请求；多个 handler 通常不会同时存在。
    const handler = handlers[0];
    Promise.resolve()
      .then(() => handler(message.method, message.params ?? null))
      .then(
        (result) => {
          this._sendResponse({ jsonrpc: '2.0', id: message.id, result: result ?? null }, null);
        },
        (error) => {
          const rpcError =
            error instanceof RpcError
              ? error
              : new RpcError({
                  code: RPC_CODES.INTERNAL_ERROR,
                  message: error instanceof Error ? error.message : String(error),
                });
          this._sendResponse(
            {
              jsonrpc: '2.0',
              id: message.id,
              error: {
                code: rpcError.code ?? RPC_CODES.INTERNAL_ERROR,
                message: rpcError.message,
                ...(rpcError.data !== undefined ? { data: rpcError.data } : {}),
              },
            },
            null,
          );
        },
      );
  }

  _sendResponse(message, _unused) {
    if (this._closed) return;
    try {
      this._sendObject(message);
    } catch (error) {
      console.error('[wencode] 发送 JSON-RPC 响应失败：', error);
    }
  }
}

module.exports = {
  RpcConnection,
  RpcError,
  ConnectionClosedError,
  RPC_CODES,
};
