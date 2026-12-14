// Integration tests: real local HTTP mock core + fake vscode + the controller.
// Every test uses injected sleep/timings so the suite finishes quickly while
// still exercising real fetch, AbortController and node:http sockets.
import test from 'node:test';
import assert from 'node:assert/strict';
import net from 'node:net';
import path from 'node:path';
import {
  TOKEN_A,
  TOKEN_B,
  HOOK_A,
  HOOK_B,
  captureSleep,
  assertLogsRedacted,
  startMockCore,
  writeConnectionFile,
  makeConnection,
  makeTarget,
  createHarness,
  waitFor,
  delay,
} from './helpers.mjs';

const logsOf = (h) => h.fake.outputLines;
const logText = (h) => h.fake.outputLines.join('\n');

/** Controller options that keep the production default backoff values (1500..5000) but sleep only a few ms. */
function defaultBackoffCapture(recorded) {
  return {
    backoffBaseMs: undefined,
    backoffMaxMs: undefined,
    sleep: captureSleep(recorded, 6),
  };
}

async function getClosedPort() {
  const server = net.createServer();
  await new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', resolve);
  });
  const { port } = server.address();
  await new Promise((resolve) => server.close(resolve));
  return port;
}

// ---------------------------------------------------------------------------
// Happy path + wire contract
// ---------------------------------------------------------------------------

test('200 target: sends token/wait_ms/ipc, shows matching terminal with preserveFocus=false, then acks once', { timeout: 15000 }, async (t) => {
  const events = [];
  const h = await createHarness(t, {
    start: false,
    coreOptions: {
      intercept: async ({ url, res, record }) => {
        // Observe the ack arriving relative to terminal.show() without altering behavior.
        if (record.method === 'POST' && url.pathname === '/v1/navigation/ack') events.push('ack');
        return false;
      },
    },
    controllerOptions: { waitMs: undefined, requestTimeoutMs: undefined },
  });

  h.fake.addTerminal({ name: 'shell', cwd: 'D:\\other' });
  const appTerminal = h.fake.addTerminal({ name: 'zsh', cwd: 'C:\\Work\\App' });
  const originalShow = appTerminal.show;
  appTerminal.show = (preserveFocus) => {
    events.push('show');
    originalShow(preserveFocus);
  };
  h.fake.addTerminal({ name: 'app', cwd: 'E:\\not-this-app' });

  h.core.enqueue(makeTarget({ id: 'nav-happy', session_id: 'sess-happy', agent: 'dsh', cwd: 'c:/work/app/', ipc_hook: HOOK_A }));
  h.controller.start();

  await waitFor(() => h.core.state.acks.length === 1 && logText(h).includes('acknowledged id=nav-happy'), { message: 'navigation ack and its log line' });
  assert.deepEqual(events, ['show', 'ack'], 'terminal.show must happen before the ack is sent');
  assert.equal(h.core.state.delivered.length, 1);
  assert.equal(h.core.state.delivered[0].id, 'nav-happy');

  // ---- GET wire contract ----
  assert.ok(h.core.state.polls.length >= 1);
  const poll = h.core.state.polls[0];
  assert.equal(poll.method, 'GET');
  assert.equal(poll.path, '/v1/editor/navigation');
  assert.equal(poll.query.wait_ms, '20000');
  assert.equal(poll.query.ipc, HOOK_A);
  assert.equal(poll.hasIpcParam, true);
  assert.equal(poll.tokenHeader, TOKEN_A);
  assert.equal(poll.contentType, undefined);
  assert.match(poll.rawUrl, /^\/v1\/editor\/navigation\?wait_ms=20000&ipc=/);
  assert.ok(poll.rawUrl.includes('ipc=%5C%5C.%5Cpipe%5Cwinisland-test-window-a'), 'ipc must be URL-encoded in the query string');
  assert.equal(poll.rawUrl.includes(TOKEN_A), false, 'the token must never appear in the URL');

  // ---- terminal.show contract ----
  assert.equal(h.fake.showCalls.length, 1);
  assert.equal(h.fake.showCalls[0].terminal, appTerminal, 'cwd match must win over name matches');
  assert.equal(h.fake.showCalls[0].preserveFocus, false);

  // ---- POST ack contract ----
  const ack = h.core.state.acks[0];
  assert.equal(ack.record.method, 'POST');
  assert.equal(ack.record.path, '/v1/navigation/ack');
  assert.equal(ack.record.tokenHeader, TOKEN_A);
  assert.match(ack.record.contentType, /^application\/json/);
  assert.deepEqual(ack.body, { id: 'nav-happy' });
  assert.deepEqual(Object.keys(ack.body), ['id']);
  assert.equal(ack.rawBody, '{"id":"nav-happy"}');
  assert.equal(ack.record.rawUrl, '/v1/navigation/ack');

  // ---- logs ----
  const logs = logText(h);
  assert.match(logs, /WinIsland extension activated/);
  assert.match(logs, /poller started \(start\); wait_ms=20000; ipc=set/);
  assert.match(logs, /connected to WinIsland at 127\.0\.0\.1:\d+/);
  assert.match(logs, /matched by cwd/);
  assert.match(logs, /acknowledged id=nav-happy agent=dsh session=sess-happy/);
  assert.equal(logs.includes(TOKEN_A), false, 'token leaked into logs');
  assertLogsRedacted(h.fake.outputLines, [TOKEN_A, TOKEN_B]);
  assert.deepEqual(h.core.state.handlerErrors, []);
});

