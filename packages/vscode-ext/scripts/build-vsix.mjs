#!/usr/bin/env node
/**
 * Build dist/winisland-vscode-<version>.vsix without vsce or any npm package.
 *
 * The VSIX is a plain ZIP (OPC package) written by hand with Node's built-in
 * zlib. It contains exactly the files VS Code needs to install the extension:
 *
 *   [Content_Types].xml
 *   extension.vsixmanifest
 *   extension/package.json
 *   extension/extension.js
 *   extension/README.md
 *
 * Usage (from anywhere):
 *   node scripts/build-vsix.mjs
 *   node scripts/build-vsix.mjs --out some/other.vsix
 */

import { readFile, writeFile, mkdir, stat } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import zlib from 'node:zlib';

const SCRIPT_DIR = path.dirname(fileURLToPath(import.meta.url));
const DEFAULT_ROOT = path.resolve(SCRIPT_DIR, '..');
const ARTIFACT_BASENAME = 'winisland-vscode';
const FIXED_DATE = new Date(Date.UTC(2026, 0, 1, 0, 0, 0)); // deterministic archives

// ---------------------------------------------------------------------------
// CRC32 + ZIP writer
// ---------------------------------------------------------------------------

const CRC_TABLE = new Uint32Array(256);
for (let n = 0; n < 256; n += 1) {
  let c = n;
  for (let k = 0; k < 8; k += 1) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
  CRC_TABLE[n] = c >>> 0;
}

export function crc32(buffer) {
  let crc = 0xffffffff;
  for (let i = 0; i < buffer.length; i += 1) crc = CRC_TABLE[(crc ^ buffer[i]) & 0xff] ^ (crc >>> 8);
  return (crc ^ 0xffffffff) >>> 0;
}

const UINT32_MAX = 0xffffffff;
const UINT16_MAX = 0xffff;

function assertUInt32(value, label) {
  if (!Number.isInteger(value) || value < 0 || value > UINT32_MAX) throw new RangeError(`${label} is out of ZIP32 range: ${value}`);
}
function assertUInt16(value, label) {
  if (!Number.isInteger(value) || value < 0 || value > UINT16_MAX) throw new RangeError(`${label} is out of ZIP16 range: ${value}`);
}

/**
 * Write a ZIP archive containing `entries` ([{ name, data }]) using DEFLATE.
 * No ZIP64, no encryption, UTF-8 file names, deterministic timestamps.
 */
export function createZip(entries, options = {}) {
  if (!Array.isArray(entries) || entries.length === 0) throw new TypeError('createZip requires a non-empty array of entries');
  assertUInt16(entries.length, 'entry count');
  const date = options.date instanceof Date ? options.date : FIXED_DATE;
  const dosTime = (date.getUTCHours() << 11) | (date.getUTCMinutes() << 5) | Math.floor(date.getUTCSeconds() / 2);
  const dosDate = ((Math.max(1980, date.getUTCFullYear()) - 1980) << 9) | ((date.getUTCMonth() + 1) << 5) | date.getUTCDate();
  const flags = 0x0800; // UTF-8 names
  const method = 8; // deflate
  const localParts = [];
  const centralParts = [];
  const seenNames = new Set();
  let offset = 0;

  for (const entry of entries) {
    if (!entry || typeof entry.name !== 'string' || entry.name.length === 0) throw new TypeError('zip entry requires a non-empty name');
    const name = entry.name.replace(/\\/g, '/');
    if (name.startsWith('/') || name.split('/').includes('..')) throw new Error(`unsafe zip entry name: ${entry.name}`);
    if (seenNames.has(name)) throw new Error(`duplicate zip entry name: ${name}`);
    seenNames.add(name);
    const nameBytes = Buffer.from(name, 'utf8');
    assertUInt16(nameBytes.length, 'file name length');
    const data = Buffer.isBuffer(entry.data) ? entry.data : Buffer.from(entry.data);
    assertUInt32(data.length, 'uncompressed size');
    const compressed = zlib.deflateRawSync(data, { level: 9 });
    assertUInt32(compressed.length, 'compressed size');
    const checksum = crc32(data);

    const local = Buffer.alloc(30);
    local.writeUInt32LE(0x04034b50, 0); // local file header signature
    local.writeUInt16LE(20, 4); // version needed to extract (2.0)
    local.writeUInt16LE(flags, 6);
    local.writeUInt16LE(method, 8);
    local.writeUInt16LE(dosTime, 10);
    local.writeUInt16LE(dosDate, 12);
    local.writeUInt32LE(checksum, 14);
    local.writeUInt32LE(compressed.length, 18);
    local.writeUInt32LE(data.length, 22);
    local.writeUInt16LE(nameBytes.length, 26);
    local.writeUInt16LE(0, 28); // extra field length
    assertUInt32(offset, 'local header offset');
    localParts.push(local, nameBytes, compressed);

    const central = Buffer.alloc(46);
    central.writeUInt32LE(0x02014b50, 0); // central directory header signature
    central.writeUInt16LE(20, 4); // version made by (MS-DOS, 2.0)
    central.writeUInt16LE(20, 6); // version needed
    central.writeUInt16LE(flags, 8);
    central.writeUInt16LE(method, 10);
    central.writeUInt16LE(dosTime, 12);
    central.writeUInt16LE(dosDate, 14);
    central.writeUInt32LE(checksum, 16);
    central.writeUInt32LE(compressed.length, 20);
    central.writeUInt32LE(data.length, 24);
    central.writeUInt16LE(nameBytes.length, 28);
    central.writeUInt16LE(0, 30); // extra length
    central.writeUInt16LE(0, 32); // comment length
    central.writeUInt16LE(0, 34); // disk number start
    central.writeUInt16LE(0, 36); // internal attributes
    central.writeUInt32LE(0, 38); // external attributes
    central.writeUInt32LE(offset, 42); // relative offset of local header
    centralParts.push(central, nameBytes);

    offset += local.length + nameBytes.length + compressed.length;
  }

  const centralSize = centralParts.reduce((sum, part) => sum + part.length, 0);
  assertUInt32(offset, 'central directory offset');
  assertUInt32(centralSize, 'central directory size');
  const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0); // end of central directory signature
  end.writeUInt16LE(0, 4); // number of this disk
  end.writeUInt16LE(0, 6); // disk with start of central directory
  end.writeUInt16LE(entries.length, 8);
  end.writeUInt16LE(entries.length, 10);
  end.writeUInt32LE(centralSize, 12);
  end.writeUInt32LE(offset, 16);
  end.writeUInt16LE(0, 20); // comment length

  return Buffer.concat([...localParts, ...centralParts, end]);
}

