import { useEffect, useRef, useState } from 'react';
import { api, isTauri } from './api';
import { useStore, deriveSounds, type Tab } from './store';
import { agentKey, filterSilentSnapshot } from './format';
import { playSound } from './sound';
import { ChevronDown, ChevronUp, Logo, Pin, PixelPrompt } from './components/Icons';
import { AgentBadge } from './components/Bits';
import { SessionCard } from './components/SessionCard';
import { UsagePanel } from './components/UsagePanel';
import { SettingsPanel } from './components/SettingsPanel';
import { Switcher } from './components/Switcher';
import type { AppSnapshot } from './types';

function useNow(intervalMs = 1000): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const id = window.setInterval(() => setNow(Date.now()), intervalMs);
    return () => window.clearInterval(id);
  }, [intervalMs]);
  return now;
}

function isEditable(element: Element | null): boolean {
  if (!element) return false;
  if (element instanceof HTMLTextAreaElement) return true;
  if (element instanceof HTMLInputElement) {
    return !['checkbox', 'radio', 'range', 'button', 'submit', 'color', 'file'].includes(element.type);
  }
  return element instanceof HTMLElement && element.isContentEditable;
}

function pendingIds(snapshot: AppSnapshot | null): Set<string> {
  const ids = new Set<string>();
  if (!snapshot) return ids;
  for (const session of snapshot.sessions) for (const pending of session.pending) ids.add(pending.id);
  return ids;
}

// ---------------------------------------------------------------------------
// Collapsed island pill
// ---------------------------------------------------------------------------

function Pill({ now }: { now: number }) {
  const t = useStore((s) => s.t);
  const snapshot = useStore((s) => s.snapshot);
  const silentRules = useStore((s) => s.prefs.silentRules);
  const glance = useStore((s) => s.prefs.glance);
  const filtered = snapshot ? filterSilentSnapshot(snapshot, silentRules) : null;
  const sessions = filtered?.sessions ?? [];
  const pendingTotal = filtered?.pending_total ?? 0;
  const working = sessions.filter((s) => s.status === 'working').length;
  const errors = sessions.filter((s) => s.status === 'error').length;
  const unread = sessions.filter((s) => s.unread > 0).length;

  let text: string;
  let tone: 'waiting' | 'working' | 'error' | 'unread' | 'done' | 'calm';
  if (pendingTotal > 0) {
    text = t('pill.waiting', { n: pendingTotal });
    tone = 'waiting';
  } else if (working > 0) {
    text = t('pill.working', { n: working });
    tone = 'working';
  } else if (errors > 0) {
    text = t('pill.error', { n: errors });
    tone = 'error';
  } else if (unread > 0) {
    if (glance) {
      text = t('pill.doneGlance');
      tone = 'done';
    } else {
      text = t('pill.unread', { n: unread });
      tone = 'unread';
    }
  } else {
    text = t('pill.quiet');
    tone = 'calm';
  }
  const visible = sessions.slice(0, 5);
  void now;

  return (
    <div className={`pill tone-${tone}`} role="button" aria-label={text}>
      <PixelPrompt size={19} className="pill-glyph" />
      <span className="pill-text">{text}</span>
      <span className="pill-dots" aria-hidden="true">
        {visible.map((session) => (
          <span
            key={session.id}
            className={`pill-dot agent-${agentKey(session.agent)} s-${session.status}`}
          />
        ))}
      </span>
      {pendingTotal > 0 ? (
        <span className="pill-badge">{pendingTotal}</span>
      ) : (
        sessions.length > 0 && <span className="pill-count">{sessions.length}</span>
      )}
    </div>
  );
}

// ---------------------------------------------------------------------------
// Expanded panel
// ---------------------------------------------------------------------------

