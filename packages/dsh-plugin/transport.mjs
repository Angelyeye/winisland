// WinIsland DSH 插件的本机 HTTP 传输层。
// 设计参考：Daozai（MIT）integrations/deepseek-harness；本文件为 WinIsland 独立实现。
import { request as httpRequest } from 'node:http';
import { readFile, stat } from 'node:fs/promises';

export const SOURCE = 'dsh';
export const PROTOCOL_VERSION = 1;
/** WinIsland HTTP 接口的请求体上限（见 crates/core/src/protocol.rs MAX_HTTP_BODY_BYTES）。 */
export const MAX_BODY_BYTES = 128 * 1024;
export const MAX_WAIT_MS = 120_000;
export const DEFAULT_REQUEST_TIMEOUT_MS = 3_000;
export const DEFAULT_POLL_WAIT_MS = 15_000;
export const DEFAULT_CANCEL_TIMEOUT_MS = 1_500;
const MAX_RESPONSE_BYTES = 512 * 1024;
const TOKEN_PATTERN = /^[0-9a-f]{64}$/;

/**
 * 严格校验 connection.json 里的关键字段。只接受回环端使用的 v1 描述符；
 * 其余字段（pid/pipe/started_at/version）仅作诊断，不作为连接条件。
 * @returns {{port: number, token: string} | null}
 */
export function validateConnection(value) {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) return null;
  const { v, port, token } = value;
  if (v !== PROTOCOL_VERSION) return null;
  if (!Number.isInteger(port) || port < 1 || port > 65535) return null;
  if (typeof token !== 'string' || !TOKEN_PATTERN.test(token)) return null;
  return Object.freeze({ port, token });
}

// 按 mtime/size/ctime 缓存；每次调用仍会 stat，连接文件变化后自动重新读取。键里没有 token，不会被打印。
const connectionCache = new Map();

/** 清空连接文件缓存（测试或诊断用）。 */
export function clearConnectionCache(file) {
  if (file === undefined) connectionCache.clear();
  else connectionCache.delete(file);
}

/**
 * 读取并校验连接文件。任何失败都返回 null，不抛异常，不记录文件内容。
 * @param {string} file
 * @param {{useCache?: boolean}} [options]
 * @returns {Promise<{port: number, token: string} | null>}
 */
export async function readConnection(file, { useCache = true } = {}) {
  if (typeof file !== 'string' || file.length === 0) return null;
  try {
    const info = await stat(file);
    const key = `${info.mtimeMs}:${info.ctimeMs}:${info.size}`;
    const cached = connectionCache.get(file);
    if (useCache && cached !== undefined && cached.key === key) return cached.value;
    const text = await readFile(file, 'utf8');
    let value = null;
    try {
      value = validateConnection(JSON.parse(text));
    } catch {
      value = null;
    }
    connectionCache.set(file, { key, value });
    return value;
  } catch {
    connectionCache.delete(file);
    return null;
  }
}

/**
 * 把多个 AbortSignal 合成一个可释放的 signal（Node 20 全版本可用）。
 * @param {Array<AbortSignal | undefined | null>} signals
 */
export function linkSignals(signals) {
  const controller = new AbortController();
  const unique = [...new Set(signals.filter((signal) => signal && typeof signal.addEventListener === 'function'))];
  const onAbort = (event) => {
    const source = event?.target;
    try { controller.abort(source?.reason); } catch { controller.abort(); }
  };
  for (const signal of unique) {
    if (signal.aborted) {
      try { controller.abort(signal.reason); } catch { controller.abort(); }
      break;
    }
    signal.addEventListener('abort', onAbort, { once: true });
  }
  return {
    signal: controller.signal,
    dispose() {
      for (const signal of unique) signal.removeEventListener('abort', onAbort);
    },
  };
}

function clampWait(waitMs) {
  if (!Number.isFinite(waitMs)) return DEFAULT_POLL_WAIT_MS;
  return Math.min(MAX_WAIT_MS, Math.max(0, Math.trunc(waitMs)));
}

/**
 * 对 127.0.0.1 发一次 HTTP 请求。不抛异常，统一返回 {status, json?, error?}；
 * status 为 0 表示连接层失败（无连接文件/被拒绝/网络错误/超时/中止）。
 */