// ---------------------------------------------------------------------------
// VSIX metadata
// ---------------------------------------------------------------------------

export function escapeXml(value) {
  return String(value)
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&apos;');
}

export function renderContentTypes() {
  return [
    '<?xml version="1.0" encoding="utf-8"?>',
    '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">',
    '  <Default Extension=".vsixmanifest" ContentType="text/xml" />',
    '  <Default Extension=".json" ContentType="application/json" />',
    '  <Default Extension=".js" ContentType="application/javascript" />',
    '  <Default Extension=".md" ContentType="text/markdown" />',
    '</Types>',
    '',
  ].join('\n');
}

/** Build extension.vsixmanifest for a VS Code extension (no TargetPlatform: platform-neutral). */
export function renderVsixManifest(pkg) {
  const tags = Array.isArray(pkg.keywords) ? pkg.keywords.join(',') : '';
  const categories = Array.isArray(pkg.categories) ? pkg.categories.join(',') : 'Other';
  const engine = pkg.engines.vscode;
  const minimum = String(engine).replace(/^\^/, '');
  const extensionKind = Array.isArray(pkg.extensionKind) && pkg.extensionKind.length > 0 ? pkg.extensionKind.join(',') : 'workspace';
  return [
    '<?xml version="1.0" encoding="utf-8"?>',
    '<PackageManifest Version="2.0.0" xmlns="http://schemas.microsoft.com/developer/vsx-schema/2011" xmlns:d="http://schemas.microsoft.com/developer/vsx-schema-design/2011">',
    '  <Metadata>',
    `    <Identity Language="en-US" Id="${escapeXml(pkg.name)}" Version="${escapeXml(pkg.version)}" Publisher="${escapeXml(pkg.publisher)}" />`,
    `    <DisplayName>${escapeXml(pkg.displayName || pkg.name)}</DisplayName>`,
    `    <Description xml:space="preserve">${escapeXml(pkg.description || '')}</Description>`,
    `    <Tags>${escapeXml(tags)}</Tags>`,
    `    <Categories>${escapeXml(categories)}</Categories>`,
    '    <GalleryFlags>Public</GalleryFlags>',
    '    <Properties>',
    `      <Property Id="Microsoft.VisualStudio.Code.Engine" Value="${escapeXml(engine)}" />`,
    `      <Property Id="Microsoft.VisualStudio.Code.ExtensionKind" Value="${escapeXml(extensionKind)}" />`,
    '    </Properties>',
    '  </Metadata>',
    '  <Installation>',
    '    <InstallationTarget Id="Microsoft.VisualStudio.Code" />',
    '  </Installation>',
    '  <Dependencies />',
    '  <Assets>',
    '    <Asset Type="Microsoft.VisualStudio.Code.Manifest" Path="extension/package.json" Addressable="true" />',
    '    <Asset Type="Microsoft.VisualStudio.Services.Content.Details" Path="extension/README.md" Addressable="true" />',
    '  </Assets>',
    '  <Prerequisites>',
    `    <Prerequisite Id="Microsoft.VisualStudio.Component.VsCode" Version="[${escapeXml(minimum)},)" DisplayName="Visual Studio Code" />`,
    '  </Prerequisites>',
    '</PackageManifest>',
    '',
  ].join('\n');
}

