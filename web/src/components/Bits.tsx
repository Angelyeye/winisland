import type { ButtonHTMLAttributes, ReactNode } from 'react';
import { useStore } from '../store';
import type { AgentSource, SessionStatus } from '../types';
import { statusKey } from '../i18n';
import { agentKey, agentLetter } from '../format';

export function AgentBadge({ agent, size = 'md' }: { agent: AgentSource; size?: 'sm' | 'md' }) {
  const label = useStore((s) => s.t(`agent.${agentKey(agent)}` as const));
  return (
    <span className={`agent-badge agent-${agentKey(agent)} agent-${size}`} title={label} aria-label={label}>
      {agentLetter(agent)}
    </span>
  );
}

export function StatusPill({ status }: { status: SessionStatus }) {
  const text = useStore((s) => s.t(statusKey(status)));
  return (
    <span className={`status-pill status-${status}`}>
      <span className="status-dot" />
      {text}
    </span>
  );
}

export function TinyButton({
  children,
  className = '',
  ...rest
}: ButtonHTMLAttributes<HTMLButtonElement> & { children: ReactNode }) {
  return (
    <button type="button" className={`btn tiny ${className}`} {...rest}>
      {children}
    </button>
  );
}
