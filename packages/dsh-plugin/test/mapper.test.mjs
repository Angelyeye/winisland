// 纯函数与事件映射测试：不联网，不需要 mock HTTP 服务。
import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  LIMITS,
  buildQuestionInfo,
  convertAnswers,
  createEventMapper,
  extractText,
  fitEvent,
  mapApprovalDecision,
  oneLine,
  summarizeToolArguments,
  truncateUtf8,
} from '../index.mjs';
import { makeSession, sessionEvent } from '../testlib/helpers.mjs';

function counterIds(prefix = 'turn') {
  let n = 0;
  return () => `${prefix}-${++n}`;
}

test('truncateUtf8 同时尊重字符数与 UTF-8 字节数，不切断代理对', () => {
  assert.equal(truncateUtf8('hello', 10, 10), 'hello');
  assert.equal(truncateUtf8('你好世界', 10, 6), '你好');
  assert.equal(truncateUtf8('你好世界', 2, 100), '你好');
  assert.equal(truncateUtf8('ab😀cd', 3, 100), 'ab😀');
  assert.equal(truncateUtf8('ab😀cd', 10, 6), 'ab😀');
  assert.equal(truncateUtf8('', 5, 5), '');
  assert.equal(truncateUtf8(null, 5, 5), '');
  const long = 'x'.repeat(100_000);
  assert.equal(Buffer.byteLength(truncateUtf8(long, 1000, 500)), 500);
});

test('extractText 只取 text block，忽略 reasoning/tool-call 等', () => {
  assert.equal(extractText([
    { type: 'reasoning', text: 'SECRET' },
    { type: 'text', text: '第一段' },
    { type: 'tool-call', id: 'c1', name: 'Bash', arguments: '{}' },
    { type: 'text', text: '第二段' },
  ]), '第一段\n第二段');
  assert.equal(extractText('plain'), 'plain');
  assert.equal(extractText([{ type: 'reasoning', text: '只有思考' }]), '');
  assert.equal(extractText(undefined), '');
});

test('summarizeToolArguments 提取常见参数或回退到压平原文', () => {
  assert.equal(summarizeToolArguments(JSON.stringify({ command: 'cargo test --all', description: 'run tests' })), 'cargo test --all');
  assert.equal(summarizeToolArguments(JSON.stringify({ file_path: 'C:\\work\\a.rs', content: 'x' })), 'C:\\work\\a.rs');
  assert.equal(summarizeToolArguments(JSON.stringify({ query: 'find\nme' })), 'find me');
  assert.equal(summarizeToolArguments('{"unknown":1}'), '{"unknown":1}');
  assert.equal(summarizeToolArguments('{bad json'), '{bad json');
  assert.equal(summarizeToolArguments(''), '');
  assert.equal(summarizeToolArguments(undefined), '');
  assert.ok(oneLine('a\n\n  b\tc', 80) === 'a b c');
});

test('buildQuestionInfo 归一化普通单选/多选/自填问题', () => {
  const info = buildQuestionInfo([
    {
      id: 'q1', header: '数据库', question: '用哪个？', detail: '仅影响本地开发',
      options: [{ label: 'Postgres', description: '生产一致' }, { label: 'SQLite' }],
    },
    {
      id: 'q2', question: '要哪些附加项？', multiSelect: true,
      options: [{ label: 'Lint' }, { label: 'Docs', description: '补文档' }],
    },
    { id: 'q3', question: '还有补充吗？' },
  ]);
  assert.deepEqual(info, {
    deferred: false,
    questions: [
      {
        id: 'q1', header: '数据库', question: '用哪个？\n\n仅影响本地开发',
        options: [{ label: 'Postgres', description: '生产一致' }, { label: 'SQLite' }],
        multi_select: false, allow_custom: true,
      },
      {
        id: 'q2', question: '要哪些附加项？',
        options: [{ label: 'Lint' }, { label: 'Docs', description: '补文档' }],
        multi_select: true, allow_custom: true,
      },
      { id: 'q3', question: '还有补充吗？', options: [], multi_select: false, allow_custom: true },
    ],
  });
});