function SessionsView({ now }: { now: number }) {
  const t = useStore((s) => s.t);
  const snapshot = useStore((s) => s.snapshot);
  const silentRules = useStore((s) => s.prefs.silentRules);
  const setTab = useStore((s) => s.setTab);
  const integrations = useStore((s) => s.integrations);
  const noneConnected = integrations.length > 0 && integrations.every((item) => !item.installed);
  const archived = useStore((s) => s.archived);
  const loadArchived = useStore((s) => s.loadArchived);
  const archiveSession = useStore((s) => s.archiveSession);
  const [showArchived, setShowArchived] = useState(false);
  const sessions = snapshot ? filterSilentSnapshot(snapshot, silentRules).sessions : [];

  useEffect(() => {
    void loadArchived();
  }, [loadArchived]);

  const archivedBlock = archived.length > 0 && (
    <div className="archived-block">
      <button
        type="button"
        className="archived-toggle"
        onClick={() => setShowArchived((v) => !v)}
        aria-expanded={showArchived}
      >
        <ChevronDown size={13} className={showArchived ? 'flip' : ''} />
        {t('sessions.archivedCount', { n: archived.length })}
      </button>
      {showArchived && (
        <div className="archived-list">
          {archived.map((session) => (
            <div className="archived-item" key={session.id}>
              <AgentBadge agent={session.agent} size="sm" />
              <span className="archived-title">
                {session.title?.trim() || session.project || t('session.fallbackTitle')}
              </span>
              <button
                type="button"
                className="btn tiny ghost"
                onClick={() => void archiveSession(session.id, false)}
              >
                {t('sessions.restore')}
              </button>
            </div>
          ))}
        </div>
      )}
    </div>
  );

  if (!sessions.length) {
    return (
      <>
        <div className="empty">
          <div className="empty-art">
            <Logo size={44} />
          </div>
          <div className="empty-title">{t('empty.title')}</div>
          <div className="empty-hint">{t('empty.hint')}</div>
          <div className="empty-actions">
            {noneConnected ? (
              <>
                <div className="empty-setup-hint">{t('empty.setupHint')}</div>
                <button type="button" className="btn primary" onClick={() => setTab('settings')}>
                  {t('empty.setup')} →
                </button>
              </>
            ) : (
              <button type="button" className="btn ghost tiny" onClick={() => setTab('settings')}>
                {t('empty.openSettings')}
              </button>
            )}
          </div>
        </div>
        {archivedBlock}
      </>
    );
  }

  return (
    <div className="sessions-view">
      {sessions.map((session) => (
        <SessionCard key={session.id} session={session} now={now} />
      ))}
      {archivedBlock}
    </div>
  );
}

function ExpandedPanel({ now }: { now: number }) {
  const t = useStore((s) => s.t);
  const snapshot = useStore((s) => s.snapshot);
  const tab = useStore((s) => s.tab);
  const setTab = useStore((s) => s.setTab);
  const pinned = useStore((s) => s.pinned);
  const setPinned = useStore((s) => s.setPinned);
  const collapse = useStore((s) => s.collapse);
  const demo = useStore((s) => s.demo);
  const silentRules = useStore((s) => s.prefs.silentRules);
  const pendingTotal = snapshot ? filterSilentSnapshot(snapshot, silentRules).pending_total : 0;
  const tabs: Tab[] = ['sessions', 'usage', 'settings'];

  return (
    <div className="panel">
      <header className="panel-head">
        <span className="win-dots" aria-hidden="true">
          <i />
          <i />
          <i />
        </span>
        <div className="brand">
          <Logo size={20} />
          <span className="brand-name">WinIsland</span>
          {demo && <span className="demo-chip">Preview</span>}
        </div>
        <nav className="tabs" role="tablist" aria-label="WinIsland">
          {tabs.map((item) => (
            <button
              key={item}
              type="button"
              role="tab"
              aria-selected={tab === item}
              className={`tab ${tab === item ? 'active' : ''}`}
              onClick={() => setTab(item)}
            >
              {t(`tabs.${item}`)}
              {item === 'sessions' && pendingTotal > 0 && <span className="tab-badge">{pendingTotal}</span>}
            </button>
          ))}
        </nav>
        <div className="head-actions">
          <button
            type="button"
            className={`icon-btn ${pinned ? 'active' : ''}`}
            title={pinned ? t('panel.unpin') : t('panel.pin')}
            aria-pressed={pinned}
            onClick={() => setPinned(!pinned)}
          >
            <Pin size={15} />
          </button>
          <button
            type="button"
            className="icon-btn"
            title={t('panel.collapse')}
            aria-label={t('panel.collapse')}
            onClick={() => void collapse(true)}
          >
            <ChevronUp size={18} />
          </button>
        </div>
      </header>

      <div className="panel-body" role="tabpanel">
        {tab === 'sessions' && <SessionsView now={now} />}
        {tab === 'usage' && <UsagePanel now={now} />}
        {tab === 'settings' && <SettingsPanel />}
      </div>
    </div>
  );
}

