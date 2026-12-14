'use strict';

/**
 * WinIsland — "jump back to terminal" extension for the VS Code family
 * (VS Code / Cursor / Windsurf / Antigravity IDE compatible APIs).
 *
 * The extension is a tiny local long-poll client for the WinIsland core:
 *
 *   GET  /v1/editor/navigation?wait_ms=20000&ipc=<VSCODE_IPC_HOOK_CLI>
 *        200 -> target JSON, 204 -> nothing yet
 *   POST /v1/navigation/ack  {"id":"<target.id>"}
 *
 * Design notes:
 *  - Zero third-party runtime dependencies; only Node built-ins and the
 *    `vscode` API module, which is required lazily (inside activate) so the
 *    pure helpers/controller can be unit-tested without a real VS Code host.
 *  - Everything is injectable (vscode, fetch, env, sleep, fs) so the tests run
 *    against a fake `vscode` object and a local mock HTTP core.
 *  - Nothing in the polling loop is allowed to escape as an unhandled
 *    rejection. Logging never includes the connection token.
 */

const fs = require('node:fs/promises');
const path = require('node:path');
const os = require('node:os');

const OUTPUT_CHANNEL_NAME = 'WinIsland';
const DEFAULT_WAIT_MS = 20000;
const MAX_WAIT_MS = 120000;
const DEFAULT_REQUEST_GRACE_MS = 5000;
const DEFAULT_ACK_TIMEOUT_MS = 5000;
const DEFAULT_BACKOFF_BASE_MS = 1500;
const DEFAULT_BACKOFF_MAX_MS = 5000;
const MAX_BACKOFF_ATTEMPT = 30;
const TOKEN_PATTERN = /^[0-9a-f]{64}$/;
const HEX64_PATTERN = /\b[0-9a-f]{64}\b/gi;
const CONNECTION_SUBDIR = 'WinIslandData';
const CONNECTION_FILE_NAME = 'connection.json';

/** Controller created by the most recent activate() call (for deactivate()). */
let activeController;

function clampInteger(value, fallback, min, max) {
  const number = typeof value === 'number' && Number.isFinite(value) ? Math.floor(value) : fallback;
  return Math.min(max, Math.max(min, number));
}

function positiveNumber(value, fallback) {
  return typeof value === 'number' && Number.isFinite(value) && value > 0 ? value : fallback;
}

// ---------------------------------------------------------------------------
// Connection file
// ---------------------------------------------------------------------------

/**
 * Default connection file: %LOCALAPPDATA%\WinIslandData\connection.json.
 * Falls back to %USERPROFILE%\AppData\Local (and finally the OS home) when
 * LOCALAPPDATA is not present in the injected environment.
 */
function defaultConnectionFile(env = process.env) {
  const source = env && typeof env === 'object' ? env : {};
  const localAppData = typeof source.LOCALAPPDATA === 'string' ? source.LOCALAPPDATA.trim() : '';
  if (localAppData) {
    return path.join(localAppData, CONNECTION_SUBDIR, CONNECTION_FILE_NAME);
  }
  const userProfile = typeof source.USERPROFILE === 'string' ? source.USERPROFILE.trim() : '';
  if (userProfile) {
    return path.join(userProfile, 'AppData', 'Local', CONNECTION_SUBDIR, CONNECTION_FILE_NAME);
  }
  return path.join(os.homedir(), 'AppData', 'Local', CONNECTION_SUBDIR, CONNECTION_FILE_NAME);
}

/**
 * Validate a parsed connection.json.
 * Returns { ok: true, connection: { v, port, token } } or { ok: false, reason }.
 * Reasons never contain the token or raw file contents.
 */
function validateConnection(value) {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) {
    return { ok: false, reason: 'connection is not an object' };
  }
  if (value.v !== 1) {
    return { ok: false, reason: 'unsupported connection version (expected v === 1)' };
  }
  if (!Number.isInteger(value.port) || value.port < 1 || value.port > 65535) {
    return { ok: false, reason: 'port must be an integer in 1..65535' };
  }
  if (typeof value.token !== 'string' || !TOKEN_PATTERN.test(value.token)) {
    return { ok: false, reason: 'token must be 64 lowercase hexadecimal characters' };
  }
  return { ok: true, connection: { v: 1, port: value.port, token: value.token } };
}