// ---------------------------------------------------------------------------
// 204 -> immediate next long poll
// ---------------------------------------------------------------------------

test('204: immediately starts the next long poll without backoff, then handles a later target', { timeout: 15000 }, async (t) => {
  const recorded = [];
  const h = await createHarness(t, {
    coreOptions: { mode: 'immediate204' },
    controllerOptions: { sleep: captureSleep(recorded, 6) },
  });
  h.fake.addTerminal({ name: 'app', cwd: 'C:\\work\\app' });

  await waitFor(() => h.core.state.polls.length >= 4, { message: 'several 204 polls' });
  assert.equal(h.core.state.acks.length, 0);
  assert.ok(h.core.state.polls.slice(0, 4).every((poll) => poll.responded === 204));

  h.core.enqueue(makeTarget({ id: 'nav-after-204', cwd: 'C:\\work\\app' }));
  await waitFor(() => h.core.state.acks.length === 1, { message: 'ack after 204 loop' });

  assert.equal(h.core.state.acks[0].id, 'nav-after-204');
  assert.equal(h.fake.showCalls.length, 1);
  assert.equal(h.fake.showCalls[0].preserveFocus, false);
  assert.deepEqual(recorded, [], '204 responses must not trigger backoff sleeps');
  assert.equal(logText(h).includes('retrying in'), false);
  assert.equal(logText(h).includes('poll returned HTTP'), false);
  assert.equal(logText(h).includes('malformed'), false);
  const first200 = h.core.state.polls.find((poll) => poll.responded === 200);
  assert.equal(first200.targetId, 'nav-after-204');
  assertLogsRedacted(h.fake.outputLines, [TOKEN_A]);
});

// ---------------------------------------------------------------------------
// HTTP error statuses -> backoff with default 1.5s..5s schedule -> recover
// ---------------------------------------------------------------------------

test('401/403/404/400/500 responses are retried with exponential backoff and then recover', { timeout: 30000 }, async (t) => {
  for (const status of [400, 401, 403, 404, 500]) {
    await t.test(`HTTP ${status}`, async (t2) => {
      const recorded = [];
      let injected = 0;
      const h = await createHarness(t2, {
        start: false,
        coreOptions: {
          intercept: async ({ req, url, sendJson }) => {
            if (req.method === 'GET' && url.pathname === '/v1/editor/navigation' && injected < 2) {
              injected += 1;
              sendJson(status, { error: 'injected' });
              return true;
            }
            return false;
          },
        },
        controllerOptions: defaultBackoffCapture(recorded),
      });
      h.fake.addTerminal({ name: 'app', cwd: 'C:\\work\\app' });
      h.core.enqueue(makeTarget({ id: `nav-after-${status}`, cwd: 'C:\\work\\app' }));
      h.controller.start();

      await waitFor(() => h.core.state.acks.length === 1, { message: `ack after ${status} responses` });
      assert.equal(h.core.state.acks[0].id, `nav-after-${status}`);
      assert.equal(injected, 2);
      assert.deepEqual(recorded.slice(0, 2), [1500, 3000], `unexpected backoff delays for ${status}: ${recorded}`);
      for (const value of recorded) assert.ok(value >= 1500 && value <= 5000, `backoff ${value} outside 1500..5000`);
      const logs = logText(h);
      assert.ok(logs.includes(`poll returned HTTP ${status}`), `missing status log for ${status}`);
      assert.ok(logs.includes('retrying in 1500 ms'));
      assert.ok(logs.includes('retrying in 3000 ms'));
      assert.equal(logs.includes(TOKEN_A), false);
      assert.equal(h.fake.showCalls.length, 1);
      assertLogsRedacted(h.fake.outputLines, [TOKEN_A]);
    });
  }
});

