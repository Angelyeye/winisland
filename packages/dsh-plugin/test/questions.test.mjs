// 提问（blocking user-questions/request）与延后提问（userQuestions.continued）测试。
import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  createDeferredServices,
  createNext,
  makeSession,
  sessionEvent,
  setupHost,
  sleep,
  waitFor,
} from '../testlib/helpers.mjs';

const UUID = '[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}';

test('提问：单选选中所给选项 → DSH {answers:[{id, selected}]}', async (t) => {
  const { mock, ctx } = await setupHost(t);
  const session = makeSession('session-1');
  ctx.emitSession(session, sessionEvent('turn/start', { turn: 1 }));
  const next = createNext('native');
  let settled = false;
  const questions = [{
    id: 'db', header: '数据库', detail: '仅影响本地开发', question: '用哪个数据库？',
    options: [{ label: 'Postgres', description: '生产一致' }, { label: 'SQLite' }],
  }];
  const promise = ctx.handler('user-questions/request')({
    agent: { session }, questions, signal: new AbortController().signal,
  }, next.next).then((value) => { settled = true; return value; });

  const question = await mock.waitForEvent((event) => event.kind === 'question');
  assert.match(question.request_id, new RegExp(`^dsh-question-${UUID}$`));
  assert.equal(question.session_id, 'session-1');
  assert.equal(question.cwd, 'C:\\work\\demo');
  assert.match(question.turn_id, new RegExp(`^${UUID}$`));
  assert.deepEqual(question.question, {
    deferred: false,
    questions: [{
      id: 'db', header: '数据库', question: '用哪个数据库？\n\n仅影响本地开发',
      options: [{ label: 'Postgres', description: '生产一致' }, { label: 'SQLite' }],
      multi_select: false, allow_custom: true,
    }],
  });
  const kinds = mock.events.map((event) => event.kind);
  assert.ok(kinds.indexOf('session_start') < kinds.indexOf('question'));

  await sleep(30);
  assert.equal(settled, false, 'WinIsland 回答前保持挂起');
  assert.equal(next.calls, 0);
  assert.ok(mock.decisionPolls.length >= 1);
  assert.equal(mock.decisionPolls[0].id, question.request_id);
  assert.equal(mock.decisionPolls[0].waitMs, 40);
  assert.ok(mock.pendingIds.includes(question.request_id));

  mock.decide(question.request_id, {
    decision: 'answer', answers: [{ question_id: 'db', answer: 'Postgres' }],
  });
  assert.deepEqual(await promise, { answers: [{ id: 'db', selected: ['Postgres'] }] });
  assert.equal(next.calls, 0);
  assert.equal(mock.cancels.length, 0);
  assert.ok(!mock.pendingIds.includes(question.request_id));
});

test('提问：单选自填、多选 label+自填、自由文本多题答案映射为 DSH 形状', async (t) => {
  const { mock, ctx } = await setupHost(t);
  const session = makeSession('session-1');
  ctx.emitSession(session, sessionEvent('turn/start', { turn: 1 }));
  const next = createNext('native');
  const questions = [
    { id: 'q-single', header: '方案', question: '选哪个方案？', options: [{ label: 'A' }, { label: 'B' }] },
    { id: 'q-multi', question: '要哪些附加项？', multiSelect: true, options: [{ label: 'Lint' }, { label: 'Docs' }, { label: 'Tests' }] },
    { id: 'q-free', question: '还有什么补充？' },
  ];
  const promise = ctx.handler('user-questions/request')({
    agent: { session }, questions, signal: new AbortController().signal,
  }, next.next);
  const event = await mock.waitForEvent((entry) => entry.kind === 'question');
  assert.equal(event.question.questions.length, 3);
  assert.equal(event.question.questions[0].multi_select, false);
  assert.equal(event.question.questions[1].multi_select, true);
  assert.equal(event.question.questions[2].multi_select, false);
  assert.deepEqual(event.question.questions[2].options, []);
  assert.equal(event.question.questions[2].allow_custom, true);

  mock.decide(event.request_id, {
    decision: 'answer',
    answers: [
      { question_id: 'q-single', answer: '自定义方案' },
      { question_id: 'q-multi', answer: ['Lint', '加个 e2e', '再做 benchmark', 'Docs'] },
      { question_id: 'q-free', answer: '请尽量简短' },
    ],
  });
  assert.deepEqual(await promise, {
    answers: [
      { id: 'q-single', selected: [], custom: '自定义方案' },
      { id: 'q-multi', selected: ['Lint', 'Docs'], custom: '加个 e2e\n再做 benchmark' },
      { id: 'q-free', selected: [], custom: '请尽量简短' },
    ],
  });
  assert.equal(next.calls, 0);
});

