// Pure unit tests for the extension helpers (no HTTP, no VS Code host).
import test from 'node:test';
import assert from 'node:assert/strict';
import path from 'node:path';
import os from 'node:os';
import { mkdtemp, writeFile, rm } from 'node:fs/promises';
import ext from '../extension.js';
import { TOKEN_A, TOKEN_B, HOOK_A, delay } from './helpers.mjs';

const {
  defaultConnectionFile,
  validateConnection,
  readConnection,
  parseTargetText,
  normalizeCwd,
  basenameOf,
  pickTerminal,
  computeBackoffDelay,
  buildNavigationUrl,
  buildAckUrl,
  defaultSleep,
  createController,
  activate,
  deactivate,
} = ext;

function term(name, cwd) {
  return { name, creationOptions: cwd === undefined ? {} : { cwd }, show() {} };
}

// ---------------------------------------------------------------------------
// connection file path + validation
// ---------------------------------------------------------------------------

test('defaultConnectionFile: uses %LOCALAPPDATA%\\WinIslandData\\connection.json', () => {
  assert.equal(
    defaultConnectionFile({ LOCALAPPDATA: 'C:\\Users\\alice\\AppData\\Local' }),
    path.join('C:\\Users\\alice\\AppData\\Local', 'WinIslandData', 'connection.json'),
  );
});

test('defaultConnectionFile: falls back to USERPROFILE\\AppData\\Local and then home', () => {
  assert.equal(
    defaultConnectionFile({ USERPROFILE: 'D:\\Profiles\\bob' }),
    path.join('D:\\Profiles\\bob', 'AppData', 'Local', 'WinIslandData', 'connection.json'),
  );
  const fromHome = defaultConnectionFile({});
  assert.equal(path.basename(fromHome), 'connection.json');
  assert.equal(path.basename(path.dirname(fromHome)), 'WinIslandData');
});

test('validateConnection: accepts a complete contract-shaped connection and ignores extra fields', () => {
  const result = validateConnection({
    v: 1,
    pid: 4242,
    port: 51234,
    token: TOKEN_A,
    pipe: '\\\\.\\pipe\\winisland',
    started_at: '2026-01-01T00:00:00Z',
    version: '0.1.0',
  });
  assert.deepEqual(result, { ok: true, connection: { v: 1, port: 51234, token: TOKEN_A } });
  assert.equal(validateConnection({ v: 1, port: 1, token: TOKEN_A }).ok, true);
  assert.equal(validateConnection({ v: 1, port: 65535, token: TOKEN_A }).ok, true);
});

test('validateConnection: rejects bad shapes, versions, ports and tokens without echoing the token', () => {
  const cases = [
    null,
    undefined,
    'string',
    42,
    [],
    {},
    { v: 2, port: 1234, token: TOKEN_A },
    { v: '1', port: 1234, token: TOKEN_A },
    { v: 1, port: 0, token: TOKEN_A },
    { v: 1, port: 65536, token: TOKEN_A },
    { v: 1, port: 12.5, token: TOKEN_A },
    { v: 1, port: '1234', token: TOKEN_A },
    { v: 1, port: 1234, token: TOKEN_A.slice(0, 63) },
    { v: 1, port: 1234, token: `${TOKEN_A}a` },
    { v: 1, port: 1234, token: TOKEN_A.toUpperCase() },
    { v: 1, port: 1234, token: 'g'.repeat(64) },
    { v: 1, port: 1234, token: ` ${TOKEN_A.slice(0, 63)}` },
    { v: 1, port: 1234 },
  ];
  for (const value of cases) {
    const result = validateConnection(value);
    assert.equal(result.ok, false, `expected rejection for ${JSON.stringify(value)}`);
    assert.equal(typeof result.reason, 'string');
    assert.ok(result.reason.length > 0);
    assert.equal(result.reason.includes(TOKEN_A), false, 'reason leaked the token');
  }
});

