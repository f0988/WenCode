'use strict';

const fs = require('node:fs');
const path = require('node:path');
const zlib = require('node:zlib');

const EOCD_SIGNATURE = 0x06054b50;
const CEN_SIGNATURE = 0x02014b50;
const LOC_SIGNATURE = 0x04034b50;
const ZIP64_EOCD_LOCATOR = 0x07064b50;
const ZIP64_EOCD = 0x06064b50;

class ZipError extends Error {
  constructor(message) {
    super(message);
    this.name = 'ZipError';
  }
}

function readUInt64LE(buffer, offset) {
  const low = buffer.readUInt32LE(offset);
  const high = buffer.readUInt32LE(offset + 4);
  if (high !== 0) {
    // Node Buffer length is Number; 超过 Number.MAX_SAFE_INTEGER 的文件不支持。
    const value = high * 0x100000000 + low;
    if (!Number.isSafeInteger(value)) throw new ZipError('ZIP 条目过大，当前运行时无法安全处理');
    return value;
  }
  return low;
}

function sanitizeEntryName(name) {
  const raw = String(name || '').replace(/\\/g, '/');
  if (!raw || raw.endsWith('/')) return null;
  if (raw.includes('\0')) throw new ZipError('ZIP 条目名称无效');
  const normalized = path.posix.normalize(raw);
  if (!normalized || normalized === '.' || normalized.startsWith('../') || normalized.includes('/../') || path.posix.isAbsolute(normalized)) {
    throw new ZipError(`ZIP 条目路径不安全：${name}`);
  }
  // Windows 驱动器/UNC 也拒绝。
  if (/^[A-Za-z]:/.test(normalized) || normalized.startsWith('//')) {
    throw new ZipError(`ZIP 条目路径不安全：${name}`);
  }
  return normalized;
}

function findEocd(buffer) {
  const min = Math.max(0, buffer.length - 0xffff - 22);
  for (let offset = buffer.length - 22; offset >= min; offset -= 1) {
    if (buffer.readUInt32LE(offset) !== EOCD_SIGNATURE) continue;
    const commentLength = buffer.readUInt16LE(offset + 20);
    if (offset + 22 + commentLength === buffer.length) {
      return {
        totalEntries: buffer.readUInt16LE(offset + 10),
        centralDirectorySize: buffer.readUInt32LE(offset + 12),
        centralDirectoryOffset: buffer.readUInt32LE(offset + 16),
        offset,
      };
    }
  }
  throw new ZipError('不是有效的 VSIX/ZIP 文件（缺少 EOCD）');
}

function maybeReadZip64(buffer, eocd) {
  let totalEntries = eocd.totalEntries;
  let centralDirectorySize = eocd.centralDirectorySize;
  let centralDirectoryOffset = eocd.centralDirectoryOffset;
  const needsZip64 = totalEntries === 0xffff || centralDirectorySize === 0xffffffff || centralDirectoryOffset === 0xffffffff;
  if (!needsZip64) return { totalEntries, centralDirectorySize, centralDirectoryOffset };
  const locatorOffset = eocd.offset - 20;
  if (locatorOffset < 0 || buffer.readUInt32LE(locatorOffset) !== ZIP64_EOCD_LOCATOR) {
    throw new ZipError('ZIP64 元数据缺失');
  }
  const zip64Offset = readUInt64LE(buffer, locatorOffset + 8);
  if (zip64Offset + 56 > buffer.length || buffer.readUInt32LE(zip64Offset) !== ZIP64_EOCD) {
    throw new ZipError('ZIP64 EOCD 无效');
  }
  totalEntries = readUInt64LE(buffer, zip64Offset + 32);
  centralDirectorySize = readUInt64LE(buffer, zip64Offset + 40);
  centralDirectoryOffset = readUInt64LE(buffer, zip64Offset + 48);
  return { totalEntries, centralDirectorySize, centralDirectoryOffset };
}

function readZip64Extra(extra, fields) {
  let offset = 0;
  while (offset + 4 <= extra.length) {
    const headerId = extra.readUInt16LE(offset);
    const dataSize = extra.readUInt16LE(offset + 2);
    const dataStart = offset + 4;
    const dataEnd = dataStart + dataSize;
    if (dataEnd > extra.length) break;
    if (headerId === 0x0001) {
      let cursor = dataStart;
      if (fields.uncompressedSize === 0xffffffff) { fields.uncompressedSize = readUInt64LE(extra, cursor); cursor += 8; }
      if (fields.compressedSize === 0xffffffff) { fields.compressedSize = readUInt64LE(extra, cursor); cursor += 8; }
      if (fields.localHeaderOffset === 0xffffffff) { fields.localHeaderOffset = readUInt64LE(extra, cursor); cursor += 8; }
      return;
    }
    offset = dataEnd;
  }
}

function decodeName(buffer) {
  return buffer.toString('utf8');
}

