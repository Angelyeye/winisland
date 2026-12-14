import { useState } from 'react';
import { useStore } from '../store';
import type { Session } from '../types';
import { relativeTime } from '../format';
import { Archive, ArrowUpRight, Clock, Loader, X } from './Icons';
import { AgentBadge, StatusPill } from './Bits';
import { ApprovalCard, PlanCard, QuestionCard } from './Requests';
import { Markdown } from './Markdown';

export function SessionCard({ session, now }: { session: Session; now: number }) {
  const t = useStore((s) => s.t);
  const prefs = useStore((s) => s.prefs);
  const jumpToSession = useStore((s) => s.jumpToSession);
  const archiveSession = useStore((s) => s.archiveSession);
  const dismissSession = useStore((s) => s.dismissSession);
  const [resultExpanded, setResultExpanded] = useState(false);

  const pending = session.pending[0];
  const title =
    session.title?.trim() ||
    session.project ||
    session.cwd?.split(/[\\/]/).filter(Boolean).pop() ||
    t('session.fallbackTitle');

  const metaParts: string[] = [];
  if (session.project) metaParts.push(session.project);
  if (session.branch) metaParts.push(session.branch);
  if (prefs.showModel && session.model) metaParts.push(session.model);
  if (prefs.showModel && session.effort) metaParts.push(session.effort);
  if (prefs.showSpeed && session.speed_tps != null) metaParts.push(`${Math.round(session.speed_tps)} tok/s`);

  const result = session.last_result?.trim() ?? '';
  const resultIsLong = result.length > 220 || result.split('\n').length > 4;
  const showResult =
    result.length > 0 &&
    ((session.status === 'done' || session.unread > 0) ||
      ((session.status === 'idle' || session.status === 'interrupted') && resultIsLong === true));
  const showError = session.status === 'error' && !!session.last_error;

  const onJump = async () => {
    await jumpToSession(session.id);
  };

  return (
    <article
      className={`card session-card ${pending ? `waiting kind-${pending.kind}` : ''} status-${session.status}`}
      data-session-id={session.id}
    >
      <header className="card-head">
        <AgentBadge agent={session.agent} />
        <button type="button" className="card-title-wrap" onClick={() => void onJump()} title={t('session.jump')}>
          <span className="card-title-row">
            <span className="card-title">{title}</span>
            {session.unread > 0 && <span className="unread-dot" aria-label="unread" />}
          </span>
          {metaParts.length > 0 && <span className="card-meta">{metaParts.join(' · ')}</span>}
        </button>
        <StatusPill status={session.status} />
      </header>

      {pending ? (
        <>
          <div className="request-divider" />
          {pending.kind === 'approval' && <ApprovalCard request={pending} />}
          {pending.kind === 'question' && <QuestionCard request={pending} />}
          {pending.kind === 'plan' && <PlanCard request={pending} />}
          {session.pending.length > 1 && (
            <div className="queued-note">{t('session.queued', { n: session.pending.length - 1 })}</div>
          )}
        </>
      ) : (
        <>
          {session.status === 'working' && session.current_step && (
            <div className="step">
              <Loader size={13} className="step-spin" />
              <span className="step-text">{session.current_step}</span>
            </div>
          )}
          {showResult && (
            <div className={`result-block ${resultExpanded ? 'open' : ''} ${resultIsLong ? 'long' : ''}`}>
              <div className="result-label">{t('session.latest')}</div>
              <div className="result-content">
                <Markdown>{result}</Markdown>
              </div>
              {resultIsLong && (
                <button
                  type="button"
                  className="link-btn"
                  onClick={() => setResultExpanded((v) => !v)}
                >
                  {resultExpanded ? t('session.hideResult') : t('session.showResult')}
                </button>
              )}
            </div>
          )}
          {showError && (
            <div className="error-line">
              <X size={13} />
              <span>{session.last_error}</span>
            </div>
          )}
        </>
      )}

      <footer className="card-foot">
        <span className="foot-time">
          <Clock size={12} />
          {relativeTime(session.updated_at, now, t)}
        </span>
        {(session.subagent_count ?? 0) > 0 && (
          <span className="foot-chip">{t('session.subagents', { n: session.subagent_count ?? 0 })}</span>
        )}
        <span className="spacer" />
        <div className="foot-actions">
          <button type="button" className="btn tiny ghost" onClick={() => void onJump()}>
            <ArrowUpRight size={13} />
            {t('session.jump')}
          </button>
          <button
            type="button"
            className="icon-btn"
            title={t('session.archive')}
            aria-label={t('session.archive')}
            onClick={() => void archiveSession(session.id, true)}
          >
            <Archive size={14} />
          </button>
          <button
            type="button"
            className="icon-btn"
            title={t('session.dismiss')}
            aria-label={t('session.dismiss')}
            onClick={() => void dismissSession(session.id)}
          >
            <X size={14} />
          </button>
        </div>
      </footer>
    </article>
  );
}