test('wrong token: every poll gets 401, retries at 1.5s/3s/5s/5s (capped), logs never contain either token', { timeout: 15000 }, async (t) => {
  const recorded = [];
  const h = await createHarness(t, {
    writeConnection: false,
    start: false,
    controllerOptions: defaultBackoffCapture(recorded),
  });
  // The file carries TOKEN_B while the core expects TOKEN_A: simulates a stale connection file.
  await writeConnectionFile(h.connectionFile, makeConnection(h.core.port, TOKEN_B));
  h.fake.addTerminal({ name: 'app', cwd: 'C:\\work\\app' });
  h.controller.start();

  // Unauthorized requests are rejected before the mock registers a long-poll waiter,
  // so count them via rejectedAuth / raw request log rather than state.polls.
  const navigationRequests = () => h.core.state.requests.filter((request) => request.method === 'GET' && request.path === '/v1/editor/navigation');
  await waitFor(() => h.core.state.rejectedAuth >= 5 && recorded.length >= 5, { message: 'five rejected polls and their backoffs' });
  assert.ok(h.core.state.rejectedAuth >= 5);
  assert.ok(navigationRequests().length >= 5);
  assert.equal(h.core.state.polls.length, 0);
  assert.equal(h.core.state.acks.length, 0);
  assert.equal(h.fake.showCalls.length, 0);
  assert.equal(h.core.state.delivered.length, 0);
  assert.deepEqual(recorded.slice(0, 5), [1500, 3000, 5000, 5000, 5000]);
  for (const value of recorded) assert.ok(value >= 1500 && value <= 5000);
  // Every rejected request carried the token from the (stale) connection file and no token in the URL.
  for (const request of navigationRequests()) {
    assert.equal(request.tokenHeader, TOKEN_B);
    assert.equal(request.rawUrl.includes(TOKEN_B), false);
  }

  const logs = logText(h);
  assert.match(logs, /poll returned HTTP 401/);
  assert.match(logs, /retrying in 5000 ms/);
  assert.equal(logs.includes(TOKEN_A), false, 'core token leaked into logs');
  assert.equal(logs.includes(TOKEN_B), false, 'connection token leaked into logs');
  assertLogsRedacted(h.fake.outputLines, [TOKEN_A, TOKEN_B]);

  // dispose() aborts the sleeping retry: no more requests after it.
  h.controller.dispose();
  const countAfterDispose = navigationRequests().length;
  await delay(80);
  assert.equal(navigationRequests().length, countAfterDispose, 'requests continued after dispose');
});

// ---------------------------------------------------------------------------
// connection.json failures -> backoff -> recovery
// ---------------------------------------------------------------------------

test('connection.json missing, malformed, then invalid: backs off, never crashes, recovers once valid', { timeout: 20000 }, async (t) => {
  const recorded = [];
  const h = await createHarness(t, {
    writeConnection: false,
    start: false,
    controllerOptions: defaultBackoffCapture(recorded),
  });
  h.fake.addTerminal({ name: 'app', cwd: 'C:\\work\\app' });
  h.controller.start();

  await waitFor(() => logText(h).includes('connection file read failed (ENOENT)'), { message: 'ENOENT log' });

  // Malformed JSON that embeds the token: the SyntaxError text must be dropped.
  await writeConnectionFileRaw(h.connectionFile, `{"v":1,"port":${h.core.port},"token":"${TOKEN_A}"`);
  await waitFor(() => logText(h).includes('connection file is not valid JSON'), { message: 'invalid JSON log' });

  // Valid JSON but fails the contract (port out of range).
  await writeConnectionFile(h.connectionFile, { v: 1, port: 70000, token: TOKEN_A });
  await waitFor(() => logText(h).includes('connection file rejected: port must be an integer in 1..65535'), { message: 'validation log' });

  // Token with wrong format.
  await writeConnectionFile(h.connectionFile, { v: 1, port: h.core.port, token: 'not-a-token' });
  await waitFor(() => logText(h).includes('connection file rejected: token must be 64 lowercase hexadecimal characters'), { message: 'token validation log' });

  h.core.enqueue(makeTarget({ id: 'nav-after-file-fixes', cwd: 'C:\\work\\app' }));
  await writeConnectionFile(h.connectionFile, makeConnection(h.core.port, TOKEN_A));
  await waitFor(() => h.core.state.acks.length === 1, { message: 'ack after connection file becomes valid' });

  assert.equal(h.core.state.acks[0].id, 'nav-after-file-fixes');
  assert.equal(h.fake.showCalls.length, 1);
  assert.deepEqual(recorded.slice(0, 3), [1500, 3000, 5000]);
  for (const value of recorded) assert.ok(value >= 1500 && value <= 5000);
  const logs = logText(h);
  assert.match(logs, /connection unavailable:/);
  assert.match(logs, /connected to WinIsland at 127\.0\.0\.1:/);
  assert.equal(logs.includes(TOKEN_A), false, 'token from file/log leaked');
  assert.equal(logs.includes('not-a-token'), false, 'raw token value leaked into logs');
  assertLogsRedacted(h.fake.outputLines, [TOKEN_A]);
});

async function writeConnectionFileRaw(filePath, text) {
  const { writeFile } = await import('node:fs/promises');
  await writeFile(filePath, text, 'utf8');
}