test('buildQuestionInfo 遇到 intent 或异常结构返回 null（交回 DSH 原生）', () => {
  const base = { id: 'q1', question: 'Q?', options: [{ label: 'A' }] };
  assert.equal(buildQuestionInfo([]), null);
  assert.equal(buildQuestionInfo(null), null);
  assert.equal(buildQuestionInfo([{ ...base, intent: { kind: 'plan-review', approve: 'A' } }]), null);
  assert.equal(buildQuestionInfo([{ ...base, intent: { kind: 'approval', approve: 'A', reject: 'B' } }]), null);
  assert.equal(buildQuestionInfo([{ ...base, id: '' }]), null);
  assert.equal(buildQuestionInfo([{ ...base, question: '   ' }]), null);
  assert.equal(buildQuestionInfo([{ ...base, multiSelect: 'yes' }]), null);
  assert.equal(buildQuestionInfo([{ ...base, options: 'A' }]), null);
  assert.equal(buildQuestionInfo([{ ...base, options: [{}] }]), null);
  assert.equal(buildQuestionInfo([base, { ...base }]), null, '重复 question id 不是普通问题');
  assert.equal(buildQuestionInfo([{ ...base, header: 42 }]), null);
  // intent: null 视为没有 intent，仍是普通问题。
  assert.ok(buildQuestionInfo([{ ...base, intent: null }]) !== null);
});

test('convertAnswers：单选/多选/自填映射为 DSH {id, selected, custom}', () => {
  const info = buildQuestionInfo([
    { id: 'q1', question: '数据库？', options: [{ label: 'Postgres' }, { label: 'SQLite' }] },
    { id: 'q2', question: '附加项？', multiSelect: true, options: [{ label: 'Lint' }, { label: 'Docs' }] },
  ]);

  // 单选选中的 label → selected；无 custom 字段。
  assert.deepEqual(convertAnswers(info, [{ question_id: 'q1', answer: 'Postgres' }, { question_id: 'q2', answer: ['Lint', 'Docs'] }]), {
    answers: [{ id: 'q1', selected: ['Postgres'] }, { id: 'q2', selected: ['Lint', 'Docs'] }],
  });

  // 单选自填 → selected: []，custom 为第一个非 label 值。
  assert.deepEqual(convertAnswers(info, [
    { question_id: 'q1', answer: 'DuckDB' },
    { question_id: 'q2', answer: ['Lint', '再加一个 e2e', '还有 README'] },
  ]), {
    answers: [
      { id: 'q1', selected: [], custom: 'DuckDB' },
      { id: 'q2', selected: ['Lint'], custom: '再加一个 e2e\n还有 README' },
    ],
  });

  // 多选：label 与自填混合；自填追加在最后（换行合并）。
  assert.deepEqual(convertAnswers(info, [
    { question_id: 'q1', answer: ['SQLite'] },
    { question_id: 'q2', answer: ['自定义一', 'Docs', '自定义二'] },
  ]), {
    answers: [
      { id: 'q1', selected: ['SQLite'] },
      { id: 'q2', selected: ['Docs'], custom: '自定义一\n自定义二' },
    ],
  });

  // 不在选项中的值一律进 custom；空值被忽略；answer 为数组的单选也兼容。
  assert.deepEqual(convertAnswers(info, [
    { question_id: 'q1', answer: ['  ', 'Other DB'] },
    { question_id: 'q2', answer: '纯文本多选' },
  ]), {
    answers: [{ id: 'q1', selected: [], custom: 'Other DB' }, { id: 'q2', selected: [], custom: '纯文本多选' }],
  });

  // 不完整/为空/重复/类型错误 → null（调用方回退原生）。
  assert.equal(convertAnswers(info, [{ question_id: 'q1', answer: 'Postgres' }]), null, '缺 q2');
  assert.equal(convertAnswers(info, []), null);
  assert.equal(convertAnswers(info, [{ question_id: 'q1', answer: '   ' }, { question_id: 'q2', answer: ['Lint'] }]), null);
  assert.equal(convertAnswers(info, [{ question_id: 'q1', answer: 'A' }, { question_id: 'q1', answer: 'B' }, { question_id: 'q2', answer: ['Lint'] }]), null);
  assert.equal(convertAnswers(info, [{ question_id: 'q1', answer: 3 }, { question_id: 'q2', answer: ['Lint'] }]), null);
  assert.equal(convertAnswers(null, []), null);
});

test('mapApprovalDecision 只映射单次允许/拒绝，其余交回原生', () => {
  assert.equal(mapApprovalDecision({ decision: 'allow_once' }), 'allowed-once');
  assert.equal(mapApprovalDecision({ decision: 'deny' }), 'rejected');
  assert.equal(mapApprovalDecision({ decision: 'return_to_client' }), null);
  assert.equal(mapApprovalDecision({ decision: 'allow_always' }), null);
  assert.equal(mapApprovalDecision({ decision: 'answer' }), null);
  assert.equal(mapApprovalDecision(undefined), null);
});

