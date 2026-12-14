// Host 插件的端到端测试：真实 HTTP 往返到本地 mock WinIsland + 假 Cordis ctx。
// 不依赖真实 DSH 进程或真实 WinIsland 进程。
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { reserveLoopbackPort } from '../prepare.mjs';
import {
  createNext,
  makeSession,
  sessionEvent,
  setupHost,
  sleep,
  waitFor,
  writeDescriptor,
} from '../testlib/helpers.mjs';

const MODEL_CONFIG = { provider: 'deepseek', model: 'deepseek-v4', reasoningEffort: 'high' };

function emitTurnPreamble(ctx, session, { withTool = true, callId = 'c1', toolName = 'Bash', args } = {}) {
  ctx.emitSession(session, sessionEvent('turn/start', { turn: 1 }));
  ctx.emitSession(session, sessionEvent('request/header', { reason: 'initial', header: { config: MODEL_CONFIG } }));
  if (withTool) {
    ctx.emitSession(session, sessionEvent('tool/call', {
      turn: 1, step: 1, callId, name: toolName, arguments: args ?? JSON.stringify({ command: 'cargo test --all' }),
    }));
  }
}

const UUID = '[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}';

test('session/event 归一化后按顺序 POST /v1/events（带 connection.json 的 token）', async (t) => {
  const { mock, ctx, api } = await setupHost(t);
  const session = makeSession('s-http');
  const args = JSON.stringify({ command: 'cargo test --all' });

  ctx.emitSession(session, sessionEvent('turn/start', { turn: 1 }));
  ctx.emitSession(session, sessionEvent('request/header', { reason: 'initial', header: { config: MODEL_CONFIG } }));
  ctx.emitSession(session, sessionEvent('user/message', {
    id: 'm1', role: 'user', source: { kind: 'user' }, content: [{ type: 'text', text: '请修复登录' }],
  }));
  ctx.emitSession(session, sessionEvent('session/title', { title: '修复登录', messageSeqs: [2], source: { kind: 'user' } }));
  ctx.emitSession(session, sessionEvent('tool/call', { turn: 1, step: 1, callId: 'c1', name: 'Bash', arguments: args }));
  ctx.emitSession(session, sessionEvent('tool/result', {
    turn: 1, step: 1,
    message: { role: 'tool', toolCallId: 'c1', isError: false, source: { kind: 'tool', callId: 'c1' }, content: [{ type: 'text', text: 'ok' }] },
  }));
  ctx.emitSession(session, sessionEvent('assistant/message', {
    turn: 1, step: 2, message: { role: 'assistant', content: [{ type: 'reasoning', text: '思考' }, { type: 'text', text: '已修复并通过测试。' }] },
  }));
  ctx.emitSession(session, sessionEvent('turn/end', { turn: 1, reason: { kind: 'completed' } }));

  await waitFor(() => mock.events.length >= 6, { message: '6 个 WinIsland 事件' });
  await api.flush();

  assert.deepEqual(mock.events.map((event) => event.kind), [
    'session_start', 'prompt', 'session_start', 'tool_start', 'tool_end', 'turn_end',
  ]);
  assert.equal(mock.authFailures.length, 0, '所有请求都携带正确 token');
  for (const event of mock.events) {
    assert.equal(event.v, 1);
    assert.equal(event.type, 'event');
    assert.equal(event.source, 'dsh');
    assert.equal(event.session_id, 's-http');
    assert.equal(event.cwd, 'C:\\work\\demo');
    assert.equal(typeof event.ts, 'number');
  }

  const [start, prompt, titleUpdate, toolStart, toolEnd, turnEnd] = mock.events;
  assert.equal(start.title, undefined, '标题出现前的 session_start 不带 title');
  assert.equal(start.meta, undefined, 'request/header 在 session_start 之后才到');

  assert.equal(prompt.text, '请修复登录');
  assert.deepEqual(prompt.meta, { model: 'deepseek-v4', effort: 'high' });
  assert.ok(typeof prompt.turn_id === 'string' && prompt.turn_id.length > 0);
  assert.equal(prompt.title, undefined, '标题未知时不带 title，由 WinIsland 从 prompt 推导');

  assert.equal(titleUpdate.kind, 'session_start');
  assert.equal(titleUpdate.title, '修复登录');
  assert.deepEqual(titleUpdate.meta, { model: 'deepseek-v4', effort: 'high' });
  assert.equal(mock.events.filter((event) => event.kind === 'session_start').length, 2, '同名标题不会重复发');

  assert.equal(toolStart.turn_id, prompt.turn_id);
  assert.deepEqual(toolStart.tool, { name: 'Bash', summary: 'cargo test --all', input: args });

  assert.equal(toolEnd.turn_id, prompt.turn_id);
  assert.deepEqual(toolEnd.tool, { name: 'Bash' });

  assert.equal(turnEnd.turn_id, prompt.turn_id);
  assert.equal(turnEnd.turn.outcome, 'completed');
  assert.equal(turnEnd.turn.text, '已修复并通过测试。');
  assert.equal(typeof turnEnd.turn.duration_ms, 'number');
  assert.ok(turnEnd.turn.duration_ms >= 0);
  assert.equal(mock.decisionPolls.length, 0);
  assert.equal(mock.navPolls.length, 0, '没有页面轮询时 relay 不向 WinIsland 领取导航');
});

