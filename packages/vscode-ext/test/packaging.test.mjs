// Packaging tests: manifest sanity, hand-written VSIX (ZIP) structure and the CLI.
import test from 'node:test';
import assert from 'node:assert/strict';
import path from 'node:path';
import os from 'node:os';
import { fileURLToPath } from 'node:url';
import { spawnSync } from 'node:child_process';
import { mkdtemp, readFile, rm, stat } from 'node:fs/promises';
import { buildVsix, defaultOutFile, renderVsixManifest, crc32 } from '../scripts/build-vsix.mjs';
import { readZipEntries } from './zip-reader.mjs';

const TEST_DIR = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(TEST_DIR, '..');
const EXPECTED_ENTRIES = [
  '[Content_Types].xml',
  'extension.vsixmanifest',
  'extension/package.json',
  'extension/extension.js',
  'extension/README.md',
];

test('package.json: VS Code extension manifest, settings schema, activation event, zero dependencies', async () => {
  const pkg = JSON.parse(await readFile(path.join(ROOT, 'package.json'), 'utf8'));
  assert.equal(pkg.name, 'winisland-vscode');
  assert.equal(pkg.publisher, 'winisland');
  assert.equal(pkg.version, '0.1.0');
  assert.equal(pkg.displayName, 'WinIsland');
  assert.equal(pkg.engines.vscode, '^1.85.0');
  assert.equal(pkg.main, './extension.js');
  assert.ok(pkg.activationEvents.includes('onStartupFinished'));
  assert.deepEqual(pkg.extensionKind, ['ui']);
  assert.equal(pkg.dependencies, undefined, 'extension must have no runtime dependencies');
  assert.equal(pkg.devDependencies, undefined, 'extension must have no third-party dev dependencies either');
  assert.equal(pkg.targetPlatform, undefined);

  const properties = pkg.contributes.configuration.properties;
  assert.ok(properties['winisland.enabled']);
  assert.equal(properties['winisland.enabled'].type, 'boolean');
  assert.equal(properties['winisland.enabled'].default, true);
  assert.ok(properties['winisland.connectionFile']);
  assert.equal(properties['winisland.connectionFile'].type, 'string');
  assert.equal(properties['winisland.connectionFile'].default, '');
  assert.match(properties['winisland.connectionFile'].description, /LOCALAPPDATA%.*WinIslandData.*connection\.json/);
  assert.equal(pkg.scripts.test, 'node --test');
});

