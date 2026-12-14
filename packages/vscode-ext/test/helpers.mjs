// Shared test fixtures: fake `vscode` API, local mock WinIsland core, harness.
// Everything here uses only Node built-ins; no real VS Code process is started.

import http from 'node:http';
import assert from 'node:assert/strict';
import { mkdtemp, mkdir, writeFile, rm } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import ext from '../extension.js';

const { createController, defaultSleep } = ext;

export const TOKEN_A = 'a'.repeat(64);
export const TOKEN_B = 'b'.repeat(64);
export const TOKEN_C = '0123456789abcdef'.repeat(4);
export const HOOK_A = '\\\\.\\pipe\\winisland-test-window-a';
export const HOOK_B = '\\\\.\\pipe\\winisland-test-window-b';

// ---------------------------------------------------------------------------
// Small async helpers
// ---------------------------------------------------------------------------

export function delay(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

export async function waitFor(predicate, options = {}) {
  const { timeout = 5000, interval = 8, message = 'condition' } = options;
  const deadline = Date.now() + timeout;
  let lastError;
  for (;;) {
    try {
      const value = await predicate();
      if (value) return value;
    } catch (error) {
      lastError = error;
    }
    if (Date.now() >= deadline) break;
    await delay(interval);
  }
  const detail = lastError ? ` (last error: ${lastError.message})` : '';
  throw new Error(`Timed out after ${timeout}ms waiting for ${message}${detail}`);
}

/** A sleep that records the *requested* delay but only really waits a few ms. */
export function captureSleep(recorded, maxActualMs = 6) {
  return (ms, signal) => {
    recorded.push(ms);
    return defaultSleep(Math.min(ms, maxActualMs), signal);
  };
}

/** Assert that logs contain no token and no 64-char hex string at all. */
export function assertLogsRedacted(outputLines, tokens = []) {
  for (const line of outputLines) {
    for (const token of tokens) {
      assert.equal(line.includes(token), false, `log line leaked a token: ${line}`);
    }
    assert.equal(/\b[0-9a-f]{64}\b/i.test(line), false, `log line contains a 64-hex secret-looking value: ${line}`);
  }
}

// ---------------------------------------------------------------------------
// Fake vscode
// ---------------------------------------------------------------------------

export function createFakeVscode(initialConfig = {}) {
  const config = { enabled: true, connectionFile: '', ...initialConfig };
  const outputLines = [];
  const outputChannels = [];
  const configListeners = new Set();
  const activeListeners = new Set();
  const closeListeners = new Set();
  const showCalls = [];
  const terminals = [];
  let activeTerminal;

  const makeDisposable = (set, listener) => ({
    dispose() {
      set.delete(listener);
    },
  });

  const vscode = {
    window: {
      terminals,
      get activeTerminal() {
        return activeTerminal;
      },
      set activeTerminal(value) {
        activeTerminal = value;
      },
      createOutputChannel(name) {
        const channel = {
          name,
          lines: [],
          disposed: false,
          appendLine(line) {
            this.lines.push(line);
            outputLines.push(line);
          },
          dispose() {
            channel.disposed = true;
          },
        };
        outputChannels.push(channel);
        return channel;
      },
      onDidChangeActiveTerminal(listener) {
        activeListeners.add(listener);
        return makeDisposable(activeListeners, listener);
      },
      onDidCloseTerminal(listener) {
        closeListeners.add(listener);
        return makeDisposable(closeListeners, listener);
      },
    },
    workspace: {
      getConfiguration(section) {
        if (section !== 'winisland') throw new Error(`unexpected configuration section: ${section}`);
        return {
          get(key, defaultValue) {
            return Object.prototype.hasOwnProperty.call(config, key) ? config[key] : defaultValue;
          },
        };
      },
      onDidChangeConfiguration(listener) {
        configListeners.add(listener);
        return makeDisposable(configListeners, listener);
      },
    },
  };

  return {
    vscode,
    terminals,
    outputLines,
    outputChannels,
    showCalls,
    config,
    get activeTerminal() {
      return activeTerminal;
    },
    setConfig(patch) {
      Object.assign(config, patch);
    },
    fireConfigChange(keys = ['winisland']) {
      const event = {
        affectsConfiguration(section) {
          return keys.some((key) => section === key || section.startsWith(`${key}.`) || key.startsWith(`${section}.`));
        },
      };
      for (const listener of [...configListeners]) listener(event);
    },
    changeConfig(patch, keys = ['winisland']) {
      Object.assign(config, patch);
      this.fireConfigChange(keys);
    },
    addTerminal({ name = 'terminal', cwd, showError } = {}) {
      const terminal = { name, creationOptions: cwd === undefined ? {} : { cwd } };
      terminal.show = (preserveFocus) => {
        showCalls.push({ terminal, preserveFocus });
        if (showError) throw showError;
      };
      terminals.push(terminal);
      return terminal;
    },
    removeTerminal(terminal) {
      const index = terminals.indexOf(terminal);
      if (index >= 0) terminals.splice(index, 1);
      if (activeTerminal === terminal) activeTerminal = undefined;
      for (const listener of [...closeListeners]) listener(terminal);
    },
    activateTerminal(terminal) {
      activeTerminal = terminal;
      for (const listener of [...activeListeners]) listener(terminal);
    },
    listenerCounts() {
      return { config: configListeners.size, active: activeListeners.size, close: closeListeners.size };
    },
  };
}

// ---------------------------------------------------------------------------
// Mock WinIsland core
// ---------------------------------------------------------------------------

export function makeConnection(port, token, extra = {}) {
  return {
    v: 1,
    pid: process.pid,
    port,
    token,
    pipe: '\\\\.\\pipe\\winisland-test',
    started_at: new Date().toISOString(),
    version: '0.1.0-test',
    ...extra,
  };
}

export async function writeConnectionFile(filePath, connection) {
  await mkdir(path.dirname(filePath), { recursive: true });
  await writeFile(filePath, JSON.stringify(connection, null, 2), 'utf8');
}

function sendJson(res, status, value) {
  if (res.writableEnded || res.destroyed) return;
  const body = Buffer.from(JSON.stringify(value), 'utf8');
  res.writeHead(status, {
    'content-type': 'application/json; charset=utf-8',
    'content-length': body.length,
  });
  res.end(body);
}

function sendText(res, status, text, contentType = 'application/json; charset=utf-8') {
  if (res.writableEnded || res.destroyed) return;
  const body = Buffer.from(text, 'utf8');
  res.writeHead(status, { 'content-type': contentType, 'content-length': body.length });
  res.end(body);
}

function send204(res) {
  if (res.writableEnded || res.destroyed) return;
  res.writeHead(204);
  res.end();
}

/**
 * Local HTTP server implementing the WinIsland core contract used by the
 * extension. It records every request, enforces the token header, validates
 * wait_ms, routes targets by `ipc`, long-polls for up to wait_ms and records
 * acks. `intercept` can override any request (error injection, raw bodies).
 */
export async function startMockCore(options = {}) {
  const token = options.token || TOKEN_A;
  const mode = options.mode || 'longpoll';
  const intercept = typeof options.intercept === 'function' ? options.intercept : null;
  const state = {
    requests: [],
    polls: [],
    acks: [],
    delivered: [],
    rejectedAuth: 0,
    handlerErrors: [],
    queue: [],
    waiters: new Set(),
    sockets: new Set(),
  };

  const matchesIpc = (target, ipc) => {
    const hook = target && target.ipc_hook;
    return hook === undefined || hook === null || hook === '' || hook === ipc;
  };

  const deliver = (waiter, target) => {
    clearTimeout(waiter.timer);
    state.waiters.delete(waiter);
    waiter.pollRecord.responded = 200;
    waiter.pollRecord.targetId = target.id;
    state.delivered.push(target);
    sendJson(waiter.res, 200, target);
  };

  const pump = () => {
    for (const waiter of [...state.waiters]) {
      if (waiter.res.writableEnded || waiter.res.destroyed) {
        clearTimeout(waiter.timer);
        state.waiters.delete(waiter);
        continue;
      }
      const index = state.queue.findIndex((target) => matchesIpc(target, waiter.ipc));
      if (index === -1) continue;
      const [target] = state.queue.splice(index, 1);
      deliver(waiter, target);
    }
  };

  const handle = async (req, res, url, rawBody, parsedBody) => {
    const record = {
      method: req.method,
      path: url.pathname,
      rawUrl: req.url,
      query: Object.fromEntries(url.searchParams.entries()),
      hasIpcParam: url.searchParams.has('ipc'),
      tokenHeader: req.headers['x-winisland-token'],
      contentType: req.headers['content-type'],
      headers: { ...req.headers },
      at: Date.now(),
    };
    state.requests.push(record);

    if (url.pathname.startsWith('/v1/') && record.tokenHeader !== token) {
      state.rejectedAuth += 1;
      sendJson(res, 401, { error: 'unauthorized' });
      return;
    }

    if (intercept) {
      const handled = await intercept({
        req,
        res,
        url,
        record,
        rawBody,
        parsedBody,
        state,
        token,
        sendJson: (status, value) => sendJson(res, status, value),
        sendText: (status, text, contentType) => sendText(res, status, text, contentType),
        send204: () => send204(res),
      });
      if (handled) return;
    }

    if (req.method === 'GET' && url.pathname === '/v1/editor/navigation') {
      const waitRaw = url.searchParams.get('wait_ms');
      if (waitRaw === null || !/^\d+$/.test(waitRaw) || Number(waitRaw) > 120000) {
        sendJson(res, 400, { error: 'invalid wait_ms' });
        return;
      }
      const waitMs = Number(waitRaw);
      const ipc = url.searchParams.get('ipc') || '';
      const pollRecord = { ...record, waitMs, ipc, responded: null, aborted: false };
      state.polls.push(pollRecord);
      record.poll = pollRecord;

      if (mode === 'immediate204') {
        const index = state.queue.findIndex((target) => matchesIpc(target, ipc));
        if (index >= 0) {
          const [target] = state.queue.splice(index, 1);
          pollRecord.responded = 200;
          pollRecord.targetId = target.id;
          state.delivered.push(target);
          sendJson(res, 200, target);
        } else {
          pollRecord.responded = 204;
          send204(res);
        }
        return;
      }

      const waiter = { ipc, res, pollRecord, timer: null };
      state.waiters.add(waiter);
      waiter.timer = setTimeout(() => {
        state.waiters.delete(waiter);
        if (!res.writableEnded && !res.destroyed) {
          pollRecord.responded = 204;
          send204(res);
        }
      }, waitMs);
      res.on('close', () => {
        if (!res.writableEnded) {
          clearTimeout(waiter.timer);
          state.waiters.delete(waiter);
          pollRecord.aborted = true;
        }
      });
      pump();
      return;
    }

    if (req.method === 'POST' && url.pathname === '/v1/navigation/ack') {
      if (!parsedBody || typeof parsedBody !== 'object' || Array.isArray(parsedBody) || typeof parsedBody.id !== 'string' || parsedBody.id.trim() === '') {
        sendJson(res, 400, { error: 'invalid_id' });
        return;
      }
      state.acks.push({ id: parsedBody.id, body: parsedBody, record, rawBody, at: Date.now() });
      sendJson(res, 200, { ok: true });
      return;
    }

    sendJson(res, 404, { error: 'not_found' });
  };

  const server = http.createServer((req, res) => {
    const chunks = [];
    req.on('data', (chunk) => chunks.push(chunk));
    req.on('error', () => {});
    req.on('end', () => {
      const rawBody = Buffer.concat(chunks).toString('utf8');
      let parsedBody;
      try {
        parsedBody = rawBody ? JSON.parse(rawBody) : undefined;
      } catch {
        parsedBody = undefined;
      }
      let url;
      try {
        url = new URL(req.url, 'http://127.0.0.1');
      } catch {
        sendJson(res, 400, { error: 'bad_url' });
        return;
      }
      handle(req, res, url, rawBody, parsedBody).catch((error) => {
        state.handlerErrors.push(error);
        try {
          if (!res.headersSent) sendJson(res, 500, { error: 'mock_handler_error' });
          else res.destroy();
        } catch {
          /* ignore */
        }
      });
    });
  });

  server.on('connection', (socket) => {
    state.sockets.add(socket);
    socket.on('close', () => state.sockets.delete(socket));
  });

  await new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', () => {
      server.off('error', reject);
      resolve();
    });
  });
  const address = server.address();
  const port = address.port;

  const core = {
    port,
    token,
    state,
    mode,
    enqueue(target) {
      state.queue.push({ ...target });
      pump();
    },
    get polls() {
      return state.polls;
    },
    get acks() {
      return state.acks;
    },
    get requests() {
      return state.requests;
    },
    async close() {
      for (const waiter of state.waiters) {
        clearTimeout(waiter.timer);
        waiter.pollRecord.aborted = true;
        try {
          waiter.res.destroy();
        } catch {
          /* ignore */
        }
      }
      state.waiters.clear();
      for (const socket of state.sockets) socket.destroy();
      await new Promise((resolve) => server.close(() => resolve()));
    },
  };
  return core;
}