test('WinIsland 未运行：session/event 监听器不抛异常、不阻塞，事件静默丢弃', async (t) => {
  const { mock, ctx, api } = await setupHost(t, { connection: 'none', deps: { pollWaitMs: 15_000 } });
  const session = makeSession('s-offline');
  assert.doesNotThrow(() => {
    ctx.emitSession(session, sessionEvent('turn/start', { turn: 1 }));
    ctx.emitSession(session, sessionEvent('user/message', {
      id: 'm', role: 'user', source: { kind: 'user' }, content: [{ type: 'text', text: 'hi' }],
    }));
    ctx.emitSession(session, sessionEvent('tool/call', { turn: 1, callId: 'c1', name: 'Bash', arguments: '{}' }));
    ctx.emitSession(session, sessionEvent('turn/end', { turn: 1, reason: { kind: 'completed' } }));
    ctx.emitSession(null, null);
    ctx.emitSession({}, { type: 42 });
    ctx.emitSession(makeSession('x'), null);
  });
  await api.flush();
  assert.equal(mock.events.length, 0);
  assert.equal(mock.eventPosts.length, 0);
  assert.equal(mock.pendingIds.length, 0);
  assert.equal(mock.decisionPolls.length, 0);
});

test('审批 allow_once：事件形状正确，等待长轮询决策后返回 allowed-once', async (t) => {
  const { mock, ctx } = await setupHost(t);
  const session = makeSession('session-1');
  const args = JSON.stringify({ command: 'cargo test --all', description: 'run tests' });
  emitTurnPreamble(ctx, session, { args });
  const next = createNext('native');
  const ac = new AbortController();
  let settled = false;
  const resultPromise = ctx.handler('approval/request')({
    agent: { session }, toolName: 'Bash', callId: 'c1', reason: '需要运行测试来验证修复', signal: ac.signal,
  }, next.next).then((value) => { settled = true; return value; });

  const approval = await mock.waitForEvent((event) => event.kind === 'approval_request');
  assert.match(approval.request_id, new RegExp(`^dsh-approval-${UUID}$`));
  assert.equal(approval.session_id, 'session-1');
  assert.equal(approval.cwd, 'C:\\work\\demo');
  assert.deepEqual(approval.meta, { model: 'deepseek-v4', effort: 'high' });
  const turnPrompt = mock.events.find((event) => event.kind === 'prompt' || event.kind === 'tool_start');
  assert.equal(typeof approval.turn_id, 'string');
  assert.ok(approval.turn_id.length > 0);
  assert.equal(approval.turn_id, turnPrompt?.turn_id, '审批事件沿用当前 turn_id');
  assert.deepEqual(approval.tool, { name: 'Bash', summary: 'cargo test --all', input: args });
  assert.equal(approval.approval.title, 'Bash · cargo test --all');
  assert.equal(approval.approval.command, args, '审批卡 command 使用 tool/call 的原始 arguments 字符串');
  assert.equal(approval.approval.reason, '需要运行测试来验证修复');
  assert.deepEqual(approval.approval.options, ['allow_once', 'deny']);
  assert.equal(approval.approval.allow_always, false);
  assert.equal(approval.approval.risk, undefined);

  // 审批事件按顺序排在本轮 prompt/tool_start 之后。
  const kinds = mock.events.map((event) => event.kind);
  assert.ok(kinds.indexOf('tool_start') < kinds.indexOf('approval_request'));
  assert.ok(mock.pendingIds.includes(approval.request_id));

  await sleep(40);
  assert.equal(settled, false, '决策到达前 handler 保持挂起');
  assert.equal(next.calls, 0);
  assert.ok(mock.decisionPolls.length >= 1, '已经开始长轮询 decision');
  assert.ok(mock.decisionPolls.every((poll) => poll.id === approval.request_id && poll.waitMs === 40));

  mock.decide(approval.request_id, { decision: 'allow_once' });
  const result = await resultPromise;
  assert.equal(result, 'allowed-once');
  assert.equal(next.calls, 0, '被岛处理的审批不再调用原生 next()');
  assert.equal(mock.cancels.length, 0, '已消费的审批无需 cancel');
  assert.ok(!mock.pendingIds.includes(approval.request_id));
});

