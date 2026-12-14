// 测试辅助：本地 mock WinIsland HTTP 服务、假 Cordis ctx、等待/临时目录工具。
// 只使用 Node 内置模块（node:http / node:fs / node:test），不依赖真实 DSH 或 WinIsland 进程。
import { createServer } from 'node:http';
import { randomBytes } from 'node:crypto';
import { mkdtemp, rm, writeFile, stat } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { attach } from '../index.mjs';
import { reserveLoopbackPort } from '../prepare.mjs';

export const quietLogger = { warn() {} };

export function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

/** 轮询等待条件成立（默认 4 秒超时）；条件抛错视为尚未成立。 */
export async function waitFor(predicate, { timeout = 4_000, interval = 10, message = 'condition' } = {}) {
  const deadline = Date.now() + timeout;
  for (;;) {
    let value;
    try { value = await predicate(); } catch { value = undefined; }
    if (value) return value;
    if (Date.now() >= deadline) throw new Error(`等待超时：${message}`);
    await sleep(interval);
  }
}

function readBody(req, limit) {
  return new Promise((resolve, reject) => {
    const chunks = [];
    let size = 0;
    let settled = false;
    req.on('data', (chunk) => {
      if (settled) return;
      size += chunk.length;
      if (size > limit) {
        settled = true;
        resolve({ tooLarge: true, text: null });
        return;
      }
      chunks.push(chunk);
    });
    req.on('end', () => {
      if (settled) return;
      settled = true;
      resolve({ tooLarge: false, text: Buffer.concat(chunks).toString('utf8') });
    });
    req.on('error', (error) => {
      if (settled) return;
      settled = true;
      reject(error);
    });
  });
}

function send(res, status, value, extraHeaders = {}) {
  if (res.writableEnded || res.destroyed) return;
  if (value === undefined) {
    res.writeHead(status, extraHeaders).end();
    return;
  }
  const text = JSON.stringify(value);
  res.writeHead(status, {
    'Content-Type': 'application/json; charset=utf-8',
    'Content-Length': Buffer.byteLength(text, 'utf8'),
    ...extraHeaders,
  }).end(text);
}

/**
 * 启动一个内存版 WinIsland HTTP mock，实现插件依赖的全部端点并校验 token：
 *   POST /v1/events、GET /v1/requests/{id}/decision、POST /v1/requests/{id}/cancel、
 *   GET /v1/navigation、POST /v1/navigation/ack。
 * 测试通过 decide()/dropPending()/pushNavigation() 驱动长轮询结果。
 */