test('connection refused (ECONNREFUSED): backs off with default schedule and recovers when connection.json points at the live core', { timeout: 20000 }, async (t) => {
  const recorded = [];
  const h = await createHarness(t, {
    writeConnection: false,
    start: false,
    controllerOptions: defaultBackoffCapture(recorded),
  });
  const closedPort = await getClosedPort();
  await writeConnectionFile(h.connectionFile, makeConnection(closedPort, TOKEN_A));
  h.fake.addTerminal({ name: 'app', cwd: 'C:\\work\\app' });
  h.core.enqueue(makeTarget({ id: 'nav-after-core-up', cwd: 'C:\\work\\app' }));
  h.controller.start();

  await waitFor(() => recorded.length >= 3 && logText(h).includes('poll request failed'), { message: 'ECONNREFUSED retries' });
  const logsBefore = logText(h);
  assert.match(logsBefore, /poll request failed:/);
  assert.ok(logsBefore.includes('ECONNREFUSED'), `expected ECONNREFUSED in logs:\n${logsBefore}`);
  assert.deepEqual(recorded.slice(0, 3), [1500, 3000, 5000]);

  // Core "restarts" on the real mock port: the controller re-reads connection.json every cycle.
  await writeConnectionFile(h.connectionFile, makeConnection(h.core.port, TOKEN_A));
  await waitFor(() => h.core.state.acks.length === 1, { message: 'ack after reconnecting to live port' });
  assert.equal(h.core.state.acks[0].id, 'nav-after-core-up');
  assert.equal(h.fake.showCalls.length, 1);
  for (const value of recorded) assert.ok(value >= 1500 && value <= 5000);
  assert.equal(logText(h).includes(TOKEN_A), false);
  assertLogsRedacted(h.fake.outputLines, [TOKEN_A]);
});

// ---------------------------------------------------------------------------
// Timeouts / malformed 200 responses
// ---------------------------------------------------------------------------

test('a hung poll is aborted after requestTimeoutMs, logged as a timeout, and retried', { timeout: 15000 }, async (t) => {
  let hungPolls = 0;
  const h = await createHarness(t, {
    start: false,
    coreOptions: {
      intercept: async ({ req, url }) => {
        if (req.method === 'GET' && url.pathname === '/v1/editor/navigation' && hungPolls === 0) {
          hungPolls += 1;
          return true; // never respond: the client must time out and abort
        }
        return false;
      },
    },
    controllerOptions: { waitMs: 50, requestTimeoutMs: 120, ackTimeoutMs: 300 },
  });
  h.fake.addTerminal({ name: 'app', cwd: 'C:\\work\\app' });
  h.core.enqueue(makeTarget({ id: 'nav-after-timeout', cwd: 'C:\\work\\app' }));
  h.controller.start();

  await waitFor(() => h.core.state.acks.length === 1, { message: 'ack after timeout recovery' });
  assert.equal(hungPolls, 1);
  // The intercepted (hanging) request never reaches the mock's normal poll registry;
  // the registered poll is the successful retry after the timeout.
  assert.ok(h.core.state.requests.filter((request) => request.method === 'GET' && request.path === '/v1/editor/navigation').length >= 2, 'expected at least the timed-out request and a successful retry');
  assert.ok(h.core.state.polls.length >= 1);
  assert.equal(h.core.state.polls[0].responded, 200);
  assert.equal(h.core.state.acks[0].id, 'nav-after-timeout');
  assert.equal(h.fake.showCalls.length, 1);
  const logs = logText(h);
  assert.match(logs, /poll request failed: \[ETIMEDOUT\] request timed out after 120 ms/);
  assert.match(logs, /retrying in \d+ ms/);
  assert.equal(logs.includes(TOKEN_A), false);
});

test('malformed or incomplete 200 targets are logged and retried with backoff; the next valid target is handled', { timeout: 15000 }, async (t) => {
  let injected = 0;
  const recorded = [];
  const h = await createHarness(t, {
    start: false,
    coreOptions: {
      intercept: async ({ req, url, sendText, sendJson }) => {
        if (req.method === 'GET' && url.pathname === '/v1/editor/navigation' && injected < 2) {
          injected += 1;
          if (injected === 1) sendText(200, '{"id": broken');
          else sendJson(200, { session_id: 'missing-id', agent: 'dsh' });
          return true;
        }
        return false;
      },
    },
    controllerOptions: defaultBackoffCapture(recorded),
  });
  h.fake.addTerminal({ name: 'app', cwd: 'C:\\work\\app' });
  h.core.enqueue(makeTarget({ id: 'nav-after-malformed', cwd: 'C:\\work\\app' }));
  h.controller.start();

  await waitFor(() => h.core.state.acks.length === 1, { message: 'ack after malformed targets' });
  assert.equal(injected, 2);
  assert.equal(h.core.state.acks[0].id, 'nav-after-malformed');
  assert.equal(h.fake.showCalls.length, 1);
  assert.deepEqual(recorded.slice(0, 2), [1500, 3000]);
  const logs = logText(h);
  assert.match(logs, /ignoring malformed navigation target: target is not valid JSON/);
  assert.match(logs, /ignoring malformed navigation target: target\.id is missing or empty/);
  assert.equal(logs.includes('"session_id":"missing-id"'), false, 'raw target body should not be logged');
  assertLogsRedacted(h.fake.outputLines, [TOKEN_A]);
});

// ---------------------------------------------------------------------------
// No terminal / show() failure / ack failure policies
// ---------------------------------------------------------------------------