test('审批 deny → rejected；return_to_client / allow_always → 交回原生 next()', async (t) => {
  const { mock, ctx } = await setupHost(t);
  const session = makeSession('session-1');
  emitTurnPreamble(ctx, session);
  const handler = ctx.handler('approval/request');
  const next = createNext('native');
  const ids = [];

  const run = async (decision) => {
    const target = ids.length + 1;
    const promise = handler({
      agent: { session }, toolName: 'Bash', callId: 'c1', reason: 'reason', signal: new AbortController().signal,
    }, next.next);
    await waitFor(
      () => mock.events.filter((event) => event.kind === 'approval_request').length === target,
      { message: `第 ${target} 条审批事件` },
    );
    const approval = mock.events.filter((event) => event.kind === 'approval_request').at(-1);
    ids.push(approval.request_id);
    assert.ok(mock.pendingIds.includes(approval.request_id));
    mock.decide(approval.request_id, { decision });
    return promise;
  };

  assert.equal(await run('deny'), 'rejected');
  assert.equal(next.calls, 0);
  assert.ok(!mock.cancels.includes(ids[0]), 'deny 已由 WinIsland 消费，不发 cancel');

  assert.equal(await run('return_to_client'), 'native');
  assert.equal(next.calls, 1);
  assert.ok(!mock.pendingIds.includes(ids[1]));

  assert.equal(await run('allow_always'), 'native');
  assert.equal(next.calls, 2, 'allow_always 不在岛提供，回退原生');
  assert.ok(!mock.pendingIds.includes(ids[2]));
  assert.notEqual(ids[0], ids[1]);
  assert.notEqual(ids[1], ids[2]);
});

test('审批 abort：返回 cancelled、不调 next()、向 WinIsland cancel 待处理请求', async (t) => {
  const { mock, ctx } = await setupHost(t);
  const session = makeSession('session-1');
  emitTurnPreamble(ctx, session);
  const handler = ctx.handler('approval/request');
  const next = createNext('native');
  const ac = new AbortController();
  const resultPromise = handler({ agent: { session }, toolName: 'Bash', callId: 'c1', reason: 'reason', signal: ac.signal }, next.next);
  const approval = await mock.waitForEvent((event) => event.kind === 'approval_request');
  assert.ok(mock.pendingIds.includes(approval.request_id));

  ac.abort();
  assert.equal(await resultPromise, 'cancelled');
  assert.equal(next.calls, 0);
  await waitFor(() => mock.cancels.includes(approval.request_id), { message: 'POST cancel' });
  assert.ok(!mock.pendingIds.includes(approval.request_id), 'cancel 后 mock 中不再挂起');

  // 进入 handler 之前就已经中止：直接 cancelled，不发送新的审批事件。
  const countBefore = mock.events.filter((event) => event.kind === 'approval_request').length;
  const pre = new AbortController();
  pre.abort();
  assert.equal(await handler({ agent: { session }, toolName: 'Bash', callId: 'c1', signal: pre.signal }, next.next), 'cancelled');
  await sleep(30);
  assert.equal(mock.events.filter((event) => event.kind === 'approval_request').length, countBefore);
  assert.equal(next.calls, 0);
});