test('提问：Decision 轮询遇到 204 超时继续下一轮，直到拿到答案', async (t) => {
  const { mock, ctx } = await setupHost(t, {
    mockOptions: { maxDecisionWaitMs: 20 },
    deps: { pollWaitMs: 25, pollMarginMs: 600 },
  });
  const session = makeSession('session-1');
  ctx.emitSession(session, sessionEvent('turn/start', { turn: 1 }));
  const next = createNext('native');
  const promise = ctx.handler('user-questions/request')({
    agent: { session },
    questions: [{ id: 'q1', question: '继续吗？', options: [{ label: '继续' }, { label: '停止' }] }],
    signal: new AbortController().signal,
  }, next.next);
  const event = await mock.waitForEvent((entry) => entry.kind === 'question');

  await sleep(110);
  assert.ok(mock.decisionPolls.length >= 2, `应已发生多次 204 长轮询，实际 ${mock.decisionPolls.length} 次`);
  assert.ok(mock.decisionPolls.every((poll) => poll.id === event.request_id && poll.waitMs === 25));
  assert.ok(mock.pendingIds.includes(event.request_id), '204 超时后请求仍在等待，不应提前回退');

  mock.decide(event.request_id, { decision: 'answer', answers: [{ question_id: 'q1', answer: '继续' }] });
  assert.deepEqual(await promise, { answers: [{ id: 'q1', selected: ['继续'] }] });
  assert.equal(next.calls, 0);
  assert.ok(mock.decisionPolls.length >= 2);
});

test('提问：带 intent 或结构异常的问题直接 next()，不向 WinIsland 发送任何事件', async (t) => {
  const { mock, ctx } = await setupHost(t);
  const session = makeSession('session-1');
  ctx.emitSession(session, sessionEvent('turn/start', { turn: 1 }));
  // 等 turn/start 的 session_start 落地，方便后面断言没有多余的 question 事件。
  await mock.waitForEvent((event) => event.kind === 'session_start');
  const next = createNext('native-question');
  const handler = ctx.handler('user-questions/request');
  const cases = [
    [{ id: 'plan', question: '是否批准计划？', detail: '# Plan', options: [{ label: '批准' }, { label: '拒绝' }], intent: { kind: 'plan-review', approve: '批准' } }],
    [{ id: 'perm', question: '允许访问吗？', options: [{ label: '允许' }, { label: '拒绝' }], intent: { kind: 'approval', approve: '允许', reject: '拒绝' } }],
    [{ id: 'bad', question: 'Q?', options: [{ label: '' }] }],
    [{ id: 'dup', question: 'Q1?' }, { id: 'dup', question: 'Q2?' }],
    [],
  ];
  let expected = 0;
  for (const questions of cases) {
    const result = await handler({ agent: { session }, questions, signal: new AbortController().signal }, next.next);
    expected += 1;
    assert.equal(result, 'native-question');
    assert.equal(next.calls, expected);
  }
  await sleep(40);
  assert.equal(mock.events.filter((event) => event.kind === 'question').length, 0);
  assert.equal(mock.decisionPolls.length, 0);
  assert.equal(mock.pendingIds.length, 0);
});

