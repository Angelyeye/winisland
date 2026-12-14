// WinIsland × DeepSeek Harness（DSH）Cordis 插件：Host 入口。
// 设计参考：Daozai（MIT）integrations/deepseek-harness；本文件为 WinIsland 独立实现。
//
// 事件/字段名对照已安装的 DSH 0.3.0-rc.2 源码确认：
//   - dsh-session/src/types.ts：turn/start、turn/end{reason:{kind,error?}}、user/message、assistant/message、
//     tool/call{callId,name,arguments}、tool/result{message:{toolCallId,...}}、request/header{header:{config}}
//   - dsh-session-title/src/types.ts：session/title{title}
//   - dsh-user-approval/src/types.ts：approval/request req{agent,toolName,callId?,reason?,signal?}
//   - dsh-user-questions/src/types.ts：user-questions/request req{questions,agent?,signal?,wait?}；answers[{id,selected,custom?}]
// 连接与事件契约见 crates/core/src/protocol.rs 与 crates/core/src/server.rs。
import { randomUUID } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { WinislandClient, linkSignals } from './transport.mjs';
import { startRelay } from './relay.mjs';

export const name = 'winisland-dsh-plugin';

/** 单条事件与各类文本的尺寸上限，避免触及 WinIsland 128 KiB 请求体限制。 */
export const LIMITS = Object.freeze({
  maxEventBytes: 120 * 1024,
  turnTextChars: 60_000,
  turnTextBytes: 48_000,
  toolArgumentsBytes: 12_000,
  promptChars: 8_000,
  promptBytes: 8_000,
  approvalReasonChars: 4_000,
  approvalReasonBytes: 4_000,
  questionTextChars: 8_000,
  questionTextBytes: 16_000,
  maxCallsPerTurn: 64,
  maxTitleChars: 200,
});

export const TURN_OUTCOMES = Object.freeze(['completed', 'error', 'interrupted']);

/** 按字符数与 UTF-8 字节数双重截断，不切断代理对。 */
export function truncateUtf8(text, maxChars = Number.POSITIVE_INFINITY, maxBytes = Number.POSITIVE_INFINITY) {
  if (typeof text !== 'string' || text.length === 0) return '';
  if (text.length <= maxChars && Buffer.byteLength(text, 'utf8') <= maxBytes) return text;
  let out = '';
  let chars = 0;
  let bytes = 0;
  for (const ch of text) {
    if (chars >= maxChars) break;
    const code = ch.codePointAt(0) ?? 0;
    const size = code < 0x80 ? 1 : code < 0x800 ? 2 : code < 0x10000 ? 3 : 4;
    if (bytes + size > maxBytes) break;
    out += ch;
    chars += 1;
    bytes += size;
  }
  return out;
}

/** 折叠空白为一行并截断，用于工具摘要/标题。 */
export function oneLine(text, maxChars = 80) {
  const flat = String(text ?? '').replace(/\s+/g, ' ').trim();
  return truncateUtf8(flat, maxChars, Math.max(16, maxChars * 4));
}

/** 从 DSH 消息的 ContentBlock[] 中提取可见文本块（忽略 reasoning/tool-call/image 等）。 */
export function extractText(content) {
  if (typeof content === 'string') return content;
  if (!Array.isArray(content)) return '';
  const parts = [];
  for (const block of content) {
    if (block?.type === 'text' && typeof block.text === 'string') parts.push(block.text);
  }
  return parts.join('\n');
}

/**
 * 从 tool/call 的原始 arguments 字符串生成一行工具摘要；不合法 JSON 时退回压平后的原文。
 * @param {string} args
 */
export function summarizeToolArguments(args) {
  if (typeof args !== 'string' || args.trim().length === 0) return '';
  let parsed;
  try {
    parsed = JSON.parse(args);
  } catch {
    return oneLine(args, 80);
  }
  if (typeof parsed === 'string' && parsed.trim()) return oneLine(parsed, 80);
  if (parsed !== null && typeof parsed === 'object' && !Array.isArray(parsed)) {
    for (const key of ['command', 'cmd', 'script', 'file_path', 'path', 'pattern', 'query', 'url']) {
      const value = parsed[key];
      if (typeof value === 'string' && value.trim()) return oneLine(value, 80);
    }
  }
  return oneLine(args, 80);
}

/**
 * 把事件压到 maxBytes 以内（默认 120 KiB，低于 WinIsland 的 128 KiB 上限）。
 * 优先保留结构字段，按需截断文本/命令/问题；仍放不下时返回 null（调用方不发送）。
 */