test('fitEvent 把超限事件压到上限内，无法压缩时返回 null', () => {
  const event = {
    v: 1, type: 'event', source: 'dsh', kind: 'prompt', session_id: 's1',
    text: 'a'.repeat(200_000),
    raw: { huge: 'r'.repeat(50_000) },
  };
  const fitted = fitEvent(event, 8_000);
  assert.ok(fitted !== null);
  assert.ok(Buffer.byteLength(JSON.stringify(fitted)) <= 8_000);
  assert.equal(fitted.kind, 'prompt');
  assert.equal(fitted.session_id, 's1');
  assert.equal(fitted.raw, undefined);
  assert.ok(fitted.text.length > 0 && fitted.text.length < 200_000);

  // 原始事件不被修改（超限时会克隆）。
  assert.equal(event.text.length, 200_000);

  const approval = fitEvent({
    v: 1, type: 'event', source: 'dsh', kind: 'approval_request', session_id: 's1', request_id: 'r1',
    tool: { name: 'Bash', input: 'x'.repeat(30_000), summary: 'x'.repeat(30_000) },
    approval: { title: 'Bash · x', command: 'x'.repeat(30_000), reason: 'r'.repeat(30_000), options: ['allow_once', 'deny'], allow_always: false },
  }, 16_000);
  assert.ok(approval !== null);
  assert.ok(Buffer.byteLength(JSON.stringify(approval)) <= 16_000);
  assert.equal(approval.tool.name, 'Bash');
  assert.deepEqual(approval.approval.options, ['allow_once', 'deny']);

  // 必填的短字段之外没有任何可裁剪字符串 → 放不下就丢弃，不发送超限请求。
  assert.equal(fitEvent({ v: 1, type: 'event', kind: 'tool_start', session_id: 's1', tool: { name: 'n'.repeat(200_000) } }, 8_000), null);
});