test('no terminal: logs it, does NOT call show, still acks the target, and keeps polling for the next target', { timeout: 15000 }, async (t) => {
  const h = await createHarness(t, { start: false });
  h.core.enqueue(makeTarget({ id: 'nav-no-terminal', cwd: 'C:\\work\\app' }));
  h.controller.start();

  await waitFor(() => h.core.state.acks.length === 1 && logText(h).includes('acknowledged id=nav-no-terminal'), { message: 'ack with no terminals and its log line' });
  assert.equal(h.core.state.acks[0].id, 'nav-no-terminal');
  assert.equal(h.fake.showCalls.length, 0);
  let logs = logText(h);
  assert.match(logs, /no terminal available for id=nav-no-terminal .*\(terminals=0\); acknowledging target without switching/);
  assert.match(logs, /acknowledged id=nav-no-terminal/);

  // The loop continues: once a terminal exists, the next target is shown.
  const terminal = h.fake.addTerminal({ name: 'app', cwd: 'C:\\work\\app' });
  h.core.enqueue(makeTarget({ id: 'nav-with-terminal', cwd: 'C:\\work\\app' }));
  await waitFor(() => h.core.state.acks.length === 2, { message: 'ack for second target' });
  assert.equal(h.core.state.acks[1].id, 'nav-with-terminal');
  assert.equal(h.fake.showCalls.length, 1);
  assert.equal(h.fake.showCalls[0].terminal, terminal);
  assert.equal(h.fake.showCalls[0].preserveFocus, false);
  logs = logText(h);
  assert.match(logs, /target id=nav-with-terminal .* -> terminal "app" \(matched by cwd\)/);
  assertLogsRedacted(h.fake.outputLines, [TOKEN_A]);
});

test('terminal.show(false) throwing: logged, target still acked, polling continues', { timeout: 15000 }, async (t) => {
  const h = await createHarness(t, { start: false });
  const broken = h.fake.addTerminal({ name: 'broken-terminal', cwd: 'C:\\work\\app', showError: new Error('terminal was disposed') });
  h.core.enqueue(makeTarget({ id: 'nav-show-throws', cwd: 'C:\\work\\app' }));
  h.controller.start();

  await waitFor(() => h.core.state.acks.length === 1 && logText(h).includes('acknowledged id=nav-show-throws'), { message: 'ack after show() threw and its log line' });
  assert.equal(h.core.state.acks[0].id, 'nav-show-throws');
  assert.equal(h.fake.showCalls.length, 1);
  assert.equal(h.fake.showCalls[0].terminal, broken);
  let logs = logText(h);
  assert.match(logs, /terminal\.show\(false\) failed for "broken-terminal": terminal was disposed; acknowledging target anyway/);
  assert.match(logs, /acknowledged id=nav-show-throws/);
  assert.equal(h.core.state.handlerErrors.length, 0);

  // Polling continues: after the broken terminal disappears, a healthy terminal handles the next target.
  h.fake.removeTerminal(broken);
  const healthy = h.fake.addTerminal({ name: 'healthy', cwd: 'C:\\work\\app' });
  h.core.enqueue(makeTarget({ id: 'nav-after-show-failure', cwd: 'C:\\work\\app' }));
  await waitFor(() => h.core.state.acks.length === 2, { message: 'ack for next target' });
  assert.equal(h.fake.showCalls.length, 2);
  assert.equal(h.fake.showCalls[1].terminal, healthy);
  logs = logText(h);
  assert.match(logs, /acknowledged id=nav-after-show-failure/);
  assertLogsRedacted(h.fake.outputLines, [TOKEN_A]);
});

test('ack returning HTTP 500: logged, not retried for the same target (no duplicate show), next target is still handled', { timeout: 15000 }, async (t) => {
  let ackAttempts = 0;
  const h = await createHarness(t, {
    start: false,
    coreOptions: {
      intercept: async ({ req, url, sendJson }) => {
        if (req.method === 'POST' && url.pathname === '/v1/navigation/ack') {
          ackAttempts += 1;
          if (ackAttempts === 1) {
            sendJson(500, { error: 'injected ack failure' });
            return true;
          }
        }
        return false;
      },
    },
  });
  const terminal = h.fake.addTerminal({ name: 'app', cwd: 'C:\\work\\app' });
  h.core.enqueue(makeTarget({ id: 'nav-ack-500', cwd: 'C:\\work\\app' }));
  h.controller.start();

  await waitFor(() => ackAttempts === 1 && logText(h).includes('returned HTTP 500'), { message: 'logged ack 500' });
  assert.match(logText(h), /ack for id=nav-ack-500 .* returned HTTP 500/);
  assert.equal(h.fake.showCalls.length, 1);
  assert.equal(h.core.state.acks.length, 0);

  h.core.enqueue(makeTarget({ id: 'nav-after-ack-500', cwd: 'C:\\work\\app' }));
  await waitFor(() => h.core.state.acks.length === 1 && logText(h).includes('acknowledged id=nav-after-ack-500'), { message: 'second target acked and its log line' });
  assert.equal(h.core.state.acks[0].id, 'nav-after-ack-500');
  assert.equal(h.fake.showCalls.length, 2, 'first target must be shown once and not replayed');
  assert.equal(h.fake.showCalls[1].terminal, terminal);
  const logs = logText(h);
  assert.match(logs, /acknowledged id=nav-after-ack-500/);
  assert.equal(logs.includes(TOKEN_A), false);
  assertLogsRedacted(h.fake.outputLines, [TOKEN_A]);
});

