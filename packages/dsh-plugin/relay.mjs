// WinIsland DSH 插件的导航 relay（Host 侧）。
// 设计参考：Daozai（MIT）integrations/deepseek-harness；本文件为 WinIsland 独立实现。
//
// 凭据只留在 Host：页面端只拿到随机 route 与 {session, request_id}。
// 页面 GET → Host 长轮询 WinIsland /v1/navigation → 200 目标 → 页面 uiWorkspace.openSession
// → 页面 POST ack → Host POST /v1/navigation/ack {id}。
import { createServer } from 'node:http';

const ROUTE_PATTERN = /^[0-9a-f]{48}$/;
const LOOPBACK_ORIGIN = /^https?:\/\/(?:localhost|127\.0\.0\.1)(?::[0-9]{1,5})?$/;
const MAX_ACK_BYTES = 1024;
const DEFAULT_PENDING_TTL_MS = 4_500;

function endQuiet(res, status = 204, headers) {
  if (res.writableEnded || res.destroyed) return;
  try { res.writeHead(status, headers).end(); } catch { /* 页面已断开 */ }
}

function sendJson(res, status, value) {
  if (res.writableEnded || res.destroyed) return;
  try {
    const text = JSON.stringify(value);
    res.writeHead(status, {
      'Content-Type': 'application/json; charset=utf-8',
      'Content-Length': Buffer.byteLength(text, 'utf8'),
      'Cache-Control': 'no-store',
    }).end(text);
  } catch { /* 页面已断开 */ }
}

/**
 * 启动只监听 127.0.0.1 的导航 relay。
 * @param {object} options
 * @param {number} options.port 1..65535（prepare.mjs 用系统分配的临时端口）
 * @param {string} options.route 24 随机字节的 hex（48 位小写）
 * @param {import('./transport.mjs').WinislandClient} options.client
 * @param {number} [options.pollWaitMs] 每次向 WinIsland 长轮询的 wait_ms
 * @param {number} [options.pendingTtlMs] 已领取但未确认目标在 relay 内的保留时间
 * @param {{warn?: Function}} [options.logger]
 * @param {(message: string) => void} [options.warn]
 * @returns {{ready: Promise<{ok:boolean, port?:number, error?:string}>, close: () => void, readonly port: number|null, readonly pending: object|null}}
 */