// ---------------------------------------------------------------------------
// Root
// ---------------------------------------------------------------------------

export default function App() {
  const ready = useStore((s) => s.ready);
  const expanded = useStore((s) => s.expanded);
  const demo = useStore((s) => s.demo);
  const reduceMotion = useStore((s) => s.prefs.reduceMotion);
  const snapshot = useStore((s) => s.snapshot);
  const toast = useStore((s) => s.toast);
  const quiet = useStore((s) => s.quiet);
  const switcherOpen = useStore((s) => s.switcherOpen);
  const now = useNow(1000);
  const leaveTimer = useRef<number | null>(null);
  const lastSnapshot = useRef<AppSnapshot | null>(null);
  const initialized = useRef(false);

  useEffect(() => {
    if (initialized.current) return;
    initialized.current = true;
    void useStore.getState().init();
  }, []);

  // Sounds + auto-expand when a new blocking request arrives.
  useEffect(() => {
    if (!snapshot) return;
    const previous = lastSnapshot.current;
    if (previous) {
      const state = useStore.getState();
      const rules = state.prefs.silentRules;
      const beforeVisible = filterSilentSnapshot(previous, rules);
      const afterVisible = filterSilentSnapshot(snapshot, rules);
      if (state.prefs.sound && !state.quiet) {
        for (const cue of deriveSounds(beforeVisible, afterVisible)) {
          if (cue === 'done' && state.prefs.glance) continue;
          playSound(cue);
        }
      }
      const before = pendingIds(beforeVisible);
      let hadNew = false;
      for (const id of pendingIds(afterVisible)) if (!before.has(id)) hadNew = true;
      if (hadNew && !state.expanded && !state.quiet) void state.expand();
    }
    lastSnapshot.current = snapshot;
  }, [snapshot]);

  // Typing needs focus: temporarily lift WS_EX_NOACTIVATE while an input is focused.
  useEffect(() => {
    if (!isTauri) return;
    let releaseTimer: number | null = null;
    const onFocusIn = (event: FocusEvent) => {
      if (releaseTimer != null) {
        window.clearTimeout(releaseTimer);
        releaseTimer = null;
      }
      if (isEditable(event.target as Element | null)) void api.setInputMode(true);
    };
    const onFocusOut = () => {
      if (releaseTimer != null) window.clearTimeout(releaseTimer);
      releaseTimer = window.setTimeout(() => {
        releaseTimer = null;
        if (!isEditable(document.activeElement)) void api.setInputMode(false);
      }, 30);
    };
    document.addEventListener('focusin', onFocusIn);
    document.addEventListener('focusout', onFocusOut);
    return () => {
      document.removeEventListener('focusin', onFocusIn);
      document.removeEventListener('focusout', onFocusOut);
    };
  }, []);

  const cancelLeave = () => {
    if (leaveTimer.current != null) {
      window.clearTimeout(leaveTimer.current);
      leaveTimer.current = null;
    }
  };

  const onPointerEnter = () => {
    cancelLeave();
    const state = useStore.getState();
    if (!state.expanded) void state.expand();
  };

  const onPointerLeave = () => {
    cancelLeave();
    const state = useStore.getState();
    if (!state.expanded || state.pinned) return;
    if (isEditable(document.activeElement)) return;
    leaveTimer.current = window.setTimeout(() => {
      leaveTimer.current = null;
      const current = useStore.getState();
      if (current.pinned || isEditable(document.activeElement)) return;
      void current.collapse();
    }, state.prefs.hoverDelay);
  };

  useEffect(() => () => cancelLeave(), []);

  return (
    <div
      className={`shell ${expanded ? 'expanded' : 'collapsed'} ${demo ? 'demo' : ''} ${reduceMotion ? 'reduce-motion' : ''}`}
      onPointerEnter={onPointerEnter}
      onPointerLeave={onPointerLeave}
    >
      {!ready ? null : expanded ? <ExpandedPanel now={now} /> : <Pill now={now} />}
      {ready && switcherOpen && <Switcher />}
      {toast && <div className={`toast kind-${toast.kind}`}>{toast.text}</div>}
    </div>
  );
}
