// Wire types mirrored from crates/core/src/protocol.rs and engine.rs.
// Field names intentionally stay snake_case to match Rust's serde output.

export type AgentSource = 'codex' | 'antigravity' | 'dsh' | 'unknown';

export type SessionStatus =
  | 'idle'
  | 'working'
  | 'waiting_approval'
  | 'waiting_question'
  | 'waiting_plan'
  | 'done'
  | 'error'
  | 'interrupted';

export type DecisionKind = 'allow_once' | 'allow_always' | 'deny' | 'answer' | 'return_to_client';

export type RiskLevel = 'low' | 'medium' | 'high';

export interface ApprovalInfo {
  title?: string | null;
  command?: string | null;
  reason?: string | null;
  risk?: RiskLevel | null;
  options?: DecisionKind[];
  allow_always?: boolean;
}

export interface QuestionOption {
  label: string;
  description?: string | null;
}

export interface QuestionItem {
  id: string;
  header?: string | null;
  question: string;
  options?: QuestionOption[];
  multi_select?: boolean;
  allow_custom?: boolean;
}

export interface QuestionInfo {
  questions: QuestionItem[];
  deferred?: boolean;
}

export interface PlanInfo {
  title?: string | null;
  body: string;
  allow_feedback?: boolean;
}

export interface ToolInfo {
  name: string;
  input?: unknown;
  summary?: string | null;
}

export interface PendingRequest {
  id: string;
  kind: 'approval' | 'question' | 'plan';
  created_at: number;
  expires_at: number;
  approval?: ApprovalInfo | null;
  question?: QuestionInfo | null;
  plan?: PlanInfo | null;
  tool?: ToolInfo | null;
}

export interface Session {
  id: string;
  agent: AgentSource;
  title?: string | null;
  cwd?: string | null;
  project?: string | null;
  repo?: string | null;
  branch?: string | null;
  model?: string | null;
  effort?: string | null;
  speed_tps?: number | null;
  agent_version?: string | null;
  pid?: number | null;
  terminal?: string | null;
  env?: Record<string, string>;
  status: SessionStatus;
  unread: number;
  archived: boolean;
  started_at: number;
  updated_at: number;
  last_event_at: number;
  ended?: boolean;
  ended_at?: number | null;
  turn_id?: string | null;
  last_prompt?: string | null;
  last_result?: string | null;
  last_error?: string | null;
  current_tool?: ToolInfo | null;
  current_step?: string | null;
  last_tool_name?: string | null;
  subagent_count?: number;
  pending: PendingRequest[];
  title_is_explicit?: boolean;
  revision?: number;
}

export interface UsageWindow {
  label: string;
  used_percent?: number | null;
  resets_at?: number | null;
  detail?: string | null;
}

export interface UsageSnapshot {
  provider: string;
  account: string;
  plan?: string | null;
  windows: UsageWindow[];
  fetched_at: number;
  ttl_ms: number;
  source?: string | null;
}

export interface AlertSettings {
  enabled: boolean;
  thresholds: number[];
  notify_on_reset: boolean;
}

export interface AppSnapshot {
  sessions: Session[];
  pending_total: number;
  revision: number;
  generated_at: number;
  usage: UsageSnapshot[];
  alert_settings: AlertSettings;
}

export interface Answer {
  question_id: string;
  answer: string | string[];
}

export interface DecisionPayload {
  v: number;
  type: 'decision';
  request_id: string;
  decision: DecisionKind;
  answers?: Answer[];
  reason?: string;
}

export interface DecideResult {
  status: 'resolved' | 'duplicate' | 'not_found' | 'invalid' | 'offline';
  reason?: string;
}

export interface JumpResult {
  status: 'queued' | 'queued_editor' | 'opened' | 'focused' | 'unsupported' | 'not_found' | 'offline';
  url?: string;
  via?: string;
}

export interface UpdateInfo {
  current: string;
  latest: string;
  update_available: boolean;
  url: string;
  download_url?: string | null;
  published_at?: string | null;
  notes?: string | null;
}

export interface UpdateProgress {
  downloaded: number;
  total?: number | null;
  percent?: number | null;
  done: boolean;
}

export interface UiPrefs {
  top_offset: number;
  panel_height: number;
  notifications?: boolean;
  language?: string;
  silent_rules?: string[];
  quiet_hours_enabled?: boolean;
  quiet_start_minute?: number;
  quiet_end_minute?: number;
  glance?: boolean;
}

export interface AppInfo {
  version: string;
  protocol: number;
  data_dir: string;
  log_dir: string;
  port: number | null;
  pipe: string | null;
  platform: string;
  arch: string;
  helper_path?: string | null;
}

export interface IntegrationCapabilities {
  approvals: boolean;
  questions: boolean;
  plans: boolean;
  usage: boolean;
  jump: boolean;
}

export interface IntegrationStatus {
  agent: string;
  display_name: string;
  detected: boolean;
  executable?: string | null;
  config_path: string;
  config_exists: boolean;
  installable: boolean;
  installed: boolean;
  up_to_date: boolean;
  events: string[];
  missing_events: string[];
  outdated_events: string[];
  other_handlers: number;
  helper_path: string;
  helper_exists: boolean;
  needs_trust: boolean;
  note?: string | null;
  capabilities: IntegrationCapabilities;
  managed_by: string;
}

export interface IntegrationActionResult {
  ok: boolean;
  message: string;
  changed: boolean;
  status?: IntegrationStatus | null;
}

export type Lang = 'zh' | 'en';

export interface LocalPrefs {
  lang: Lang;
  hoverDelay: number;
  showModel: boolean;
  showSpeed: boolean;
  reduceMotion: boolean;
  sound: boolean;
  notifications: boolean;
  silentRules: string[];
  quietHours: boolean;
  quietStart: number;
  quietEnd: number;
  glance: boolean;
}

export interface Toast {
  id: number;
  text: string;
  kind: 'info' | 'success' | 'error';
}
