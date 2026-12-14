import type { AgentSource, RiskLevel } from './types';
import type { MessageKey } from './i18n';

type TFn = (key: MessageKey, vars?: Record<string, string | number>) => string;

const SEC = 1000;
const MIN = 60 * SEC;
const HOUR = 60 * MIN;
const DAY = 24 * HOUR;

export function relativeTime(ts: number, now: number, t: TFn): string {
  const diff = Math.max(0, now - ts);
  if (diff < 10 * SEC) return t('time.now');
  if (diff < MIN) return t('time.sec', { n: Math.floor(diff / SEC) });
  if (diff < HOUR) return t('time.min', { n: Math.floor(diff / MIN) });
  if (diff < DAY) return t('time.hour', { n: Math.floor(diff / HOUR) });
  return t('time.day', { n: Math.floor(diff / DAY) });
}

export function countdown(resetsAt: number | null | undefined, now: number, t: TFn): string {
  if (resetsAt == null) return '';
  const diff = resetsAt - now;
  if (diff <= 0) return t('usage.resetSoon');
  if (diff >= DAY) return t('usage.resetInDays', { n: Math.floor(diff / DAY) });
  if (diff >= HOUR) return t('usage.resetInHours', { n: Math.floor(diff / HOUR) });
  return t('usage.resetInMinutes', { n: Math.max(1, Math.floor(diff / MIN)) });
}

export function ageLabel(fetchedAt: number, now: number, t: TFn): string {
  const diff = Math.max(0, now - fetchedAt);
  if (diff < 10 * SEC) return t('usage.updatedNow');
  if (diff < MIN) return t('usage.updatedSec', { n: Math.floor(diff / SEC) });
  return t('usage.updatedMin', { n: Math.floor(diff / MIN) });
}

export function agentKey(agent: AgentSource): 'codex' | 'antigravity' | 'dsh' | 'unknown' {
  return agent === 'codex' || agent === 'antigravity' || agent === 'dsh' ? agent : 'unknown';
}

export function agentLetter(agent: AgentSource): string {
  switch (agent) {
    case 'codex':
      return 'C';
    case 'antigravity':
      return 'A';
    case 'dsh':
      return 'D';
    default:
      return '?';
  }
}

export function riskKey(risk: RiskLevel | null | undefined): MessageKey {
  switch (risk) {
    case 'high':
      return 'approval.risk.high';
    case 'medium':
      return 'approval.risk.medium';
    default:
      return 'approval.risk.low';
  }
}

export function providerName(provider: string): string {
  switch (provider) {
    case 'codex':
      return 'Codex';
    case 'dsh':
      return 'DeepSeek Harness';
    case 'antigravity':
      return 'Antigravity';
    default:
      return provider;
  }
}

export function maskAccount(account: string): string {
  // Keep the account recognisable while avoiding a full email on screen.
  const at = account.indexOf('@');
  if (at > 1) return `${account.slice(0, 2)}***${account.slice(at)}`;
  return account;
}