test('ack transport failure / timeout: logged, loop keeps polling, next target is handled', { timeout: 15000 }, async (t) => {
  let ackAttempts = 0;
  const h = await createHarness(t, {
    start: false,
    coreOptions: {
      intercept: async ({ req, url, res }) => {
        if (req.method === 'POST' && url.pathname === '/v1/navigation/ack') {
          ackAttempts += 1;
          if (ackAttempts === 1) {
            res.destroy(); // abrupt socket close -> fetch rejects
            return true;
          }
          if (ackAttempts === 2) {
            return true; // never answer -> ack timeout
          }
        }
        return false;
      },
    },
    controllerOptions: { ackTimeoutMs: 120 },
  });
  h.fake.addTerminal({ name: 'app', cwd: 'C:\\work\\app' });
  h.core.enqueue(makeTarget({ id: 'nav-ack-socket-closed', cwd: 'C:\\work\\app' }));
  h.controller.start();

  await waitFor(() => logText(h).includes('ack request failed for id=nav-ack-socket-closed'), { message: 'logged ack transport failure' });

  h.core.enqueue(makeTarget({ id: 'nav-ack-timeout', cwd: 'C:\\work\\app' }));
  await waitFor(() => logText(h).includes('ack request failed for id=nav-ack-timeout'), { message: 'logged ack timeout' });
  assert.match(logText(h), /ack request failed for id=nav-ack-timeout .*: \[ETIMEDOUT\] request timed out after 120 ms/);
  assert.equal(ackAttempts, 2);

  h.core.enqueue(makeTarget({ id: 'nav-ack-finally-ok', cwd: 'C:\\work\\app' }));
  await waitFor(() => h.core.state.acks.length === 1 && logText(h).includes('acknowledged id=nav-ack-finally-ok'), { message: 'third target acked and its log line' });
  assert.equal(h.core.state.acks[0].id, 'nav-ack-finally-ok');
  assert.equal(h.fake.showCalls.length, 3);
  assert.equal(ackAttempts, 3);
  assert.match(logText(h), /acknowledged id=nav-ack-finally-ok/);
  assert.equal(h.fake.showCalls.filter((call) => call.terminal).length, 3);
  assertLogsRedacted(h.fake.outputLines, [TOKEN_A]);
});

// ---------------------------------------------------------------------------
// Settings: enabled toggle, unrelated changes, connectionFile switch
// ---------------------------------------------------------------------------

test('winisland.enabled toggles polling: false aborts in-flight poll and stops; true resumes; unrelated settings do not restart', { timeout: 20000 }, async (t) => {
  const h = await createHarness(t, { start: false, settings: { enabled: false } });
  h.fake.addTerminal({ name: 'app', cwd: 'C:\\work\\app' });
  h.controller.start();

  await waitFor(() => logText(h).includes('winisland.enabled is false; not polling'), { message: 'disabled log at start' });
  await delay(50);
  assert.equal(h.core.state.polls.length, 0, 'disabled extension must not poll');

  // Enable -> polls + handles a target.
  h.core.enqueue(makeTarget({ id: 'nav-enabled-1', cwd: 'C:\\work\\app' }));
  h.fake.changeConfig({ enabled: true }, ['winisland.enabled']);
  await waitFor(() => h.core.state.acks.length === 1, { message: 'ack after enabling' });
  assert.equal(h.core.state.acks[0].id, 'nav-enabled-1');

  // Wait for the next long poll to be in flight; an unrelated config change must not restart it.
  await waitFor(() => {
    const last = h.core.state.polls[h.core.state.polls.length - 1];
    return h.core.state.polls.length >= 2 && last && last.responded === null && !last.aborted;
  }, { message: 'second long poll in flight' });
  const pollsBeforeUnrelated = h.core.state.polls.length;
  h.fake.fireConfigChange(['editor.tabSize']);
  await delay(40);
  assert.equal(h.core.state.polls.length, pollsBeforeUnrelated, 'unrelated setting change restarted the poller');
  assert.equal(logText(h).includes('settings changed; restarting poller'), false);

  // Disable while a long poll is in flight: it must be aborted and no further polls made.
  const inFlight = h.core.state.polls[h.core.state.polls.length - 1];
  h.fake.changeConfig({ enabled: false }, ['winisland.enabled']);
  await waitFor(() => inFlight.aborted === true, { message: 'in-flight poll aborted on disable' });
  await waitFor(() => logText(h).includes('winisland.enabled is false; polling stopped'), { message: 'disabled log' });
  const countAtDisable = h.core.state.polls.length;
  await delay(80);
  assert.equal(h.core.state.polls.length, countAtDisable, 'polls continued while disabled');
  assert.equal(h.core.state.acks.length, 1);
  assert.equal(h.fake.showCalls.length, 1);

  // Re-enable -> new target is delivered.
  h.core.enqueue(makeTarget({ id: 'nav-enabled-2', cwd: 'C:\\work\\app' }));
  h.fake.changeConfig({ enabled: true }, ['winisland.enabled']);
  await waitFor(() => h.core.state.acks.length === 2, { message: 'ack after re-enabling' });
  assert.equal(h.core.state.acks[1].id, 'nav-enabled-2');
  assert.equal(h.fake.showCalls.length, 2);
  const logs = logText(h);
  assert.match(logs, /poller stopped \(disabled\)/);
  assert.match(logs, /poller started \(configuration changed\)/);
  assertLogsRedacted(h.fake.outputLines, [TOKEN_A]);
});