export function fitEvent(event, maxBytes = LIMITS.maxEventBytes) {
  if (event === null || typeof event !== 'object') return null;
  const measure = (value) => {
    try { return Buffer.byteLength(JSON.stringify(value), 'utf8'); } catch { return Number.POSITIVE_INFINITY; }
  };
  let size = measure(event);
  if (size <= maxBytes) return event;
  let clone;
  try { clone = JSON.parse(JSON.stringify(event)); } catch { return null; }
  if (clone.raw !== undefined) {
    delete clone.raw;
    size = measure(clone);
    if (size <= maxBytes) return clone;
  }
  const slots = [];
  const add = (get, set, remove) => {
    const value = get();
    if (typeof value === 'string' && value.length > 0) slots.push({ get, set, remove });
  };
  add(() => clone.text, (v) => { clone.text = v; }, () => { delete clone.text; });
  add(() => clone.title, (v) => { clone.title = v; }, () => { delete clone.title; });
  add(() => clone.tool?.input, (v) => { clone.tool.input = v; }, () => { delete clone.tool.input; });
  add(() => clone.tool?.summary, (v) => { clone.tool.summary = v; }, () => { delete clone.tool.summary; });
  add(() => clone.approval?.command, (v) => { clone.approval.command = v; }, () => { delete clone.approval.command; });
  add(() => clone.approval?.reason, (v) => { clone.approval.reason = v; }, () => { delete clone.approval.reason; });
  add(() => clone.approval?.title, (v) => { clone.approval.title = v; }, () => { delete clone.approval.title; });
  add(() => clone.turn?.text, (v) => { clone.turn.text = v; }, () => { delete clone.turn.text; });
  add(() => clone.turn?.error, (v) => { clone.turn.error = v; }, () => { delete clone.turn.error; });
  for (const q of clone.question?.questions ?? []) {
    add(() => q.question, (v) => { q.question = v; }, () => { q.question = ''; });
    add(() => q.header, (v) => { q.header = v; }, () => { delete q.header; });
    for (const option of q.options ?? []) {
      add(() => option.description, (v) => { option.description = v; }, () => { delete option.description; });
    }
  }
  for (let round = 0; round < 256 && size > maxBytes; round += 1) {
    let longest = null;
    let longestBytes = 0;
    for (const slot of slots) {
      const value = slot.get();
      if (typeof value !== 'string') continue;
      const bytes = Buffer.byteLength(value, 'utf8');
      if (bytes > longestBytes) { longestBytes = bytes; longest = slot; }
    }
    if (longest === null || longestBytes === 0) break;
    const needToCut = size - maxBytes;
    let keepBytes = Math.max(0, longestBytes - needToCut - 16);
    if (keepBytes < 16) keepBytes = 0;
    if (keepBytes >= longestBytes) keepBytes = Math.floor(longestBytes / 2);
    if (keepBytes === 0) {
      longest.remove();
    } else {
      const next = truncateUtf8(longest.get(), Number.POSITIVE_INFINITY, keepBytes);
      if (next.length === 0) longest.remove();
      else longest.set(next);
    }
    size = measure(clone);
    if (size <= maxBytes) return clone;
  }
  return size <= maxBytes ? clone : null;
}

/**
 * 把 DSH 的 AskUserQuestionItem[] 归一化为 WinIsland QuestionInfo。
 * 带 intent（如 plan-review / approval 范围授权）或结构异常的问题返回 null，交由 DSH 原生处理。
 * @returns {{questions: Array<object>, deferred: boolean} | null}
 */
export function buildQuestionInfo(questions) {
  if (!Array.isArray(questions) || questions.length === 0) return null;
  const seen = new Set();
  const normalized = [];
  for (const q of questions) {
    if (q === null || typeof q !== 'object' || Array.isArray(q)) return null;
    if (q.intent !== undefined && q.intent !== null) return null;
    if (typeof q.id !== 'string' || q.id.trim().length === 0 || seen.has(q.id)) return null;
    if (typeof q.question !== 'string' || q.question.trim().length === 0) return null;
    if (q.multiSelect !== undefined && typeof q.multiSelect !== 'boolean') return null;
    if (q.options !== undefined && !Array.isArray(q.options)) return null;
    if (q.header !== undefined && q.header !== null && typeof q.header !== 'string') return null;
    if (q.detail !== undefined && q.detail !== null && typeof q.detail !== 'string') return null;
    const options = [];
    for (const option of q.options ?? []) {
      if (option === null || typeof option !== 'object' || typeof option.label !== 'string' || option.label.trim().length === 0) {
        return null;
      }
      if (option.description !== undefined && option.description !== null && typeof option.description !== 'string') return null;
      const item = { label: option.label };
      if (typeof option.description === 'string' && option.description.trim().length > 0) item.description = option.description;
      options.push(item);
    }
    seen.add(q.id);
    let text = q.question;
    // WinIsland QuestionItem 没有 detail 字段：把补充说明并进题干，避免丢失上下文。
    if (typeof q.detail === 'string' && q.detail.trim().length > 0) text = `${q.question}\n\n${q.detail}`;
    text = truncateUtf8(text, LIMITS.questionTextChars, LIMITS.questionTextBytes);
    const entry = {
      id: q.id,
      question: text,
      options,
      multi_select: q.multiSelect === true,
      allow_custom: true,
    };
    if (typeof q.header === 'string' && q.header.trim().length > 0) entry.header = q.header.trim();
    normalized.push(entry);
  }
  return { questions: normalized, deferred: false };
}

function normalizeAnswerValues(answer) {
  if (typeof answer === 'string') return [answer];
  if (Array.isArray(answer) && answer.every((value) => typeof value === 'string')) return answer;
  return null;
}

/**
 * 把 WinIsland Decision.answers（[{question_id, answer: string | string[]}]）转回 DSH 的
 * AskUserQuestionAnswer（{answers:[{id, selected: string[], custom?: string}]}）。
 *
 * 规则（与 WinIsland core 的问题作答 UI 对齐）：
 *  - 值等于某个选项 label → 进 selected；
 *  - 其余值 → 进 custom；单选取第一个非 label 值，多选则以换行合并多个非 label 值；
 *  - 必须为原请求中的每道题各提供一条非空答案，否则返回 null（调用方回退原生）。
 */