/**
 * Read + validate connection.json. Rejects with an Error carrying a short
 * `.code` and `.kind`; the message is safe to log (no token / no file body).
 */
async function readConnection(filePath, options = {}) {
  const fsImpl = options.fsImpl || fs;
  let text;
  try {
    text = await fsImpl.readFile(filePath, 'utf8');
  } catch (error) {
    const code = error && typeof error.code === 'string' ? error.code : 'READ_FAILED';
    const wrapped = new Error(`connection file read failed (${code})`);
    wrapped.code = code;
    wrapped.kind = 'read';
    throw wrapped;
  }
  let parsed;
  try {
    parsed = JSON.parse(text);
  } catch {
    // Deliberately drop the SyntaxError message: it can quote file contents.
    const wrapped = new Error('connection file is not valid JSON');
    wrapped.code = 'EINVALIDJSON';
    wrapped.kind = 'parse';
    throw wrapped;
  }
  const result = validateConnection(parsed);
  if (!result.ok) {
    const wrapped = new Error(`connection file rejected: ${result.reason}`);
    wrapped.code = 'EINVALIDCONNECTION';
    wrapped.kind = 'validate';
    throw wrapped;
  }
  return result.connection;
}

// ---------------------------------------------------------------------------
// Target parsing
// ---------------------------------------------------------------------------

/**
 * Parse the body of a 200 navigation response.
 * Only `id` is required by this extension (it is needed for the ack); the
 * other fields are informational and tolerated if missing.
 */
function parseTargetText(text) {
  let parsed;
  try {
    parsed = JSON.parse(text);
  } catch {
    return { ok: false, reason: 'target is not valid JSON' };
  }
  if (parsed === null || typeof parsed !== 'object' || Array.isArray(parsed)) {
    return { ok: false, reason: 'target is not an object' };
  }
  if (typeof parsed.id !== 'string' || parsed.id.trim() === '') {
    return { ok: false, reason: 'target.id is missing or empty' };
  }
  return { ok: true, target: parsed };
}

// ---------------------------------------------------------------------------
// Terminal matching
// ---------------------------------------------------------------------------

/**
 * Normalize a Windows directory path for comparison: forward slashes to
 * backslashes, duplicate separators collapsed, trailing separators removed
 * (drive roots keep theirs), lower-cased. This is a lexical normalization
 * only (no filesystem access, no short-name / symlink resolution).
 */