test('事件映射：turn/start → prompt → tool_start → tool_end → turn_end（completed）', () => {
  let clock = 1_000;
  const mapper = createEventMapper({ now: () => clock, newId: counterIds() });
  const session = makeSession('s-1');

  clock = 1_000;
  let out = mapper.translate(session, sessionEvent('turn/start', { turn: 1 }));
  assert.deepEqual(out, [{
    v: 1, type: 'event', source: 'dsh', kind: 'session_start', session_id: 's-1', ts: 1_000, cwd: 'C:\\work\\demo',
  }]);
  assert.equal(mapper.currentTurnId('s-1'), 'turn-1');

  clock = 1_005;
  out = mapper.translate(session, sessionEvent('request/header', {
    reason: 'initial', header: { config: { provider: 'deepseek', model: 'deepseek-v4', reasoningEffort: 'high' } },
  }));
  assert.deepEqual(out, [], '已登记的会话遇到 request/header 不重复发事件');

  clock = 1_010;
  out = mapper.translate(session, sessionEvent('user/message', {
    id: 'm1', role: 'user', source: { kind: 'user' },
    content: [{ type: 'text', text: '请修复登录' }],
  }));
  assert.deepEqual(out, [{
    v: 1, type: 'event', source: 'dsh', kind: 'prompt', session_id: 's-1', ts: 1_010,
    cwd: 'C:\\work\\demo', meta: { model: 'deepseek-v4', effort: 'high' },
    text: '请修复登录', turn_id: 'turn-1',
  }]);

  // 系统注入的 user/message（非真人来源）不算 prompt。
  assert.deepEqual(mapper.translate(session, sessionEvent('user/message', {
    id: 'm2', role: 'user', source: { kind: 'goal-continuation' }, content: [{ type: 'text', text: '自动继续' }],
  })), []);
  assert.deepEqual(mapper.translate(session, sessionEvent('user/message', {
    id: 'm3', role: 'user', source: { kind: 'user-question-reply', callId: 'c1' }, content: [{ type: 'text', text: '迟到回答' }],
  })), []);

  const args = JSON.stringify({ command: 'cargo test --all' });
  clock = 1_020;
  out = mapper.translate(session, sessionEvent('tool/call', { turn: 1, step: 1, callId: 'call-1', name: 'Bash', arguments: args }));
  assert.deepEqual(out, [{
    v: 1, type: 'event', source: 'dsh', kind: 'tool_start', session_id: 's-1', ts: 1_020,
    cwd: 'C:\\work\\demo', meta: { model: 'deepseek-v4', effort: 'high' },
    turn_id: 'turn-1', tool: { name: 'Bash', summary: 'cargo test --all', input: args },
  }]);
  assert.deepEqual(mapper.lookupCall('s-1', 'call-1'), { name: 'Bash', arguments: args, summary: 'cargo test --all' });
  assert.equal(mapper.lookupCall('s-1', 'missing'), undefined);

  clock = 1_030;
  out = mapper.translate(session, sessionEvent('tool/result', {
    turn: 1, step: 1, message: { role: 'tool', toolCallId: 'call-1', content: [{ type: 'text', text: 'ok' }], source: { kind: 'tool', callId: 'call-1' } },
  }));
  assert.deepEqual(out, [{
    v: 1, type: 'event', source: 'dsh', kind: 'tool_end', session_id: 's-1', ts: 1_030,
    cwd: 'C:\\work\\demo', meta: { model: 'deepseek-v4', effort: 'high' },
    turn_id: 'turn-1', tool: { name: 'Bash' },
  }]);
  assert.equal(mapper.lookupCall('s-1', 'call-1'), undefined, 'tool/result 后清理 call 记录');

  // 中间步骤的助手文本与最终文本：完成卡使用最后一条非空助手消息。
  clock = 1_040;
  assert.deepEqual(mapper.translate(session, sessionEvent('assistant/message', {
    turn: 1, step: 1, message: { role: 'assistant', source: { kind: 'model', provider: 'deepseek', model: 'deepseek-v4' }, content: [{ type: 'text', text: '我先检查一下。' }] },
  })), []);
  clock = 1_050;
  assert.deepEqual(mapper.translate(session, sessionEvent('assistant/message', {
    turn: 1, step: 2, message: { role: 'assistant', content: [{ type: 'reasoning', text: '思考' }, { type: 'text', text: '已经修复完成。' }] },
  })), []);
  clock = 1_300;
  out = mapper.translate(session, sessionEvent('turn/end', { turn: 1, reason: { kind: 'completed' } }));
  assert.deepEqual(out, [{
    v: 1, type: 'event', source: 'dsh', kind: 'turn_end', session_id: 's-1', ts: 1_300,
    cwd: 'C:\\work\\demo', meta: { model: 'deepseek-v4', effort: 'high' },
    turn_id: 'turn-1',
    turn: { outcome: 'completed', text: '已经修复完成。', duration_ms: 300 },
  }]);
  assert.equal(mapper.currentTurnId('s-1'), undefined);

  // 第二轮复用同一 mapper：新的 turn_id，不重复发 session_start。
  clock = 2_000;
  assert.deepEqual(mapper.translate(session, sessionEvent('turn/start', { turn: 2 })), []);
  out = mapper.translate(session, sessionEvent('user/message', {
    id: 'm4', role: 'user', source: { kind: 'user' }, content: [{ type: 'text', text: '再跑一次测试' }],
  }));
  assert.equal(out.length, 1);
  assert.equal(out[0].kind, 'prompt');
  assert.equal(out[0].turn_id, 'turn-2');
  assert.equal(out[0].text, '再跑一次测试');
});

test('事件映射：turn/end 的 outcome 与 error 字段', () => {
  const cases = [
    [{ kind: 'completed' }, { outcome: 'completed' }],
    [{ kind: 'max-tokens' }, { outcome: 'completed' }],
    [{ kind: 'aborted', reason: { kind: 'user' } }, { outcome: 'interrupted' }],
    [{ kind: 'interrupted' }, { outcome: 'interrupted' }],
    [{ kind: 'forked' }, { outcome: 'interrupted' }],
    [{ kind: 'blocked' }, { outcome: 'interrupted' }],
    [{ kind: 'error', error: { message: 'provider exploded', code: 'UNKNOWN' } }, { outcome: 'error', error: 'provider exploded' }],
    [{ kind: 'error', error: { code: 'UNKNOWN' } }, { outcome: 'error', error: 'DeepSeek Harness turn failed' }],
    [{ kind: 'error', error: 'plain failure' }, { outcome: 'error', error: 'plain failure' }],
    [{ kind: 'something-new' }, { outcome: 'completed' }],
    [undefined, { outcome: 'completed' }],
  ];
  for (const [reason, expected] of cases) {
    const mapper = createEventMapper({ now: () => 5_000, newId: counterIds() });
    const session = makeSession('s');
    mapper.translate(session, sessionEvent('turn/start', { turn: 1 }));
    mapper.translate(session, sessionEvent('assistant/message', {
      turn: 1, message: { role: 'assistant', content: [{ type: 'text', text: '部分输出' }] },
    }));
    const [event] = mapper.translate(session, sessionEvent('turn/end', { turn: 1, ...(reason === undefined ? {} : { reason }) }));
    assert.equal(event.kind, 'turn_end');
    assert.equal(event.turn.outcome, expected.outcome, JSON.stringify(reason));
    assert.equal(event.turn.error, expected.error, JSON.stringify(reason));
    assert.equal(event.turn.text, '部分输出');
    assert.equal(event.turn.duration_ms, 0);
    assert.equal(event.turn_id, 'turn-1');
  }
});