export function convertAnswers(info, answers) {
  if (info === null || typeof info !== 'object' || !Array.isArray(info.questions) || info.questions.length === 0) return null;
  if (!Array.isArray(answers) || answers.length === 0) return null;
  const byId = new Map();
  for (const answer of answers) {
    if (answer === null || typeof answer !== 'object' || Array.isArray(answer)) return null;
    if (typeof answer.question_id !== 'string' || answer.question_id.length === 0) return null;
    if (byId.has(answer.question_id)) return null;
    const values = normalizeAnswerValues(answer.answer);
    if (values === null) return null;
    byId.set(answer.question_id, values);
  }
  const result = [];
  for (const q of info.questions) {
    const values = byId.get(q.id);
    if (values === undefined) return null;
    const nonBlank = values.filter((value) => typeof value === 'string' && value.trim().length > 0);
    if (nonBlank.length === 0) return null;
    const labels = new Set((q.options ?? []).map((option) => option.label));
    const selected = [];
    const customs = [];
    for (const value of nonBlank) {
      if (labels.has(value)) selected.push(value);
      else customs.push(value);
    }
    let custom = '';
    if (customs.length > 0) custom = q.multi_select === true ? customs.join('\n') : customs[0];
    const item = { id: q.id, selected };
    if (custom.trim().length > 0) item.custom = custom;
    if (item.selected.length === 0 && item.custom === undefined) return null;
    result.push(item);
  }
  return { answers: result };
}

/** WinIsland 审批决定 → DSH ApprovalOutcome；不支持的决定返回 null（回退原生）。 */
export function mapApprovalDecision(decision) {
  switch (decision?.decision) {
    case 'allow_once': return 'allowed-once';
    case 'deny': return 'rejected';
    default: return null;
  }
}

/** 只处理普通根会话；子代理（origin === 'subagent'）的会话不出现在 WinIsland 会话列表。 */
export function isRootSession(session) {
  return typeof session?.id === 'string' && session.id.trim().length > 0 && session?.header?.origin !== 'subagent';
}

function newTurnRecord(newId, now) {
  return {
    id: newId(),
    startedAt: now(),
    text: '',
    calls: new Map(),
    assistantChars: 0,
    assistantBytes: 0,
  };
}

function codePointLength(text) {
  let count = 0;
  for (const _ of text) count += 1;
  return count;
}

function mapTurnEndReason(reason) {
  const kind = typeof reason?.kind === 'string' ? reason.kind : '';
  switch (kind) {
    case 'completed':
    case 'max-tokens':
      return { outcome: 'completed' };
    case 'aborted':
    case 'interrupted':
    case 'forked':
    case 'blocked':
      // 与 DSH 状态栏一致：只有 kind === 'error' 才视为错误；其余非完成原因归为中断。
      return { outcome: 'interrupted' };
    case 'error': {
      const failure = reason?.error;
      let message = '';
      if (typeof failure === 'string') message = failure;
      else if (typeof failure?.message === 'string') message = failure.message;
      if (!message.trim()) message = 'DeepSeek Harness turn failed';
      return { outcome: 'error', error: truncateUtf8(message, 2_000, 4_000) };
    }
    default:
      // 未知/新增的 TurnEndReason 按正常完成处理（与 core 对未知 outcome 的宽容策略一致）。
      return { outcome: 'completed' };
  }
}

/**
 * 创建 DSH session/event → WinIsland Event 的有状态映射器。
 * 同一个 attach 实例内共享 turns/titles/meta，审批处理通过 lookupCall 取回 tool/call 的原始参数。
 */
