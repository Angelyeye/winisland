import { create } from 'zustand';
import { api, isTauri, listeners } from './api';
import { demoIntegrations, demoSnapshot } from './demo';
import { normalizeLang, translate, type MessageKey } from './i18n';
import { playSound, type SoundKind } from './sound';
import type {
  AppInfo,
  AppSnapshot,
  DecideResult,
  DecisionPayload,
  IntegrationStatus,
  JumpResult,
  LocalPrefs,
  Session,
  Toast,
  UiPrefs,
} from './types';

export type Tab = 'sessions' | 'usage' | 'settings';

const PREFS_KEY = 'winisland.prefs.v1';

const defaultPrefs: LocalPrefs = {
  lang: 'zh',
  hoverDelay: 420,
  showModel: true,
  showSpeed: false,
  reduceMotion: false,
  sound: true,
  notifications: true,
  silentRules: [],
  quietHours: false,
  quietStart: 22 * 60,
  quietEnd: 7 * 60,
  glance: false,
};

function normalizeMinutes(raw: unknown, fallback: number): number {
  const value = Number(raw);
  if (!Number.isFinite(value)) return fallback;
  return ((Math.round(value) % 1440) + 1440) % 1440;
}

function normalizeRules(raw: unknown): string[] {
  if (!Array.isArray(raw)) return [];
  const out: string[] = [];
  const seen = new Set<string>();
  for (const item of raw) {
    if (typeof item !== 'string') continue;
    const value = item.trim().slice(0, 80);
    if (!value) continue;
    const key = value.toLowerCase();
    if (seen.has(key)) continue;
    seen.add(key);
    out.push(value);
    if (out.length >= 50) break;
  }
  return out;
}

function loadPrefs(): LocalPrefs {
  try {
    const raw = localStorage.getItem(PREFS_KEY);
    if (!raw) return { ...defaultPrefs };
    const parsed = JSON.parse(raw) as Partial<LocalPrefs>;
    return {
      ...defaultPrefs,
      ...parsed,
      lang: normalizeLang(parsed.lang),
      hoverDelay: Math.min(2000, Math.max(80, Number(parsed.hoverDelay) || defaultPrefs.hoverDelay)),
      silentRules: normalizeRules((parsed as Partial<LocalPrefs>).silentRules),
      quietHours: parsed.quietHours === true,
      quietStart: normalizeMinutes(parsed.quietStart, defaultPrefs.quietStart),
      quietEnd: normalizeMinutes(parsed.quietEnd, defaultPrefs.quietEnd),
      glance: parsed.glance === true,
    };
  } catch {
    return { ...defaultPrefs };
  }
}

function savePrefs(prefs: LocalPrefs): void {
  try {
    localStorage.setItem(PREFS_KEY, JSON.stringify(prefs));
  } catch {
    /* storage is best effort */
  }
}

const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

// ---------------------------------------------------------------------------
// Demo runtime: lets the UI run in a plain browser for previews/screenshots.
// ---------------------------------------------------------------------------

function demoAfterDecision(snapshot: AppSnapshot, decision: DecisionPayload): AppSnapshot {
  const now = Date.now();
  const sessions = snapshot.sessions.map((session) => {
    if (!session.pending.some((p) => p.id === decision.request_id)) return session;
    const pending = session.pending.filter((p) => p.id !== decision.request_id);
    const status = pending.length
      ? pending[0].kind === 'approval'
        ? 'waiting_approval'
        : pending[0].kind === 'question'
          ? 'waiting_question'
          : 'waiting_plan'
      : 'working';
    return { ...session, pending, status, updated_at: now, last_event_at: now } as Session;
  });
  return {
    ...snapshot,
    sessions,
    pending_total: sessions.reduce((sum, s) => sum + s.pending.length, 0),
    revision: snapshot.revision + 1,
    generated_at: now,
  };
}

function patchDemoSession(snapshot: AppSnapshot, id: string, patch: Partial<Session> | null): AppSnapshot {
  const now = Date.now();
  const sessions = snapshot.sessions
    .map((s) => (s.id === id ? (patch ? ({ ...s, ...patch } as Session) : null) : s))
    .filter((s): s is Session => s !== null);
  return {
    ...snapshot,
    sessions,
    pending_total: sessions.reduce((sum, s) => sum + s.pending.length, 0),
    revision: snapshot.revision + 1,
    generated_at: now,
  };
}