export async function startMockWinisland(options = {}) {
  const token = options.token ?? randomBytes(32).toString('hex');
  const state = {
    events: [],
    cancels: [],
    decisionPolls: [],
    navPolls: [],
    navAcks: [],
    pending: new Map(), // requestId -> { id, kind, session_id, waiters: Set<fn> }
    decisions: new Map(), // requestId -> Decision
    navigationQueue: [],
    navigationWaiters: new Set(),
    rejectEvents: options.rejectEvents === true,
    rejectStatus: options.rejectStatus ?? 422,
    failDecisionStatus: null, // number 或 (requestId) => number|null
    authFailures: [],
    eventPosts: [],
    maxDecisionWaitMs: options.maxDecisionWaitMs ?? 5_000,
    maxNavWaitMs: options.maxNavWaitMs ?? 5_000,
    navCounter: 0,
    closed: false,
  };

  function decide(requestId, input = {}) {
    if (typeof requestId !== 'string' || requestId.length === 0) throw new Error('decide: requestId required');
    if (input === null || typeof input !== 'object') throw new Error('decide: decision input required');
    const decision = {
      v: 1,
      type: 'decision',
      request_id: requestId,
      decision: input.decision,
      ...(input.answers !== undefined ? { answers: input.answers } : {}),
      ...(input.reason !== undefined ? { reason: input.reason } : {}),
    };
    state.decisions.set(requestId, decision);
    const entry = state.pending.get(requestId);
    if (entry !== undefined) {
      state.pending.delete(requestId);
      for (const wake of [...entry.waiters]) wake({ type: 'decision', decision });
      entry.waiters.clear();
    }
    return true;
  }

  /** 模拟请求过期/被另一端取消：等待中的长轮询立即得到 410，之后的轮询得到 404。 */
  function dropPending(requestId) {
    const entry = state.pending.get(requestId);
    if (entry === undefined) return false;
    state.pending.delete(requestId);
    for (const wake of [...entry.waiters]) wake({ type: 'gone' });
    entry.waiters.clear();
    return true;
  }

  /** 推入一个导航目标；若有页面侧长轮询在等，立即交给它，否则留在队列。 */
  function pushNavigation(input = {}) {
    const target = {
      id: input.id ?? `nav-${++state.navCounter}`,
      session_id: input.session_id ?? 'session-1',
      agent: input.agent ?? 'dsh',
      created_at: input.created_at ?? Date.now(),
    };
    if (input.id !== undefined) state.navCounter += 1;
    for (const waiter of state.navigationWaiters) {
      state.navigationWaiters.delete(waiter);
      waiter({ type: 'target', target });
      return target;
    }
    state.navigationQueue.push(target);
    return target;
  }

  const server = createServer(async (req, res) => {
    const method = req.method ?? 'GET';
    const url = new URL(req.url ?? '/', 'http://127.0.0.1');
    const pathname = url.pathname;

    // 所有 /v1/* 端点都要求正确的 x-winisland-token。
    const provided = req.headers['x-winisland-token'];
    if (provided !== token) {
      state.authFailures.push({ method, path: pathname });
      state.events.push({ __authFailure: true });
      send(res, 401, { ok: false, error: { code: 'unauthorized', message: 'missing or invalid token' } });
      return;
    }

    try {
      if (method === 'POST' && pathname === '/v1/events') {
        const body = await readBody(req, 128 * 1024);
        if (body.tooLarge) {
          send(res, 413, { ok: false, error: { code: 'too_large', message: 'body exceeds 128 KiB' } });
          return;
        }
        let event;
        try { event = JSON.parse(body.text); } catch { send(res, 400, { ok: false, error: { code: 'malformed_json' } }); return; }
        state.eventPosts.push({ event, at: Date.now() });
        if (state.rejectEvents) {
          send(res, state.rejectStatus, { ok: false, accepted: false, duplicate: false, error: { code: 'rejected', message: 'mock rejected event' } });
          return;
        }
        if (event?.type !== 'event' || event?.source !== 'dsh' || typeof event?.session_id !== 'string' || event.session_id.length === 0) {
          send(res, 400, { ok: false, error: { code: 'invalid_event' } });
          return;
        }
        state.events.push(event);
        const isRequest = ['approval_request', 'question', 'plan'].includes(event.kind);
        if (isRequest && typeof event.request_id === 'string' && event.request_id.length > 0 && !state.decisions.has(event.request_id)) {
          state.pending.set(event.request_id, {
            id: event.request_id, kind: event.kind, session_id: event.session_id, waiters: new Set(),
          });
        }
        send(res, 202, {
          ok: true, accepted: true, duplicate: false,
          ...(typeof event.request_id === 'string' ? { request_id: event.request_id } : {}),
        });
        return;
      }

      const decisionMatch = /^\/v1\/requests\/([^/]+)\/decision$/.exec(pathname);
      if (method === 'GET' && decisionMatch !== null) {
        const requestId = decodeURIComponent(decisionMatch[1]);
        const waitMsRaw = Number.parseInt(url.searchParams.get('wait_ms') ?? '25000', 10);
        const waitMs = Number.isFinite(waitMsRaw) ? Math.min(120_000, Math.max(0, waitMsRaw)) : 25_000;
        state.decisionPolls.push({ id: requestId, waitMs, at: Date.now() });
        const fail = typeof state.failDecisionStatus === 'function' ? state.failDecisionStatus(requestId) : state.failDecisionStatus;
        if (typeof fail === 'number') {
          send(res, fail, { ok: false, error: { code: 'mock_failure', message: 'injected decision failure' } });
          return;
        }
        if (state.decisions.has(requestId)) {
          send(res, 200, state.decisions.get(requestId));
          return;
        }
        const entry = state.pending.get(requestId);
        if (entry === undefined) {
          send(res, 404, { ok: false, error: { code: 'not_found', message: 'no pending or resolved request' } });
          return;
        }
        const outcome = await new Promise((resolve) => {
          let settled = false;
          let timer;
          const finish = (value) => {
            if (settled) return;
            settled = true;
            clearTimeout(timer);
            entry.waiters.delete(finish);
            resolve(value);
          };
          timer = setTimeout(() => finish({ type: 'timeout' }), Math.min(waitMs, state.maxDecisionWaitMs));
          entry.waiters.add(finish);
          res.on('close', () => {
            if (!settled) finish({ type: 'gone' });
          });
        });
        if (outcome.type === 'decision') send(res, 200, outcome.decision);
        else if (outcome.type === 'timeout') send(res, 204);
        else send(res, 410, { ok: false, error: { code: 'request_closed' } });
        return;
      }

      const cancelMatch = /^\/v1\/requests\/([^/]+)\/cancel$/.exec(pathname);
      if (method === 'POST' && cancelMatch !== null) {
        const requestId = decodeURIComponent(cancelMatch[1]);
        await readBody(req, 128 * 1024).catch(() => ({ text: '' }));
        state.cancels.push(requestId);
        const expired = dropPending(requestId);
        send(res, 200, { ok: true, expired });
        return;
      }

      if (method === 'GET' && pathname === '/v1/navigation') {
        const waitMsRaw = Number.parseInt(url.searchParams.get('wait_ms') ?? '25000', 10);
        const waitMs = Number.isFinite(waitMsRaw) ? Math.min(120_000, Math.max(0, waitMsRaw)) : 25_000;
        state.navPolls.push({ waitMs, at: Date.now() });
        if (state.navigationQueue.length > 0) {
          send(res, 200, state.navigationQueue.shift());
          return;
        }
        if (waitMs === 0 || state.closed) {
          send(res, 204);
          return;
        }
        const outcome = await new Promise((resolve) => {
          let settled = false;
          let timer;
          const finish = (value) => {
            if (settled) return;
            settled = true;
            clearTimeout(timer);
            state.navigationWaiters.delete(finish);
            resolve(value);
          };
          timer = setTimeout(() => finish({ type: 'timeout' }), Math.min(waitMs, state.maxNavWaitMs));
          state.navigationWaiters.add(finish);
          res.on('close', () => {
            if (!settled) finish({ type: 'closed' });
          });
        });
        if (outcome.type === 'target') send(res, 200, outcome.target);
        else send(res, 204);
        return;
      }

      if (method === 'POST' && pathname === '/v1/navigation/ack') {
        const body = await readBody(req, 128 * 1024);
        let ack;
        try { ack = JSON.parse(body.text); } catch { send(res, 400, { ok: false, error: { code: 'malformed_json' } }); return; }
        if (typeof ack?.id !== 'string' || ack.id.trim().length === 0) {
          send(res, 400, { ok: false, error: { code: 'invalid_id' } });
          return;
        }
        state.navAcks.push(ack.id);
        send(res, 200, { ok: true });
        return;
      }

      send(res, 404, { ok: false, error: { code: 'not_found' } });
    } catch (error) {
      send(res, 500, { ok: false, error: { code: 'mock_error', message: String(error?.message ?? error) } });
    }
  });

  await new Promise((resolveListen, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', resolveListen);
  });
  const address = server.address();
  const port = typeof address === 'object' && address !== null ? address.port : null;

  async function close() {
    if (state.closed) return;
    state.closed = true;
    for (const requestId of [...state.pending.keys()]) dropPending(requestId);
    for (const waiter of [...state.navigationWaiters]) waiter({ type: 'closed' });
    state.navigationWaiters.clear();
    try { server.closeAllConnections?.(); } catch { /* ignore */ }
    await new Promise((resolveClose) => {
      const timer = setTimeout(resolveClose, 500);
      server.close(() => { clearTimeout(timer); resolveClose(); });
    });
  }

  return {
    token,
    port,
    url: `http://127.0.0.1:${port}`,
    state,
    get events() { return state.events.filter((event) => event.__authFailure !== true); },
    get eventPosts() { return state.eventPosts; },
    get cancels() { return state.cancels; },
    get decisionPolls() { return state.decisionPolls; },
    get navPolls() { return state.navPolls; },
    get navAcks() { return state.navAcks; },
    get authFailures() { return state.authFailures; },
    get pendingIds() { return [...state.pending.keys()]; },
    decide,
    dropPending,
    pushNavigation,
    close,
    waitForEvent(predicate, opts = {}) {
      return waitFor(() => state.events.find(predicate), { message: 'mock event', ...opts });
    },
  };
}