test('事件映射：session/title 跟踪标题并在回合中同步、回合外不降级状态', () => {
  const mapper = createEventMapper({ now: () => 100, newId: counterIds() });
  const session = makeSession('s-title');

  // 标题先于一切活动到达：session_start 带标题。
  let out = mapper.translate(session, sessionEvent('session/title', {
    title: '修复登录超时', messageSeqs: [1], source: { kind: 'provider', provider: 'x' },
  }));
  assert.equal(out.length, 1);
  assert.equal(out[0].kind, 'session_start');
  assert.equal(out[0].title, '修复登录超时');

  let turnStart = mapper.translate(session, sessionEvent('turn/start', { turn: 1 }));
  assert.deepEqual(turnStart, [], '会话已登记，turn/start 不单独发事件');
  let prompt = mapper.translate(session, sessionEvent('user/message', {
    id: 'm', role: 'user', source: { kind: 'user' }, content: [{ type: 'text', text: 'hi' }],
  }));
  assert.equal(prompt[0].kind, 'prompt');
  assert.equal(prompt[0].title, '修复登录超时');

  // 同名标题不重复发。
  assert.deepEqual(mapper.translate(session, sessionEvent('session/title', { title: '修复登录超时' })), []);

  // 回合进行中标题变化：发带新标题的 session_start（保持 Working 状态，不产生新 turn）。
  out = mapper.translate(session, sessionEvent('session/title', { title: '登录超时：最终标题' }));
  assert.equal(out.length, 1);
  assert.equal(out[0].kind, 'session_start');
  assert.equal(out[0].title, '登录超时：最终标题');
  assert.equal(mapper.currentTurnId('s-title'), 'turn-1', '标题同步不影响当前 turn');

  // 回合结束后标题再变：不立即发 session_start（避免把 WinIsland 的 Done/Error 状态重置为 Idle）。
  mapper.translate(session, sessionEvent('turn/end', { turn: 1, reason: { kind: 'completed' } }));
  assert.deepEqual(mapper.translate(session, sessionEvent('session/title', { title: '迟到的标题' })), []);

  // 下一轮 prompt 带上最新标题，由 prompt 更新 WinIsland 的会话标题。
  mapper.translate(session, sessionEvent('turn/start', { turn: 2 }));
  prompt = mapper.translate(session, sessionEvent('user/message', {
    id: 'm2', role: 'user', source: { kind: 'user' }, content: [{ type: 'text', text: '继续' }],
  }));
  assert.equal(prompt[0].kind, 'prompt');
  assert.equal(prompt[0].title, '迟到的标题');
});

test('事件映射：子代理会话完全忽略', () => {
  const mapper = createEventMapper({ now: () => 100, newId: counterIds() });
  const child = makeSession('child-1', { origin: 'subagent', parentSession: 's-root' });
  for (const [type, data] of [
    ['turn/start', { turn: 1 }],
    ['user/message', { id: 'm', role: 'user', source: { kind: 'user' }, content: [{ type: 'text', text: 'hi' }] }],
    ['tool/call', { callId: 'c1', name: 'Bash', arguments: '{}' }],
    ['session/title', { title: '子代理' }],
    ['turn/end', { turn: 1, reason: { kind: 'completed' } }],
  ]) {
    assert.deepEqual(mapper.translate(child, sessionEvent(type, data)), [], type);
  }
  // 非子代理的 side/rewind 会话按普通会话处理。
  const side = makeSession('side-1', { origin: 'side' });
  const out = mapper.translate(side, sessionEvent('turn/start', { turn: 1 }));
  assert.equal(out[0].kind, 'session_start');
});