test('changing winisland.connectionFile aborts the old loop and polls the new core/token', { timeout: 20000 }, async (t) => {
  const h = await createHarness(t, { start: false });
  const coreB = await startMockCore({ token: TOKEN_B });
  t.after(() => coreB.close());
  const fileB = path.join(h.dir, 'connection-b.json');
  await writeConnectionFile(fileB, makeConnection(coreB.port, TOKEN_B));

  h.fake.addTerminal({ name: 'app', cwd: 'C:\\work\\app' });
  h.core.enqueue(makeTarget({ id: 'nav-on-core-a', cwd: 'C:\\work\\app' }));
  h.controller.start();
  await waitFor(() => h.core.state.acks.length === 1, { message: 'ack on core A' });
  assert.equal(h.core.state.acks[0].id, 'nav-on-core-a');
  assert.equal(h.core.state.acks[0].record.tokenHeader, TOKEN_A);

  // Wait until the next long poll against core A is in flight.
  await waitFor(() => {
    const last = h.core.state.polls[h.core.state.polls.length - 1];
    return h.core.state.polls.length >= 2 && last && last.responded === null && !last.aborted;
  }, { message: 'in-flight poll on core A' });

  // Point the setting at core B's connection file.
  h.fake.changeConfig({ connectionFile: fileB }, ['winisland.connectionFile']);
  await waitFor(() => coreB.state.polls.length >= 1, { message: 'poll on core B' });
  await waitFor(() => h.core.state.polls.some((poll) => poll.responded === null && poll.aborted === true), { message: 'old core A poll aborted' });

  const pollsOnAAfterSwitch = h.core.state.polls.length;
  coreB.enqueue(makeTarget({ id: 'nav-on-core-b', cwd: 'C:\\work\\app' }));
  await waitFor(() => coreB.state.acks.length === 1, { message: 'ack on core B' });
  assert.equal(coreB.state.acks[0].id, 'nav-on-core-b');
  assert.equal(coreB.state.acks[0].record.tokenHeader, TOKEN_B);
  assert.equal(coreB.state.polls[0].tokenHeader, TOKEN_B);
  assert.equal(coreB.state.polls[0].query.ipc, HOOK_A);
  await delay(60);
  assert.equal(h.core.state.polls.length, pollsOnAAfterSwitch, 'polls continued against old core A after switching connectionFile');
  assert.equal(h.core.state.acks.length, 1);
  assert.equal(h.fake.showCalls.length, 2);
  assert.equal(h.fake.showCalls[1].preserveFocus, false);

  const logs = logText(h);
  assert.match(logs, /WinIsland settings changed; restarting poller/);
  assert.match(logs, /poller stopped \(restart\)/);
  assert.equal(logs.includes(TOKEN_A), false);
  assert.equal(logs.includes(TOKEN_B), false);
  assertLogsRedacted(h.fake.outputLines, [TOKEN_A, TOKEN_B]);
});

// ---------------------------------------------------------------------------
// dispose / subscriptions
// ---------------------------------------------------------------------------

test('dispose aborts the in-flight long poll, stops all requests, removes listeners, and is idempotent', { timeout: 15000 }, async (t) => {
  const h = await createHarness(t, { start: false });
  h.controller.start();
  await waitFor(() => h.core.state.polls.length >= 1 && h.core.state.polls[0].responded === null, { message: 'in-flight poll' });
  assert.deepEqual(h.fake.listenerCounts(), { config: 1, active: 1, close: 1 });

  h.controller.dispose();
  await waitFor(() => h.core.state.polls[0].aborted === true, { message: 'poll aborted on dispose' });
  assert.deepEqual(h.fake.listenerCounts(), { config: 0, active: 0, close: 0 });
  const count = h.core.state.polls.length;
  await delay(80);
  assert.equal(h.core.state.polls.length, count, 'polls continued after dispose');
  const logs = logText(h);
  assert.match(logs, /poller stopped \(dispose\)/);

  // Further calls are harmless no-ops.
  assert.doesNotThrow(() => h.controller.dispose());
  assert.doesNotThrow(() => h.controller.start());
  assert.doesNotThrow(() => h.fake.fireConfigChange(['winisland']));
  await delay(40);
  assert.equal(h.core.state.polls.length, count, 'disposed controller must stay inert');
  assertLogsRedacted(h.fake.outputLines, [TOKEN_A]);
});

// ---------------------------------------------------------------------------
// Multi-window / IPC routing, empty IPC, default connection path
// ---------------------------------------------------------------------------

