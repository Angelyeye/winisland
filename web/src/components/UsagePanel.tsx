import { useStore } from '../store';
import type { AgentSource } from '../types';
import { ageLabel, countdown, maskAccount, providerName } from '../format';
import { AgentBadge } from './Bits';
import { Sparkle } from './Icons';

export function UsagePanel({ now }: { now: number }) {
  const t = useStore((s) => s.t);
  const snapshot = useStore((s) => s.snapshot);
  const usage = snapshot?.usage ?? [];
  const alerts = snapshot?.alert_settings;

  if (!usage.length) {
    return (
      <div className="empty">
        <div className="empty-art small">
          <Sparkle size={22} />
        </div>
        <div className="empty-title">{t('usage.title')}</div>
        <div className="empty-hint">{t('usage.empty')}</div>
      </div>
    );
  }

  const tiers = (alerts?.thresholds ?? []).map((x) => `${x}%`).join(' · ') || '—';
  const ruleText = alerts?.enabled
    ? t(alerts.notify_on_reset ? 'usage.alertsTiers' : 'usage.alertsTiersPlain', { tiers })
    : t('usage.alertsOff');
  const warnAt = alerts?.thresholds?.[0] ?? 80;

  return (
    <div className="usage-panel">
      <div className="usage-rules">
        <span className="eyebrow teal">
          <Sparkle size={13} />
          {t('usage.alertsTitle')}
        </span>
        <span className="rules-text">{ruleText}</span>
      </div>
      {usage.map((snap) => {
        const stale = now > snap.fetched_at + snap.ttl_ms;
        return (
          <section key={`${snap.provider}:${snap.account}`} className="usage-card">
            <header className="usage-head">
              <AgentBadge agent={snap.provider as AgentSource} size="sm" />
              <div className="usage-title-wrap">
                <div className="usage-title">{providerName(snap.provider)}</div>
                <div className="usage-sub">
                  {maskAccount(snap.account)}
                  {snap.plan ? ` · ${snap.plan}` : ''}
                </div>
              </div>
              <div className={`usage-age ${stale ? 'stale' : ''}`}>
                {ageLabel(snap.fetched_at, now, t)}
                {stale ? ` · ${t('usage.stale')}` : ''}
              </div>
            </header>
            <div className="usage-windows">
              {snap.windows.map((win) => {
                const pct = win.used_percent ?? null;
                const clamped = pct == null ? 0 : Math.max(0, Math.min(100, pct));
                const level = pct == null ? 'none' : pct >= 100 ? 'full' : pct >= warnAt ? 'warn' : 'ok';
                return (
                  <div className={`uwin level-${level} ${pct == null ? 'uwin-raw' : ''}`} key={win.label}>
                    <div className="uwin-top">
                      <span className="uwin-label">{win.label}</span>
                      {pct != null && <span className="uwin-pct">{`${Math.round(pct)}%`}</span>}
                    </div>
                    {pct != null && (
                      <div className="ubar" role="progressbar" aria-valuenow={Math.round(clamped)} aria-valuemin={0} aria-valuemax={100}>
                        <div className="ubar-fill" style={{ width: `${clamped}%` }} />
                      </div>
                    )}
                    <div className="uwin-foot">
                      <span className="uwin-detail">{win.detail ?? ''}</span>
                      <span className="uwin-reset">{countdown(win.resets_at, now, t)}</span>
                    </div>
                  </div>
                );
              })}
            </div>
          </section>
        );
      })}
    </div>
  );
}
