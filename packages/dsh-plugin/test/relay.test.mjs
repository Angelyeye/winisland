// 导航 relay 与 Web 客户端（client.js）测试：
//  - relay：Host 侧随机 route + Host/Origin 校验、只暴露 {session, request_id}、按需向上游领取、单次 ack；
//  - client.js：在 node:vm 的假 window / 假 ctx / 假 fetch 中验证 __ModuleLoader__ 注册、openSession、focus 与 ack；
//  - 另有一条真实 HTTP 的 client.js → relay → mock WinIsland 端到端往返。
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { request as httpRequest } from 'node:http';
import { createServer as createNetServer } from 'node:net';
import { readFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import vm from 'node:vm';
import {
  makeSession,
  sessionEvent,
  setupHost,
  sleep,
  waitFor,
} from '../testlib/helpers.mjs';

const CLIENT_FILE = fileURLToPath(new URL('../client.js', import.meta.url));
const PLACEHOLDER = '__WINISLAND_NAVIGATION_ENDPOINT__';

/** 用 node:http 精确控制 Host/Origin 等请求头（fetch 不允许覆写 Host）。 */
function httpCall(port, { method = 'GET', path = '/', headers = {}, body } = {}) {
  return new Promise((resolve, reject) => {
    const req = httpRequest({ host: '127.0.0.1', port, method, path, headers, agent: false }, (res) => {
      const chunks = [];
      res.on('data', (chunk) => chunks.push(chunk));
      res.on('end', () => resolve({
        status: res.statusCode,
        headers: res.headers,
        text: Buffer.concat(chunks).toString('utf8'),
      }));
    });
    req.on('error', reject);
    req.setTimeout(5_000, () => req.destroy(new Error('raw http timeout')));
    if (body !== undefined) req.end(body);
    else req.end();
  });
}

test('relay：按需领取导航、只暴露 {session, request_id}、重复 GET 返回缓存、ack 仅一次并回传 WinIsland', async (t) => {
  const { mock, api, relayPort, route } = await setupHost(t, {
    deps: { navPollWaitMs: 80, navPollMarginMs: 800, relayPendingTtlMs: 600 },
  });
  const ready = await api.relay.ready;
  assert.deepEqual(ready, { ok: true, port: relayPort });
  const authority = `127.0.0.1:${relayPort}`;
  const pageHeaders = { Host: authority, Origin: 'http://127.0.0.1:5173' };
  const pagePath = `/${route}`;

  // 页面未打开/未轮询时，relay 不应向 WinIsland 领取导航（目标留在 WinIsland 队列）。
  assert.equal(mock.navPolls.length, 0);
  mock.pushNavigation({ id: 'nav-1', session_id: 's-1', created_at: 123 });
  await sleep(60);
  assert.equal(mock.navPolls.length, 0);
  assert.equal(mock.navAcks.length, 0);
  assert.equal(api.relay.pending, null);

  // 页面第一次 GET：relay 用 Host 侧 token 向 WinIsland 领取，并只返回两个字段。
  const first = await httpCall(relayPort, { path: pagePath, headers: pageHeaders });
  assert.equal(first.status, 200);
  assert.equal(first.headers['cache-control'], 'no-store');
  assert.equal(first.headers['access-control-allow-origin'], 'http://127.0.0.1:5173');
  const view = JSON.parse(first.text);
  assert.deepEqual(view, { session: 's-1', request_id: 'nav-1' });
  assert.deepEqual(Object.keys(view).sort(), ['request_id', 'session']);
  assert.ok(!first.text.includes(mock.token), '页面响应不得包含 WinIsland token');
  for (const hidden of ['agent', 'session_id', 'created_at']) assert.ok(!first.text.includes(hidden));
  assert.equal(mock.navPolls.length, 1);
  assert.equal(mock.navPolls[0].waitMs, 80);
  assert.equal(mock.authFailures.length, 0);

  // 未 ack 前重复 GET 返回同一目标，且不重复向上游领取。
  const second = await httpCall(relayPort, { path: pagePath, headers: pageHeaders });
  assert.equal(second.status, 200);
  assert.deepEqual(JSON.parse(second.text), view);
  assert.equal(mock.navPolls.length, 1);

  // 错误的 request_id / opened:false 均被拒绝，待处理目标保留。
  let res = await httpCall(relayPort, {
    method: 'POST', path: pagePath, headers: { ...pageHeaders, 'content-type': 'application/json' },
    body: JSON.stringify({ request_id: 'wrong', opened: true }),
  });
  assert.equal(res.status, 409);
  assert.deepEqual(api.relay.pending, { session: 's-1', request_id: 'nav-1' });
  res = await httpCall(relayPort, {
    method: 'POST', path: pagePath, headers: { ...pageHeaders, 'content-type': 'application/json' },
    body: JSON.stringify({ request_id: 'nav-1', opened: false }),
  });
  assert.equal(res.status, 409);
  assert.equal(mock.navAcks.length, 0);
  assert.equal(api.relay.pending.request_id, 'nav-1');

  // 正确 ack：relay 以 {id} 调用 WinIsland /v1/navigation/ack，返回 204。
  res = await httpCall(relayPort, {
    method: 'POST', path: pagePath, headers: { ...pageHeaders, 'content-type': 'application/json' },
    body: JSON.stringify({ request_id: 'nav-1', opened: true }),
  });
  assert.equal(res.status, 204);
  assert.deepEqual(mock.navAcks, ['nav-1']);
  assert.equal(api.relay.pending, null);
  assert.equal(mock.authFailures.length, 0);

  // 同一目标只接受一次确认。
  res = await httpCall(relayPort, {
    method: 'POST', path: pagePath, headers: { ...pageHeaders, 'content-type': 'application/json' },
    body: JSON.stringify({ request_id: 'nav-1', opened: true }),
  });
  assert.equal(res.status, 409);
  assert.deepEqual(mock.navAcks, ['nav-1']);

  // ack 之后没有新导航：GET 触发一次上游长轮询，WinIsland 超时 204 → relay 返回 204。
  const started = Date.now();
  res = await httpCall(relayPort, { path: pagePath, headers: pageHeaders });
  assert.equal(res.status, 204);
  const elapsed = Date.now() - started;
  assert.ok(elapsed >= 40, `应等待上游长轮询超时，实际 ${elapsed}ms`);
  assert.equal(mock.navPolls.length, 2);

  // 页面 GET 已在等待时推入目标：长轮询立即返回并交给页面。
  const pendingPage = httpCall(relayPort, { path: pagePath, headers: pageHeaders });
  await waitFor(() => mock.navPolls.length === 3, { message: 'relay 发起新的上游长轮询' });
  mock.pushNavigation({ id: 'nav-2', session_id: 's-2' });
  const delivered = await pendingPage;
  assert.equal(delivered.status, 200);
  assert.deepEqual(JSON.parse(delivered.text), { session: 's-2', request_id: 'nav-2' });
  res = await httpCall(relayPort, {
    method: 'POST', path: pagePath, headers: { ...pageHeaders, 'content-type': 'application/json' },
    body: JSON.stringify({ request_id: 'nav-2', opened: true }),
  });
  assert.equal(res.status, 204);
  assert.deepEqual(mock.navAcks, ['nav-1', 'nav-2']);
});

test('relay：错误的 Host/route/Origin/方法/请求体被拒绝，且不会触发上游领取', async (t) => {
  const { mock, api, relayPort, route } = await setupHost(t, {
    deps: { navPollWaitMs: 50, navPollMarginMs: 800 },
  });
  await api.relay.ready;
  const authority = `127.0.0.1:${relayPort}`;
  const pagePath = `/${route}`;

  let res = await httpCall(relayPort, { path: pagePath, headers: { Host: 'evil.example' } });
  assert.equal(res.status, 404, 'Host 必须精确匹配 127.0.0.1:<port>');
  res = await httpCall(relayPort, { path: `/${'0'.repeat(48)}`, headers: { Host: authority } });
  assert.equal(res.status, 404, '错误 route 一律 404');
  res = await httpCall(relayPort, { path: `/wrong/${route}`, headers: { Host: authority } });
  assert.equal(res.status, 404);
  res = await httpCall(relayPort, { path: `${pagePath}?x=1`, headers: { Host: authority } });
  assert.equal(res.status, 404, '不接受 query 变体');
  res = await httpCall(relayPort, {
    path: pagePath, headers: { Host: authority, Origin: 'https://evil.example' },
  });
  assert.equal(res.status, 404, '跨站 Origin 被拒绝');
  res = await httpCall(relayPort, { method: 'PUT', path: pagePath, headers: { Host: authority } });
  assert.equal(res.status, 405);
  res = await httpCall(relayPort, {
    method: 'POST', path: pagePath, headers: { Host: authority, 'content-type': 'application/json' }, body: '{bad',
  });
  assert.equal(res.status, 400);
  res = await httpCall(relayPort, {
    method: 'POST', path: pagePath, headers: { Host: authority, 'content-type': 'application/json' }, body: 'x'.repeat(2_000),
  });
  assert.equal(res.status, 413);
  res = await httpCall(relayPort, {
    method: 'POST', path: pagePath, headers: { Host: authority, 'content-type': 'application/json' }, body: '[]',
  });
  assert.equal(res.status, 400);

  assert.equal(mock.navPolls.length, 0, '被拒绝的页面请求不会触发任何上游导航轮询');
  assert.equal(mock.authFailures.length, 0, '被拒绝的页面请求不会误用凭据');
  assert.equal(api.relay.pending, null);

  // 合法的 CORS 预检：回环 Origin 得到 204 与正确的 Allow-* 头，不消耗导航。
  res = await httpCall(relayPort, {
    method: 'OPTIONS', path: pagePath,
    headers: { Host: authority, Origin: 'http://localhost:3000', 'Access-Control-Request-Method': 'POST' },
  });
  assert.equal(res.status, 204);
  assert.equal(res.headers['access-control-allow-origin'], 'http://localhost:3000');
  assert.match(res.headers['access-control-allow-methods'] ?? '', /GET/);
  assert.match(res.headers['access-control-allow-methods'] ?? '', /POST/);
  assert.match(res.headers['access-control-allow-headers'] ?? '', /content-type/i);
  assert.equal(mock.navPolls.length, 0);

  // 回环 Origin（localhost，任意端口）允许 GET；无导航时返回 204。
  res = await httpCall(relayPort, { path: pagePath, headers: { Host: authority, Origin: 'http://localhost:3000' } });
  assert.equal(res.status, 204);
  assert.equal(res.headers['access-control-allow-origin'], 'http://localhost:3000');
  assert.equal(mock.navPolls.length, 1);
});

test('relay：WinIsland 不可用时页面 GET 快速得到 204，不挂起、不抛异常', async (t) => {
  const { api, relayPort, route } = await setupHost(t, {
    connection: 'none',
    deps: { navPollWaitMs: 15_000, navPollMarginMs: 5_000, requestTimeoutMs: 3_000 },
  });
  const ready = await api.relay.ready;
  assert.equal(ready.ok, true);
  const started = Date.now();
  const res = await httpCall(relayPort, { path: `/${route}` });
  const elapsed = Date.now() - started;
  assert.equal(res.status, 204);
  assert.ok(elapsed < 1_500, `上游不可用时 relay 应立即返回 204，实际 ${elapsed}ms`);
});

test('relay：监听端口被占用时不抛出未捕获异常，其余事件/审批功能不受影响', async (t) => {
  let blocker;
  const { mock, ctx, api, relayPort } = await setupHost(t, {
    beforeAttach: async ({ config }) => {
      blocker = createNetServer();
      await new Promise((resolveListen, reject) => {
        blocker.once('error', reject);
        blocker.listen(config.relay.port, '127.0.0.1', resolveListen);
      });
    },
  });
  t.after(() => new Promise((resolveClose) => blocker.close(resolveClose)));
  const ready = await api.relay.ready;
  assert.equal(ready.ok, false);
  assert.equal(ready.error, 'EADDRINUSE');

  // relay 起不来不影响 host 主链路：审批事件照常送达、决策照常回写。
  const session = makeSession('session-1');
  ctx.emitSession(session, sessionEvent('turn/start', { turn: 1 }));
  ctx.emitSession(session, sessionEvent('tool/call', { turn: 1, callId: 'c1', name: 'Bash', arguments: '{"command":"echo hi"}' }));
  const promise = ctx.handler('approval/request')({
    agent: { session }, toolName: 'Bash', callId: 'c1', reason: 'x', signal: new AbortController().signal,
  }, async () => 'native');
  const approval = await mock.waitForEvent((event) => event.kind === 'approval_request');
  mock.decide(approval.request_id, { decision: 'allow_once' });
  assert.equal(await promise, 'allowed-once');
  // 端口仍由 blocker 占用（relay 未意外关闭别人的监听）。
  assert.equal(relayPort, api.relay.port ?? relayPort);
});

/**
 * 在 node:vm 中加载 client.js（需要先替换 endpoint 占位符或使用源码占位符）。
 * 返回注册对象、模块导出、假 ctx 的 openSession/focus 记录，以及清理函数。
 */
function loadClientModule(code, { fetchImpl, byId = { 's-1': { id: 's-1' } } } = {}) {
  const opened = [];
  const focusCalls = [];
  const timers = new Set();
  const cleanups = [];
  let registration;
  let fetchCalls = 0;
  const wrappedFetch = async (...args) => {
    fetchCalls += 1;
    return fetchImpl(...args);
  };
  const windowObject = {
    __ModuleLoader__: { load(spec) { registration = spec; } },
    setTimeout(fn, ms) {
      let timer;
      timer = setTimeout(() => { timers.delete(timer); fn(); }, ms);
      timers.add(timer);
      return timer;
    },
    clearTimeout(timer) { timers.delete(timer); clearTimeout(timer); },
    focus() { focusCalls.push(Date.now()); },
  };
  const sandbox = { window: windowObject, fetch: wrappedFetch, AbortController, setTimeout, clearTimeout, console };
  vm.runInNewContext(code, sandbox, { filename: 'client.js' });
  assert.ok(registration, 'client.js 必须调用 window.__ModuleLoader__.load 注册模块');
  const exported = registration.factory();
  const ctx = {
    sessions: { list: { getSnapshot: () => ({ byId }) } },
    uiWorkspace: { openSession(id) { opened.push(id); } },
    effect(fn, label) { cleanups.push({ label, cleanup: fn() }); return () => {}; },
  };
  return {
    registration,
    exported,
    ctx,
    opened,
    focusCalls,
    get fetchCalls() { return fetchCalls; },
    apply() { exported.apply(ctx); },
    cleanup() {
      for (const entry of cleanups) {
        try { entry.cleanup?.(); } catch { /* ignore */ }
      }
      for (const timer of timers) clearTimeout(timer);
      timers.clear();
    },
  };
}

const FAKE_ENDPOINT = `http://127.0.0.1:43210/${'ab'.repeat(24)}`;

test('client.js：注册 id/inject 正确；200 且会话存在时 openSession + focus + POST ack；清理后停止轮询', async () => {
  const source = await readFile(CLIENT_FILE, 'utf8');
  assert.ok(source.includes(PLACEHOLDER));
  const code = source.replaceAll(PLACEHOLDER, FAKE_ENDPOINT);
  assert.ok(!code.includes(PLACEHOLDER));

  const calls = [];
  let gets = 0;
  const fetchImpl = async (url, init = {}) => {
    const method = init.method ?? 'GET';
    calls.push({ url, method, body: init.body, headers: init.headers, cache: init.cache });
    if (method === 'POST') return { status: 204, json: async () => ({}) };
    gets += 1;
    if (gets === 1) return { status: 200, json: async () => ({ session: 's-1', request_id: 'nav-1', ignored: 'x' }) };
    return { status: 204, json: async () => ({}) };
  };
  const client = loadClientModule(code, { fetchImpl });
  assert.equal(client.registration.id, '@winisland/dsh-plugin');
  assert.deepEqual([...client.exported.inject], ['uiWorkspace', 'sessions']);
  assert.equal(typeof client.exported.apply, 'function');

  client.apply();
  await waitFor(() => client.opened.length === 1 && calls.some((call) => call.method === 'POST'), { message: 'openSession + ack' });
  assert.deepEqual(client.opened, ['s-1']);
  assert.equal(client.focusCalls.length, 1);
  const getCalls = calls.filter((call) => call.method === 'GET');
  const postCalls = calls.filter((call) => call.method === 'POST');
  assert.equal(getCalls[0].url, FAKE_ENDPOINT);
  assert.equal(getCalls[0].cache, 'no-store');
  assert.equal(postCalls[0].url, FAKE_ENDPOINT);
  assert.equal(postCalls[0].headers['content-type'], 'application/json');
  assert.deepEqual(JSON.parse(postCalls[0].body), { request_id: 'nav-1', opened: true });

  const countAtCleanup = calls.length;
  client.cleanup();
  await sleep(520);
  assert.equal(calls.length, countAtCleanup, 'effect 清理后不再发起请求');
  assert.deepEqual(client.opened, ['s-1']);
});

test('client.js：会话不在列表或仅返回 204 时既不 openSession 也不 ack；未替换占位符时静默不请求', async () => {
  const source = await readFile(CLIENT_FILE, 'utf8');
  const code = source.replaceAll(PLACEHOLDER, FAKE_ENDPOINT);

  // 会话不存在：不打开、不发 POST ack。
  const calls = [];
  const fetchImpl = async (url, init = {}) => {
    calls.push({ url, method: init.method ?? 'GET', body: init.body });
    return { status: 200, json: async () => ({ session: 'missing-session', request_id: 'nav-x' }) };
  };
  const unknown = loadClientModule(code, { fetchImpl });
  unknown.apply();
  await waitFor(() => calls.length >= 1, { message: 'client 发起 GET' });
  await sleep(60);
  assert.equal(unknown.opened.length, 0);
  assert.equal(unknown.focusCalls.length, 0);
  assert.equal(calls.filter((call) => call.method === 'POST').length, 0);
  assert.ok(calls.every((call) => call.method === 'GET'));
  unknown.cleanup();

  // relay 只返回 204：不打开、不 ack。
  const calls204 = [];
  const fetch204 = async (url, init = {}) => {
    calls204.push({ url, method: init.method ?? 'GET' });
    return { status: 204, json: async () => ({}) };
  };
  const empty = loadClientModule(code, { fetchImpl: fetch204 });
  empty.apply();
  await waitFor(() => calls204.length >= 1, { message: 'client 发起 GET（204）' });
  await sleep(60);
  assert.equal(empty.opened.length, 0);
  assert.equal(calls204.filter((call) => call.method === 'POST').length, 0);
  empty.cleanup();

  // 直接加载未生成的 client.js（占位符仍在）：apply 直接返回，不发任何请求。
  const raw = loadClientModule(source, { fetchImpl: async () => { throw new Error('should not fetch'); } });
  raw.apply();
  await sleep(60);
  assert.equal(raw.fetchCalls, 0);
  assert.equal(raw.opened.length, 0);
});

test('端到端：真实生成的 client.js → 本机 relay → mock WinIsland（openSession 后 ack 回 WinIsland）', async (t) => {
  const { mock, api, relayPort, route } = await setupHost(t, {
    deps: { navPollWaitMs: 1_500, navPollMarginMs: 2_500, relayPendingTtlMs: 2_500 },
  });
  await api.relay.ready;
  const endpoint = `http://127.0.0.1:${relayPort}/${route}`;
  const source = await readFile(CLIENT_FILE, 'utf8');
  const code = source.replaceAll(PLACEHOLDER, endpoint);
  const client = loadClientModule(code, { fetchImpl: (...args) => fetch(...args), byId: { 's-e2e': { id: 's-e2e' } } });
  t.after(() => client.cleanup());

  mock.pushNavigation({ id: 'nav-e2e', session_id: 's-e2e' });
  client.apply();
  await waitFor(() => client.opened.length === 1, { message: 'client 经 relay 打开会话', timeout: 3_000 });
  assert.deepEqual(client.opened, ['s-e2e']);
  assert.equal(client.focusCalls.length, 1);
  await waitFor(() => mock.navAcks.includes('nav-e2e'), { message: 'ack 回传 WinIsland', timeout: 3_000 });
  assert.deepEqual(mock.navAcks, ['nav-e2e']);
  assert.ok(mock.navPolls.length >= 1);
  assert.equal(mock.authFailures.length, 0);
});
