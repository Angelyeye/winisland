import type { AppSnapshot, ApprovalInfo, IntegrationStatus, PendingRequest, QuestionInfo, Session, UsageSnapshot } from './types';

// Demo data is only used when the renderer runs outside Tauri (vite preview /
// browser screenshots). It lets contributors and screenshots exercise every
// card type without connecting real agents.

const now = Date.now();
const min = 60_000;
const hour = 3_600_000;

function baseSession(partial: Partial<Session> & Pick<Session, 'id' | 'agent' | 'status'>): Session {
  return {
    title: null,
    cwd: null,
    project: null,
    repo: null,
    branch: null,
    model: null,
    effort: null,
    speed_tps: null,
    agent_version: null,
    pid: null,
    terminal: null,
    env: {},
    unread: 0,
    archived: false,
    started_at: now - 20 * min,
    updated_at: now - min,
    last_event_at: now - min,
    ended: false,
    ended_at: null,
    turn_id: null,
    last_prompt: null,
    last_result: null,
    last_error: null,
    current_tool: null,
    current_step: null,
    last_tool_name: null,
    subagent_count: 0,
    pending: [],
    title_is_explicit: true,
    revision: 1,
    ...partial,
  };
}

function approvalRequest(id: string, title: string, command: string, reason: string, risk: ApprovalInfo['risk']): PendingRequest {
  return {
    id,
    kind: 'approval',
    created_at: now - 40_000,
    expires_at: now + hour,
    approval: {
      title,
      command,
      reason,
      risk,
      options: ['allow_once', 'deny'],
      allow_always: false,
    },
    tool: { name: 'Bash', summary: command },
  };
}

const questionPayload: QuestionInfo = {
  questions: [
    {
      id: 'q1',
      header: '会话刷新方案',
      question: '登录超时后，你希望用哪种方式刷新会话状态？',
      options: [
        { label: 'SWR', description: '轻量、内置轮询与重新验证，改动最小' },
        { label: 'TanStack Query', description: '更强的缓存与重试控制，需要引入新依赖' },
      ],
      multi_select: false,
      allow_custom: true,
    },
    {
      id: 'q2',
      header: '验证范围',
      question: '这次修复需要补充哪些验证？（可多选）',
      options: [
        { label: '单元测试', description: '覆盖 refresh 与 401 重试逻辑' },
        { label: 'E2E 测试', description: '登录超时后回到原页面的完整路径' },
        { label: '手动验证', description: '只在本地走一遍，不新增自动化' },
      ],
      multi_select: true,
      allow_custom: true,
    },
  ],
  deferred: false,
};

const sessions: Session[] = [
  baseSession({
    id: 'dsh-demo-approval',
    agent: 'dsh',
    status: 'waiting_approval',
    title: '重构支付模块的幂等校验',
    project: 'checkout-service',
    branch: 'feat/idempotency',
    cwd: 'C:\\work\\checkout-service',
    model: 'deepseek-v4',
    effort: 'high',
    started_at: now - 26 * min,
    updated_at: now - 50_000,
    last_event_at: now - 50_000,
    last_prompt: '帮我重构支付模块的幂等校验，并补齐集成测试',
    pending: [
      approvalRequest(
        'demo-approval-1',
        '运行数据库迁移脚本',
        'pnpm prisma migrate deploy --schema prisma/schema.prisma && pnpm test:e2e --grep "idempotency"',
        '需要在测试库执行迁移，并运行幂等性端到端测试来验证改动。',
        'medium',
      ),
    ],
    revision: 7,
  }),
  baseSession({
    id: 'dsh-demo-question',
    agent: 'dsh',
    status: 'waiting_question',
    title: '登录超时后自动刷新会话',
    project: 'web-console',
    branch: 'fix/session-refresh',
    cwd: 'C:\\work\\web-console',
    model: 'deepseek-v4',
    effort: 'medium',
    started_at: now - 14 * min,
    updated_at: now - 25_000,
    last_event_at: now - 25_000,
    pending: [
      {
        id: 'demo-question-1',
        kind: 'question',
        created_at: now - 25_000,
        expires_at: now + hour,
        question: questionPayload,
      },
    ],
    revision: 4,
  }),
  baseSession({
    id: 'codex-demo-working',
    agent: 'codex',
    status: 'working',
    title: '补全审批状态机的边界测试',
    project: 'winisland',
    branch: 'main',
    cwd: 'C:\\work\\winisland',
    model: 'gpt-5.2-codex',
    effort: 'high',
    started_at: now - 9 * min,
    updated_at: now - 4_000,
    last_event_at: now - 4_000,
    current_tool: {
      name: 'Bash',
      input: { command: 'cargo test --workspace --all-targets' },
      summary: 'cargo test --workspace --all-targets',
    },
    current_step: 'cargo test --workspace --all-targets',
    last_tool_name: 'Bash',
    speed_tps: 68.4,
    revision: 12,
  }),
  baseSession({
    id: 'antigravity-demo-done',
    agent: 'antigravity',
    status: 'done',
    title: '为设置页添加多语言支持',
    project: 'winisland-web',
    cwd: 'C:\\work\\winisland-web',
    model: 'gemini-3-pro',
    effort: 'low',
    started_at: now - 44 * min,
    updated_at: now - 8 * min,
    last_event_at: now - 8 * min,
    unread: 1,
    last_result:
      '已完成设置页的多语言支持。\n\n- 新增 `zh-CN` / `en` 词典与 `t()` 查表函数\n- 所有可见文案改为键名引用，切换语言即时生效\n- 补充了 12 个缺失的英文文案\n\n```ts\nexport function translate(lang: Lang, key: MessageKey) {\n  return dictionaries[lang][key] ?? zh[key];\n}\n```\n\n> 下一步可以接入系统语言自动识别。',
    revision: 9,
  }),
];