test('提问：答案不完整/不合法时回退原生 next() 并 cancel 待处理问题', async (t) => {
  const { mock, ctx } = await setupHost(t);
  const session = makeSession('session-1');
  ctx.emitSession(session, sessionEvent('turn/start', { turn: 1 }));
  const next = createNext('native');
  const handler = ctx.handler('user-questions/request');
  const questions = [
    { id: 'q1', question: '数据库？', options: [{ label: 'Postgres' }, { label: 'SQLite' }] },
    { id: 'q2', question: '附加项？', multiSelect: true, options: [{ label: 'Lint' }, { label: 'Docs' }] },
  ];

  let promise = handler({ agent: { session }, questions, signal: new AbortController().signal }, next.next);
  let event = await mock.waitForEvent((entry) => entry.kind === 'question');
  // 缺 q2。
  mock.decide(event.request_id, { decision: 'answer', answers: [{ question_id: 'q1', answer: 'Postgres' }] });
  assert.equal(await promise, 'native');
  assert.equal(next.calls, 1);
  await waitFor(() => mock.cancels.includes(event.request_id), { message: '不完整答案后 cancel' });
  assert.ok(!mock.pendingIds.includes(event.request_id));

  // 答案值为空白。
  promise = handler({ agent: { session }, questions, signal: new AbortController().signal }, next.next);
  await waitFor(() => mock.events.filter((entry) => entry.kind === 'question').length >= 2, { message: '第二个提问事件' });
  event = mock.events.filter((entry) => entry.kind === 'question').at(-1);
  mock.decide(event.request_id, {
    decision: 'answer',
    answers: [{ question_id: 'q1', answer: '   ' }, { question_id: 'q2', answer: ['Lint'] }],
  });
  assert.equal(await promise, 'native');
  assert.equal(next.calls, 2);
  await waitFor(() => mock.cancels.includes(event.request_id), { message: '空白答案后 cancel' });
  assert.ok(!mock.pendingIds.includes(event.request_id));
});

test('提问：请求 signal 中止时回退原生 next() 并 cancel；预先中止不发送事件', async (t) => {
  const { mock, ctx } = await setupHost(t);
  const session = makeSession('session-1');
  ctx.emitSession(session, sessionEvent('turn/start', { turn: 1 }));
  const next = createNext('native');
  const handler = ctx.handler('user-questions/request');
  const questions = [{ id: 'q1', question: '继续吗？', options: [{ label: '继续' }, { label: '停止' }] }];
  const ac = new AbortController();
  const promise = handler({ agent: { session }, questions, signal: ac.signal }, next.next);
  const event = await mock.waitForEvent((entry) => entry.kind === 'question');
  assert.ok(mock.pendingIds.includes(event.request_id));

  ac.abort();
  assert.equal(await promise, 'native', '中止时交回 next()，由 DSH 按 signal 收尾');
  assert.equal(next.calls, 1);
  await waitFor(() => mock.cancels.includes(event.request_id), { message: 'abort 后 cancel' });
  assert.ok(!mock.pendingIds.includes(event.request_id));

  const countBefore = mock.events.filter((entry) => entry.kind === 'question').length;
  const pre = new AbortController();
  pre.abort();
  assert.equal(await handler({ agent: { session }, questions, signal: pre.signal }, next.next), 'native');
  assert.equal(next.calls, 2);
  await sleep(30);
  assert.equal(mock.events.filter((entry) => entry.kind === 'question').length, countBefore);
});

test('提问：return_to_client 交回原生 next()，不发 cancel；会话事件被拒绝/decision 500 时回退 next()', async (t) => {
  // return_to_client：WinIsland 已消费该决定，不需要 cancel。
  {
    const { mock, ctx } = await setupHost(t);
    const session = makeSession('session-1');
    ctx.emitSession(session, sessionEvent('turn/start', { turn: 1 }));
    const next = createNext('native');
    const promise = ctx.handler('user-questions/request')({
      agent: { session }, questions: [{ id: 'q1', question: '继续吗？', options: [{ label: '继续' }] }],
      signal: new AbortController().signal,
    }, next.next);
    const event = await mock.waitForEvent((entry) => entry.kind === 'question');
    mock.decide(event.request_id, { decision: 'return_to_client' });
    assert.equal(await promise, 'native');
    assert.equal(next.calls, 1);
    assert.ok(!mock.cancels.includes(event.request_id));
    assert.ok(!mock.pendingIds.includes(event.request_id));
  }

  // POST /v1/events 被 422 拒绝。
  {
    const { mock, ctx } = await setupHost(t, { mockOptions: { rejectEvents: true } });
    const session = makeSession('session-1');
    const next = createNext('native');
    const started = Date.now();
    const result = await ctx.handler('user-questions/request')({
      agent: { session }, questions: [{ id: 'q1', question: '继续吗？', options: [{ label: '继续' }] }],
      signal: new AbortController().signal,
    }, next.next);
    assert.equal(result, 'native');
    assert.equal(next.calls, 1);
    assert.ok(Date.now() - started < 1_500);
    await waitFor(() => mock.eventPosts.some((post) => post.event.kind === 'question'), { message: '尝试发送 question 事件' });
    assert.equal(mock.decisionPolls.length, 0);
  }

  // 轮询得到 500。
  {
    const { mock, ctx } = await setupHost(t);
    const session = makeSession('session-1');
    const next = createNext('native');
    mock.state.failDecisionStatus = 500;
    const promise = ctx.handler('user-questions/request')({
      agent: { session }, questions: [{ id: 'q1', question: '继续吗？', options: [{ label: '继续' }] }],
      signal: new AbortController().signal,
    }, next.next);
    const event = await mock.waitForEvent((entry) => entry.kind === 'question');
    assert.equal(await promise, 'native');
    assert.equal(next.calls, 1);
    await waitFor(() => mock.cancels.includes(event.request_id), { message: '500 后 cancel' });
    assert.ok(!mock.pendingIds.includes(event.request_id));
  }
});