export function createEventMapper({ now = Date.now, newId = () => randomUUID() } = {}) {
  const turns = new Map();
  const titles = new Map();
  const sentTitles = new Map();
  const started = new Set();
  const metas = new Map();

  function titleFor(session) {
    if (!isRootSession(session)) return undefined;
    const id = session.id;
    let title = titles.get(id);
    if (typeof title !== 'string' || title.trim().length === 0) {
      // 已安装版本的 SessionHeader 没有 title；这里保留旧版/防御性回退。
      const fallback = typeof session?.header?.title === 'string' ? session.header.title : session?.title;
      if (typeof fallback === 'string' && fallback.trim().length > 0) title = fallback.trim();
    }
    return typeof title === 'string' && title.trim().length > 0 ? title : undefined;
  }

  function metaFor(sessionId) {
    const meta = metas.get(sessionId);
    return meta === undefined ? undefined : { ...meta };
  }

  function lookupCall(sessionId, callId) {
    if (typeof sessionId !== 'string' || typeof callId !== 'string') return undefined;
    const call = turns.get(sessionId)?.calls.get(callId);
    if (call === undefined) return undefined;
    return { name: call.name, arguments: call.arguments, summary: call.summary };
  }

  function currentTurnId(sessionId) {
    return turns.get(sessionId)?.id;
  }

  function updateMeta(sessionId, data) {
    const config = data?.header?.config;
    if (config === null || typeof config !== 'object') return;
    const next = {};
    if (typeof config.model === 'string' && config.model.trim().length > 0) next.model = truncateUtf8(config.model.trim(), 120, 240);
    if (typeof config.reasoningEffort === 'string' && config.reasoningEffort.trim().length > 0) {
      next.effort = truncateUtf8(config.reasoningEffort.trim(), 60, 120);
    }
    if (next.model !== undefined) metas.set(sessionId, next);
    else if (next.effort !== undefined && !metas.has(sessionId)) metas.set(sessionId, next);
  }

  function translate(session, event) {
    try {
      if (!isRootSession(session) || event === null || typeof event !== 'object') return [];
      const sid = session.id;
      const type = event.type;
      const data = event.data ?? {};
      const out = [];

      const make = (kind, extra) => {
        const result = { v: 1, type: 'event', source: 'dsh', kind, session_id: sid, ts: Math.trunc(now()) };
        const cwd = session.header?.cwd;
        if (typeof cwd === 'string' && cwd.trim().length > 0) result.cwd = cwd;
        const meta = metaFor(sid);
        if (meta !== undefined) result.meta = meta;
        return Object.assign(result, extra);
      };

      const ensureStarted = (refreshTitle = false) => {
        if (!started.has(sid)) {
          started.add(sid);
          const extra = {};
          const title = titleFor(session);
          if (title !== undefined) {
            extra.title = title;
            sentTitles.set(sid, title);
          }
          out.push(make('session_start', extra));
          return;
        }
        if (!refreshTitle) return;
        const title = titleFor(session);
        if (title === undefined || sentTitles.get(sid) === title) return;
        // 只在会话仍处于本轮进行中时同步标题（WinIsland 的 session_start 会把 Done/Error 重置为 Idle）；
        // 回合结束后的新标题留到下一次 prompt 再带出。回合进行中发 session_start 不影响 Working 状态。
        if (!turns.has(sid)) return;
        sentTitles.set(sid, title);
        out.push(make('session_start', { title }));
      };

      if (type === 'request/header') {
        updateMeta(sid, data);
        if (!started.has(sid)) ensureStarted(false);
        return out;
      }
      if (type === 'session/title') {
        const raw = data?.title;
        if (typeof raw === 'string' && raw.trim().length > 0) {
          titles.set(sid, truncateUtf8(raw.trim(), LIMITS.maxTitleChars, LIMITS.maxTitleChars * 4));
        }
        ensureStarted(true);
        return out;
      }

      // 其余任何实时会话事件都视为会话活动，保证 WinIsland 先收到 session_start。
      ensureStarted(false);

      if (type === 'turn/start') {
        turns.set(sid, newTurnRecord(newId, now));
        return out;
      }

      // assistant/message 可能携带 provider/model，作为 request/header 缺失时的兜底元数据。
      if (type === 'assistant/message') {
        const sourceModel = data?.message?.source?.model;
        if (typeof sourceModel === 'string' && sourceModel.trim().length > 0 && !metas.has(sid)) {
          metas.set(sid, { model: truncateUtf8(sourceModel.trim(), 120, 240) });
        }
      }

      const ensureTurn = () => {
        let turn = turns.get(sid);
        if (turn === undefined) {
          turn = newTurnRecord(newId, now);
          turns.set(sid, turn);
        }
        return turn;
      };

      if (type === 'user/message') {
        // 只有真人输入（source.kind === 'user'）才是 prompt；注入提示、工具回灌、迟到回答都忽略。
        if (data?.source?.kind !== 'user') return out;
        const content = data?.content ?? data?.message?.content;
        const text = truncateUtf8(extractText(content), LIMITS.promptChars, LIMITS.promptBytes);
        if (text.trim().length === 0) return out;
        const turn = ensureTurn();
        const extra = { text, turn_id: turn.id };
        const title = titleFor(session);
        if (title !== undefined) extra.title = title;
        out.push(make('prompt', extra));
        return out;
      }

      if (type === 'assistant/message') {
        const text = extractText(data?.message?.content ?? data?.content);
        if (text.trim().length === 0) return out;
        const turn = ensureTurn();
        const remainingChars = Math.max(0, LIMITS.turnTextChars - turn.assistantChars);
        const remainingBytes = Math.max(0, LIMITS.turnTextBytes - turn.assistantBytes);
        if (remainingChars === 0 || remainingBytes === 0) return out;
        const fitted = truncateUtf8(text, remainingChars, remainingBytes);
        if (fitted.length === 0) return out;
        turn.assistantChars += codePointLength(fitted);
        turn.assistantBytes += Buffer.byteLength(fitted, 'utf8');
        // 完成卡展示本轮最后一条非空助手消息；累计预算防止一轮内多次消息撑大状态。
        turn.text = fitted;
        return out;
      }

      if (type === 'tool/call') {
        const name = typeof data?.name === 'string' && data.name.trim().length > 0
          ? truncateUtf8(data.name, 120, 240)
          : 'tool';
        let args = '';
        if (typeof data?.arguments === 'string') args = data.arguments;
        else if (data?.arguments !== undefined && data?.arguments !== null) {
          try { args = JSON.stringify(data.arguments); } catch { args = ''; }
        }
        const summary = summarizeToolArguments(args);
        const withinInputLimit = args.length > 0 && Buffer.byteLength(args, 'utf8') <= LIMITS.toolArgumentsBytes;
        const turn = ensureTurn();
        const callId = typeof data?.callId === 'string' && data.callId.length > 0 ? data.callId : undefined;
        if (callId !== undefined && turn.calls.size < LIMITS.maxCallsPerTurn) {
          // 超限的 arguments 不保留原文，只留摘要供审批卡标题使用。
          turn.calls.set(callId, { name, arguments: withinInputLimit ? args : undefined, summary });
        }
        const tool = { name };
        if (summary.length > 0) tool.summary = truncateUtf8(summary, 160, 480);
        if (withinInputLimit) tool.input = args;
        out.push(make('tool_start', { turn_id: turn.id, tool }));
        return out;
      }

      if (type === 'tool/result') {
        const callId = [data?.message?.toolCallId, data?.message?.source?.callId, data?.callId]
          .find((value) => typeof value === 'string' && value.length > 0);
        const turn = turns.get(sid);
        const call = callId !== undefined && turn !== undefined ? turn.calls.get(callId) : undefined;
        if (callId !== undefined && turn !== undefined) turn.calls.delete(callId);
        const extra = {};
        if (turn !== undefined) extra.turn_id = turn.id;
        if (call !== undefined) extra.tool = { name: call.name };
        out.push(make('tool_end', extra));
        return out;
      }

      if (type === 'turn/end') {
        const turn = turns.get(sid);
        turns.delete(sid);
        const mapped = mapTurnEndReason(data?.reason);
        const turnInfo = { outcome: mapped.outcome };
        if (mapped.error !== undefined) turnInfo.error = mapped.error;
        if (turn !== undefined && turn.text.length > 0) turnInfo.text = turn.text;
        if (turn !== undefined) {
          turnInfo.duration_ms = Math.max(0, Math.round(now() - turn.startedAt));
        }
        const extra = { turn: turnInfo };
        if (turn !== undefined) extra.turn_id = turn.id;
        out.push(make('turn_end', extra));
        return out;
      }

      // 其余 DSH 事件（step/start、request/context、assistant/attempt、approval/asked 等）只用于确保会话已登记。
      return out;
    } catch {
      return [];
    }
  }

  return {
    translate,
    titleFor,
    metaFor,
    lookupCall,
    currentTurnId,
    isStarted: (sessionId) => started.has(sessionId),
    resetSession(sessionId) {
      turns.delete(sessionId);
      titles.delete(sessionId);
      sentTitles.delete(sessionId);
      started.delete(sessionId);
      metas.delete(sessionId);
    },
  };
}

