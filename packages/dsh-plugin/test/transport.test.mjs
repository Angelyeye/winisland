// 传输层测试：connection.json 严格校验/mtime 缓存、WinIsland HTTP 客户端各方法的成功与失败语义。
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { join } from 'node:path';
import { randomBytes } from 'node:crypto';
import {
  WinislandClient,
  clearConnectionCache,
  readConnection,
  validateConnection,
} from '../transport.mjs';
import {
  makeTempDir,
  removeDir,
  sleep,
  startMockWinisland,
  waitFor,
  writeConnectionFile,
  writeDescriptor,
} from '../testlib/helpers.mjs';

test('validateConnection 严格校验 v/port/token', () => {
  const token = randomBytes(32).toString('hex');
  assert.deepEqual(validateConnection({ v: 1, port: 1234, token }), { port: 1234, token });
  assert.deepEqual(validateConnection({ v: 1, port: 1, token }), { port: 1, token });
  assert.deepEqual(validateConnection({ v: 1, port: 65535, token }), { port: 65535, token });

  const bad = [
    null, undefined, 'str', 42, [],
    { v: 2, port: 1234, token },
    { v: '1', port: 1234, token },
    { v: 1, port: 0, token },
    { v: 1, port: 65536, token },
    { v: 1, port: 1.5, token },
    { v: 1, port: '1234', token },
    { v: 1, port: 1234, token: token.toUpperCase() },
    { v: 1, port: 1234, token: token.slice(1) },
    { v: 1, port: 1234, token: `${token}0` },
    { v: 1, port: 1234, token: `${token.slice(0, 63)}g` },
    { v: 1, port: 1234, token: ` ${token}` },
    { v: 1, port: 1234, token: 1234 },
    { v: 1, port: 1234 },
  ];
  for (const value of bad) assert.equal(validateConnection(value), null, JSON.stringify(value));
});

test('readConnection：按 mtime/size/ctime 缓存，文件变化后重新读取；无效内容返回 null', async (t) => {
  const dir = await makeTempDir();
  t.after(() => removeDir(dir));
  clearConnectionCache();
  const file = join(dir, 'connection.json');
  const tokenA = randomBytes(32).toString('hex');
  const tokenB = 'b'.repeat(64);

  assert.equal(await readConnection(file), null, '不存在的文件返回 null');
  assert.equal(await readConnection(undefined), null);
  assert.equal(await readConnection(''), null);

  await writeDescriptor(file, { v: 1, pid: 1, port: 41001, token: tokenA, pipe: 'p', started_at: 1, version: 't' });
  assert.deepEqual(await readConnection(file), { port: 41001, token: tokenA });
  assert.deepEqual(await readConnection(file), { port: 41001, token: tokenA }, '命中缓存');

  // 相同字节长度、不同端口的重写：mtime/ctime 变化后必须重新解析。
  await sleep(25);
  await writeDescriptor(file, { v: 1, pid: 2, port: 41002, token: tokenB, pipe: 'p', started_at: 2, version: 't' });
  assert.deepEqual(await readConnection(file), { port: 41002, token: tokenB });

  // 无效 token → null（不抛异常，不返回部分数据）。
  await sleep(25);
  await writeDescriptor(file, { v: 1, pid: 3, port: 41003, token: tokenB.toUpperCase(), pipe: 'p', started_at: 3, version: 't' });
  assert.equal(await readConnection(file), null);

  // 非 JSON → null。
  await sleep(25);
  await writeDescriptor(file, '{not json');
  assert.equal(await readConnection(file), null);

  // 恢复合法后重新可用；useCache:false 也必须读到最新内容。
  await sleep(25);
  await writeDescriptor(file, { v: 1, pid: 4, port: 41004, token: tokenA, pipe: 'p', started_at: 4, version: 't' });
  assert.deepEqual(await readConnection(file, { useCache: false }), { port: 41004, token: tokenA });

  // 文件被删除后缓存失效。
  await removeDir(dir);
  assert.equal(await readConnection(file), null);
});

