'use strict';

/** 可释放资源，对应 VS Code 的 Disposable 语义。 */
class Disposable {
  constructor(callOnDispose) {
    this._callOnDispose = callOnDispose;
    this._disposed = false;
  }

  get disposed() {
    return this._disposed;
  }

  dispose() {
    if (this._disposed) return;
    this._disposed = true;
    const fn = this._callOnDispose;
    this._callOnDispose = null;
    if (typeof fn === 'function') fn();
  }

  static from(...disposables) {
    return new Disposable(() => {
      for (const disposable of disposables) {
        if (disposable && typeof disposable.dispose === 'function') disposable.dispose();
      }
    });
  }
}

/**
 * 创建 VS Code 风格的 Event：事件本身是函数，
 * `event(listener, thisArgs?, disposables?)` 返回 Disposable。
 */
function createEvent() {
  const listeners = new Set();
  const event = (listener, thisArgs, disposables) => {
    if (typeof listener !== 'function') {
      throw new TypeError('listener 必须是函数');
    }
    const entry = { listener, thisArgs };
    listeners.add(entry);
    const disposable = new Disposable(() => {
      listeners.delete(entry);
    });
    if (Array.isArray(disposables)) disposables.push(disposable);
    return disposable;
  };
  event.fire = (value) => {
    let firstError;
    for (const entry of Array.from(listeners)) {
      try {
        entry.listener.call(entry.thisArgs, value);
      } catch (error) {
        if (firstError === undefined) firstError = error;
      }
    }
    if (firstError !== undefined) {
      // 与 VS Code 一样不让单个监听器异常打断其它监听器，但要把错误暴露出来。
      console.error('[wencode] Event 监听器抛出异常：', firstError);
    }
  };
  Object.defineProperty(event, 'size', {
    get: () => listeners.size,
  });
  return event;
}

module.exports = { Disposable, createEvent };