export interface WinState {
  ready: boolean;
  demo: boolean;
  snapshot: AppSnapshot | null;
  appInfo: AppInfo | null;
  backendPrefs: UiPrefs;
  prefs: LocalPrefs;
  expanded: boolean;
  pinned: boolean;
  tab: Tab;
  toast: Toast | null;
  prevSnapshot: AppSnapshot | null;
  integrations: IntegrationStatus[];
  quiet: boolean;
  switcherOpen: boolean;
  archived: Session[];

  init: () => Promise<void>;
  t: (key: MessageKey, vars?: Record<string, string | number>) => string;
  showToast: (text: string, kind?: Toast['kind']) => void;
  expand: () => Promise<void>;
  collapse: (force?: boolean) => Promise<void>;
  setExpandedFromBackend: (expanded: boolean) => void;
  setPinned: (pinned: boolean) => void;
  setSwitcherOpen: (open: boolean) => void;
  setTab: (tab: Tab) => void;
  updatePrefs: (patch: Partial<LocalPrefs>) => void;
  commitBackendPrefs: (prefs: UiPrefs) => Promise<void>;
  decide: (decision: DecisionPayload) => Promise<DecideResult>;
  markRead: (sessionId: string) => Promise<void>;
  archiveSession: (sessionId: string, archived: boolean) => Promise<void>;
  dismissSession: (sessionId: string) => Promise<void>;
  jumpToSession: (sessionId: string) => Promise<JumpResult>;
  toggleStartup: (enabled: boolean) => Promise<boolean>;
  openDataDir: () => Promise<void>;
  refreshInfo: () => Promise<void>;
  loadIntegrations: () => Promise<void>;
  loadArchived: () => Promise<void>;
  installIntegration: (agent: string) => Promise<void>;
  uninstallIntegration: (agent: string) => Promise<void>;
}

let initialized = false;
let toastCounter = 1;