/** 写入一个合法的 connection.json（形状同 crates/core/src/server.rs ConnectionInfo）。 */
export async function writeConnectionFile(file, mock, overrides = {}) {
  const descriptor = {
    v: 1,
    pid: process.pid,
    port: mock.port,
    token: mock.token,
    pipe: '\\\\.\\pipe\\winisland-test',
    started_at: Date.now(),
    version: '0.1.0-test',
    ...overrides,
  };
  await writeFile(file, JSON.stringify(descriptor), 'utf8');
  return file;
}

/** 假 Cordis ctx：收集 on handlers 与 effect cleanups，get(name) 返回注入的假服务。 */
export function createFakeContext(services = {}) {
  const handlers = new Map();
  const effects = [];
  const ctx = {
    handlers,
    effects,
    services,
    on(name, fn, options) {
      const list = handlers.get(name) ?? [];
      const entry = { fn, options };
      list.push(entry);
      handlers.set(name, list);
      return () => {
        const index = list.indexOf(entry);
        if (index >= 0) list.splice(index, 1);
      };
    },
    effect(fn, label) {
      const cleanup = fn();
      effects.push({ label, cleanup });
      return () => {
        if (typeof cleanup === 'function') cleanup();
      };
    },
    get(name) { return services[name]; },
    /** 取某个事件注册的第一个 handler（本插件每个事件只注册一个）。 */
    handler(name) {
      const list = handlers.get(name);
      if (!list || list.length === 0) throw new Error(`no handler registered for ${name}`);
      return list[0].fn;
    },
    /** 调用某个会话事件的全部 handler。 */
    emitSession(session, event) {
      for (const entry of handlers.get('session/event') ?? []) entry.fn(session, event);
    },
    async dispose() {
      while (effects.length > 0) {
        const entry = effects.pop();
        if (typeof entry.cleanup === 'function') await entry.cleanup();
      }
    },
  };
  return ctx;
}