function rawRequest(conn, method, path, { body, signal, timeoutMs = DEFAULT_REQUEST_TIMEOUT_MS } = {}) {
  return new Promise((resolve) => {
    let settled = false;
    let timer;
    let req;
    const finish = (result) => {
      if (settled) return;
      settled = true;
      if (timer !== undefined) clearTimeout(timer);
      signal?.removeEventListener('abort', onAbort);
      resolve(result);
    };
    if (signal?.aborted) {
      finish({ status: 0, error: 'aborted' });
      return;
    }

    let payload = null;
    const headers = {
      'x-winisland-token': conn.token,
      accept: 'application/json',
    };
    if (body !== undefined) {
      try {
        payload = Buffer.from(JSON.stringify(body), 'utf8');
      } catch {
        finish({ status: 0, error: 'encode' });
        return;
      }
      headers['content-type'] = 'application/json';
      headers['content-length'] = String(payload.length);
    }

    const onAbort = () => {
      try { req?.destroy(); } catch { /* already gone */ }
      finish({ status: 0, error: 'aborted' });
    };

    try {
      req = httpRequest(
        { host: '127.0.0.1', port: conn.port, method, path, headers, agent: false },
        (res) => {
          const chunks = [];
          let size = 0;
          res.on('data', (chunk) => {
            size += chunk.length;
            if (size > MAX_RESPONSE_BYTES) {
              try { req.destroy(); } catch { /* ignore */ }
              finish({ status: 0, error: 'response_too_large' });
              return;
            }
            chunks.push(chunk);
          });
          res.on('end', () => {
            const text = Buffer.concat(chunks).toString('utf8');
            let json;
            if (text.trim().length > 0) {
              try { json = JSON.parse(text); } catch { json = undefined; }
            }
            finish({ status: res.statusCode ?? 0, json });
          });
          res.on('error', () => finish({ status: 0, error: 'network' }));
          res.on('close', () => {
            if (!res.complete) finish({ status: 0, error: 'network' });
          });
        },
      );
      req.on('error', (error) => {
        finish({ status: 0, error: error?.code === 'ECONNREFUSED' ? 'refused' : 'network' });
      });
      timer = setTimeout(() => {
        try { req.destroy(); } catch { /* ignore */ }
        finish({ status: 0, error: 'timeout' });
      }, Math.max(1, timeoutMs));
      timer.unref?.();
      signal?.addEventListener('abort', onAbort, { once: true });
      if (payload !== null) req.end(payload);
      else req.end();
    } catch {
      finish({ status: 0, error: 'network' });
    }
  });
}

const DECISION_KINDS = new Set(['allow_once', 'allow_always', 'deny', 'answer', 'return_to_client']);

/** 校验 /decision 返回的 Decision 结构；不合法返回 null。 */
export function validateDecision(value, expectedRequestId) {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) return null;
  if (value.v !== PROTOCOL_VERSION || value.type !== 'decision') return null;
  if (typeof value.request_id !== 'string' || value.request_id !== expectedRequestId) return null;
  if (typeof value.decision !== 'string' || !DECISION_KINDS.has(value.decision)) return null;
  if (value.answers !== undefined) {
    if (!Array.isArray(value.answers)) return null;
    for (const item of value.answers) {
      if (item === null || typeof item !== 'object') return null;
      if (typeof item.question_id !== 'string') return null;
      const ok = typeof item.answer === 'string'
        || (Array.isArray(item.answer) && item.answer.every((part) => typeof part === 'string'));
      if (!ok) return null;
    }
  }
  return value;
}

/** 校验 /v1/navigation 返回的目标；只接受本插件所属的 dsh 来源。 */
export function validateNavigationTarget(value) {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) return null;
  const { id, session_id, agent, created_at } = value;
  if (typeof id !== 'string' || id.length === 0) return null;
  if (typeof session_id !== 'string' || session_id.length === 0) return null;
  if (agent !== 'dsh') return null;
  if (created_at !== undefined && typeof created_at !== 'number') return null;
  return { id, session_id, agent, created_at };
}

/**
 * WinIsland 本机 HTTP 客户端。所有方法都不抛异常；失败以 {ok:false} / {kind:'error'} 表示，
 * 调用方据此快速回退到 DSH 原生处理。
 */
export class WinislandClient {
  constructor({
    connectionFile,
    requestTimeoutMs = DEFAULT_REQUEST_TIMEOUT_MS,
    pollWaitMs = DEFAULT_POLL_WAIT_MS,
    pollMarginMs = 5_000,
    navPollWaitMs = DEFAULT_POLL_WAIT_MS,
    navPollMarginMs = 5_000,
    cancelTimeoutMs = DEFAULT_CANCEL_TIMEOUT_MS,
  } = {}) {
    this.connectionFile = connectionFile;
    this.requestTimeoutMs = requestTimeoutMs;
    this.pollWaitMs = pollWaitMs;
    this.pollMarginMs = pollMarginMs;
    this.navPollWaitMs = navPollWaitMs;
    this.navPollMarginMs = navPollMarginMs;
    this.cancelTimeoutMs = cancelTimeoutMs;
  }