export const useStore = create<WinState>()((set, get) => ({
  ready: false,
  demo: false,
  snapshot: null,
  prevSnapshot: null,
  appInfo: null,
  backendPrefs: { top_offset: 0, panel_height: 640, notifications: true, language: 'zh' },
  prefs: loadPrefs(),
  expanded: false,
  pinned: false,
  tab: 'sessions',
  toast: null,
  integrations: [],
  quiet: false,
  switcherOpen: false,
  archived: [],

  init: async () => {
    if (initialized) return;
    initialized = true;
    const params = new URLSearchParams(window.location.search);
    if (isTauri) {
      const [snapshot, info, backendPrefs] = await Promise.all([api.getSnapshot(), api.getAppInfo(), api.getPrefs()]);
      set({
        snapshot,
        appInfo: info,
        backendPrefs: backendPrefs ?? get().backendPrefs,
        demo: false,
      });
      if (backendPrefs && typeof backendPrefs.notifications === 'boolean' && backendPrefs.notifications !== get().prefs.notifications) {
        const prefs = { ...get().prefs, notifications: backendPrefs.notifications };
        savePrefs(prefs);
        set({ prefs });
      }
      if (
        backendPrefs &&
        Array.isArray(backendPrefs.silent_rules) &&
        get().prefs.silentRules.length === 0 &&
        backendPrefs.silent_rules.length > 0
      ) {
        const prefs = { ...get().prefs, silentRules: normalizeRules(backendPrefs.silent_rules) };
        savePrefs(prefs);
        set({ prefs });
      }
      await listeners.snapshot((next) => {
        set((state) => ({ snapshot: next, prevSnapshot: state.snapshot }));
      });
      await listeners.expanded((expanded) => set({ expanded }));
      await listeners.quiet((quiet) => set({ quiet }));
      await listeners.switcher(() => set({ switcherOpen: true }));
      const list = await api.getIntegrations();
      if (list) set({ integrations: list });
      const archived = await api.getArchivedSessions();
      if (archived) set({ archived });
    } else {
      const demoBase = demoSnapshot();
      const demoStatuses = demoIntegrations();
      set({
        snapshot: params.has('empty')
          ? { ...demoBase, sessions: [], pending_total: 0 }
          : demoBase,
        demo: true,
        expanded: params.has('expanded'),
        tab: (params.get('tab') as Tab) || 'sessions',
        pinned: params.has('pinned'),
        integrations: params.has('firstrun')
          ? demoStatuses.map((item) => ({
              ...item,
              installed: false,
              up_to_date: false,
              config_exists: false,
              events: [],
              missing_events: [],
              outdated_events: [],
              other_handlers: 0,
            }))
          : demoStatuses,
        switcherOpen: params.has('switcher'),
      });
      const langParam = params.get('lang');
      if (langParam === 'en' || langParam === 'zh') {
        get().updatePrefs({ lang: langParam });
      }
    }
    set({ ready: true });
  },

  t: (key, vars) => translate(get().prefs.lang, key, vars),

  showToast: (text, kind = 'info') => {
    const id = toastCounter++;
    set({ toast: { id, text, kind } });
    window.setTimeout(() => {
      if (get().toast?.id === id) set({ toast: null });
    }, 2800);
  },

  expand: async () => {
    const state = get();
    if (state.expanded) return;
    set({ expanded: true });
    if (!state.demo) {
      await api.setIslandExpanded(true, state.backendPrefs.panel_height);
    }
  },

  collapse: async (force = false) => {
    const state = get();
    if (!state.expanded) return;
    if (state.pinned && !force) return;
    set({ expanded: false });
    if (!state.demo) {
      await sleep(120);
      if (!get().expanded) await api.setIslandExpanded(false);
    }
  },

  setExpandedFromBackend: (expanded) => set({ expanded }),
  setPinned: (pinned) => set({ pinned }),
  setSwitcherOpen: (open) => set({ switcherOpen: open }),
  setTab: (tab) => set({ tab }),

  updatePrefs: (patch) => {
    const prefs = { ...get().prefs, ...patch };
    savePrefs(prefs);
    set({ prefs });
    if (
      isTauri &&
      !get().demo &&
      ('notifications' in patch ||
        'lang' in patch ||
        'silentRules' in patch ||
        'quietHours' in patch ||
        'quietStart' in patch ||
        'quietEnd' in patch ||
        'glance' in patch)
    ) {
      const backend = get().backendPrefs;
      void api
        .setPrefs({
          ...backend,
          notifications: prefs.notifications,
          language: prefs.lang,
          silent_rules: prefs.silentRules,
          quiet_hours_enabled: prefs.quietHours,
          quiet_start_minute: prefs.quietStart,
          quiet_end_minute: prefs.quietEnd,
          glance: prefs.glance,
        })
        .then((saved) => {
          if (saved) set({ backendPrefs: saved });
        });
    }
  },

  commitBackendPrefs: async (prefs) => {
    const clean: UiPrefs = {
      top_offset: Math.max(0, Math.min(48, Math.round(prefs.top_offset))),
      panel_height: Math.max(420, Math.min(900, Math.round(prefs.panel_height))),
      notifications: prefs.notifications ?? get().backendPrefs.notifications ?? get().prefs.notifications,
      language: prefs.language ?? get().backendPrefs.language ?? get().prefs.lang,
      silent_rules: prefs.silent_rules ?? get().backendPrefs.silent_rules ?? get().prefs.silentRules,
      quiet_hours_enabled:
        prefs.quiet_hours_enabled ?? get().backendPrefs.quiet_hours_enabled ?? get().prefs.quietHours,
      quiet_start_minute:
        prefs.quiet_start_minute ?? get().backendPrefs.quiet_start_minute ?? get().prefs.quietStart,
      quiet_end_minute: prefs.quiet_end_minute ?? get().backendPrefs.quiet_end_minute ?? get().prefs.quietEnd,
      glance: prefs.glance ?? get().backendPrefs.glance ?? get().prefs.glance,
    };
    set({ backendPrefs: clean });
    if (get().demo) return;
    const saved = await api.setPrefs(clean);
    if (saved) set({ backendPrefs: saved });
  },

  decide: async (decision) => {
    const state = get();
    if (state.demo) {
      if (!state.snapshot) return { status: 'offline' };
      set({ snapshot: demoAfterDecision(state.snapshot, decision) });
      playSound('decision');
      return { status: 'resolved' };
    }
    const result = await api.decide(decision);
    if (!result) return { status: 'offline' };
    if (result.status === 'invalid' || result.status === 'not_found') {
      get().showToast(get().t('toast.decisionFailed', { reason: result.reason ?? result.status }), 'error');
    } else {
      playSound('decision');
    }
    // The engine event is authoritative, but refreshing here closes any race.
    const fresh = await api.getSnapshot();
    if (fresh) set((s) => ({ snapshot: fresh, prevSnapshot: s.snapshot }));
    return result;
  },

  markRead: async (sessionId) => {
    const state = get();
    if (state.demo) {
      const target = state.snapshot?.sessions.find((s) => s.id === sessionId);
      if (!state.snapshot || !target) return;
      const terminal = ['done', 'error', 'interrupted'].includes(target.status);
      set({ snapshot: patchDemoSession(state.snapshot, sessionId, { unread: 0, ...(terminal ? { status: 'idle' } : {}) }) });
      return;
    }
    const snapshot = await api.markRead(sessionId);
    if (snapshot) set((s) => ({ snapshot, prevSnapshot: s.snapshot }));
  },

  archiveSession: async (sessionId, archived) => {
    const state = get();
    if (state.demo) {
      if (!state.snapshot) return;
      if (archived) {
        const target = state.snapshot.sessions.find((s) => s.id === sessionId);
        if (!target) return;
        set({
          snapshot: patchDemoSession(state.snapshot, sessionId, null),
          archived: [{ ...target, archived: true }, ...state.archived],
        });
      } else {
        const target = state.archived.find((s) => s.id === sessionId);
        if (!target) return;
        const restored = { ...target, archived: false };
        const sessions = [...state.snapshot.sessions, restored];
        set({
          archived: state.archived.filter((s) => s.id !== sessionId),
          snapshot: {
            ...state.snapshot,
            sessions,
            pending_total: sessions.reduce((n, s) => n + s.pending.length, 0),
            revision: state.snapshot.revision + 1,
            generated_at: Date.now(),
          },
        });
      }
      return;
    }
    const snapshot = await api.archiveSession(sessionId, archived);
    if (snapshot) set((s) => ({ snapshot, prevSnapshot: s.snapshot }));
    const list = await api.getArchivedSessions();
    if (list) set({ archived: list });
  },

  dismissSession: async (sessionId) => {
    const state = get();
    if (state.demo) {
      if (state.snapshot) set({ snapshot: patchDemoSession(state.snapshot, sessionId, null) });
      return;
    }
    const snapshot = await api.dismissSession(sessionId);
    if (snapshot) set((s) => ({ snapshot, prevSnapshot: s.snapshot }));
  },

  jumpToSession: async (sessionId) => {
    const state = get();
    if (state.demo) {
      const session = state.snapshot?.sessions.find((s) => s.id === sessionId);
      return {
        status:
          session?.agent === 'dsh'
            ? 'queued'
            : session?.agent === 'codex'
              ? 'opened'
              : session?.agent === 'antigravity'
                ? 'focused'
                : 'unsupported',
      };
    }
    const result = (await api.jumpToSession(sessionId)) ?? { status: 'offline' as const };
    const t = get().t;
    switch (result.status) {
      case 'queued':
        get().showToast(t('toast.jumpQueued'), 'success');
        break;
      case 'queued_editor':
        get().showToast(t('toast.jumpEditorQueued'), 'success');
        break;
      case 'opened':
        get().showToast(t('toast.jumpOpened'), 'success');
        break;
      case 'focused':
        get().showToast(
          result.via && result.via !== 'antigravity' ? t('toast.jumpFocusedTerminal') : t('toast.jumpFocused'),
          'success',
        );
        break;
      case 'unsupported':
      case 'not_found':
      case 'offline':
        get().showToast(result.status === 'unsupported' ? t('toast.jumpUnsupported') : t('toast.jumpNotFound'), 'info');
        break;
    }
    if (result.status !== 'not_found' && result.status !== 'unsupported' && result.status !== 'offline') {
      await get().markRead(sessionId);
    }
    return result;
  },

  toggleStartup: async (enabled) => {
    if (get().demo) return enabled;
    const ok = await api.setStartupEnabled(enabled);
    return ok === true;
  },

  openDataDir: async () => {
    if (get().demo) return;
    await api.openDataDir();
  },

  refreshInfo: async () => {
    if (get().demo) return;
    const info = await api.getAppInfo();
    if (info) set({ appInfo: info });
  },

  loadIntegrations: async () => {
    if (get().demo) return;
    const list = await api.getIntegrations();
    if (list) set({ integrations: list });
  },

  loadArchived: async () => {
    if (get().demo) return;
    const list = await api.getArchivedSessions();
    if (list) set({ archived: list });
  },

  installIntegration: async (agent) => {
    const state = get();
    const name = state.integrations.find((i) => i.agent === agent)?.display_name ?? agent;
    if (state.demo) {
      set({
        integrations: state.integrations.map((item) =>
          item.agent === agent
            ? {
                ...item,
                installed: true,
                up_to_date: true,
                config_exists: true,
                needs_trust: agent === 'codex',
                events:
                  agent === 'codex'
                    ? ['SessionStart', 'UserPromptSubmit', 'PreToolUse', 'PostToolUse', 'PermissionRequest', 'Stop', 'Interrupt', 'SessionEnd']
                    : ['SessionStart', 'PreInvocation', 'PreToolUse', 'PostToolUse', 'Stop'],
              }
            : item,
        ),
      });
      state.showToast(state.t('toast.integrationInstalled', { name }), 'success');
      return;
    }
    const result = await api.installIntegration(agent);
    if (!result) {
      get().showToast(get().t('toast.integrationFailed'), 'error');
      return;
    }
    get().showToast(result.message || (result.ok ? get().t('toast.integrationInstalled', { name }) : get().t('toast.integrationFailed')), result.ok ? 'success' : 'error');
    await get().loadIntegrations();
  },

  uninstallIntegration: async (agent) => {
    const state = get();
    const name = state.integrations.find((i) => i.agent === agent)?.display_name ?? agent;
    if (state.demo) {
      set({
        integrations: state.integrations.map((item) =>
          item.agent === agent ? { ...item, installed: false, up_to_date: false, needs_trust: false, events: [] } : item,
        ),
      });
      state.showToast(state.t('toast.integrationRemoved', { name }), 'success');
      return;
    }
    const result = await api.uninstallIntegration(agent);
    if (!result) {
      get().showToast(get().t('toast.integrationFailed'), 'error');
      return;
    }
    get().showToast(result.message || (result.ok ? get().t('toast.integrationRemoved', { name }) : get().t('toast.integrationFailed')), result.ok ? 'success' : 'error');
    await get().loadIntegrations();
  },
}));

/**
 * Compare the previous and current snapshot to derive audio cues.
 * Called from the React layer whenever a new snapshot arrives.
 */
export function deriveSounds(prev: AppSnapshot | null, next: AppSnapshot): SoundKind[] {
  const sounds: SoundKind[] = [];
  if (!prev) {
    if (next.pending_total > 0) sounds.push('request');
    return sounds;
  }
  const prevPending = new Set<string>();
  for (const s of prev.sessions) for (const p of s.pending) prevPending.add(p.id);
  let newPending = false;
  for (const s of next.sessions) {
    for (const p of s.pending) {
      if (!prevPending.has(p.id)) newPending = true;
    }
  }
  if (newPending) sounds.push('request');
  const prevById = new Map(prev.sessions.map((s) => [s.id, s]));
  let completed = false;
  let failed = false;
  for (const s of next.sessions) {
    const before = prevById.get(s.id);
    if (!before) continue;
    if (before.status !== 'done' && s.status === 'done') completed = true;
    if (before.status !== 'error' && s.status === 'error') failed = true;
  }
  if (completed) sounds.push('done');
  if (failed) sounds.push('error');
  return sounds;
}
