import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import type {
  AppInfo,
  AppSnapshot,
  DecideResult,
  DecisionPayload,
  IntegrationActionResult,
  IntegrationStatus,
  JumpResult,
  Session,
  UpdateInfo,
  UpdateProgress,
  UiPrefs,
} from './types';

/** True when the renderer runs inside the Tauri shell (not a plain browser). */
export const isTauri = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;

async function call<T>(command: string, args?: Record<string, unknown>): Promise<T | null> {
  if (!isTauri) return null;
  try {
    return await invoke<T>(command, args);
  } catch (error) {
    console.warn('[winisland] command failed', command, error);
    return null;
  }
}

async function on<T>(event: string, handler: (payload: T) => void): Promise<UnlistenFn> {
  if (!isTauri) return () => {};
  return listen<T>(event, (e) => handler(e.payload));
}

// Tauri maps camelCase JS argument keys to snake_case Rust parameters.
export const api = {
  getSnapshot: () => call<AppSnapshot>('get_snapshot'),
  decide: (decision: DecisionPayload) => call<DecideResult>('decide', { decision }),
  markRead: (sessionId: string) => call<AppSnapshot | null>('mark_read', { sessionId }),
  archiveSession: (sessionId: string, archived: boolean) =>
    call<AppSnapshot | null>('archive_session', { sessionId, archived }),
  dismissSession: (sessionId: string) => call<AppSnapshot>('dismiss_session', { sessionId }),
  getArchivedSessions: () => call<Session[]>('get_archived_sessions'),
  setIslandExpanded: (expanded: boolean, height?: number) =>
    call<null>('set_island_expanded', { expanded, height }),
  setInputMode: (active: boolean) => call<null>('set_input_mode', { active }),
  jumpToSession: (sessionId: string) => call<JumpResult>('jump_to_session', { sessionId }),
  getAppInfo: () => call<AppInfo>('get_app_info'),
  getPrefs: () => call<UiPrefs>('get_prefs'),
  setPrefs: (prefs: UiPrefs) => call<UiPrefs>('set_prefs', { prefs }),
  openDataDir: () => call<boolean>('open_data_dir'),
  openExternal: (url: string) => call<boolean>('open_external', { url }),
  checkForUpdate: () => call<UpdateInfo | null>('check_for_update'),
  downloadUpdate: (version: string) => call<string | null>('download_update', { version }),
  installUpdate: (path: string) => call<boolean>('install_update', { path }),
  setStartupEnabled: (enabled: boolean) => call<boolean>('set_startup_enabled', { enabled }),
  getStartupEnabled: () => call<boolean>('get_startup_enabled'),
  getIntegrations: () => call<IntegrationStatus[]>('get_integrations'),
  installIntegration: (agent: string) => call<IntegrationActionResult>('install_integration', { agent }),
  uninstallIntegration: (agent: string) => call<IntegrationActionResult>('uninstall_integration', { agent }),
};

export const EVENTS = {
  snapshot: 'winisland://snapshot',
  expanded: 'winisland://expanded',
  quiet: 'winisland://quiet',
  switcher: 'winisland://switcher',
  updateProgress: 'winisland://update-progress',
} as const;

export const listeners = {
  snapshot: (handler: (snapshot: AppSnapshot) => void) => on<AppSnapshot>(EVENTS.snapshot, handler),
  expanded: (handler: (expanded: boolean) => void) => on<boolean>(EVENTS.expanded, handler),
  quiet: (handler: (quiet: boolean) => void) => on<boolean>(EVENTS.quiet, handler),
  switcher: (handler: () => void) => on<boolean>(EVENTS.switcher, handler),
  updateProgress: (handler: (progress: UpdateProgress) => void) => on<UpdateProgress>(EVENTS.updateProgress, handler),
};