function addSessionContext(event, session, mapper) {
  const cwd = session?.header?.cwd;
  if (typeof cwd === 'string' && cwd.trim().length > 0) event.cwd = cwd;
  if (typeof session?.id === 'string') {
    const meta = mapper.metaFor(session.id);
    if (meta !== undefined) event.meta = meta;
    const turnId = mapper.currentTurnId(session.id);
    if (turnId !== undefined) event.turn_id = turnId;
  }
  return event;
}

function buildApprovalRequest({ session, req, mapper, requestId, now }) {
  const sid = session.id;
  const toolName = typeof req.toolName === 'string' && req.toolName.trim().length > 0
    ? truncateUtf8(req.toolName.trim(), 120, 240)
    : 'tool';
  const callId = typeof req.callId === 'string' && req.callId.length > 0 ? req.callId : undefined;
  const recorded = callId === undefined ? undefined : mapper.lookupCall(sid, callId);
  // callId 对上了才采用其参数/摘要；对不上时仍展示工具名与 reason（不因缺少 operation 放弃拦截）。
  const call = recorded !== undefined && recorded.name === toolName ? recorded : undefined;
  const rawArguments = typeof call?.arguments === 'string' && call.arguments.length > 0 ? call.arguments : undefined;
  const compactSummary = truncateUtf8(oneLine(call?.summary ?? ''), 64, 192);
  const title = compactSummary.length > 0 ? `${toolName} · ${compactSummary}` : toolName;

  const tool = { name: toolName };
  if (compactSummary.length > 0) tool.summary = compactSummary;
  if (rawArguments !== undefined) tool.input = rawArguments;

  const approval = {
    title,
    options: ['allow_once', 'deny'],
    allow_always: false,
  };
  if (rawArguments !== undefined) approval.command = rawArguments;
  if (typeof req.reason === 'string' && req.reason.trim().length > 0) {
    approval.reason = truncateUtf8(req.reason, LIMITS.approvalReasonChars, LIMITS.approvalReasonBytes);
  }

  const event = {
    v: 1,
    type: 'event',
    source: 'dsh',
    kind: 'approval_request',
    session_id: sid,
    request_id: requestId,
    ts: Math.trunc(now()),
    tool,
    approval,
  };
  return addSessionContext(event, session, mapper);
}

/**
 * 挂载插件运行时。可注入 deps 以便测试（时间、日志、轮询间隔、UUID 等）。
 * 所有网络调用都只连 127.0.0.1，失败/中止时快速回退 DSH 原生链路，绝不抛出未捕获异常。
 *
 * @param {object} ctx Cordis Context（或测试用假 ctx：on/effect/get）
 * @param {{connectionFile?: string, relay?: {port: number, route: string}}} config
 * @param {object} [deps]
 */
