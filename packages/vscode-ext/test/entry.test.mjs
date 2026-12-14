// Activation entry point tests: activate(context, injected) / deactivate().
// The real VS Code module is never loaded because `vscode` is injected.
import test from 'node:test';
import assert from 'node:assert/strict';
import path from 'node:path';
import os from 'node:os';
import { mkdtemp, rm } from 'node:fs/promises';
import ext from '../extension.js';
import {
  TOKEN_A,
  HOOK_A,
  createFakeVscode,
  startMockCore,
  writeConnectionFile,
  makeConnection,
  makeTarget,
  waitFor,
  delay,
  assertLogsRedacted,
} from './helpers.mjs';

test('activate() creates the "WinIsland" OutputChannel, wires disposables, polls with injected deps; deactivate() stops and aborts', { timeout: 20000 }, async (t) => {
  const core = await startMockCore({ token: TOKEN_A });
  const dir = await mkdtemp(path.join(os.tmpdir(), 'winisland-entry-'));
  t.after(async () => {
    ext.deactivate();
    await core.close();
    await rm(dir, { recursive: true, force: true });
  });
  const connectionFile = path.join(dir, 'connection.json');
  await writeConnectionFile(connectionFile, makeConnection(core.port, TOKEN_A));

  const fake = createFakeVscode({ enabled: true, connectionFile });
  const terminal = fake.addTerminal({ name: 'app', cwd: 'C:\\work\\app' });
  const env = { LOCALAPPDATA: path.join(dir, 'local'), VSCODE_IPC_HOOK_CLI: HOOK_A };
  const context = { subscriptions: [] };

  const returned = ext.activate(context, {
    vscode: fake.vscode,
    env,
    waitMs: 5000,
    requestTimeoutMs: 5500,
    ackTimeoutMs: 500,
    backoffBaseMs: 12,
    backoffMaxMs: 36,
  });

  assert.equal(typeof returned, 'object');
  assert.equal(typeof returned.dispose, 'function');
  assert.equal(fake.outputChannels.length, 1);
  assert.equal(fake.outputChannels[0].name, 'WinIsland');
  assert.deepEqual(context.subscriptions, [fake.outputChannels[0], returned], 'OutputChannel and controller are registered as Disposables');
  assert.deepEqual(fake.listenerCounts(), { config: 1, active: 1, close: 1 });
  assert.ok(fake.outputLines.some((line) => line.includes('WinIsland extension activated')));
  assert.ok(fake.outputLines.some((line) => line.includes('poller started (start)')));

  core.enqueue(makeTarget({ id: 'nav-via-activate', cwd: 'C:\\work\\app' }));
  await waitFor(() => core.state.acks.length === 1 && fake.outputLines.some((line) => line.includes('acknowledged id=nav-via-activate')), { message: 'ack through activate() and its log line' });
  assert.equal(core.state.acks[0].id, 'nav-via-activate');
  assert.equal(core.state.acks[0].record.tokenHeader, TOKEN_A);
  assert.equal(core.state.polls[0].query.ipc, HOOK_A);
  assert.equal(fake.showCalls.length, 1);
  assert.equal(fake.showCalls[0].terminal, terminal);
  assert.equal(fake.showCalls[0].preserveFocus, false);
  assert.ok(fake.outputLines.some((line) => line.includes('acknowledged id=nav-via-activate')));

  // The loop is now in its next long poll. deactivate() must abort it and remove listeners.
  await waitFor(() => {
    const polls = core.state.polls;
    return polls.length >= 2 && polls[polls.length - 1].responded === null && polls[polls.length - 1].aborted === false;
  }, { message: 'in-flight long poll before deactivate' });
  const inFlight = core.state.polls[core.state.polls.length - 1];

  ext.deactivate();
  await waitFor(() => inFlight.aborted === true, { message: 'poll aborted by deactivate()' });
  assert.deepEqual(fake.listenerCounts(), { config: 0, active: 0, close: 0 });
  const pollsAfterDeactivate = core.state.polls.length;
  await delay(80);
  assert.equal(core.state.polls.length, pollsAfterDeactivate, 'polls continued after deactivate()');
  assert.ok(fake.outputLines.some((line) => line.includes('poller stopped (dispose)')));
  assert.deepEqual(core.state.handlerErrors, []);
  assertLogsRedacted(fake.outputLines, [TOKEN_A]);

  // VS Code disposes context.subscriptions after deactivation; both must be safely disposable.
  assert.doesNotThrow(() => {
    for (const disposable of context.subscriptions) disposable.dispose();
  });
  assert.equal(fake.outputChannels[0].disposed, true);
  assert.doesNotThrow(() => ext.deactivate());
  assert.doesNotThrow(() => returned.dispose());
});

test('activate() respects winisland.enabled=false and starts polling once the setting is turned on', { timeout: 20000 }, async (t) => {
  const core = await startMockCore({ token: TOKEN_A });
  const dir = await mkdtemp(path.join(os.tmpdir(), 'winisland-entry-'));
  t.after(async () => {
    ext.deactivate();
    await core.close();
    await rm(dir, { recursive: true, force: true });
  });
  const connectionFile = path.join(dir, 'connection.json');
  await writeConnectionFile(connectionFile, makeConnection(core.port, TOKEN_A));
  const fake = createFakeVscode({ enabled: false, connectionFile });
  fake.addTerminal({ name: 'app', cwd: 'C:\\work\\app' });
  const context = { subscriptions: [] };

  ext.activate(context, {
    vscode: fake.vscode,
    env: { LOCALAPPDATA: path.join(dir, 'local'), VSCODE_IPC_HOOK_CLI: HOOK_A },
    waitMs: 5000,
    requestTimeoutMs: 5500,
    backoffBaseMs: 12,
    backoffMaxMs: 36,
  });

  await waitFor(() => fake.outputLines.some((line) => line.includes('winisland.enabled is false')), { message: 'disabled log' });
  await delay(50);
  assert.equal(core.state.polls.length, 0);

  core.enqueue(makeTarget({ id: 'nav-after-toggle', cwd: 'C:\\work\\app' }));
  fake.changeConfig({ enabled: true }, ['winisland.enabled']);
  await waitFor(() => core.state.acks.length === 1, { message: 'ack after enabling' });
  assert.equal(core.state.acks[0].id, 'nav-after-toggle');
  assert.equal(fake.showCalls.length, 1);

  // The loop immediately starts its next long poll after the ack. Wait for that
  // request to reach the mock before deactivating, so the assertion below
  // distinguishes "aborted an in-flight poll" from "request still on the wire".
  await waitFor(() => {
    const polls = core.state.polls;
    const last = polls[polls.length - 1];
    return polls.length >= 2 && last && last.responded === null && last.aborted === false;
  }, { message: 'in-flight long poll before deactivate' });
  const inFlight = core.state.polls[core.state.polls.length - 1];

  ext.deactivate();
  await waitFor(() => inFlight.aborted === true, { message: 'in-flight poll aborted by deactivate()' });
  const count = core.state.polls.length;
  await delay(60);
  assert.equal(core.state.polls.length, count, 'polls continued after deactivate()');
  assertLogsRedacted(fake.outputLines, [TOKEN_A]);
});