function normalizeCwd(value) {
  if (typeof value !== 'string') return '';
  let result = value.trim();
  if (!result) return '';
  result = result.replace(/\//g, '\\');
  result = result.replace(/\\{2,}/g, '\\');
  result = result.replace(/\\+$/g, '');
  if (/^[a-z]:$/i.test(result)) result += '\\';
  return result.toLowerCase();
}

function cwdToPath(cwd) {
  if (typeof cwd === 'string') return cwd;
  if (cwd && typeof cwd === 'object' && typeof cwd.fsPath === 'string') return cwd.fsPath;
  return '';
}

function basenameOf(cwd) {
  if (typeof cwd !== 'string') return '';
  const trimmed = cwd.trim().replace(/\//g, '\\').replace(/\\+$/g, '');
  if (!trimmed) return '';
  const parts = trimmed.split('\\');
  const base = parts[parts.length - 1];
  if (!base || /^[a-z]:$/i.test(base)) return '';
  return base;
}

/**
 * Pick the terminal for a target.
 *
 * Priority:
 *   1. terminal.creationOptions.cwd equals target.cwd after normalization
 *      (Windows: case-insensitive, slash-insensitive, trailing slash ignored)
 *   2. terminal.name equals target.cwd's basename, then contains it
 *      (case-insensitive)
 *   3. the only terminal, if there is exactly one
 *   4. otherwise the most recently active terminal, then the active terminal,
 *      then the last terminal in the list
 *   5. no terminals -> { terminal: undefined, reason: 'no-terminals' }
 *
 * `state` = { lastActiveTerminal, activeTerminal }; both are optional.
 * Within a matching tier the most recently active matching terminal wins,
 * then the active matching terminal, then the first match.
 */
function pickTerminal(terminals, target, state = {}) {
  const list = Array.isArray(terminals) ? terminals.filter(Boolean) : [];
  if (list.length === 0) {
    return { terminal: undefined, reason: 'no-terminals' };
  }
  const targetCwd = target && typeof target.cwd === 'string' ? target.cwd : '';
  const lastActive = state.lastActiveTerminal && list.includes(state.lastActiveTerminal) ? state.lastActiveTerminal : undefined;
  const active = state.activeTerminal && list.includes(state.activeTerminal) ? state.activeTerminal : undefined;

  const prefer = (matches, reason) => {
    let chosen;
    if (lastActive && matches.includes(lastActive)) chosen = lastActive;
    else if (active && matches.includes(active)) chosen = active;
    else chosen = matches[0];
    return { terminal: chosen, reason };
  };

  const normalizedTarget = normalizeCwd(targetCwd);
  if (normalizedTarget) {
    const cwdMatches = list.filter((terminal) => {
      const creation = terminal.creationOptions;
      return normalizeCwd(cwdToPath(creation && creation.cwd)) === normalizedTarget;
    });
    if (cwdMatches.length > 0) return prefer(cwdMatches, 'cwd');
  }

  const base = basenameOf(targetCwd);
  if (base) {
    const baseLower = base.toLowerCase();
    const exact = list.filter((terminal) => typeof terminal.name === 'string' && terminal.name.trim().toLowerCase() === baseLower);
    if (exact.length > 0) return prefer(exact, 'name-exact');
    const partial = list.filter((terminal) => typeof terminal.name === 'string' && terminal.name.trim().toLowerCase().includes(baseLower));
    if (partial.length > 0) return prefer(partial, 'name-contains');
  }

  if (list.length === 1) return { terminal: list[0], reason: 'only-terminal' };
  if (lastActive) return { terminal: lastActive, reason: 'last-active' };
  if (active) return { terminal: active, reason: 'active-terminal' };
  return { terminal: list[list.length - 1], reason: 'last-terminal' };
}

// ---------------------------------------------------------------------------
// Backoff, URLs, sleep
// ---------------------------------------------------------------------------

/**
 * Exponential backoff: base, 2*base, 4*base, ... capped at max.
 * Defaults: 1500ms -> 3000ms -> 5000ms -> 5000ms ...
 */
function computeBackoffDelay(attempt, options = {}) {
  const baseMs = positiveNumber(options.baseMs, DEFAULT_BACKOFF_BASE_MS);
  const maxMs = Math.max(baseMs, positiveNumber(options.maxMs, Math.max(DEFAULT_BACKOFF_MAX_MS, baseMs)));
  const safeAttempt = Number.isFinite(attempt) ? Math.min(MAX_BACKOFF_ATTEMPT, Math.max(0, Math.floor(attempt))) : 0;
  return Math.min(maxMs, baseMs * 2 ** safeAttempt);
}

function buildNavigationUrl(port, waitMs, ipc) {
  const url = new URL(`http://127.0.0.1:${port}/v1/editor/navigation`);
  url.searchParams.set('wait_ms', String(waitMs));
  // Always set the parameter, even when the environment has no CLI hook:
  // the core uses it to route a target to the VS Code window owning it.
  url.searchParams.set('ipc', typeof ipc === 'string' ? ipc : '');
  return url.toString();
}

function buildAckUrl(port) {
  return new URL(`http://127.0.0.1:${port}/v1/navigation/ack`).toString();
}

/**
 * setTimeout-based sleep that resolves early (never rejects) when the signal
 * aborts, clearing its timer. Injectable via createController({ sleep }).
 */
function defaultSleep(ms, signal) {
  return new Promise((resolve) => {
    if (signal && signal.aborted) {
      resolve();
      return;
    }
    let settled = false;
    const finish = () => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      if (signal) signal.removeEventListener('abort', finish);
      resolve();
    };
    const timer = setTimeout(finish, Math.max(0, ms));
    if (signal) signal.addEventListener('abort', finish, { once: true });
  });
}

// ---------------------------------------------------------------------------
// Controller
// ---------------------------------------------------------------------------

class NavigationController {
  constructor(options) {
    if (!options || !options.vscode) {
      throw new TypeError('createController requires { vscode }');
    }
    const vscode = options.vscode;
    this._vscode = vscode;
    this._output = options.output || null;
    this._env = options.env || process.env;
    this._fetch = typeof options.fetchImpl === 'function' ? options.fetchImpl : globalThis.fetch;
    this._fs = options.fsImpl || fs;
    this._sleep = typeof options.sleep === 'function' ? options.sleep : defaultSleep;

    this._waitMs = clampInteger(options.waitMs, DEFAULT_WAIT_MS, 0, MAX_WAIT_MS);
    const grace = options.requestGraceMs === undefined ? DEFAULT_REQUEST_GRACE_MS : Math.max(0, Number(options.requestGraceMs) || 0);
    this._requestTimeoutMs = positiveNumber(options.requestTimeoutMs, this._waitMs + grace);
    this._ackTimeoutMs = positiveNumber(options.ackTimeoutMs, DEFAULT_ACK_TIMEOUT_MS);
    this._backoffBaseMs = positiveNumber(options.backoffBaseMs, DEFAULT_BACKOFF_BASE_MS);
    this._backoffMaxMs = Math.max(this._backoffBaseMs, positiveNumber(options.backoffMaxMs, Math.max(DEFAULT_BACKOFF_MAX_MS, this._backoffBaseMs)));

    this._settings = null;
    this._started = false;
    this._disposed = false;
    this._run = null;
    this._runSeq = 0;
    this._lastAnnounced = null;
    this._lastActiveTerminal = undefined;
    this._secrets = new Set();
    this._subscriptions = [];

    this._registerListeners();
  }

  // ---- public lifecycle --------------------------------------------------

  start() {
    if (this._disposed || this._started) return;
    this._started = true;
    this._log('WinIsland extension activated');
    this._applySettings('start');
  }

  /** Force a clean poller restart (also used internally on config changes). */
  restart(reason = 'manual restart') {
    if (this._disposed) return;
    if (!this._started) {
      this.start();
      return;
    }
    this._applySettings(reason, true);
  }

  dispose() {
    if (this._disposed) return;
    this._disposed = true;
    this._stopRun('dispose');
    for (const disposable of this._subscriptions.splice(0)) {
      try {
        if (disposable && typeof disposable.dispose === 'function') disposable.dispose();
      } catch {
        /* never let cleanup throw into VS Code */
      }
    }
  }

  // ---- settings & listeners ---------------------------------------------

  _registerListeners() {
    const vscode = this._vscode;
    const workspace = vscode.workspace;
    const window = vscode.window;

    if (workspace && typeof workspace.onDidChangeConfiguration === 'function') {
      try {
        const disposable = workspace.onDidChangeConfiguration((event) => this._onConfigurationChanged(event));
        if (disposable) this._subscriptions.push(disposable);
      } catch (error) {
        this._log(`could not subscribe to configuration changes: ${this._describeError(error)}`);
      }
    }
    if (window && typeof window.onDidChangeActiveTerminal === 'function') {
      try {
        const disposable = window.onDidChangeActiveTerminal((terminal) => {
          this._lastActiveTerminal = terminal || undefined;
        });
        if (disposable) this._subscriptions.push(disposable);
      } catch (error) {
        this._log(`could not subscribe to active terminal changes: ${this._describeError(error)}`);
      }
    }
    if (window && typeof window.onDidCloseTerminal === 'function') {
      try {
        const disposable = window.onDidCloseTerminal((terminal) => {
          if (this._lastActiveTerminal === terminal) this._lastActiveTerminal = undefined;
        });
        if (disposable) this._subscriptions.push(disposable);
      } catch (error) {
        this._log(`could not subscribe to terminal close events: ${this._describeError(error)}`);
      }
    }
  }

  _readSettings() {
    let enabled = true;
    let connectionFileValue = '';
    try {
      const config = this._vscode.workspace.getConfiguration('winisland');
      if (config && typeof config.get === 'function') {
        enabled = config.get('enabled', true) !== false;
        const rawFile = config.get('connectionFile', '');
        connectionFileValue = typeof rawFile === 'string' ? rawFile.trim() : '';
      }
    } catch (error) {
      this._log(`could not read winisland settings; using defaults: ${this._describeError(error)}`);
    }
    return {
      enabled,
      connectionFile: connectionFileValue || defaultConnectionFile(this._env),
    };
  }

  _onConfigurationChanged(event) {
    if (this._disposed || !this._started) return;
    let affectsUs = true;
    try {
      if (event && typeof event.affectsConfiguration === 'function') {
        affectsUs = event.affectsConfiguration('winisland') === true;
      }
    } catch {
      affectsUs = true;
    }
    if (!affectsUs) return;
    try {
      this._applySettings('configuration changed', false);
    } catch (error) {
      this._log(`failed to apply configuration change: ${this._describeError(error)}`);
    }
  }

  _applySettings(reason, force) {
    const next = this._readSettings();
    const previous = this._settings;
    this._settings = next;

    if (!next.enabled) {
      if (this._run) {
        this._stopRun('disabled');
        this._log('winisland.enabled is false; polling stopped');
      } else if (!previous || previous.enabled !== false) {
        this._log('winisland.enabled is false; not polling');
      }
      return;
    }

    const changed = !previous || previous.enabled !== true || previous.connectionFile !== next.connectionFile;
    if (changed || force || !this._run) {
      if (previous && this._run && (changed || force)) {
        this._log('WinIsland settings changed; restarting poller');
      }
      this._startRun(reason);
    }
  }

  _ipcValue() {
    const value = this._env && this._env.VSCODE_IPC_HOOK_CLI;
    return typeof value === 'string' ? value : '';
  }

  // ---- poller lifecycle --------------------------------------------------

  _startRun(reason) {
    this._stopRun('restart');
    const run = {
      abort: new AbortController(),
      id: ++this._runSeq,
      failures: 0,
      reason,
      signal: null,
    };
    run.signal = run.abort.signal;
    this._run = run;
    this._lastAnnounced = null;
    this._log(
      `poller started (${reason}); wait_ms=${this._waitMs}; ipc=${this._ipcValue() ? 'set' : 'empty'}; connectionFile="${this._settings.connectionFile}"`,
    );
    // Attach a catch even though _runLoop is written not to throw: the loop
    // must never surface as an unhandled rejection inside the extension host.
    this._runPromise = this._runLoop(run).catch((error) => {
      if (this._isLive(run)) this._log(`poller loop error: ${this._describeError(error)}`);
    });
  }

  _stopRun(reason) {
    const run = this._run;
    if (!run) return;
    this._run = null;
    try {
      run.abort.abort();
    } catch {
      /* already aborted */
    }
    this._log(`poller stopped (${reason})`);
  }

  _isLive(run) {
    return !this._disposed && this._run === run && !run.signal.aborted;
  }

  async _runLoop(run) {
    while (this._isLive(run)) {
      const settings = this._settings;
      const file = settings ? settings.connectionFile : defaultConnectionFile(this._env);

      let connection;
      try {
        connection = await readConnection(file, { fsImpl: this._fs });
      } catch (error) {
        if (!this._isLive(run)) break;
        this._log(`connection unavailable: ${this._describeError(error)} [${file}]`);
        if (!(await this._backoff(run))) break;
        continue;
      }
      if (!this._isLive(run)) break;
      this._rememberSecret(connection.token);

      const announcedKey = `${file}|${connection.port}`;
      if (this._lastAnnounced !== announcedKey) {
        this._lastAnnounced = announcedKey;
        this._log(`connected to WinIsland at 127.0.0.1:${connection.port}; ipc=${this._ipcValue() ? 'set' : 'empty'}`);
      }

      let response;
      try {
        response = await this._request(run, {
          method: 'GET',
          url: buildNavigationUrl(connection.port, this._waitMs, this._ipcValue()),
          headers: {
            'x-winisland-token': connection.token,
            accept: 'application/json',
          },
          timeoutMs: this._requestTimeoutMs,
        });
      } catch (error) {
        if (!this._isLive(run)) break;
        this._log(`poll request failed: ${this._describeError(error)}`);
        if (!(await this._backoff(run))) break;
        continue;
      }
      if (!this._isLive(run)) break;

      if (response.status === 204) {
        // Long-poll ended with no task: immediately start the next long-poll.
        run.failures = 0;
        continue;
      }

      if (response.status === 200) {
        const parsed = parseTargetText(response.text);
        if (!parsed.ok) {
          this._log(`ignoring malformed navigation target: ${parsed.reason}`);
          if (!(await this._backoff(run))) break;
          continue;
        }
        run.failures = 0;
        try {
          await this._handleTarget(run, connection, parsed.target);
        } catch (error) {
          if (!this._isLive(run)) break;
          this._log(`failed to handle navigation target: ${this._describeError(error)}`);
          if (!(await this._backoff(run))) break;
          continue;
        }
        continue;
      }

      // 400 / 401 / 403 / 404 / 5xx / anything else: log status only (never
      // response headers or bodies) and retry with backoff.
      this._log(`poll returned HTTP ${response.status}${httpHint(response.status)}`);
      if (!(await this._backoff(run))) break;
    }
  }

  async _backoff(run) {
    if (!this._isLive(run)) return false;
    const attempt = run.failures;
    run.failures = Math.min(MAX_BACKOFF_ATTEMPT, run.failures + 1);
    const delay = computeBackoffDelay(attempt, { baseMs: this._backoffBaseMs, maxMs: this._backoffMaxMs });
    this._log(`retrying in ${Math.round(delay)} ms`);
    try {
      await this._sleep(delay, run.signal);
    } catch (error) {
      if (!this._isLive(run)) return false;
      this._log(`backoff wait interrupted: ${this._describeError(error)}`);
    }
    return this._isLive(run);
  }

  /**
   * Perform one HTTP request and buffer its body. The abort controller and
   * timeout stay armed until the body has been consumed, so a stalled body
   * cannot hang the loop and dispose()/restart() abort in-flight requests.
   */
  async _request(run, { method, url, headers, body, timeoutMs }) {
    if (typeof this._fetch !== 'function') {
      throw new Error('global fetch is not available in this runtime');
    }
    const controller = new AbortController();
    let timedOut = false;
    const onAbort = () => {
      try {
        controller.abort();
      } catch {
        /* ignore */
      }
    };
    if (run.signal.aborted) onAbort();
    else run.signal.addEventListener('abort', onAbort, { once: true });
    const timer = setTimeout(() => {
      timedOut = true;
      onAbort();
    }, timeoutMs);
    try {
      const response = await this._fetch(url, {
        method,
        headers,
        body,
        signal: controller.signal,
      });
      const text = await response.text();
      return { status: response.status, ok: Boolean(response.ok), text };
    } catch (error) {
      if (timedOut) {
        const timeoutError = new Error(`request timed out after ${timeoutMs} ms`);
        timeoutError.code = 'ETIMEDOUT';
        throw timeoutError;
      }
      if (run.signal.aborted) {
        const aborted = new Error('request aborted');
        aborted.code = 'EABORTED';
        throw aborted;
      }
      throw error;
    } finally {
      clearTimeout(timer);
      run.signal.removeEventListener('abort', onAbort);
    }
  }

  // ---- target handling ---------------------------------------------------

  async _handleTarget(run, connection, target) {
    const window = this._vscode.window || {};
    const terminals = Array.isArray(window.terminals) ? window.terminals : [];
    const choice = pickTerminal(terminals, target, {
      lastActiveTerminal: this._lastActiveTerminal,
      activeTerminal: window.activeTerminal,
    });
    const label = describeTarget(target);

    if (!choice.terminal) {
      // Contract: the core pops a target when the GET returns it. Not acking
      // would leave the target pending/stuck forever, so we ack even though
      // there is nothing to show, and make the situation visible in the log.
      this._log(`no terminal available for ${label} (terminals=0); acknowledging target without switching`);
    } else {
      const terminalName = typeof choice.terminal.name === 'string' ? choice.terminal.name : 'terminal';
      try {
        // false = preserveFocus: do not keep the editor focused; reveal the terminal.
        choice.terminal.show(false);
        this._log(`target ${label} -> terminal "${terminalName}" (matched by ${choice.reason}); revealing terminal`);
      } catch (error) {
        // Still ack: the target has already been popped by the GET, and a
        // failing show() must not wedge the core's navigation queue.
        this._log(`terminal.show(false) failed for "${terminalName}": ${this._describeError(error)}; acknowledging target anyway`);
      }
    }

    await this._ack(run, connection, target.id, label);
  }

  async _ack(run, connection, id, label) {
    let response;
    try {
      response = await this._request(run, {
        method: 'POST',
        url: buildAckUrl(connection.port),
        headers: {
          'x-winisland-token': connection.token,
          'content-type': 'application/json',
          accept: 'application/json',
        },
        body: JSON.stringify({ id }),
        timeoutMs: this._ackTimeoutMs,
      });
    } catch (error) {
      if (!this._isLive(run)) return false;
      this._log(`ack request failed for ${label}: ${this._describeError(error)}`);
      return false;
    }
    if (!this._isLive(run)) return false;
    if (response.status >= 200 && response.status < 300) {
      this._log(`acknowledged ${label}`);
      return true;
    }
    this._log(`ack for ${label} returned HTTP ${response.status}`);
    return false;
  }

  // ---- logging -----------------------------------------------------------

  _rememberSecret(token) {
    if (typeof token === 'string' && token) this._secrets.add(token);
  }

  _redactText(text) {
    let output = String(text);
    for (const secret of this._secrets) {
      if (secret) output = output.split(secret).join('[redacted]');
    }
    return output.replace(HEX64_PATTERN, '[redacted]');
  }

  _describeError(error) {
    if (!error) return 'unknown error';
    if (typeof error === 'string') return this._redactText(error).slice(0, 400);
    const name = error.name && error.name !== 'Error' ? `${error.name}: ` : '';
    const code = error.code ? `[${error.code}] ` : '';
    const message = typeof error.message === 'string' ? error.message : String(error);
    let causeCode = '';
    if (error.cause && typeof error.cause === 'object' && typeof error.cause.code === 'string') {
      causeCode = ` (cause: ${error.cause.code})`;
    }
    return this._redactText(`${name}${code}${message}${causeCode}`).slice(0, 400);
  }

  _log(message) {
    const line = `[${new Date().toISOString()}] ${this._redactText(message)}`;
    try {
      if (this._output && typeof this._output.appendLine === 'function') this._output.appendLine(line);
    } catch {
      /* an OutputChannel that was already disposed must never break polling */
    }
  }
}

function httpHint(status) {
  switch (status) {
    case 400:
      return ' (bad request)';
    case 401:
    case 403:
      return ' (token rejected; waiting for the next connection.json or retrying)';
    case 404:
      return ' (editor navigation endpoint not found; core may be older or restarting)';
    default:
      return '';
  }
}

function describeTarget(target) {
  const agent = typeof target.agent === 'string' && target.agent ? target.agent : 'unknown-agent';
  const session = typeof target.session_id === 'string' && target.session_id ? target.session_id : '-';
  const cwd = typeof target.cwd === 'string' && target.cwd ? ` cwd="${target.cwd}"` : '';
  return `id=${target.id} agent=${agent} session=${session}${cwd}`;
}

/**
 * Create a controller. Required: { vscode }. Optional injectables:
 * output (OutputChannel-like), env, fetchImpl, fsImpl, sleep, waitMs,
 * requestTimeoutMs (or requestGraceMs), ackTimeoutMs, backoffBaseMs, backoffMaxMs.
 */
function createController(options) {
  return new NavigationController(options);
}

// ---------------------------------------------------------------------------
// Activation entry points
// ---------------------------------------------------------------------------

/**
 * VS Code calls activate(context). The optional second argument is only for
 * tests / embedding: { vscode, fetchImpl, env, sleep, fsImpl, output, ... }.
 * `vscode` is required lazily so importing this file never needs the module.
 */
function activate(context, injected = {}) {
  const options = injected && typeof injected === 'object' ? injected : {};
  const vscode = options.vscode || require('vscode');
  if (activeController) {
    try {
      activeController.dispose();
    } catch {
      /* ignore a failed cleanup of a previous incarnation */
    }
    activeController = undefined;
  }

  const output = vscode.window.createOutputChannel(OUTPUT_CHANNEL_NAME);
  const controller = createController({ ...options, vscode, output });
  activeController = controller;

  if (context && Array.isArray(context.subscriptions)) {
    context.subscriptions.push(output, controller);
  }
  controller.start();
  return controller;
}

function deactivate() {
  if (!activeController) return;
  const controller = activeController;
  activeController = undefined;
  try {
    controller.dispose();
  } catch {
    /* deactivate must never throw */
  }
}

module.exports = {
  activate,
  deactivate,
  createController,
  NavigationController,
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
  OUTPUT_CHANNEL_NAME,
  DEFAULT_WAIT_MS,
  MAX_WAIT_MS,
  DEFAULT_REQUEST_GRACE_MS,
  DEFAULT_ACK_TIMEOUT_MS,
  DEFAULT_BACKOFF_BASE_MS,
  DEFAULT_BACKOFF_MAX_MS,
};