export function startRelay({
  port,
  route,
  client,
  pollWaitMs = 15_000,
  pendingTtlMs = DEFAULT_PENDING_TTL_MS,
  logger,
  warn,
} = {}) {
  if (!Number.isInteger(port) || port < 1 || port > 65535) throw new TypeError('relay port must be an integer in 1..65535');
  if (typeof route !== 'string' || !ROUTE_PATTERN.test(route)) throw new TypeError('relay route must be 48 lowercase hex characters');
  if (client === null || typeof client !== 'object'
    || typeof client.getNavigation !== 'function' || typeof client.ackNavigation !== 'function') {
    throw new TypeError('relay requires a WinislandClient');
  }

  const authority = `127.0.0.1:${port}`;
  const ttl = Math.max(100, Number.isFinite(pendingTtlMs) ? pendingTtlMs : DEFAULT_PENDING_TTL_MS);
  const wait = Math.max(0, Math.min(120_000, Number.isFinite(pollWaitMs) ? Math.trunc(pollWaitMs) : 15_000));
  const logWarn = typeof warn === 'function'
    ? warn
    : (message) => { try { logger?.warn?.(`[winisland] ${message}`); } catch { /* ignore */ } };

  let closed = false;
  let listening = false;
  let pending = null; // { id, view: {session, request_id}, expires }
  let fetching = false;
  let resolveReady = null;
  const ready = new Promise((resolve) => { resolveReady = resolve; });
  const finishReady = (value) => {
    if (resolveReady !== null) {
      const resolve = resolveReady;
      resolveReady = null;
      resolve(value);
    }
  };
  const closing = new AbortController();

  const server = createServer(async (req, res) => {
    try {
      const origin = typeof req.headers.origin === 'string' ? req.headers.origin : undefined;
      const host = typeof req.headers.host === 'string' ? req.headers.host : '';
      const url = typeof req.url === 'string' ? req.url : '';
      // 必须命中本实例的 Host、随机 route 与回环 Origin；其余一律 404，不泄露任何信息。
      if (host !== authority || url !== `/${route}`) {
        endQuiet(res, 404);
        return;
      }
      if (origin !== undefined && origin !== 'null' && !LOOPBACK_ORIGIN.test(origin)) {
        endQuiet(res, 404);
        return;
      }
      if (origin !== undefined) {
        res.setHeader('Access-Control-Allow-Origin', origin);
        res.setHeader('Vary', 'Origin');
      }
      res.setHeader('Cache-Control', 'no-store');

      if (req.method === 'OPTIONS') {
        res.setHeader('Access-Control-Allow-Methods', 'GET, POST, OPTIONS');
        res.setHeader('Access-Control-Allow-Headers', 'content-type');
        res.setHeader('Access-Control-Max-Age', '600');
        endQuiet(res, 204);
        return;
      }

      if (req.method === 'GET') {
        if (pending !== null) {
          if (pending.expires > Date.now()) {
            sendJson(res, 200, pending.view);
            return;
          }
          pending = null;
        }
        if (closed || fetching) {
          endQuiet(res, 204);
          return;
        }
        // 只有页面在轮询时才向 WinIsland 领取导航；页面不在时目标留在 WinIsland 队列中。
        fetching = true;
        let result = null;
        try {
          result = await client.getNavigation({ signal: closing.signal, waitMs: wait });
        } catch {
          result = null;
        } finally {
          fetching = false;
        }
        if (closed || result === null || result.kind !== 'target') {
          endQuiet(res, 204);
          return;
        }
        const target = result.target;
        const view = { session: target.session_id, request_id: target.id };
        pending = { id: target.id, view, expires: Date.now() + ttl };
        sendJson(res, 200, view);
        return;
      }

      if (req.method === 'POST') {
        const chunks = [];
        let size = 0;
        for await (const chunk of req) {
          size += chunk.length;
          if (size > MAX_ACK_BYTES) {
            endQuiet(res, 413);
            return;
          }
          chunks.push(chunk);
        }
        let body;
        try {
          body = JSON.parse(Buffer.concat(chunks).toString('utf8'));
        } catch {
          endQuiet(res, 400);
          return;
        }
        if (body === null || typeof body !== 'object' || Array.isArray(body)) {
          endQuiet(res, 400);
          return;
        }
        if (body.opened !== undefined && body.opened !== true) {
          endQuiet(res, 409);
          return;
        }
        if (pending === null || pending.expires <= Date.now() || body.request_id !== pending.view.request_id) {
          endQuiet(res, 409);
          return;
        }
        const targetId = pending.view.request_id;
        // 同一目标只接受一次客户端确认（先清空，再通知 WinIsland）。
        pending = null;
        let acknowledged = false;
        try {
          acknowledged = await client.ackNavigation(targetId, { signal: closing.signal });
        } catch {
          acknowledged = false;
        }
        if (closed) {
          endQuiet(res, 503);
          return;
        }
        endQuiet(res, acknowledged ? 204 : 502);
        return;
      }

      res.setHeader('Allow', 'GET, POST, OPTIONS');
      endQuiet(res, 405);
    } catch {
      endQuiet(res, 500);
    }
  });

  server.on('clientError', (_error, socket) => {
    try { socket.destroy(); } catch { /* ignore */ }
  });
  server.on('error', (error) => {
    const code = typeof error?.code === 'string' ? error.code : 'listen_failed';
    if (!listening) {
      finishReady({ ok: false, error: code });
      return;
    }
    if (!closed) logWarn(`WinIsland 会话跳转 relay 出错（${code}）。`);
  });
  server.requestTimeout = 10_000;
  server.headersTimeout = 8_000;
  try {
    server.listen(port, '127.0.0.1', () => {
      listening = true;
      const address = server.address();
      finishReady({ ok: true, port: address !== null && typeof address === 'object' ? address.port : port });
    });
  } catch (error) {
    finishReady({ ok: false, error: typeof error?.code === 'string' ? error.code : 'listen_failed' });
  }

  return {
    ready,
    get port() {
      const address = server.address();
      return address !== null && typeof address === 'object' ? address.port : null;
    },
    get pending() {
      return pending === null ? null : { ...pending.view };
    },
    close() {
      if (closed) return;
      closed = true;
      pending = null;
      try { closing.abort(); } catch { /* ignore */ }
      try { server.close(); } catch { /* ignore */ }
      try { server.closeAllConnections?.(); } catch { /* ignore */ }
      finishReady({ ok: false, error: 'closed' });
    },
  };
}

export const startNavigationRelay = startRelay;
export { ROUTE_PATTERN as RELAY_ROUTE_PATTERN };