test('事件映射：元数据、duration 与无前驱 turn/end 的防御性处理', () => {
  let clock = 10_000;
  const mapper = createEventMapper({ now: () => clock, newId: counterIds() });
  const session = makeSession('s-meta');

  // 首个事件是 request/header：它会触发 session_start，并携带 model/effort。
  let out = mapper.translate(session, sessionEvent('request/header', {
    header: { config: { provider: 'p', model: 'deepseek-chat', reasoningEffort: 'medium' } },
  }));
  assert.equal(out.length, 1);
  assert.equal(out[0].kind, 'session_start');
  assert.deepEqual(out[0].meta, { model: 'deepseek-chat', effort: 'medium' });

  clock = 10_100;
  mapper.translate(session, sessionEvent('turn/start', { turn: 1 }));

  // 新 header 没有 reasoningEffort：旧 effort 不应残留。
  mapper.translate(session, sessionEvent('request/header', {
    header: { config: { provider: 'p', model: 'deepseek-chat' } },
  }));
  out = mapper.translate(session, sessionEvent('user/message', { id: 'm', role: 'user', source: { kind: 'user' }, content: [{ type: 'text', text: 'hi' }] }));
  assert.deepEqual(out[0].meta, { model: 'deepseek-chat' });

  // 没有任何 turn/start 的 turn/end 仍产出合法事件（不编造 turn_id/duration/text）。
  clock = 10_500;
  const orphanMapper = createEventMapper({ now: () => clock, newId: counterIds() });
  out = orphanMapper.translate(session, sessionEvent('turn/end', { turn: 9, reason: { kind: 'aborted', reason: { kind: 'user' } } }));
  assert.equal(out.length, 2, 'session_start + turn_end');
  assert.equal(out[1].kind, 'turn_end');
  assert.equal(out[1].turn.outcome, 'interrupted');
  assert.equal(out[1].turn.text, undefined);
  assert.equal(out[1].turn.duration_ms, undefined);
  assert.equal(out[1].turn_id, undefined);
});

test('事件映射：超大 tool arguments 不发送 input、不保留原文，只留摘要', () => {
  const mapper = createEventMapper({ now: () => 100, newId: counterIds() });
  const session = makeSession('s-big');
  mapper.translate(session, sessionEvent('turn/start', { turn: 1 }));
  const bigCommand = `echo ${'x'.repeat(15_000)}`;
  const args = JSON.stringify({ command: bigCommand });
  assert.ok(Buffer.byteLength(args, 'utf8') > LIMITS.toolArgumentsBytes);
  const [event] = mapper.translate(session, sessionEvent('tool/call', { callId: 'big', name: 'Bash', arguments: args }));
  assert.equal(event.kind, 'tool_start');
  assert.equal(event.tool.name, 'Bash');
  assert.equal(event.tool.input, undefined, '超限不发 input');
  assert.ok(event.tool.summary.startsWith('echo xxx'));
  assert.ok(Buffer.byteLength(event.tool.summary, 'utf8') <= 480);
  const call = mapper.lookupCall('s-big', 'big');
  assert.equal(call.arguments, undefined);
  assert.ok(call.summary.startsWith('echo xxx'));
});

test('事件映射：助手文本累计预算（约 60000 字符且不超过字节上限）', () => {
  const mapper = createEventMapper({ now: () => 100, newId: counterIds() });
  const session = makeSession('s-huge');
  mapper.translate(session, sessionEvent('turn/start', { turn: 1 }));
  const huge = '中'.repeat(30_000); // 30000 字符 / 90000 字节
  mapper.translate(session, sessionEvent('assistant/message', { message: { content: [{ type: 'text', text: huge }] } }));
  mapper.translate(session, sessionEvent('assistant/message', { message: { content: [{ type: 'text', text: '尾巴' }] } }));
  const [end] = mapper.translate(session, sessionEvent('turn/end', { reason: { kind: 'completed' } }));
  const text = end.turn.text;
  assert.ok(Buffer.byteLength(text, 'utf8') <= LIMITS.turnTextBytes);
  assert.ok([...text].length <= LIMITS.turnTextChars);
  assert.ok(text.length > 0);
  // 预算耗尽后不再被后续消息覆盖，完成卡仍是受控大小的文本。
  assert.ok(!text.endsWith('尾巴'));
});