test('WinislandClient.postEvent：202 成功、422 拒绝、超限不发送、无效连接文件不发送', async (t) => {
  const mock = await startMockWinisland({ rejectEvents: true });
  const dir = await makeTempDir();
  t.after(async () => { await mock.close(); await removeDir(dir); });
  const file = join(dir, 'connection.json');
  await writeConnectionFile(file, mock);
  const client = new WinislandClient({ connectionFile: file, requestTimeoutMs: 800 });
  const event = { v: 1, type: 'event', source: 'dsh', kind: 'turn_end', session_id: 's-1', turn: { outcome: 'completed' } };

  const rejected = await client.postEvent(event);
  assert.equal(rejected.ok, false);
  assert.equal(rejected.status, 422);
  assert.equal(rejected.error, 'rejected');
  assert.equal(mock.eventPosts.length, 1);
  assert.equal(mock.events.length, 0);

  mock.state.rejectEvents = false;
  const accepted = await client.postEvent({ ...event, request_id: 'r-ignored' });
  assert.deepEqual(accepted, { ok: true, status: 202, accepted: true, duplicate: false, request_id: 'r-ignored' });
  assert.equal(mock.events.length, 1);
  assert.equal(mock.authFailures.length, 0);

  // 超过 128 KiB 的 JSON 在客户端直接拒绝，不占用 HTTP 请求。
  const postsBefore = mock.eventPosts.length;
  const huge = { ...event, text: 'x'.repeat(140_000) };
  const tooLarge = await client.postEvent(huge);
  assert.deepEqual(tooLarge, { ok: false, status: 0, error: 'too_large' });
  assert.equal(mock.eventPosts.length, postsBefore);

  // token 不合法的连接文件：一律视为没有连接，不发送。
  await sleep(25);
  await writeDescriptor(file, { v: 1, pid: 1, port: mock.port, token: 'bad', pipe: 'p', started_at: 0, version: 't' });
  const noConnection = await client.postEvent(event);
  assert.equal(noConnection.ok, false);
  assert.equal(noConnection.status, 0);
  assert.equal(mock.eventPosts.length, postsBefore);
});

test('WinislandClient：getDecision 处理 204 超时、200 决策、404/410、非法响应与 cancel', async (t) => {
  const mock = await startMockWinisland({ maxDecisionWaitMs: 25 });
  const dir = await makeTempDir();
  t.after(async () => { await mock.close(); await removeDir(dir); });
  const file = join(dir, 'connection.json');
  await writeConnectionFile(file, mock);
  const client = new WinislandClient({ connectionFile: file, pollWaitMs: 25, pollMarginMs: 500, cancelTimeoutMs: 500 });

  const post = (kind, requestId) => client.postEvent({
    v: 1, type: 'event', source: 'dsh', kind, session_id: 's-1', request_id: requestId,
  });
  assert.equal((await post('approval_request', 'req-1')).ok, true);

  // 204 → timeout（纯超时，不代表失败）。
  const timedOut = await client.getDecision('req-1', { waitMs: 25 });
  assert.deepEqual(timedOut, { kind: 'timeout' });
  assert.equal(mock.decisionPolls.at(-1).waitMs, 25);

  // 200 → decision。
  mock.decide('req-1', { decision: 'allow_once' });
  const decided = await client.getDecision('req-1', { waitMs: 25 });
  assert.equal(decided.kind, 'decision');
  assert.equal(decided.decision.decision, 'allow_once');
  assert.equal(decided.decision.request_id, 'req-1');
  assert.equal(decided.decision.v, 1);
  assert.equal(decided.decision.type, 'decision');

  // 未知 id → 404 → gone。
  assert.deepEqual(await client.getDecision('does-not-exist', { waitMs: 25 }), { kind: 'gone', status: 404 });

  // 请求在长轮询期间被取消/过期 → 410 → gone。
  assert.equal((await post('question', 'req-2')).ok, true);
  const waiting = client.getDecision('req-2', { waitMs: 1_000 });
  await waitFor(() => mock.decisionPolls.some((poll) => poll.id === 'req-2'), { message: 'mock 收到 req-2 长轮询' });
  mock.dropPending('req-2');
  assert.deepEqual(await waiting, { kind: 'gone', status: 410 });

  // cancel：已挂起请求返回 expired:true；再次 cancel 仍 200 但 expired:false（客户端都视为 ok）。
  assert.equal((await post('approval_request', 'req-3')).ok, true);
  assert.equal(await client.cancelRequest('req-3'), true);
  assert.ok(mock.cancels.includes('req-3'));
  assert.ok(!mock.pendingIds.includes('req-3'));
  assert.equal(await client.cancelRequest('req-3'), true);

  // 连接文件缺失时快速失败（不抛异常）。
  await removeDir(dir);
  const offline = await client.getDecision('req-1', { waitMs: 15_000 });
  assert.equal(offline.kind, 'error');
  assert.equal(offline.error, 'no_connection');
});