export function attach(ctx, config, deps = {}) {
  const now = typeof deps.now === 'function' ? deps.now : Date.now;
  const logger = deps.logger ?? console;
  const makeUuid = typeof deps.randomUUID === 'function' ? deps.randomUUID : () => randomUUID();
  const settings = {
    pollWaitMs: deps.pollWaitMs ?? 15_000,
    pollMarginMs: deps.pollMarginMs ?? 5_000,
    navPollWaitMs: deps.navPollWaitMs ?? 15_000,
    navPollMarginMs: deps.navPollMarginMs ?? 5_000,
    requestTimeoutMs: deps.requestTimeoutMs ?? 3_000,
    cancelTimeoutMs: deps.cancelTimeoutMs ?? 1_500,
    deferredIntervalMs: deps.deferredIntervalMs ?? 1_500,
    deferredWatchMs: deps.deferredWatchMs ?? 450,
    relayPendingTtlMs: deps.relayPendingTtlMs ?? 4_500,
    warnIntervalMs: deps.warnIntervalMs ?? 30_000,
  };

  const shutdown = new AbortController();
  const mapper = createEventMapper({ now, newId: makeUuid });
  const client = deps.client ?? new WinislandClient({
    connectionFile: typeof config?.connectionFile === 'string' ? config.connectionFile : undefined,
    requestTimeoutMs: settings.requestTimeoutMs,
    pollWaitMs: settings.pollWaitMs,
    pollMarginMs: settings.pollMarginMs,
    navPollWaitMs: settings.navPollWaitMs,
    navPollMarginMs: settings.navPollMarginMs,
    cancelTimeoutMs: settings.cancelTimeoutMs,
  });

  // 同一会话的事件按顺序串行发送，保证 session_start → prompt → tool_start → approval_request 等顺序。
  let queue = Promise.resolve();
  function enqueue(event) {
    const fitted = fitEvent(event);
    if (fitted === null) return Promise.resolve({ ok: false, status: 0, error: 'too_large' });
    const job = queue.then(async () => {
      if (shutdown.signal.aborted) return { ok: false, status: 0, error: 'shutdown' };
      if (typeof client.postEvent !== 'function') return { ok: false, status: 0, error: 'no_transport' };
      try { return await client.postEvent(fitted); } catch { return { ok: false, status: 0, error: 'internal' }; }
    }).catch(() => ({ ok: false, status: 0, error: 'internal' }));
    queue = job.then(() => undefined);
    return job;
  }

  // 日志限频，避免 WinIsland 未运行时每条事件都刷 DSH 日志；日志中不出现 token/正文。
  const warnedAt = new Map();
  function warn(key, message) {
    const stamp = Date.now();
    const last = warnedAt.get(key);
    if (last !== undefined && stamp - last < settings.warnIntervalMs) return;
    warnedAt.set(key, stamp);
    try { logger?.warn?.(`[winisland] ${message}`); } catch { /* logger must never break the plugin */ }
  }

  async function cancelQuietly(requestId) {
    try {
      if (typeof client.cancelRequest !== 'function') return false;
      return await client.cancelRequest(requestId);
    } catch {
      return false;
    }
  }

  /** 循环长轮询直到拿到决定、请求失效/网络失败、或 signal 中止。204 表示本次等待超时，继续下一轮。 */
  async function waitForDecision(requestId, signal) {
    while (!signal.aborted) {
      const result = await client.getDecision(requestId, { signal, waitMs: settings.pollWaitMs });
      if (signal.aborted) return { kind: 'aborted' };
      if (result?.kind === 'decision') return result;
      if (result?.kind === 'timeout') continue;
      if (result?.kind === 'gone') return { kind: 'gone', status: result.status };
      return { kind: 'error', error: result?.error ?? 'network' };
    }
    return { kind: 'aborted' };
  }

  // ---- session/event → WinIsland events -----------------------------------
  function onSessionEvent(session, event) {
    try {
      if (shutdown.signal.aborted) return;
      const events = mapper.translate(session, event);
      for (const item of events) void enqueue(item);
    } catch {
      // 监听器不能影响 DSH 主流程。
    }
  }
  ctx.on('session/event', onSessionEvent, { global: true });

  // ---- approval/request ----------------------------------------------------
  const APPROVAL_NEXT = Object.freeze({ type: 'next' });
  const APPROVAL_CANCELLED = Object.freeze({ type: 'cancelled' });

  async function interceptApproval(req) {
    const session = req?.agent?.session;
    if (!isRootSession(session) || shutdown.signal.aborted) return APPROVAL_NEXT;
    if (req?.signal?.aborted) return APPROVAL_CANCELLED;

    const requestId = `dsh-approval-${makeUuid()}`;
    let event;
    try {
      event = buildApprovalRequest({ session, req, mapper, requestId, now });
    } catch {
      return APPROVAL_NEXT;
    }

    const linked = linkSignals([shutdown.signal, req?.signal]);
    let resolved = false; // 已拿到 allow_once/deny 并交回 DSH，无需 cancel
    let attempted = false;
    try {
      attempted = true;
      const ack = await enqueue(event);
      if (!ack?.ok) {
        warn('event', 'WinIsland 不可用或拒绝了审批事件，已回退 DSH 原生处理。');
        return APPROVAL_NEXT;
      }
      const result = await waitForDecision(requestId, linked.signal);
      if (req?.signal?.aborted) return APPROVAL_CANCELLED;
      if (shutdown.signal.aborted) return APPROVAL_NEXT;
      if (result.kind === 'decision') {
        const outcome = mapApprovalDecision(result.decision);
        if (outcome !== null) {
          resolved = true;
          return { type: 'outcome', value: outcome };
        }
        // return_to_client 已由 WinIsland 记录为最终决定，无需再 cancel。
        if (result.decision.decision === 'return_to_client') resolved = true;
        // return_to_client、范围授权 allow_always 等继续走 DSH 原生；不向岛提供范围授权。
        return APPROVAL_NEXT;
      }
      if (result.kind === 'error') warn('poll', 'WinIsland 审批轮询失败，已回退 DSH 原生处理。');
      return APPROVAL_NEXT;
    } catch {
      return req?.signal?.aborted ? APPROVAL_CANCELLED : APPROVAL_NEXT;
    } finally {
      linked.dispose();
      if (attempted && !resolved) await cancelQuietly(requestId);
    }
  }

  async function handleApproval(req, next) {
    let result;
    try {
      result = await interceptApproval(req);
    } catch {
      result = req?.signal?.aborted ? APPROVAL_CANCELLED : APPROVAL_NEXT;
    }
    if (result.type === 'outcome') return result.value;
    if (result.type === 'cancelled') return 'cancelled';
    // req.signal 中止后回退原生：DSH 的 decide() 会把中止竞态解析为 'cancelled'。
    if (req?.signal?.aborted) return 'cancelled';
    return next();
  }
  ctx.on('approval/request', handleApproval, { prepend: true });

  // ---- user-questions/request ---------------------------------------------
  const QUESTION_NEXT = Object.freeze({ type: 'next' });

  async function interceptQuestion(req) {
    try {
      const session = req?.agent?.session;
      const info = buildQuestionInfo(req?.questions);
      if (!isRootSession(session) || info === null || shutdown.signal.aborted) return QUESTION_NEXT;
      if (req?.signal?.aborted) return QUESTION_NEXT;

      const requestId = `dsh-question-${makeUuid()}`;
      const event = addSessionContext({
        v: 1,
        type: 'event',
        source: 'dsh',
        kind: 'question',
        session_id: session.id,
        request_id: requestId,
        ts: Math.trunc(now()),
        question: info,
      }, session, mapper);

      const linked = linkSignals([shutdown.signal, req?.signal]);
      let resolved = false; // answer 已交回或 return_to_client 已由 WinIsland 记录
      let attempted = false;
      try {
        attempted = true;
        const ack = await enqueue(event);
        if (!ack?.ok) {
          warn('event', 'WinIsland 不可用或拒绝了提问事件，已回退 DSH 原生处理。');
          return QUESTION_NEXT;
        }
        const result = await waitForDecision(requestId, linked.signal);
        // 中止（请求被撤销或插件卸载）：回退原生；DSH 会按 signal 处理 ASK_ABORTED / 其他 answerer。
        if (shutdown.signal.aborted || req?.signal?.aborted) return QUESTION_NEXT;
        if (result.kind === 'decision') {
          if (result.decision.decision === 'return_to_client') {
            resolved = true;
            return QUESTION_NEXT;
          }
          if (result.decision.decision === 'answer') {
            const converted = convertAnswers(info, result.decision.answers);
            if (converted !== null) {
              resolved = true;
              return { type: 'answers', answers: converted.answers };
            }
            warn('answer', 'WinIsland 返回的答案不完整，已回退 DSH 原生提问。');
          }
        } else if (result.kind === 'error') {
          warn('poll', 'WinIsland 提问轮询失败，已回退 DSH 原生处理。');
        }
        return QUESTION_NEXT;
      } finally {
        linked.dispose();
        if (attempted && !resolved) await cancelQuietly(requestId);
      }
    } catch {
      return QUESTION_NEXT;
    }
  }

  async function handleQuestion(req, next) {
    let result;
    try {
      result = await interceptQuestion(req);
    } catch {
      result = QUESTION_NEXT;
    }
    if (result.type === 'answers') return { answers: result.answers };
    return next();
  }
  ctx.on('user-questions/request', handleQuestion, { prepend: true });

  // ---- 延后提问（userQuestions.continued）---------------------------------
  const handled = new Set(); // 已被 WinIsland 处理（answer 或 return_to_client）的 continued 问题
  const activeLifetimes = new Set();
  let deferredBusy = false;
  let timer = null;
  let relay = null;
  let disposed = false;

  function getService(serviceName) {
    try {
      return typeof ctx.get === 'function' ? ctx.get(serviceName) : undefined;
    } catch {
      return undefined;
    }
  }

  async function pollContinued() {
    if (shutdown.signal.aborted) return;
    const service = getService('userQuestions');
    const registry = getService('agents');
    if (!service || typeof service.continued !== 'function' || typeof registry?.list !== 'function') return;

    const items = [];
    let agents;
    try { agents = registry.list(); } catch { return; }
    if (!Array.isArray(agents)) return;
    for (const agent of agents) {
      const session = agent?.session;
      if (!isRootSession(session)) continue;
      let pending;
      try { pending = service.continued(agent); } catch { pending = undefined; }
      if (!Array.isArray(pending)) continue;
      for (const question of pending) {
        if (question === null || typeof question !== 'object') continue;
        if (typeof question.callId !== 'string' || question.callId.length === 0) continue;
        if (!Array.isArray(question.questions)) continue;
        if (question.state !== undefined && question.state !== 'continued') continue;
        items.push({ agent, session, question, key: JSON.stringify([session.id, question.callId]) });
      }
    }
    const activeKeys = new Set(items.map((item) => item.key));
    for (const key of handled) if (!activeKeys.has(key)) handled.delete(key);
    if (shutdown.signal.aborted) return;

    const next = items.find((item) => !handled.has(item.key) && buildQuestionInfo(item.question.questions) !== null);
    if (next !== undefined) await offerContinued(next, service);
  }

  async function offerContinued(item, service) {
    const { agent, session, question, key } = item;
    if (typeof service.answer !== 'function') return;
    const snapshotInfo = buildQuestionInfo(question.questions);
    if (snapshotInfo === null) return;
    snapshotInfo.deferred = true;
    const snapshot = JSON.stringify(snapshotInfo);

    const readLive = () => {
      try {
        const current = service.continued(agent);
        if (!Array.isArray(current)) return null;
        const live = current.find((entry) => entry?.callId === question.callId && (entry.state === undefined || entry.state === 'continued'));
        if (live === undefined) return null;
        const info = buildQuestionInfo(live.questions);
        if (info === null) return null;
        info.deferred = true;
        return { info, comparison: JSON.stringify(info) };
      } catch {
        return null;
      }
    };

    const lifetime = new AbortController();
    activeLifetimes.add(lifetime);
    const linked = linkSignals([shutdown.signal, lifetime.signal]);
    let requestId;
    let resolved = false; // WinIsland 已收到最终决定（answer/return_to_client）或已写入 DSH
    let attempted = false;
    let watchTimer = null;
    try {
      requestId = `dsh-question-${makeUuid()}`;
      const event = addSessionContext({
        v: 1,
        type: 'event',
        source: 'dsh',
        kind: 'question',
        session_id: session.id,
        request_id: requestId,
        ts: Math.trunc(now()),
        question: snapshotInfo,
      }, session, mapper);

      attempted = true;
      const ack = await enqueue(event);
      if (!ack?.ok) return;

      // 原生客户端可能先回答，或问题内容被更新：发现快照变化就停止等待并取消岛上的待处理请求。
      watchTimer = setInterval(() => {
        if (lifetime.signal.aborted) return;
        const live = readLive();
        if (live === null || live.comparison !== snapshot) {
          try { lifetime.abort(); } catch { /* ignore */ }
        }
      }, settings.deferredWatchMs);
      watchTimer.unref?.();

      const result = await waitForDecision(requestId, linked.signal);
      if (lifetime.signal.aborted || shutdown.signal.aborted) return;
      if (result.kind !== 'decision') {
        if (result.kind === 'error') warn('poll', 'WinIsland 延后提问轮询失败，将在下个周期重试。');
        return;
      }
      if (result.decision.decision === 'return_to_client') {
        handled.add(key);
        resolved = true;
        return;
      }
      if (result.decision.decision !== 'answer') return;
      const converted = convertAnswers(snapshotInfo, result.decision.answers);
      if (converted === null) {
        warn('answer', 'WinIsland 返回的延后提问答案不完整，未写回 DSH。');
        return;
      }
      // 写回前再核对一次：原会话仍在等待同一道题，且题干/选项没有变化。
      const live = readLive();
      if (lifetime.signal.aborted || live === null || live.comparison !== snapshot) return;
      // WinIsland 的 answer 决定已被消费；先登记 handled，避免原生抢先处理导致反复弹卡。
      handled.add(key);
      resolved = true;
      try {
        await service.answer(agent, question.callId, { answers: converted.answers });
      } catch (error) {
        warn('answer', `向 DSH 写回延后提问答案失败（${typeof error?.code === 'string' ? error.code : 'error'}）。`);
      }
    } catch {
      // 原生客户端可能已先处理同一个问题。
    } finally {
      if (watchTimer !== null) clearInterval(watchTimer);
      activeLifetimes.delete(lifetime);
      linked.dispose();
      if (attempted && !resolved) await cancelQuietly(requestId);
    }
  }

  const cleanup = () => {
    if (disposed) return;
    disposed = true;
    try { if (timer !== null) clearInterval(timer); } catch { /* ignore */ }
    try { shutdown.abort(); } catch { /* ignore */ }
    for (const lifetime of activeLifetimes) {
      try { lifetime.abort(); } catch { /* ignore */ }
    }
    try { relay?.close?.(); } catch { /* ignore */ }
  };

  // 导航 relay 与延后提问定时器由同一个 ctx.effect 管理：清理时中止轮询、关闭 relay。
  ctx.effect(() => {
    if (typeof config?.relay === 'object' && config.relay !== null) {
      try {
        relay = startRelay({
          port: config.relay.port,
          route: config.relay.route,
          client,
          pollWaitMs: settings.navPollWaitMs,
          pendingTtlMs: settings.relayPendingTtlMs,
          logger,
          warn: (message) => warn('relay', message),
        });
        relay.ready?.then((ready) => {
          if (ready && ready.ok === false) {
            warn('relay', `WinIsland 会话跳转 relay 未启动（${ready.error ?? 'listen_failed'}）；其余功能不受影响。`);
          }
        }, () => {});
      } catch {
        relay = null;
        warn('relay', 'WinIsland 会话跳转 relay 配置无效；其余功能不受影响。');
      }
    }
    const tick = () => {
      if (disposed || deferredBusy) return;
      deferredBusy = true;
      let job;
      try { job = Promise.resolve(pollContinued()); } catch { job = Promise.resolve(); }
      job.catch(() => {}).finally(() => { deferredBusy = false; });
    };
    timer = setInterval(tick, Math.max(5, settings.deferredIntervalMs));
    timer.unref?.();
    return cleanup;
  }, 'WinIsland: 会话跳转与延后提问');

  return {
    shutdown,
    client,
    mapper,
    get relay() { return relay; },
    flush: () => queue,
    pollContinued,
    dispose: cleanup,
  };
}

/**
 * Cordis 插件入口：只负责读取生成的 config.json 并调用 attach。
 * 未执行 prepare.mjs（缺少 config.json）时不抛异常，仅打印一次警告后停用。
 */
export function apply(ctx) {
  let config;
  try {
    config = JSON.parse(readFileSync(new URL('./config.json', import.meta.url), 'utf8'));
  } catch {
    try { console.warn('[winisland] 未找到或无法读取 config.json，插件未启用。请先运行 prepare.mjs，并在 DSH 安装生成的目录。'); } catch { /* ignore */ }
    return;
  }
  if (config === null || typeof config !== 'object' || Array.isArray(config)) {
    try { console.warn('[winisland] config.json 格式无效，插件未启用。'); } catch { /* ignore */ }
    return;
  }
  return attach(ctx, config);
}