function setupContinued(t, continuedQuestions, options = {}) {
  const serviceState = createDeferredServices();
  const agent = { id: 'agent-1', session: makeSession(options.sessionId ?? 's-def') };
  serviceState.agents.push(agent);
  serviceState.setContinued(agent, continuedQuestions);
  return { serviceState, agent };
}

test('延后提问：轮询 userQuestions.continued，发 deferred question 并把 WinIsland 答案写回 DSH', async (t) => {
  const q1 = {
    callId: 'call-q1', state: 'continued',
    questions: [{ id: 'approach', header: '方案', question: '继续用哪个方案？', options: [{ label: '方案 A' }, { label: '方案 B', description: '推荐' }] }],
  };
  const { serviceState, agent } = setupContinued(t, [q1]);
  const { mock } = await setupHost(t, {
    services: serviceState.services,
    deps: { deferredIntervalMs: 12, deferredWatchMs: 8 },
  });

  const event = await mock.waitForEvent((entry) => entry.kind === 'question' && entry.question?.deferred === true);
  assert.match(event.request_id, new RegExp(`^dsh-question-${UUID}$`));
  assert.equal(event.session_id, 's-def');
  assert.equal(event.cwd, 'C:\\work\\demo');
  assert.deepEqual(event.question, {
    deferred: true,
    questions: [{
      id: 'approach', header: '方案', question: '继续用哪个方案？',
      options: [{ label: '方案 A' }, { label: '方案 B', description: '推荐' }],
      multi_select: false, allow_custom: true,
    }],
  });
  assert.ok(mock.pendingIds.includes(event.request_id));

  mock.decide(event.request_id, {
    decision: 'answer', answers: [{ question_id: 'approach', answer: '方案 B' }],
  });
  await waitFor(() => serviceState.answers.length === 1, { message: '写回 DSH 答案' });
  assert.equal(serviceState.answers[0].agent, agent);
  assert.equal(serviceState.answers[0].callId, 'call-q1');
  assert.deepEqual(serviceState.answers[0].payload, { answers: [{ id: 'approach', selected: ['方案 B'] }] });

  // 问题从 continued 列表消失后，不再重复发送。
  serviceState.setContinued(agent, []);
  await sleep(80);
  assert.equal(mock.events.filter((entry) => entry.kind === 'question').length, 1);
  assert.ok(!mock.pendingIds.includes(event.request_id));
});

test('延后提问：return_to_client 不写回答案，同一问题不重复弹卡；问题消失后可重新提供', async (t) => {
  const q1 = {
    callId: 'call-q2', state: 'continued',
    questions: [{ id: 'q1', question: '选哪个？', options: [{ label: 'A' }, { label: 'B' }] }],
  };
  const { serviceState, agent } = setupContinued(t, [q1]);
  const { mock } = await setupHost(t, {
    services: serviceState.services,
    deps: { deferredIntervalMs: 12, deferredWatchMs: 8 },
  });

  const first = await mock.waitForEvent((entry) => entry.kind === 'question' && entry.question?.deferred === true);
  mock.decide(first.request_id, { decision: 'return_to_client' });
  await sleep(90);
  assert.equal(serviceState.answers.length, 0, 'return_to_client 不应写回答案');
  assert.equal(mock.events.filter((entry) => entry.kind === 'question').length, 1, '同一 continued 问题只弹一次卡');
  assert.ok(!mock.pendingIds.includes(first.request_id));

  // 问题消失一个周期后 handled 被清理；再次出现（同 callId）会重新提供。
  serviceState.setContinued(agent, []);
  await sleep(60);
  serviceState.setContinued(agent, [q1]);
  await waitFor(() => mock.events.filter((entry) => entry.kind === 'question').length === 2, { message: '重新提供延后提问' });
  const second = mock.events.filter((entry) => entry.kind === 'question').at(-1);
  assert.notEqual(second.request_id, first.request_id);
  mock.decide(second.request_id, { decision: 'answer', answers: [{ question_id: 'q1', answer: 'A' }] });
  await waitFor(() => serviceState.answers.length === 1, { message: '第二次回答写回' });
  assert.deepEqual(serviceState.answers[0].payload, { answers: [{ id: 'q1', selected: ['A'] }] });
});