test('readConnection: reads and validates a real file', async (t) => {
  const dir = await mkdtemp(path.join(os.tmpdir(), 'winisland-unit-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const file = path.join(dir, 'connection.json');
  await writeFile(file, JSON.stringify({ v: 1, pid: 1, port: 4567, token: TOKEN_A, pipe: '\\\\.\\pipe\\x', started_at: 'now', version: '0.1.0' }));
  assert.deepEqual(await readConnection(file), { v: 1, port: 4567, token: TOKEN_A });
  assert.deepEqual(await readConnection(file, { fsImpl: { readFile: async () => JSON.stringify({ v: 1, port: 99, token: TOKEN_A }) } }), { v: 1, port: 99, token: TOKEN_A });
});

test('readConnection: missing file rejects with ENOENT kind=read and a safe message', async (t) => {
  const dir = await mkdtemp(path.join(os.tmpdir(), 'winisland-unit-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  await assert.rejects(
    readConnection(path.join(dir, 'nope.json')),
    (error) => {
      assert.equal(error.code, 'ENOENT');
      assert.equal(error.kind, 'read');
      assert.equal(error.message.includes(TOKEN_A), false);
      return true;
    },
  );
});

test('readConnection: malformed JSON and invalid connection reject without leaking file contents', async (t) => {
  const dir = await mkdtemp(path.join(os.tmpdir(), 'winisland-unit-'));
  t.after(() => rm(dir, { recursive: true, force: true }));

  const malformed = path.join(dir, 'malformed.json');
  // Unterminated JSON that contains the token: the SyntaxError message must be dropped.
  await writeFile(malformed, `{"v":1,"port":4567,"token":"${TOKEN_A}"`);
  await assert.rejects(readConnection(malformed), (error) => {
    assert.equal(error.code, 'EINVALIDJSON');
    assert.equal(error.kind, 'parse');
    assert.equal(error.message.includes(TOKEN_A), false);
    assert.equal(/[0-9a-f]{64}/i.test(error.message), false);
    return true;
  });

  const invalid = path.join(dir, 'invalid.json');
  await writeFile(invalid, JSON.stringify({ v: 1, port: 4567, token: TOKEN_B.toUpperCase() }));
  await assert.rejects(readConnection(invalid), (error) => {
    assert.equal(error.code, 'EINVALIDCONNECTION');
    assert.equal(error.kind, 'validate');
    assert.equal(error.message.includes(TOKEN_B), false);
    assert.equal(error.message.includes(TOKEN_B.toUpperCase()), false);
    return true;
  });
});

// ---------------------------------------------------------------------------
// target parsing
// ---------------------------------------------------------------------------

test('parseTargetText: accepts contract targets and keeps their fields', () => {
  const target = {
    id: 'nav-1',
    session_id: 's-1',
    agent: 'dsh',
    created_at: '2026-01-01T00:00:00Z',
    cwd: 'C:\\work\\app',
    ipc_hook: HOOK_A,
  };
  const result = parseTargetText(JSON.stringify(target));
  assert.deepEqual(result, { ok: true, target });
  assert.deepEqual(parseTargetText('{"id":"x"}'), { ok: true, target: { id: 'x' } });
});

test('parseTargetText: rejects non-JSON, non-objects and targets without a usable id', () => {
  for (const text of ['', 'not json', 'null', '42', '"x"', '[]', '{}', '{"id":""}', '{"id":"   "}', '{"id":123}', '{"id":null}', '{"id":{}}']) {
    const result = parseTargetText(text);
    assert.equal(result.ok, false, `expected rejection for ${JSON.stringify(text)}`);
    assert.equal(typeof result.reason, 'string');
    assert.ok(result.reason.length > 0);
  }
});

// ---------------------------------------------------------------------------
// cwd normalization + terminal picking
// ---------------------------------------------------------------------------

test('normalizeCwd: case, separators, duplicate and trailing separators, drive roots', () => {
  assert.equal(normalizeCwd('C:\\Work\\App'), 'c:\\work\\app');
  assert.equal(normalizeCwd('c:/work/app/'), 'c:\\work\\app');
  assert.equal(normalizeCwd('  C:\\Work\\\\App\\  '), 'c:\\work\\app');
  assert.equal(normalizeCwd('C:\\'), 'c:\\');
  assert.equal(normalizeCwd('c:/'), 'c:\\');
  assert.equal(normalizeCwd('C:\\work\\app\\..\\app'), 'c:\\work\\app\\..\\app'); // lexical only, no resolution
  assert.equal(normalizeCwd(''), '');
  assert.equal(normalizeCwd('   '), '');
  assert.equal(normalizeCwd(undefined), '');
  assert.equal(normalizeCwd(123), '');
  assert.equal(normalizeCwd('\\\\server\\share\\Dir\\'), normalizeCwd('//SERVER/share/dir'));
});

test('basenameOf: Windows and POSIX separators, roots have no basename', () => {
  assert.equal(basenameOf('C:\\work\\app'), 'app');
  assert.equal(basenameOf('C:/work/app/'), 'app');
  assert.equal(basenameOf('C:\\work\\My App\\'), 'My App');
  assert.equal(basenameOf('C:\\'), '');
  assert.equal(basenameOf('C:/'), '');
  assert.equal(basenameOf(''), '');
  assert.equal(basenameOf(undefined), '');
  assert.equal(basenameOf('/home/user/my-app/'), 'my-app');
});

test('pickTerminal priority 1: cwd match wins over exact name, active and last-active terminals', () => {
  const nameAndActive = term('app', 'D:\\somewhere\\else');
  const cwdMatch = term('shell', 'C:\\Work\\App');
  const other = term('app', 'E:\\app');
  const result = pickTerminal([nameAndActive, cwdMatch, other], { cwd: 'c:/work/app/' }, { lastActiveTerminal: nameAndActive, activeTerminal: nameAndActive });
  assert.equal(result.terminal, cwdMatch);
  assert.equal(result.reason, 'cwd');
});

test('pickTerminal priority 1: accepts a Uri-like creationOptions.cwd ({ fsPath })', () => {
  const viaUri = term('uri terminal', undefined);
  viaUri.creationOptions = { cwd: { fsPath: 'C:/Work/App/' } };
  const other = term('app', 'D:\\elsewhere');
  const result = pickTerminal([other, viaUri], { cwd: 'C:\\work\\app' });
  assert.equal(result.terminal, viaUri);
  assert.equal(result.reason, 'cwd');
});

test('pickTerminal priority 1: among multiple cwd matches prefers last-active, then active, then first', () => {
  const first = term('first', 'C:\\work\\app');
  const second = term('second', 'c:/WORK/app/');
  const target = { cwd: 'C:\\Work\\App' };
  assert.equal(pickTerminal([first, second], target).terminal, first);
  assert.equal(pickTerminal([first, second], target, { activeTerminal: second }).terminal, second);
  const withBoth = pickTerminal([first, second], target, { lastActiveTerminal: second, activeTerminal: second });
  assert.equal(withBoth.terminal, second);
  const activeDifferent = pickTerminal([first, second], target, { lastActiveTerminal: first, activeTerminal: second });
  assert.equal(activeDifferent.terminal, first);
  assert.equal(activeDifferent.reason, 'cwd');
});

test('pickTerminal priority 2: exact terminal name beats contains and last-active; case-insensitive', () => {
  const containsLastActive = term('My App (1)', 'D:\\other');
  const exact = term('APP', undefined);
  const result = pickTerminal([containsLastActive, exact], { cwd: 'C:\\work\\app' }, { lastActiveTerminal: containsLastActive });
  assert.equal(result.terminal, exact);
  assert.equal(result.reason, 'name-exact');
});

test('pickTerminal priority 2: name containing the cwd basename is used when no exact/cwd match exists', () => {
  const unrelated = term('PowerShell', 'C:\\Windows');
  const contains = term('Run My App shell', undefined);
  const result = pickTerminal([unrelated, contains], { cwd: 'C:\\work\\My App' }, { lastActiveTerminal: unrelated });
  assert.equal(result.terminal, contains);
  assert.equal(result.reason, 'name-contains');
});

test('pickTerminal priority 3: a single terminal is used even when cwd and name do not match', () => {
  const only = term('zsh', 'D:\\elsewhere');
  const result = pickTerminal([only], { cwd: 'C:\\work\\app' });
  assert.deepEqual(result, { terminal: only, reason: 'only-terminal' });
});

test('pickTerminal priority 4: multiple unmatched terminals -> last-active, then active, then last in list', () => {
  const first = term('one', 'C:\\one');
  const second = term('two', 'C:\\two');
  const third = term('three', 'C:\\three');
  const target = { cwd: 'C:\\work\\app' };
  assert.equal(pickTerminal([first, second, third], target, { lastActiveTerminal: second }).terminal, second);
  assert.equal(pickTerminal([first, second, third], target, { lastActiveTerminal: first, activeTerminal: third }).terminal, first);
  assert.equal(pickTerminal([first, second, third], target, { activeTerminal: third }).terminal, third);
  assert.equal(pickTerminal([first, second, third], target).terminal, third);
  // A stale last-active reference that is no longer open is ignored.
  const closed = term('closed', 'C:\\closed');
  assert.equal(pickTerminal([first, second, third], target, { lastActiveTerminal: closed, activeTerminal: second }).terminal, second);
});

test('pickTerminal: targets without cwd skip cwd/name tiers and still use single/last-active fallbacks', () => {
  const first = term('app', 'C:\\work\\app');
  const second = term('other', 'C:\\work\\other');
  assert.deepEqual(pickTerminal([first], { id: 'x' }), { terminal: first, reason: 'only-terminal' });
  assert.equal(pickTerminal([first, second], { id: 'x' }, { lastActiveTerminal: first }).terminal, first);
  assert.equal(pickTerminal([first, second], { id: 'x' }).terminal, second);
  // Drive-root cwd has no basename, so names are not matched against "c:".
  assert.equal(pickTerminal([term('c: terminal'), term('other')], { cwd: 'C:\\' }).terminal.name, 'other');
});

test('pickTerminal: no terminals -> { terminal: undefined, reason: "no-terminals" }', () => {
  assert.deepEqual(pickTerminal([], { cwd: 'C:\\work\\app' }), { terminal: undefined, reason: 'no-terminals' });
  assert.deepEqual(pickTerminal(undefined, { cwd: 'C:\\work\\app' }), { terminal: undefined, reason: 'no-terminals' });
  assert.deepEqual(pickTerminal([null, undefined], { cwd: 'C:\\work\\app' }), { terminal: undefined, reason: 'no-terminals' });
});

// ---------------------------------------------------------------------------
// backoff, URLs, sleep
// ---------------------------------------------------------------------------

test('computeBackoffDelay: default is 1500 -> 3000 -> 5000 capped at 5000', () => {
  assert.deepEqual([0, 1, 2, 3, 4, 10].map((n) => computeBackoffDelay(n)), [1500, 3000, 5000, 5000, 5000, 5000]);
  // Every default delay is within the contract range 1.5s..5s.
  for (let attempt = 0; attempt < 20; attempt += 1) {
    const value = computeBackoffDelay(attempt);
    assert.ok(value >= 1500 && value <= 5000, `attempt ${attempt} -> ${value}`);
  }
  assert.equal(computeBackoffDelay(-5), 1500);
  assert.equal(computeBackoffDelay(NaN), 1500);
  assert.equal(computeBackoffDelay(Infinity), 1500);
});

test('computeBackoffDelay: custom base/max are honoured', () => {
  assert.deepEqual([0, 1, 2, 3, 4].map((n) => computeBackoffDelay(n, { baseMs: 10, maxMs: 45 })), [10, 20, 40, 45, 45]);
  assert.deepEqual([0, 1, 2].map((n) => computeBackoffDelay(n, { baseMs: 100, maxMs: 50 })), [100, 100, 100]);
});

test('buildNavigationUrl: loopback URL with wait_ms and always-present, properly encoded ipc', () => {
  const url = new URL(buildNavigationUrl(4321, 20000, HOOK_A));
  assert.equal(url.protocol, 'http:');
  assert.equal(url.hostname, '127.0.0.1');
  assert.equal(url.port, '4321');
  assert.equal(url.pathname, '/v1/editor/navigation');
  assert.deepEqual([...url.searchParams.keys()], ['wait_ms', 'ipc']);
  assert.equal(url.searchParams.get('wait_ms'), '20000');
  assert.equal(url.searchParams.get('ipc'), HOOK_A);

  const emptyIpc = buildNavigationUrl(4321, 20000, '');
  assert.ok(emptyIpc.includes('ipc='));
  const emptyUrl = new URL(emptyIpc);
  assert.equal(emptyUrl.searchParams.has('ipc'), true);
  assert.equal(emptyUrl.searchParams.get('ipc'), '');

  const tricky = '\\\\.\\pipe\\a b&c=d/é';
  assert.equal(new URL(buildNavigationUrl(9, 1, tricky)).searchParams.get('ipc'), tricky);
  // No token or other query parameters are ever added.
  assert.deepEqual([...new URL(buildNavigationUrl(9, 1, '')).searchParams.keys()], ['wait_ms', 'ipc']);
});

test('buildAckUrl: loopback ack endpoint', () => {
  assert.equal(buildAckUrl(4321), 'http://127.0.0.1:4321/v1/navigation/ack');
});

test('defaultSleep: resolves normally and resolves early when aborted, without rejecting', async () => {
  const started = Date.now();
  await defaultSleep(5);
  assert.ok(Date.now() - started >= 0);

  const controller = new AbortController();
  const before = Date.now();
  const sleeping = defaultSleep(60000, controller.signal);
  setTimeout(() => controller.abort(), 10);
  await sleeping; // must resolve (not reject) on abort
  assert.ok(Date.now() - before < 2000, 'aborted sleep should finish promptly');

  const alreadyAborted = new AbortController();
  alreadyAborted.abort();
  const t0 = Date.now();
  await defaultSleep(60000, alreadyAborted.signal);
  assert.ok(Date.now() - t0 < 500);
});

test('createController validates its required dependency and importing extension.js never loads vscode', () => {
  assert.equal(typeof createController, 'function');
  assert.equal(typeof activate, 'function');
  assert.equal(typeof deactivate, 'function');
  assert.throws(() => createController({}), /requires \{ vscode \}/);
  // Calling deactivate before activate is a harmless no-op.
  assert.doesNotThrow(() => deactivate());
  // A tiny smoke test that a controller with a fake vscode can be constructed and disposed.
  const disposed = [];
  const fakeVscode = {
    window: {
      terminals: [],
      onDidChangeActiveTerminal: () => ({ dispose: () => disposed.push('active') }),
      onDidCloseTerminal: () => ({ dispose: () => disposed.push('close') }),
    },
    workspace: {
      getConfiguration: () => ({ get: (_key, fallback) => fallback }),
      onDidChangeConfiguration: () => ({ dispose: () => disposed.push('config') }),
    },
  };
  const controller = createController({ vscode: fakeVscode, env: {}, output: { appendLine() {} } });
  controller.dispose();
  assert.deepEqual(disposed.sort(), ['active', 'close', 'config']);
});

test('delay helper sanity (used by async tests)', async () => {
  const before = Date.now();
  await delay(5);
  assert.ok(Date.now() - before >= 0);
});