test('审批：拿不到 call/tool 信息时仍展示工具名与 reason 并正常拦截', async (t) => {
  const { mock, ctx } = await setupHost(t);
  const session = makeSession('session-1');
  emitTurnPreamble(ctx, session, { withTool: false });
  const handler = ctx.handler('approval/request');
  const next = createNext('native');

  let promise = handler({ agent: { session }, toolName: 'DangerTool', reason: '需要危险操作', signal: new AbortController().signal }, next.next);
  let approval = await mock.waitForEvent((event) => event.kind === 'approval_request');
  assert.equal(approval.tool.name, 'DangerTool');
  assert.equal(approval.tool.input, undefined);
  assert.equal(approval.tool.summary, undefined);
  assert.equal(approval.approval.title, 'DangerTool');
  assert.equal(approval.approval.command, undefined);
  assert.equal(approval.approval.reason, '需要危险操作');
  assert.deepEqual(approval.approval.options, ['allow_once', 'deny']);
  mock.decide(approval.request_id, { decision: 'allow_once' });
  assert.equal(await promise, 'allowed-once');

  // callId 存在但记录的 tool/call 名字不同：不把别的工具参数错挂到当前审批上。
  ctx.emitSession(session, sessionEvent('tool/call', {
    turn: 1, step: 1, callId: 'c2', name: 'Bash', arguments: JSON.stringify({ command: 'rm -rf build' }),
  }));
  promise = handler({ agent: { session }, toolName: 'OtherTool', callId: 'c2', signal: new AbortController().signal }, next.next);
  await waitFor(() => mock.events.filter((event) => event.kind === 'approval_request').length === 2, { message: '两条审批事件' });
  approval = mock.events.filter((event) => event.kind === 'approval_request').at(-1);
  assert.equal(approval.tool.name, 'OtherTool');
  assert.equal(approval.tool.input, undefined);
  assert.equal(approval.approval.title, 'OtherTool');
  mock.decide(approval.request_id, { decision: 'deny' });
  assert.equal(await promise, 'rejected');

  // callId 指向一个不存在的调用：仍展示工具名。
  promise = handler({ agent: { session }, toolName: 'GhostTool', callId: 'missing-call', reason: 'why', signal: new AbortController().signal }, next.next);
  await waitFor(() => mock.events.filter((event) => event.kind === 'approval_request').length === 3, { message: '第三条审批事件' });
  approval = mock.events.filter((event) => event.kind === 'approval_request').at(-1);
  assert.equal(approval.tool.name, 'GhostTool');
  assert.equal(approval.tool.input, undefined);
  assert.equal(approval.approval.reason, 'why');
  mock.decide(approval.request_id, { decision: 'allow_once' });
  assert.equal(await promise, 'allowed-once');
  assert.equal(next.calls, 0);
});

test('审批：子代理会话不拦截，直接 next()', async (t) => {
  const { mock, ctx } = await setupHost(t);
  const child = makeSession('child-1', { origin: 'subagent', parentSession: 'session-1' });
  const next = createNext('native-subagent');
  const result = await ctx.handler('approval/request')({
    agent: { session: child }, toolName: 'Bash', callId: 'c1', reason: 'x', signal: new AbortController().signal,
  }, next.next);
  assert.equal(result, 'native-subagent');
  assert.equal(next.calls, 1);
  await sleep(30);
  assert.equal(mock.events.length, 0);
  assert.equal(mock.decisionPolls.length, 0);
});