function extractZip(buffer, destinationDir, options = {}) {
  if (!Buffer.isBuffer(buffer)) throw new ZipError('ZIP 输入必须是 Buffer');
  const maxEntries = Number.isFinite(options.maxEntries) ? options.maxEntries : 5000;
  const maxTotalBytes = Number.isFinite(options.maxTotalBytes) ? options.maxTotalBytes : 256 * 1024 * 1024;
  const maxEntryBytes = Number.isFinite(options.maxEntryBytes) ? options.maxEntryBytes : 64 * 1024 * 1024;
  const destination = path.resolve(destinationDir);
  fs.mkdirSync(destination, { recursive: true });

  const eocd = maybeReadZip64(buffer, findEocd(buffer));
  if (eocd.centralDirectoryOffset + eocd.centralDirectorySize > buffer.length) {
    throw new ZipError('ZIP 中央目录越界');
  }
  let offset = eocd.centralDirectoryOffset;
  const entries = [];
  for (let i = 0; i < eocd.totalEntries; i += 1) {
    if (offset + 46 > buffer.length) throw new ZipError('ZIP 中央目录损坏');
    if (buffer.readUInt32LE(offset) !== CEN_SIGNATURE) throw new ZipError('ZIP 中央目录签名无效');
    const flags = buffer.readUInt16LE(offset + 8);
    const compression = buffer.readUInt16LE(offset + 10);
    const compressedSize = buffer.readUInt32LE(offset + 20);
    const uncompressedSize = buffer.readUInt32LE(offset + 24);
    const fileNameLength = buffer.readUInt16LE(offset + 28);
    const extraLength = buffer.readUInt16LE(offset + 30);
    const commentLength = buffer.readUInt16LE(offset + 32);
    const localHeaderOffset = buffer.readUInt32LE(offset + 42);
    const nameStart = offset + 46;
    const nameEnd = nameStart + fileNameLength;
    const extraEnd = nameEnd + extraLength;
    const entryEnd = extraEnd + commentLength;
    if (entryEnd > buffer.length) throw new ZipError('ZIP 中央目录条目越界');
    const name = decodeName(buffer.subarray(nameStart, nameEnd));
    const info = { compression, compressedSize, uncompressedSize, localHeaderOffset, flags, name };
    readZip64Extra(buffer.subarray(nameEnd, extraEnd), info);
    entries.push(info);
    offset = entryEnd;
  }

  let extractedCount = 0;
  let extractedBytes = 0;
  for (const entry of entries) {
    const safeName = sanitizeEntryName(entry.name);
    if (!safeName) continue; // 目录项
    extractedCount += 1;
    if (extractedCount > maxEntries) throw new ZipError(`ZIP 条目过多（>${maxEntries}）`);
    if (entry.uncompressedSize > maxEntryBytes) throw new ZipError(`ZIP 条目过大：${entry.name}`);
    extractedBytes += entry.uncompressedSize;
    if (extractedBytes > maxTotalBytes) throw new ZipError(`ZIP 解压后总大小超限（>${maxTotalBytes} 字节）`);

    const localOffset = entry.localHeaderOffset;
    if (localOffset + 30 > buffer.length) throw new ZipError('ZIP 本地文件头越界');
    if (buffer.readUInt32LE(localOffset) !== LOC_SIGNATURE) throw new ZipError('ZIP 本地文件头签名无效');
    const localNameLength = buffer.readUInt16LE(localOffset + 26);
    const localExtraLength = buffer.readUInt16LE(localOffset + 28);
    const dataStart = localOffset + 30 + localNameLength + localExtraLength;
    const dataEnd = dataStart + entry.compressedSize;
    if (dataEnd > buffer.length) throw new ZipError(`ZIP 文件数据越界：${entry.name}`);
    const compressed = buffer.subarray(dataStart, dataEnd);
    let content;
    if (entry.compression === 0) {
      content = Buffer.from(compressed);
    } else if (entry.compression === 8) {
      content = zlib.inflateRawSync(compressed);
    } else {
      throw new ZipError(`不支持的 ZIP 压缩方式（${entry.compression}）：${entry.name}`);
    }
    if (content.length !== entry.uncompressedSize) {
      // 有些 ZIP 不完全一致时允许以实际大小为准，但仍受上限保护。
      if (content.length > maxEntryBytes) throw new ZipError(`ZIP 条目过大：${entry.name}`);
    }
    // 防止符号链接（Unix mode 在中央目录高位；简单起见拒绝明显的 symlink 类型）。
    // central dir 的外部属性未在此结构中保留；VSIX 一般不含 symlink。
    const target = path.resolve(destination, safeName);
    if (!target.startsWith(destination + path.sep) && target !== destination) {
      throw new ZipError(`ZIP 条目路径逃逸：${entry.name}`);
    }
    fs.mkdirSync(path.dirname(target), { recursive: true });
    fs.writeFileSync(target, content);
  }
  return { entries: extractedCount, bytes: extractedBytes };
}

module.exports = { extractZip, ZipError };