test('two windows: each poll carries its own VSCODE_IPC_HOOK_CLI and each target is revealed only in the matching window', { timeout: 20000 }, async (t) => {
  const core = await startMockCore({ token: TOKEN_A });
  const hA = await createHarness(t, { core, env: { VSCODE_IPC_HOOK_CLI: HOOK_A } });
  const hB = await createHarness(t, { core, env: { VSCODE_IPC_HOOK_CLI: HOOK_B } });
  t.after(() => core.close());

  const termA = hA.fake.addTerminal({ name: 'app-a', cwd: 'C:\\work\\app' });
  const termB = hB.fake.addTerminal({ name: 'app-b', cwd: 'C:\\work\\app' });

  await waitFor(() => core.state.waiters.size >= 2, { message: 'both windows long-polling' });
  const pollsA = core.state.polls.filter((poll) => poll.ipc === HOOK_A);
  const pollsB = core.state.polls.filter((poll) => poll.ipc === HOOK_B);
  assert.ok(pollsA.length >= 1 && pollsB.length >= 1);
  for (const poll of [...pollsA, ...pollsB]) {
    assert.equal(poll.hasIpcParam, true);
    assert.equal(poll.tokenHeader, TOKEN_A);
  }

  // Target owned by window B: the mock core routes it to B's long poll only,
  // so only B shows its terminal and acks. Window A sees nothing at all.
  core.enqueue(makeTarget({ id: 'nav-for-b', cwd: 'C:\\work\\app', ipc_hook: HOOK_B }));
  await waitFor(() => core.state.acks.length === 1, { message: 'ack from window B' });
  await delay(50);
  assert.equal(core.state.acks[0].id, 'nav-for-b');
  assert.equal(core.state.acks.length, 1);
  assert.equal(hB.fake.showCalls.length, 1);
  assert.equal(hB.fake.showCalls[0].terminal, termB);
  assert.equal(hB.fake.showCalls[0].preserveFocus, false);
  assert.equal(hA.fake.showCalls.length, 0, 'window A must not reveal B target');
  assert.equal(logText(hA).includes('nav-for-b'), false, 'window A must not even see the target meant for B');

  // Target owned by window A: only A handles it.
  core.enqueue(makeTarget({ id: 'nav-for-a', cwd: 'C:\\work\\app', ipc_hook: HOOK_A }));
  await waitFor(() => core.state.acks.length === 2, { message: 'ack from window A' });
  await delay(50);
  assert.equal(core.state.acks[1].id, 'nav-for-a');
  assert.equal(core.state.acks.length, 2);
  assert.equal(hA.fake.showCalls.length, 1);
  assert.equal(hA.fake.showCalls[0].terminal, termA);
  assert.equal(hA.fake.showCalls[0].preserveFocus, false);
  assert.equal(hB.fake.showCalls.length, 1, 'window B must not show A target');
  assert.equal(logText(hB).includes('nav-for-a'), false, 'window B must not see the target meant for A');
  assertLogsRedacted(hA.fake.outputLines, [TOKEN_A]);
  assertLogsRedacted(hB.fake.outputLines, [TOKEN_A]);
});

test('missing VSCODE_IPC_HOOK_CLI: still sends the ipc query parameter, as an empty string', { timeout: 15000 }, async (t) => {
  const h = await createHarness(t, { start: false, env: { VSCODE_IPC_HOOK_CLI: undefined } });
  h.fake.addTerminal({ name: 'app', cwd: 'C:\\work\\app' });
  h.core.enqueue(makeTarget({ id: 'nav-empty-ipc', cwd: 'C:\\work\\app' }));
  h.controller.start();
  await waitFor(() => h.core.state.acks.length === 1, { message: 'ack with empty ipc' });
  const poll = h.core.state.polls[0];
  assert.equal(poll.hasIpcParam, true);
  assert.equal(poll.query.ipc, '');
  assert.ok(poll.rawUrl.endsWith('&ipc='), `expected raw URL to end with &ipc=, got ${poll.rawUrl}`);
  assert.match(logText(h), /poller started \(start\); wait_ms=\d+; ipc=empty/);
  assert.equal(h.fake.showCalls.length, 1);
});

test('empty winisland.connectionFile uses %LOCALAPPDATA%\\WinIslandData\\connection.json from the injected env', { timeout: 15000 }, async (t) => {
  const h = await createHarness(t, { start: false, connectionAtDefault: true });
  h.fake.addTerminal({ name: 'app', cwd: 'C:\\work\\app' });
  h.core.enqueue(makeTarget({ id: 'nav-default-path', cwd: 'C:\\work\\app' }));
  h.controller.start();
  await waitFor(() => h.core.state.acks.length === 1, { message: 'ack via default connection path' });
  assert.equal(h.core.state.acks[0].id, 'nav-default-path');
  assert.equal(h.fake.showCalls.length, 1);
  assert.equal(h.connectionFile, path.join(h.localAppData, 'WinIslandData', 'connection.json'));
  assert.ok(logText(h).includes(`connectionFile="${h.defaultConnectionFile}"`));
  assertLogsRedacted(h.fake.outputLines, [TOKEN_A]);
});
