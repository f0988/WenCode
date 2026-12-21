'use strict';

/**
 * Webview 资源的 URI 映射工具。
 *
 * 与 `crates/webview-core/src/resource.rs` 的 `ResourceMapper::as_uri` 保持一致：
 *   wencode-webview://<webview-id>/<percent-encoded-absolute-path>
 */

// 与 Rust PATH_ENCODE_SET 一致的编码字符：CONTROLS + 空格 " < > ` # ? { } % \ ^ | [ ]
const CONTROL_CHARS = /[\u0000-\u001f\u007f]/;

function shouldEncodeByte(byte) {
  if (byte <= 0x1f || byte === 0x7f) return true;
  if (byte > 0x7f) return true;
  switch (String.fromCharCode(byte)) {
    case ' ':
    case '"':
    case '<':
    case '>':
    case '`':
    case '#':
    case '?':
    case '{':
    case '}':
    case '%':
    case '\\':
    case '^':
    case '|':
    case '[':
    case ']':
      return true;
    default:
      return false;
  }
}

/** 按 Rust `ASCII + 非 ASCII 逐字节 %XX` 规则编码路径（十六进制大写）。 */
function encodeUriPath(path) {
  const bytes = Buffer.from(String(path), 'utf8');
  let out = '';
  for (const byte of bytes) {
    if (!shouldEncodeByte(byte)) {
      out += String.fromCharCode(byte);
    } else {
      out += `%${byte.toString(16).toUpperCase().padStart(2, '0')}`;
    }
  }
  return out;
}

function encodeQueryOrFragment(text) {
  const bytes = Buffer.from(String(text), 'utf8');
  let out = '';
  for (const byte of bytes) {
    const ch = byte < 0x80 ? String.fromCharCode(byte) : '';
    if (byte < 0x80 && !/[\u0000-\u001f\u007f "#%<>?\\`{}^|\[\]]/.test(ch)) {
      out += ch;
    } else {
      out += `%${byte.toString(16).toUpperCase().padStart(2, '0')}`;
    }
  }
  return out;
}

function decodePercent(text) {
  try {
    return decodeURIComponent(text);
  } catch {
    return text;
  }
}

function isWindowsDrivePath(p) {
  return /^[A-Za-z]:[\\/]/.test(p);
}

/** 把本地文件系统路径转换为 URI path（Windows 盘符前加 `/`）。 */
function fsPathToUriPath(fsPath) {
  let p = String(fsPath).replace(/\\/g, '/');
  if (isWindowsDrivePath(p)) {
    p = `/${p}`;
  } else if (!p.startsWith('/')) {
    p = `/${p}`;
  }
  return p;
}

function uriPathToFsPath(uriPath) {
  const p = String(uriPath);
  if (process.platform === 'win32') {
    if (/^\/[A-Za-z]:/.test(p)) return p.slice(1).replace(/\//g, '\\');
    return p.replace(/\//g, '\\');
  }
  return p;
}

function isAbsoluteFsPath(fsPath) {
  const p = String(fsPath);
  if (!p) return false;
  if (p.startsWith('/')) return true;
  if (p.startsWith('\\')) return true;
  if (isWindowsDrivePath(p)) return true;
  return false;
}

/** 轻量的 VS Code Uri 兼容对象（足够 Webview API 使用）。 */
class Uri {
  constructor(scheme, authority, path, query, fragment, fsPath) {
    this.scheme = scheme;
    this.authority = authority ?? '';
    this.path = path ?? '';
    this.query = query ?? '';
    this.fragment = fragment ?? '';
    this._fsPath = fsPath;
  }

  get fsPath() {
    if (this._fsPath !== undefined) return this._fsPath;
    if (this.scheme === 'file') return uriPathToFsPath(decodePercent(this.path));
    return decodePercent(this.path);
  }

  with(change = {}) {
    const scheme = change.scheme ?? this.scheme;
    const authority = change.authority ?? this.authority;
    const path = change.path ?? this.path;
    const query = change.query ?? this.query;
    const fragment = change.fragment ?? this.fragment;
    const fsPath =
      change.path === undefined && change.scheme === undefined && change.authority === undefined
        ? this._fsPath
        : undefined;
    return new Uri(scheme, authority, path, query, fragment, fsPath);
  }

  toString() {
    let result = `${this.scheme}:`;
    if (this.authority || this.scheme === 'file') {
      result += `//${this.authority}`;
    }
    result += encodeUriPath(this.path);
    if (this.query) result += `?${encodeQueryOrFragment(this.query)}`;
    if (this.fragment) result += `#${encodeQueryOrFragment(this.fragment)}`;
    return result;
  }

  toJSON() {
    return {
      scheme: this.scheme,
      authority: this.authority,
      path: this.path,
      query: this.query,
      fragment: this.fragment,
      fsPath: this.fsPath,
      external: this.toString(),
    };
  }

  static file(fsPath) {
    const raw = String(fsPath);
    const fsPathValue =
      process.platform === 'win32' ? raw.replace(/\//g, '\\') : raw;
    return new Uri('file', '', fsPathToUriPath(raw), '', '', fsPathValue);
  }

  static parse(value) {
    const text = String(value);
    const match = /^([A-Za-z][A-Za-z0-9+.-]*):(?:\/\/([^/?#]*))?([^?#]*)(?:\?([^#]*))?(?:#(.*))?$/.exec(text);
    if (!match) throw new Error(`无法解析 URI：${text}`);
    const scheme = match[1];
    const authority = match[2] ?? '';
    const path = decodePercent(match[3] ?? '');
    return new Uri(scheme, authority, path, match[4] ?? '', match[5] ?? '');
  }
}

function toFsPath(value) {
  if (value instanceof Uri) return value.fsPath;
  if (typeof value === 'string') return value;
  if (value && typeof value.fsPath === 'string') return value.fsPath;
  throw new TypeError('需要 Uri 或绝对路径字符串');
}

/**
 * 把本地资源转换为 Webview 可加载的 URI。
 * 路径白名单由 Rust 侧资源处理器在加载时强制校验。
 */
function webviewUri(localResource, { scheme, webviewId }) {
  const fsPath = toFsPath(localResource);
  if (!isAbsoluteFsPath(fsPath)) {
    throw new Error(`asWebviewUri 需要绝对路径：${fsPath}`);
  }
  const local = Uri.file(fsPath);
  // 已经是目标 Webview 协议的 URI 时原样转换（避免重复编码）。
  if (local.scheme === scheme && local.authority === webviewId) {
    return local;
  }
  return new Uri(scheme, webviewId, local.path, '', '', undefined);
}

module.exports = {
  Uri,
  toFsPath,
  isAbsoluteFsPath,
  encodeUriPath,
  encodeQueryOrFragment,
  webviewUri,
  fsPathToUriPath,
  uriPathToFsPath,
  CONTROL_CHARS,
};