test('审批：超过 12000 字节的 arguments 不发 input/command，标题仍用命令摘要', async (t) => {
  const { mock, ctx } = await setupHost(t);
  const session = makeSession('session-1');
  const longCommand = `echo ${'x'.repeat(15_000)}`;
  const args = JSON.stringify({ command: longCommand });
  emitTurnPreamble(ctx, session, { args });
  const next = createNext('native');
  const promise = ctx.handler('approval/request')({
    agent: { session }, toolName: 'Bash', callId: 'c1', reason: 'long', signal: new AbortController().signal,
  }, next.next);
  const approval = await mock.waitForEvent((event) => event.kind === 'approval_request');
  assert.ok(Buffer.byteLength(args, 'utf8') > 12_000);
  assert.equal(approval.tool.input, undefined);
  assert.equal(approval.approval.command, undefined);
  assert.ok(approval.approval.title.startsWith('Bash · echo '));
  assert.ok(approval.approval.title.length <= 80);
  assert.equal(approval.approval.reason, 'long');
  assert.ok(Buffer.byteLength(JSON.stringify(approval), 'utf8') < 128 * 1024);
  mock.decide(approval.request_id, { decision: 'allow_once' });
  assert.equal(await promise, 'allowed-once');
});

test('连接失败快速回退：没有 connection.json 时审批/提问立即交回原生 next()', async (t) => {
  const { mock, ctx } = await setupHost(t, {
    connection: 'none',
    deps: { pollWaitMs: 15_000, requestTimeoutMs: 3_000 },
  });
  const session = makeSession('session-1');
  emitTurnPreamble(ctx, session);
  const approvalNext = createNext('native-approval');
  const startedApproval = Date.now();
  const approvalResult = await ctx.handler('approval/request')({
    agent: { session }, toolName: 'Bash', callId: 'c1', reason: 'x', signal: new AbortController().signal,
  }, approvalNext.next);
  const approvalElapsed = Date.now() - startedApproval;
  assert.equal(approvalResult, 'native-approval');
  assert.equal(approvalNext.calls, 1);
  assert.ok(approvalElapsed < 1_500, `审批回退耗时 ${approvalElapsed}ms，不应等待 15s 长轮询`);

  const questionNext = createNext('native-question');
  const startedQuestion = Date.now();
  const questionResult = await ctx.handler('user-questions/request')({
    agent: { session },
    questions: [{ id: 'q1', question: '继续吗？', options: [{ label: '继续' }, { label: '停止' }] }],
    signal: new AbortController().signal,
  }, questionNext.next);
  const questionElapsed = Date.now() - startedQuestion;
  assert.equal(questionResult, 'native-question');
  assert.equal(questionNext.calls, 1);
  assert.ok(questionElapsed < 1_500, `提问回退耗时 ${questionElapsed}ms`);
  assert.equal(mock.events.length, 0);
  assert.equal(mock.decisionPolls.length, 0);
});

test('连接被拒绝（connection.json 指向未监听端口）时审批快速回退 next()', async (t) => {
  const deadPort = await reserveLoopbackPort();
  const { mock, ctx } = await setupHost(t, {
    deps: { pollWaitMs: 15_000, requestTimeoutMs: 3_000, cancelTimeoutMs: 1_000 },
    beforeAttach: async ({ connectionFile }) => {
      await writeDescriptor(connectionFile, {
        v: 1, pid: 1, port: deadPort, token: 'a'.repeat(64), pipe: '\\\\.\\pipe\\dead', started_at: 0, version: 'dead',
      });
    },
  });
  const session = makeSession('session-1');
  ctx.emitSession(session, sessionEvent('turn/start', { turn: 1 }));
  const next = createNext('native');
  const started = Date.now();
  const result = await ctx.handler('approval/request')({
    agent: { session }, toolName: 'Bash', reason: 'x', signal: new AbortController().signal,
  }, next.next);
  const elapsed = Date.now() - started;
  assert.equal(result, 'native');
  assert.equal(next.calls, 1);
  assert.ok(elapsed < 2_000, `连接被拒时审批回退耗时 ${elapsed}ms`);
  assert.equal(mock.events.length, 0);
  assert.equal(mock.decisionPolls.length, 0);
});