test('buildVsix(): emits a well-formed, deterministic VSIX ZIP with the required entries and contents', { timeout: 20000 }, async (t) => {
  const dir = await mkdtemp(path.join(os.tmpdir(), 'winisland-vsix-test-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const outFile = path.join(dir, 'winisland-vscode-0.1.0.vsix');

  const result = await buildVsix({ outFile });
  assert.equal(result.outFile, outFile);
  const bytes = await readFile(outFile);
  assert.equal(result.size, bytes.length);
  assert.ok(bytes.equals(result.buffer), 'returned buffer should be byte-identical to the written file');
  assert.equal((await stat(outFile)).size, bytes.length);

  const entries = readZipEntries(bytes);
  assert.deepEqual(entries.map((entry) => entry.name), EXPECTED_ENTRIES);
  const byName = new Map(entries.map((entry) => [entry.name, entry]));
  for (const entry of entries) {
    // Every entry is deflated, flagged UTF-8, has no extra bytes and matches the reported size/CRC.
    assert.equal(entry.method, 8, `${entry.name} should be deflated`);
    assert.equal(entry.flags & 0x0800, 0x0800, `${entry.name} should carry the UTF-8 flag`);
    assert.ok(entry.compressedSize > 0, `${entry.name} should have a non-empty compressed payload`);
    const sourceEntry = result.entries.find((item) => item.name === entry.name);
    assert.ok(sourceEntry, `missing build metadata for ${entry.name}`);
    assert.equal(sourceEntry.size, entry.size);
    assert.equal(sourceEntry.crc32, entry.crc32);
    assert.equal(crc32(entry.data), entry.crc32);
  }

  const pkg = JSON.parse(await readFile(path.join(ROOT, 'package.json'), 'utf8'));
  assert.equal(byName.get('extension/package.json').text, await readFile(path.join(ROOT, 'package.json'), 'utf8'));
  assert.equal(byName.get('extension/extension.js').text, await readFile(path.join(ROOT, 'extension.js'), 'utf8'));
  assert.equal(byName.get('extension/README.md').text, await readFile(path.join(ROOT, 'README.md'), 'utf8'));
  assert.deepEqual(JSON.parse(byName.get('extension/package.json').text), pkg);

  // ---- [Content_Types].xml ----
  const contentTypes = byName.get('[Content_Types].xml').text;
  assert.ok(contentTypes.startsWith('<?xml version="1.0" encoding="utf-8"?>'));
  assert.ok(contentTypes.includes('xmlns="http://schemas.openxmlformats.org/package/2006/content-types"'));
  for (const extension of ['.vsixmanifest', '.json', '.js', '.md']) {
    assert.ok(contentTypes.includes(`Extension="${extension}"`), `content types missing ${extension}`);
  }

  // ---- extension.vsixmanifest ----
  const manifest = byName.get('extension.vsixmanifest').text;
  assert.ok(manifest.startsWith('<?xml version="1.0" encoding="utf-8"?>'));
  assert.ok(manifest.includes('<PackageManifest Version="2.0.0" xmlns="http://schemas.microsoft.com/developer/vsx-schema/2011"'));
  assert.ok(manifest.includes('<Identity Language="en-US" Id="winisland-vscode" Version="0.1.0" Publisher="winisland" />'));
  assert.ok(manifest.includes('<DisplayName>WinIsland</DisplayName>'));
  assert.ok(manifest.includes('<Description xml:space="preserve">Jump from WinIsland back to the VS Code-family terminal where your coding agent is running.</Description>'));
  assert.ok(manifest.includes('<Property Id="Microsoft.VisualStudio.Code.Engine" Value="^1.85.0" />'));
  assert.ok(manifest.includes('<Property Id="Microsoft.VisualStudio.Code.ExtensionKind" Value="ui" />'));
  assert.ok(manifest.includes('<InstallationTarget Id="Microsoft.VisualStudio.Code" />'));
  assert.ok(manifest.includes('<Asset Type="Microsoft.VisualStudio.Code.Manifest" Path="extension/package.json" Addressable="true" />'));
  assert.ok(manifest.includes('<Asset Type="Microsoft.VisualStudio.Services.Content.Details" Path="extension/README.md" Addressable="true" />'));
  assert.ok(manifest.includes('<Prerequisite Id="Microsoft.VisualStudio.Component.VsCode" Version="[1.85.0,)" DisplayName="Visual Studio Code" />'));
  assert.ok(manifest.includes('<Dependencies />'));
  assert.equal(manifest.includes('TargetPlatform'), false, 'the VSIX must stay platform-neutral (no TargetPlatform)');
  assert.equal(manifest.includes('winisland@'), false);

  // Deterministic output: building again produces identical bytes.
  const again = await buildVsix({ outFile: path.join(dir, 'again.vsix') });
  assert.ok(again.buffer.equals(bytes), 'VSIX build should be byte-for-byte deterministic');
});

test('renderVsixManifest(): XML-escapes package metadata', () => {
  const manifest = renderVsixManifest({
    name: 'winisland-vscode',
    publisher: 'acme',
    version: '1.2.3',
    displayName: 'A & B <IDE>',
    description: 'Use "quotes" & <tags>',
    keywords: ['a', 'b&c'],
    categories: ['Other'],
    engines: { vscode: '^1.90.0' },
    extensionKind: ['ui'],
  });
  assert.ok(manifest.includes('<DisplayName>A &amp; B &lt;IDE&gt;</DisplayName>'));
  assert.ok(manifest.includes('<Description xml:space="preserve">Use &quot;quotes&quot; &amp; &lt;tags&gt;</Description>'));
  assert.ok(manifest.includes('<Tags>a,b&amp;c</Tags>'));
  assert.ok(manifest.includes('Version="[1.90.0,)"'));
});

test('defaultOutFile(): dist/winisland-vscode-<version>.vsix under the package root', () => {
  assert.equal(defaultOutFile(ROOT, '0.1.0'), path.join(ROOT, 'dist', 'winisland-vscode-0.1.0.vsix'));
});

test('CLI: `node scripts/build-vsix.mjs --out <tmp>` works from an unrelated cwd and lists its entries', { timeout: 20000 }, async (t) => {
  const dir = await mkdtemp(path.join(os.tmpdir(), 'winisland-vsix-cli-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const outFile = path.join(dir, 'cli.vsix');
  const script = path.join(ROOT, 'scripts', 'build-vsix.mjs');
  const run = spawnSync(process.execPath, [script, '--out', outFile], { cwd: os.tmpdir(), encoding: 'utf8' });
  assert.equal(run.status, 0, `CLI failed: ${run.stderr}`);
  assert.match(run.stdout, /Built .*cli\.vsix \(\d+ bytes, 5 entries\)/);
  for (const name of EXPECTED_ENTRIES) assert.ok(run.stdout.includes(name), `CLI output missing ${name}`);
  const bytes = await readFile(outFile);
  assert.deepEqual(readZipEntries(bytes).map((entry) => entry.name), EXPECTED_ENTRIES);

  const help = spawnSync(process.execPath, [script, '--help'], { cwd: os.tmpdir(), encoding: 'utf8' });
  assert.equal(help.status, 0);
  assert.match(help.stdout, /Usage: node scripts\/build-vsix\.mjs/);

  const bad = spawnSync(process.execPath, [script, '--bogus'], { cwd: os.tmpdir(), encoding: 'utf8' });
  assert.notEqual(bad.status, 0);
  assert.match(bad.stderr, /unknown argument: --bogus/);
});

test('README documents installation, settings, privacy and limitations', async () => {
  const readme = await readFile(path.join(ROOT, 'README.md'), 'utf8');
  assert.ok(readme.includes('code --install-extension dist\\winisland-vscode-0.1.0.vsix'));
  assert.ok(readme.includes('%USERPROFILE%\\.vscode\\extensions\\winisland.winisland-vscode-0.1.0\\'));
  assert.ok(readme.includes('cursor --install-extension'));
  assert.ok(readme.includes('windsurf --install-extension'));
  assert.ok(readme.includes('antigravity --install-extension'));
  assert.ok(readme.includes('winisland.enabled'));
  assert.ok(readme.includes('winisland.connectionFile'));
  assert.ok(readme.includes('127.0.0.1'));
  assert.ok(readme.includes('x-winisland-token'));
  assert.ok(readme.includes('隐私'));
  assert.ok(readme.includes('限制'));
  assert.ok(readme.includes('shell integration'));
  assert.ok(readme.includes('VSCODE_IPC_HOOK_CLI'));
  assert.ok(readme.includes('仍然 ack'));
});