// ---------------------------------------------------------------------------
// Builder
// ---------------------------------------------------------------------------

export function defaultOutFile(rootDir, version) {
  return path.join(rootDir, 'dist', `${ARTIFACT_BASENAME}-${version}.vsix`);
}

/**
 * Build the VSIX. Returns { outFile, size, entries: [{ name, size, compressedSize, crc32 }] }.
 * Options: rootDir (extension package root), outFile, date.
 */
export async function buildVsix(options = {}) {
  const rootDir = options.rootDir ? path.resolve(options.rootDir) : DEFAULT_ROOT;
  const packagePath = path.join(rootDir, 'package.json');
  const pkg = JSON.parse(await readFile(packagePath, 'utf8'));
  for (const field of ['name', 'publisher', 'version', 'displayName', 'description', 'engines']) {
    if (!pkg[field]) throw new Error(`package.json is missing required field "${field}"`);
  }
  if (typeof pkg.engines.vscode !== 'string' || !pkg.engines.vscode) throw new Error('package.json engines.vscode must be a string');
  if (!/^[a-z0-9][a-z0-9.-]*$/i.test(pkg.publisher)) throw new Error(`invalid publisher: ${pkg.publisher}`);
  if (!/^\d+\.\d+\.\d+([+-].+)?$/.test(pkg.version)) throw new Error(`invalid version: ${pkg.version}`);
  if (pkg.name !== ARTIFACT_BASENAME) throw new Error(`package.json name must be "${ARTIFACT_BASENAME}", got "${pkg.name}"`);

  const outFile = options.outFile ? path.resolve(options.outFile) : defaultOutFile(rootDir, pkg.version);
  const readText = (relative) => readFile(path.join(rootDir, relative), 'utf8');
  const sources = [
    { name: '[Content_Types].xml', data: renderContentTypes() },
    { name: 'extension.vsixmanifest', data: renderVsixManifest(pkg) },
    { name: 'extension/package.json', data: await readText('package.json') },
    { name: 'extension/extension.js', data: await readText('extension.js') },
    { name: 'extension/README.md', data: await readText('README.md') },
  ];
  for (const source of sources) {
    if (typeof source.data === 'string') source.data = Buffer.from(source.data, 'utf8');
  }

  const zip = createZip(sources, { date: options.date });
  await mkdir(path.dirname(outFile), { recursive: true });
  await writeFile(outFile, zip);
  const info = await stat(outFile);
  return {
    outFile,
    size: info.size,
    entries: sources.map((source) => ({
      name: source.name,
      size: source.data.length,
      crc32: crc32(source.data),
    })),
    buffer: zip,
  };
}

// ---------------------------------------------------------------------------
// CLI
// ---------------------------------------------------------------------------

function parseArgs(argv) {
  const result = { outFile: undefined, help: false };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--help' || arg === '-h') result.help = true;
    else if (arg === '--out' || arg === '-o') {
      const value = argv[i + 1];
      if (!value) throw new Error(`${arg} requires a file path`);
      result.outFile = value;
      i += 1;
    } else if (arg.startsWith('--out=')) result.outFile = arg.slice('--out='.length);
    else throw new Error(`unknown argument: ${arg}`);
  }
  return result;
}

async function main() {
  const args = parseArgs(process.argv.slice(2));
  if (args.help) {
    console.log('Usage: node scripts/build-vsix.mjs [--out <file.vsix>]');
    console.log('Builds dist/winisland-vscode-<version>.vsix without vsce or third-party dependencies.');
    return;
  }
  const result = await buildVsix({ outFile: args.outFile ? path.resolve(process.cwd(), args.outFile) : undefined });
  console.log(`Built ${result.outFile} (${result.size} bytes, ${result.entries.length} entries)`);
  for (const entry of result.entries) console.log(`  ${entry.name}  ${entry.size} bytes  crc32=${entry.crc32.toString(16).padStart(8, '0')}`);
}

const invokedDirectly = Boolean(process.argv[1]) && pathToFileURL(path.resolve(process.argv[1])).href === import.meta.url;
if (invokedDirectly) {
  main().catch((error) => {
    console.error(`build-vsix failed: ${error && error.stack ? error.stack : error}`);
    process.exitCode = 1;
  });
}