test('延后提问：原生侧问题内容变化时取消旧待处理卡，并按新快照重新提供', async (t) => {
  const oldQuestion = {
    callId: 'call-q3', state: 'continued',
    questions: [{ id: 'q1', question: '旧问题？', options: [{ label: 'A' }, { label: 'B' }] }],
  };
  const { serviceState, agent } = setupContinued(t, [oldQuestion]);
  const { mock } = await setupHost(t, {
    services: serviceState.services,
    deps: { deferredIntervalMs: 12, deferredWatchMs: 6 },
  });

  const first = await mock.waitForEvent((entry) => entry.kind === 'question' && entry.question?.deferred === true);
  assert.equal(first.question.questions[0].question, '旧问题？');

  serviceState.setContinued(agent, [{
    callId: 'call-q3', state: 'continued',
    questions: [{ id: 'q1', question: '新问题？', options: [{ label: 'A' }, { label: 'B' }] }],
  }]);
  await waitFor(() => mock.cancels.includes(first.request_id), { message: '旧快照的待处理请求被 cancel' });
  assert.equal(serviceState.answers.length, 0);

  await waitFor(() => mock.events.some((entry) => entry.kind === 'question' && entry.question?.questions?.[0]?.question === '新问题？'), { message: '新快照的延后提问' });
  const second = mock.events.filter((entry) => entry.kind === 'question' && entry.question?.questions?.[0]?.question === '新问题？').at(-1);
  assert.notEqual(second.request_id, first.request_id);
  assert.ok(mock.pendingIds.includes(second.request_id));

  mock.decide(second.request_id, { decision: 'answer', answers: [{ question_id: 'q1', answer: 'B' }] });
  await waitFor(() => serviceState.answers.length === 1, { message: '按新快照写回答案' });
  assert.equal(serviceState.answers[0].callId, 'call-q3');
  assert.deepEqual(serviceState.answers[0].payload, { answers: [{ id: 'q1', selected: ['B'] }] });
});

test('延后提问：忽略子代理会话、非 continued 状态与带 intent 的问题', async (t) => {
  const serviceState = createDeferredServices();
  const root = { id: 'agent-root', session: makeSession('s-root') };
  const child = { id: 'agent-child', session: makeSession('s-child', { origin: 'subagent', parentSession: 's-root' }) };
  serviceState.agents.push(root, child);
  serviceState.setContinued(root, [{
    callId: 'call-intent', state: 'continued',
    questions: [{ id: 'plan', question: '批准计划？', detail: '# plan', options: [{ label: '批准' }, { label: '拒绝' }], intent: { kind: 'plan-review', approve: '批准' } }],
  }]);
  serviceState.setContinued(child, [{
    callId: 'call-child', state: 'continued',
    questions: [{ id: 'q', question: '子代理问题', options: [{ label: 'A' }] }],
  }]);
  const { mock } = await setupHost(t, {
    services: serviceState.services,
    deps: { deferredIntervalMs: 10, deferredWatchMs: 6 },
  });

  await sleep(90);
  assert.equal(mock.events.filter((entry) => entry.kind === 'question').length, 0);
  assert.equal(serviceState.answers.length, 0);

  serviceState.setContinued(root, [{
    callId: 'call-normal', state: 'continued',
    questions: [{ id: 'q', question: '普通延后问题', options: [{ label: 'A' }, { label: 'B' }] }],
  }]);
  const event = await mock.waitForEvent((entry) => entry.kind === 'question' && entry.question?.deferred === true);
  assert.equal(event.session_id, 's-root');
  assert.equal(event.question.questions[0].id, 'q');
  mock.decide(event.request_id, { decision: 'answer', answers: [{ question_id: 'q', answer: 'A' }] });
  await waitFor(() => serviceState.answers.length === 1, { message: '根会话延后问题写回' });
  assert.equal(serviceState.answers[0].agent, root);
  assert.equal(serviceState.answers[0].callId, 'call-normal');
  assert.equal(mock.events.filter((entry) => entry.kind === 'question').length, 1);
});
