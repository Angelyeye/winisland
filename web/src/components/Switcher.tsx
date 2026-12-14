import { useEffect, useMemo, useRef, useState } from 'react';
import { useStore } from '../store';
import { statusKey } from '../i18n';
import { filterSilentSnapshot } from '../format';
import type { Session } from '../types';
import { AgentBadge } from './Bits';

/**
 * Quick session switcher (Ctrl+Alt+O). The backend expands the island and
 * emits `winisland://switcher`; focusing the search input temporarily lifts
 * WS_EX_NOACTIVATE so arrow keys / Enter / Esc work inside the palette.
 */
export function Switcher() {
  const t = useStore((s) => s.t);
  const snapshot = useStore((s) => s.snapshot);
  const silentRules = useStore((s) => s.prefs.silentRules);
  const setSwitcherOpen = useStore((s) => s.setSwitcherOpen);
  const jumpToSession = useStore((s) => s.jumpToSession);
  const [query, setQuery] = useState('');
  const [index, setIndex] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);

  const sessions = useMemo(() => {
    const list = snapshot ? filterSilentSnapshot(snapshot, silentRules).sessions : [];
    const needle = query.trim().toLowerCase();
    if (!needle) return list;
    return list.filter((session) =>
      [session.title, session.project, session.cwd, session.model, session.last_prompt, session.agent]
        .filter(Boolean)
        .join(' ')
        .toLowerCase()
        .includes(needle),
    );
  }, [snapshot, silentRules, query]);

  useEffect(() => {
    setIndex(0);
  }, [query]);

  useEffect(() => {
    inputRef.current?.focus();
  }, []);

  const close = () => setSwitcherOpen(false);

  const choose = async (session: Session | undefined) => {
    if (!session) return;
    close();
    await jumpToSession(session.id);
  };

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.preventDefault();
        close();
      } else if (event.key === 'ArrowDown') {
        event.preventDefault();
        setIndex((i) => Math.min(i + 1, Math.max(0, sessions.length - 1)));
      } else if (event.key === 'ArrowUp') {
        event.preventDefault();
        setIndex((i) => Math.max(0, i - 1));
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [sessions.length]);

  return (
    <div
      className="switcher-backdrop"
      onPointerDown={(event) => {
        if (event.target === event.currentTarget) close();
      }}
    >
      <div className="switcher" role="dialog" aria-label={t('switcher.title')}>
        <div className="switcher-head">
          <span className="switcher-title">{t('switcher.title')}</span>
          <span className="switcher-hint">{t('switcher.hint')}</span>
        </div>
        <input
          ref={inputRef}
          className="input switcher-input"
          autoFocus
          placeholder={t('switcher.placeholder')}
          value={query}
          onChange={(event) => setQuery(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === 'Enter') {
              event.preventDefault();
              void choose(sessions[Math.min(index, sessions.length - 1)]);
            }
          }}
        />
        <div className="switcher-list" role="listbox">
          {sessions.length === 0 && <div className="switcher-empty">{t('switcher.empty')}</div>}
          {sessions.map((session, i) => (
            <button
              key={session.id}
              type="button"
              role="option"
              aria-selected={i === index}
              className={`switcher-item ${i === index ? 'active' : ''}`}
              onMouseEnter={() => setIndex(i)}
              onClick={() => void choose(session)}
            >
              <AgentBadge agent={session.agent} size="sm" />
              <span className="switcher-item-main">
                <span className="switcher-item-title">
                  {session.title?.trim() || session.project || t('session.fallbackTitle')}
                </span>
                <span className="switcher-item-meta">
                  {[session.project, session.model].filter(Boolean).join(' · ')}
                </span>
              </span>
              <span className={`switcher-status status-${session.status}`}>{t(statusKey(session.status))}</span>
            </button>
          ))}
        </div>
      </div>
    </div>
  );
}