// ---------------------------------------------------------------------------
// Harness: mock core + connection file + fake vscode + controller
// ---------------------------------------------------------------------------

/**
 * Start a mock core, write its connection.json, build a fake vscode + a
 * controller with test-friendly timings, register cleanup via t.after and
 * (unless options.start === false) start the controller.
 */
export async function createHarness(t, options = {}) {
  const core = options.core || (await startMockCore(options.coreOptions || {}));
  const dir = await mkdtemp(path.join(os.tmpdir(), 'winisland-vscode-test-'));
  const localAppData = path.join(dir, 'localappdata');
  const defaultConnectionFile = path.join(localAppData, 'WinIslandData', 'connection.json');
  const connectionFile = options.connectionAtDefault ? defaultConnectionFile : path.join(dir, 'connection.json');
  if (options.writeConnection !== false) {
    await writeConnectionFile(connectionFile, makeConnection(core.port, core.token, options.connectionExtra || {}));
  }
  const settings = {
    enabled: true,
    connectionFile: options.connectionAtDefault ? '' : connectionFile,
    ...(options.settings || {}),
  };
  const fake = createFakeVscode(settings);
  const output = fake.vscode.window.createOutputChannel('WinIsland');
  const env = {
    LOCALAPPDATA: localAppData,
    VSCODE_IPC_HOOK_CLI: HOOK_A,
    ...(options.env || {}),
  };
  const controller = createController({
    vscode: fake.vscode,
    output,
    env,
    waitMs: 5000,
    requestTimeoutMs: 5500,
    ackTimeoutMs: 800,
    backoffBaseMs: 12,
    backoffMaxMs: 36,
    ...(options.controllerOptions || {}),
  });

  t.after(async () => {
    controller.dispose();
    if (!options.core) await core.close();
    await rm(dir, { recursive: true, force: true });
  });

  if (options.writeConnection !== false && options.connectionAtDefault) {
    // Default-path lookup is exercised through env.LOCALAPPDATA.
    assert.equal(settings.connectionFile, '');
  }

  if (options.start !== false) controller.start();
  return { core, dir, localAppData, connectionFile, defaultConnectionFile, fake, output, env, controller, settings };
}

/** Build a minimal valid target object. */
export function makeTarget(overrides = {}) {
  return {
    id: 'target-1',
    session_id: 'session-1',
    agent: 'dsh',
    created_at: new Date().toISOString(),
    ...overrides,
  };
}