const usage: UsageSnapshot[] = [
  {
    provider: 'codex',
    account: 'dev@example.com',
    plan: 'Plus',
    windows: [
      { label: '5h', used_percent: 62, resets_at: now + 2 * hour + 15 * min, detail: '约 38% 剩余' },
      { label: '7d', used_percent: 81, resets_at: now + 3 * 24 * hour, detail: '已超过 80% 提醒阈值' },
    ],
    fetched_at: now - 18_000,
    ttl_ms: 120_000,
    source: 'rollout',
  },
  {
    provider: 'dsh',
    account: 'local',
    windows: [
      { label: '24h', detail: '¥0.8600 · 4.2k tok · 7 calls' },
      { label: '7d', detail: '¥2.75 · 48.8k tok · 23 calls' },
    ],
    fetched_at: now - 42_000,
    ttl_ms: 60_000,
    source: 'dsh-cost-tracker',
  },
  {
    provider: 'antigravity',
    account: 'default',
    windows: [
      { label: 'Gemini 7d', used_percent: 31.4, resets_at: now + 5 * 24 * hour + 3 * hour },
      { label: 'Gemini 5h', used_percent: 0, resets_at: now + 4 * hour },
      { label: 'Claude/GPT 7d', used_percent: 0 },
      { label: 'Claude/GPT 5h', used_percent: 0 },
    ],
    fetched_at: now - 8_000,
    ttl_ms: 60_000,
    source: 'antigravity-cli',
  },
];

export function demoSnapshot(): AppSnapshot {
  return {
    sessions: sessions.map((s) => ({ ...s, pending: s.pending.map((p) => ({ ...p })) })),
    pending_total: sessions.reduce((sum, s) => sum + s.pending.length, 0),
    revision: 42,
    generated_at: now,
    usage,
    alert_settings: { enabled: true, thresholds: [80], notify_on_reset: true },
  };
}

export function demoIntegrations(): IntegrationStatus[] {
  return [
    {
      agent: 'codex',
      display_name: 'Codex',
      detected: true,
      executable: 'C:\\Users\\demo\\AppData\\Local\\Programs\\codex\\codex.exe',
      config_path: 'C:\\Users\\demo\\.codex\\hooks.json',
      config_exists: true,
      installable: true,
      installed: true,
      up_to_date: true,
      events: ['SessionStart', 'UserPromptSubmit', 'PreToolUse', 'PostToolUse', 'PermissionRequest', 'Stop', 'Interrupt', 'SessionEnd'],
      missing_events: [],
      outdated_events: [],
      other_handlers: 4,
      helper_path: 'C:\\Program Files\\WinIsland\\winisland-hook.exe',
      helper_exists: true,
      needs_trust: true,
      note: null,
      capabilities: { approvals: true, questions: false, plans: false, usage: true, jump: true },
      managed_by: 'hooks',
    },
    {
      agent: 'antigravity',
      display_name: 'Antigravity',
      detected: true,
      executable: 'C:\\Users\\demo\\AppData\\Local\\Programs\\Antigravity\\Antigravity.exe',
      config_path: 'C:\\Users\\demo\\.gemini\\config\\hooks.json',
      config_exists: false,
      installable: true,
      installed: false,
      up_to_date: false,
      events: [],
      missing_events: [],
      outdated_events: [],
      other_handlers: 0,
      helper_path: 'C:\\Program Files\\WinIsland\\winisland-hook.exe',
      helper_exists: true,
      needs_trust: false,
      note: null,
      capabilities: { approvals: false, questions: false, plans: false, usage: false, jump: true },
      managed_by: 'hooks',
    },
    {
      agent: 'dsh',
      display_name: 'DeepSeek Harness',
      detected: true,
      executable: null,
      config_path: 'C:\\Users\\demo\\AppData\\Local\\WinIslandData\\dsh-plugin',
      config_exists: true,
      installable: false,
      installed: true,
      up_to_date: true,
      events: [],
      missing_events: [],
      outdated_events: [],
      other_handlers: 0,
      helper_path: 'C:\\Program Files\\WinIsland\\winisland-hook.exe',
      helper_exists: true,
      needs_trust: false,
      note: null,
      capabilities: { approvals: true, questions: true, plans: false, usage: false, jump: true },
      managed_by: 'plugin',
    },
  ];
}