  /** 每次调用按需读取（带 mtime 缓存）连接文件。 */
  async connection() {
    return readConnection(this.connectionFile);
  }

  async _request(method, path, { body, signal, timeoutMs } = {}) {
    const conn = await this.connection();
    if (conn === null) return { status: 0, error: 'no_connection' };
    if (signal?.aborted) return { status: 0, error: 'aborted' };
    return rawRequest(conn, method, path, { body, signal, timeoutMs: timeoutMs ?? this.requestTimeoutMs });
  }

  /**
   * POST /v1/events。成功条件是 202 且响应体 {ok:true, accepted:true}。
   * @returns {Promise<{ok:boolean,status?:number,accepted?:boolean,duplicate?:boolean,request_id?:string,error?:string}>}
   */
  async postEvent(event, { signal } = {}) {
    if (signal?.aborted) return { ok: false, status: 0, error: 'aborted' };
    try {
      const size = Buffer.byteLength(JSON.stringify(event), 'utf8');
      if (size > MAX_BODY_BYTES) return { ok: false, status: 0, error: 'too_large' };
    } catch {
      return { ok: false, status: 0, error: 'encode' };
    }
    const res = await this._request('POST', '/v1/events', { body: event, signal });
    const ack = res.json !== null && typeof res.json === 'object' ? res.json : null;
    if (res.status === 202 && ack?.ok === true && ack?.accepted === true) {
      return {
        ok: true,
        status: 202,
        accepted: true,
        duplicate: ack.duplicate === true,
        ...(typeof ack.request_id === 'string' ? { request_id: ack.request_id } : {}),
      };
    }
    const code = typeof ack?.error?.code === 'string' ? ack.error.code : undefined;
    return { ok: false, status: res.status, error: res.error ?? code ?? 'rejected' };
  }

  /**
   * GET /v1/requests/{id}/decision?wait_ms=N 长轮询一次。
   * @returns {Promise<{kind:'decision',decision:object}|{kind:'timeout'}|{kind:'gone',status:number}|{kind:'error',status?:number,error?:string}>}
   */
  async getDecision(requestId, { signal, waitMs = this.pollWaitMs } = {}) {
    const waited = clampWait(waitMs);
    const path = `/v1/requests/${encodeURIComponent(requestId)}/decision?wait_ms=${waited}`;
    const res = await this._request('GET', path, { signal, timeoutMs: waited + this.pollMarginMs });
    if (res.status === 204) return { kind: 'timeout' };
    if (res.status === 404 || res.status === 410) return { kind: 'gone', status: res.status };
    if (res.status === 200) {
      const decision = validateDecision(res.json, requestId);
      return decision === null
        ? { kind: 'error', status: 200, error: 'invalid_decision' }
        : { kind: 'decision', decision };
    }
    return { kind: 'error', status: res.status, error: res.error ?? 'unexpected_status' };
  }

  /** POST /v1/requests/{id}/cancel；无论服务端是否已过期，收到 200 {ok:true} 即视为成功。 */
  async cancelRequest(requestId, { signal, timeoutMs = this.cancelTimeoutMs } = {}) {
    try {
      const res = await this._request('POST', `/v1/requests/${encodeURIComponent(requestId)}/cancel`, {
        body: {}, signal, timeoutMs,
      });
      return res.status === 200 && res.json?.ok === true;
    } catch {
      return false;
    }
  }

  /**
   * GET /v1/navigation?wait_ms=N 长轮询一次（仅 host 侧 relay 调用；凭据不进页面）。
   * @returns {Promise<{kind:'target',target:{id:string,session_id:string,agent:string,created_at?:number}}|{kind:'timeout'}|{kind:'error',status?:number,error?:string}>}
   */
  async getNavigation({ signal, waitMs = this.navPollWaitMs } = {}) {
    const waited = clampWait(waitMs);
    const res = await this._request('GET', `/v1/navigation?wait_ms=${waited}`, {
      signal, timeoutMs: waited + this.navPollMarginMs,
    });
    if (res.status === 204) return { kind: 'timeout' };
    if (res.status === 200) {
      const target = validateNavigationTarget(res.json);
      return target === null
        ? { kind: 'error', status: 200, error: 'invalid_navigation' }
        : { kind: 'target', target };
    }
    return { kind: 'error', status: res.status, error: res.error ?? 'unexpected_status' };
  }

  /** POST /v1/navigation/ack {id}。 */
  async ackNavigation(id, { signal, timeoutMs = this.requestTimeoutMs } = {}) {
    try {
      const res = await this._request('POST', '/v1/navigation/ack', { body: { id }, signal, timeoutMs });
      return res.status === 200 && res.json?.ok === true;
    } catch {
      return false;
    }
  }
}