test('WinislandClient：非法 Decision 响应视为 error（调用方会回退原生）', async (t) => {
  const mock = await startMockWinisland();
  const dir = await makeTempDir();
  t.after(async () => { await mock.close(); await removeDir(dir); });
  const file = join(dir, 'connection.json');
  await writeConnectionFile(file, mock);
  const client = new WinislandClient({ connectionFile: file, pollWaitMs: 20, pollMarginMs: 400 });

  const cases = [
    { v: 1, type: 'decision', request_id: 'wrong-id', decision: 'deny' },
    { v: 1, type: 'decision', request_id: 'bad-1', decision: 'nonsense' },
    { v: 2, type: 'decision', request_id: 'bad-2', decision: 'deny' },
    { v: 1, type: 'decision', request_id: 'bad-3', decision: 'answer', answers: 'not-an-array' },
    { v: 1, type: 'decision', request_id: 'bad-4', decision: 'answer', answers: [{ question_id: 'q1', answer: 42 }] },
  ];
  for (const [index, value] of cases.entries()) {
    const id = index === 0 ? 'bad-0' : value.request_id;
    mock.state.decisions.set(id, value);
    const result = await client.getDecision(id, { waitMs: 20 });
    assert.equal(result.kind, 'error', JSON.stringify(value));
    assert.equal(result.error, 'invalid_decision');
  }
});

test('WinislandClient：getNavigation/ackNavigation 与 AbortSignal 取消长轮询', async (t) => {
  const mock = await startMockWinisland({ maxNavWaitMs: 60, maxDecisionWaitMs: 5_000 });
  const dir = await makeTempDir();
  t.after(async () => { await mock.close(); await removeDir(dir); });
  const file = join(dir, 'connection.json');
  await writeConnectionFile(file, mock);
  const client = new WinislandClient({ connectionFile: file, navPollWaitMs: 60, navPollMarginMs: 500, pollWaitMs: 5_000, pollMarginMs: 500 });

  // 没有导航目标：60ms 后 204 → timeout。
  const started = Date.now();
  assert.deepEqual(await client.getNavigation({ waitMs: 60 }), { kind: 'timeout' });
  assert.ok(Date.now() - started >= 40);
  assert.equal(mock.navPolls.at(-1).waitMs, 60);

  // 有目标：返回并校验 dsh 来源。
  mock.pushNavigation({ id: 'nav-1', session_id: 's-1', created_at: 777 });
  const target = await client.getNavigation({ waitMs: 60 });
  assert.deepEqual(target, {
    kind: 'target',
    target: { id: 'nav-1', session_id: 's-1', agent: 'dsh', created_at: 777 },
  });
  assert.equal(await client.ackNavigation('nav-1'), true);
  assert.deepEqual(mock.navAcks, ['nav-1']);
  assert.equal(mock.authFailures.length, 0);

  // 非 dsh 来源的导航目标被拒绝（防止误领其他 agent 的跳转）。
  mock.state.navigationQueue.push({ id: 'nav-x', session_id: 's-x', agent: 'codex', created_at: 1 });
  const foreign = await client.getNavigation({ waitMs: 20 });
  assert.equal(foreign.kind, 'error');
  assert.equal(foreign.error, 'invalid_navigation');

  // 对外部 AbortSignal 立即响应：中止正在等待的长轮询。
  const queued = await client.postEvent({
    v: 1, type: 'event', source: 'dsh', kind: 'question', session_id: 's-1', request_id: 'never-replied',
  });
  assert.equal(queued.ok, true);
  const ac = new AbortController();
  const pending = client.getDecision('never-replied', { signal: ac.signal, waitMs: 5_000 });
  await waitFor(() => mock.decisionPolls.some((poll) => poll.id === 'never-replied'), { message: 'mock 进入 decision 长轮询' });
  const abortStarted = Date.now();
  ac.abort();
  const aborted = await pending;
  assert.equal(aborted.kind, 'error');
  assert.equal(aborted.error, 'aborted');
  assert.ok(Date.now() - abortStarted < 500, 'abort 应立刻结束客户端长轮询');
});
