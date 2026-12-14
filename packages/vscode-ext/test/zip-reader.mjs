// Minimal ZIP reader used only by the packaging tests to prove that the VSIX
// written by scripts/build-vsix.mjs is a well-formed archive whose entries
// decompress to the expected bytes (CRC, sizes and central directory checked).
// Independent of the writer code except for the CRC32 function.

import zlib from 'node:zlib';
import { crc32 } from '../scripts/build-vsix.mjs';

export function readZipEntries(buffer) {
  if (!Buffer.isBuffer(buffer)) throw new TypeError('readZipEntries expects a Buffer');
  let eocd = -1;
  const lowest = Math.max(0, buffer.length - 22 - 0xffff);
  for (let i = buffer.length - 22; i >= lowest; i -= 1) {
    if (buffer.readUInt32LE(i) === 0x06054b50) {
      eocd = i;
      break;
    }
  }
  if (eocd < 0) throw new Error('ZIP end-of-central-directory record not found');
  const diskNumber = buffer.readUInt16LE(eocd + 4);
  const cdDisk = buffer.readUInt16LE(eocd + 6);
  const entriesOnDisk = buffer.readUInt16LE(eocd + 8);
  const totalEntries = buffer.readUInt16LE(eocd + 10);
  const cdSize = buffer.readUInt32LE(eocd + 12);
  const cdOffset = buffer.readUInt32LE(eocd + 16);
  const commentLength = buffer.readUInt16LE(eocd + 20);
  if (diskNumber !== 0 || cdDisk !== 0 || entriesOnDisk !== totalEntries) throw new Error('multi-disk ZIPs are not supported');
  if (commentLength !== 0 || eocd + 22 + commentLength !== buffer.length) throw new Error('unexpected bytes after ZIP end record');
  if (cdOffset + cdSize !== eocd) throw new Error('central directory does not end at the EOCD record');
  if (totalEntries === 0xffff) throw new Error('ZIP64 not supported by test reader');

  const entries = [];
  const names = new Set();
  let position = cdOffset;
  for (let index = 0; index < totalEntries; index += 1) {
    if (buffer.readUInt32LE(position) !== 0x02014b50) throw new Error(`bad central directory signature at ${position}`);
    const flags = buffer.readUInt16LE(position + 8);
    const method = buffer.readUInt16LE(position + 10);
    const dosTime = buffer.readUInt16LE(position + 12);
    const dosDate = buffer.readUInt16LE(position + 14);
    const expectedCrc = buffer.readUInt32LE(position + 16);
    const compressedSize = buffer.readUInt32LE(position + 20);
    const size = buffer.readUInt32LE(position + 24);
    const nameLength = buffer.readUInt16LE(position + 28);
    const extraLength = buffer.readUInt16LE(position + 30);
    const commentLen = buffer.readUInt16LE(position + 32);
    const localOffset = buffer.readUInt32LE(position + 42);
    const name = buffer.subarray(position + 46, position + 46 + nameLength).toString(flags & 0x0800 ? 'utf8' : 'latin1');
    if (names.has(name)) throw new Error(`duplicate ZIP entry: ${name}`);
    names.add(name);
    if (buffer.readUInt32LE(localOffset) !== 0x04034b50) throw new Error(`bad local file header for ${name}`);
    const localFlags = buffer.readUInt16LE(localOffset + 6);
    const localMethod = buffer.readUInt16LE(localOffset + 8);
    const localCrc = buffer.readUInt32LE(localOffset + 14);
    const localCompressedSize = buffer.readUInt32LE(localOffset + 18);
    const localSize = buffer.readUInt32LE(localOffset + 22);
    const localNameLength = buffer.readUInt16LE(localOffset + 26);
    const localExtraLength = buffer.readUInt16LE(localOffset + 28);
    if (localFlags !== flags || localMethod !== method || localCrc !== expectedCrc || localCompressedSize !== compressedSize || localSize !== size) {
      throw new Error(`local and central headers disagree for ${name}`);
    }
    const localName = buffer.subarray(localOffset + 30, localOffset + 30 + localNameLength).toString('utf8');
    if (localName !== name) throw new Error(`local and central names disagree for ${name}`);
    const dataStart = localOffset + 30 + localNameLength + localExtraLength;
    const compressed = buffer.subarray(dataStart, dataStart + compressedSize);
    let data;
    if (method === 0) data = Buffer.from(compressed);
    else if (method === 8) data = zlib.inflateRawSync(compressed);
    else throw new Error(`unsupported compression method ${method} for ${name}`);
    if (data.length !== size) throw new Error(`size mismatch for ${name}: ${data.length} !== ${size}`);
    if (crc32(data) !== expectedCrc) throw new Error(`CRC mismatch for ${name}`);
    entries.push({
      name,
      data,
      text: data.toString('utf8'),
      method,
      crc32: expectedCrc,
      size,
      compressedSize,
      dosTime,
      dosDate,
      flags,
    });
    position += 46 + nameLength + extraLength + commentLen;
  }
  if (position !== cdOffset + cdSize) throw new Error('central directory size mismatch');
  return entries;
}