export async function makeTempDir(prefix = 'winisland-dsh-test-') {
  return mkdtemp(join(tmpdir(), prefix));
}

export async function removeDir(dir) {
  await rm(dir, { recursive: true, force: true });
}

/** 生成一个根会话对象（字段名对照已安装 DSH 的 Session/SessionHeader）。 */
export function makeSession(id = 'session-1', header = {}) {
  return {
    id,
    header: {
      version: 4,
      id,
      createdAt: 1_700_000_000_000,
      cwd: 'C:\\work\\demo',
      isSeeded: false,
      ...header,
    },
  };
}

/** DSH session/event 构造辅助：{ type, data }。 */
export function sessionEvent(type, data = {}) {
  return { type, data, seq: 1, time: 1_700_000_000_000 };
}

/** 测试用 agents/userQuestions 假服务：continued() 读取可变列表，answer() 记录调用。 */
export function createDeferredServices() {
  const continuedByAgent = new Map(); // agent -> question[]
  const answers = [];
  const state = {
    agents: [],
    continuedByAgent,
    answers,
    answerThrows: null,
    setContinued(agent, questions) { continuedByAgent.set(agent, questions); },
  };
  state.services = {
    agents: {
      list() { return state.agents; },
    },
    userQuestions: {
      continued(agent) { return continuedByAgent.get(agent) ?? []; },
      async answer(agent, callId, payload) {
        if (state.answerThrows) {
          const error = state.answerThrows;
          state.answerThrows = null;
          throw error;
        }
        answers.push({ agent, callId, payload });
        return true;
      },
    },
  };
  return state;
}

export async function fileExists(file) {
  try {
    await stat(file);
    return true;
  } catch {
    return false;
  }
}

/**
 * 启动 mock WinIsland + 临时 connection.json + 假 ctx + attach，并登记 t.after 清理。
 * 默认使用很短的长轮询/超时，测试跑得快；个别测试可传 deps 覆盖。
 */
export async function setupHost(t, { deps = {}, mockOptions = {}, services = {}, connection = 'mock', beforeAttach } = {}) {
  const mock = await startMockWinisland(mockOptions);
  const dir = await mkdtemp(join(tmpdir(), 'winisland-dsh-host-'));
  const connectionFile = join(dir, 'connection.json');
  if (connection === 'mock') await writeConnectionFile(connectionFile, mock);
  const ctx = createFakeContext(services);
  const relayPort = await reserveLoopbackPort();
  const route = randomBytes(24).toString('hex');
  const config = { connectionFile, relay: { port: relayPort, route } };
  if (typeof beforeAttach === 'function') await beforeAttach({ mock, dir, connectionFile, ctx, config });
  const api = attach(ctx, config, {
    logger: quietLogger,
    pollWaitMs: 40,
    pollMarginMs: 800,
    navPollWaitMs: 40,
    navPollMarginMs: 800,
    requestTimeoutMs: 900,
    cancelTimeoutMs: 600,
    deferredIntervalMs: 25,
    deferredWatchMs: 12,
    relayPendingTtlMs: 600,
    ...deps,
  });
  await api.relay?.ready;
  t.after(async () => {
    await ctx.dispose();
    await mock.close();
    await removeDir(dir);
  });
  return { mock, dir, connectionFile, ctx, api, config, relayPort, route };
}

/** 生成一个会记录调用次数与返回值的原生 next()。 */
export function createNext(fallback = 'native') {
  let calls = 0;
  const next = async () => {
    calls += 1;
    return typeof fallback === 'function' ? fallback() : fallback;
  };
  return { next, get calls() { return calls; } };
}

export async function writeDescriptor(file, descriptor) {
  await writeFile(file, JSON.stringify(descriptor), 'utf8');
}