test('POST /v1/events 被 422 拒绝：审批快速回退 next()，不进入轮询', async (t) => {
  const { mock, ctx } = await setupHost(t, { mockOptions: { rejectEvents: true, rejectStatus: 422 } });
  const session = makeSession('session-1');
  emitTurnPreamble(ctx, session);
  const next = createNext('native');
  const started = Date.now();
  const result = await ctx.handler('approval/request')({
    agent: { session }, toolName: 'Bash', callId: 'c1', reason: 'x', signal: new AbortController().signal,
  }, next.next);
  const elapsed = Date.now() - started;
  assert.equal(result, 'native');
  assert.equal(next.calls, 1);
  assert.ok(elapsed < 1_500);
  await waitFor(() => mock.eventPosts.some((post) => post.event.kind === 'approval_request'), { message: '尝试发送审批事件' });
  assert.equal(mock.decisionPolls.length, 0, '事件未被接受时不应轮询 decision');
  assert.equal(mock.pendingIds.length, 0);
});

test('decision 返回 500 或请求 410/404 时审批回退原生并清理 pending', async (t) => {
  // 1) 轮询得到 500。
  {
    const { mock, ctx } = await setupHost(t);
    const session = makeSession('session-1');
    emitTurnPreamble(ctx, session);
    mock.state.failDecisionStatus = 500;
    const next = createNext('native');
    const promise = ctx.handler('approval/request')({
      agent: { session }, toolName: 'Bash', callId: 'c1', reason: 'x', signal: new AbortController().signal,
    }, next.next);
    const approval = await mock.waitForEvent((event) => event.kind === 'approval_request');
    assert.equal(await promise, 'native');
    assert.equal(next.calls, 1);
    await waitFor(() => mock.cancels.includes(approval.request_id), { message: '500 后 cancel 待处理请求' });
    assert.ok(!mock.pendingIds.includes(approval.request_id));
  }

  // 2) 长轮询等待期间请求过期/被另一端关闭 → 410 → 回退原生。
  {
    const { mock, ctx } = await setupHost(t);
    const session = makeSession('session-1');
    emitTurnPreamble(ctx, session);
    const next = createNext('native');
    const promise = ctx.handler('approval/request')({
      agent: { session }, toolName: 'Bash', callId: 'c1', reason: 'x', signal: new AbortController().signal,
    }, next.next);
    const approval = await mock.waitForEvent((event) => event.kind === 'approval_request');
    assert.ok(mock.pendingIds.includes(approval.request_id));
    // 让等待中的长轮询立即得到 410；下一次轮询才会是 404。
    mock.dropPending(approval.request_id);
    assert.equal(await promise, 'native');
    assert.equal(next.calls, 1);
    assert.ok(!mock.pendingIds.includes(approval.request_id));
  }
});

test('apply(ctx) 在缺少 config.json 时不抛异常（源码目录直接加载也不影响 DSH）', async () => {
  // 直接调用 apply：源码包里没有 config.json（由 prepare.mjs 生成），应打印警告并安全返回。
  const warnings = [];
  const originalWarn = console.warn;
  console.warn = (...args) => { warnings.push(args.join(' ')); };
  try {
    const { apply } = await import('../index.mjs');
    const fakeCtx = {
      on() { throw new Error('should not register handlers without config.json'); },
      effect() { throw new Error('should not register effects without config.json'); },
      get() { return undefined; },
    };
    assert.doesNotThrow(() => apply(fakeCtx));
    assert.equal(warnings.length, 1);
    assert.match(warnings[0], /config\.json/);
  } finally {
    console.warn = originalWarn;
  }
});
