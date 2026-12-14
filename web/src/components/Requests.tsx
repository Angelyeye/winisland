import { useMemo, useState } from 'react';
import { useStore } from '../store';
import type { DecisionKind, PendingRequest, QuestionItem, QuestionOption } from '../types';
import { riskKey } from '../format';
import { Markdown } from './Markdown';
import { ArrowLeft, ArrowRight, Check, HelpCircle, Shield, Sparkle, Undo, X } from './Icons';

// ---------------------------------------------------------------------------
// Approval
// ---------------------------------------------------------------------------

export function ApprovalCard({ request }: { request: PendingRequest }) {
  const t = useStore((s) => s.t);
  const decide = useStore((s) => s.decide);
  const approval = request.approval ?? {};
  const [expanded, setExpanded] = useState(false);
  const [denyOpen, setDenyOpen] = useState(false);
  const [denyReason, setDenyReason] = useState('');
  const [busy, setBusy] = useState(false);

  const title = approval.title?.trim() || request.tool?.name || t('approval.eyebrow');
  const command = approval.command?.trim() || '';
  const toolName = request.tool?.name;
  const risk = approval.risk ?? null;
  const allowAlways = approval.allow_always === true || (approval.options ?? []).includes('allow_always');
  const lines = command.split('\n').length;
  const isLong = command.length > 150 || lines > 3;

  const send = async (kind: DecisionKind, reason?: string) => {
    if (busy) return;
    setBusy(true);
    try {
      await decide({
        v: 1,
        type: 'decision',
        request_id: request.id,
        decision: kind,
        ...(reason && reason.trim() ? { reason: reason.trim() } : {}),
      });
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="request approval">
      <div className="request-head">
        <span className="eyebrow amber">
          <Shield size={13} />
          {t('approval.eyebrow')}
          {toolName && <span className="tool-chip">{toolName}</span>}
        </span>
        {risk && <span className={`risk risk-${risk}`}>{t(riskKey(risk))}</span>}
      </div>
      <div className="request-title">{title}</div>
      {command ? (
        <div className="field">
          <div className="field-label">{t('approval.command')}</div>
          <div className={`cmd-wrap ${expanded ? 'open' : ''} ${isLong ? 'long' : ''}`}>
            <pre className="cmd">{command}</pre>
          </div>
          {isLong && (
            <button type="button" className="link-btn" onClick={() => setExpanded((v) => !v)}>
              {expanded ? t('approval.collapse') : t('approval.expand')}
            </button>
          )}
        </div>
      ) : (
        <div className="muted small">{t('approval.noCommand')}</div>
      )}
      {approval.reason && (
        <div className="reason">
          <span className="reason-label">{t('approval.reason')}</span>
          <span className="reason-text">{approval.reason}</span>
        </div>
      )}
      {denyOpen && (
        <textarea
          className="input"
          rows={2}
          placeholder={t('approval.reasonPlaceholder')}
          value={denyReason}
          onChange={(event) => setDenyReason(event.target.value)}
        />
      )}
      <div className="actions">
        {denyOpen ? (
          <>
            <button
              type="button"
              className="btn danger"
              disabled={busy}
              onClick={() => void send('deny', denyReason)}
            >
              <X size={14} />
              {t('approval.confirmDeny')}
            </button>
            <button
              type="button"
              className="btn ghost"
              disabled={busy}
              onClick={() => {
                setDenyOpen(false);
                setDenyReason('');
              }}
            >
              {t('action.cancel')}
            </button>
          </>
        ) : (
          <>
            <button
              type="button"
              className="btn success"
              disabled={busy}
              onClick={() => void send('allow_once')}
            >
              <Check size={14} strokeWidth={2.4} />
              {t('approval.allowOnce')}
            </button>
            {allowAlways && (
              <button type="button" className="btn" disabled={busy} onClick={() => void send('allow_always')}>
                {t('approval.allowAlways')}
              </button>
            )}
            <button
              type="button"
              className="btn danger-ghost"
              disabled={busy}
              onClick={() => setDenyOpen(true)}
            >
              <X size={14} />
              {t('approval.deny')}
            </button>
          </>
        )}
        <span className="spacer" />
        <button
          type="button"
          className="btn ghost"
          disabled={busy}
          onClick={() => void send('return_to_client')}
        >
          <Undo size={13} />
          {t('approval.return')}
        </button>
      </div>
    </div>
  );
}

// ---------------------------------------------------------------------------
// Question
// ---------------------------------------------------------------------------

interface Draft {
  selected: string[];
  custom: string;
}

function answerFor(question: QuestionItem, draft: Draft | undefined): string | string[] | null {
  if (!draft) return null;
  const custom = draft.custom.trim();
  if (question.multi_select) {
    const values = [...draft.selected, ...(custom ? [custom] : [])];
    return values.length ? values : null;
  }
  if (draft.selected.length) return draft.selected[0];
  return custom ? custom : null;
}

export function QuestionCard({ request }: { request: PendingRequest }) {
  const t = useStore((s) => s.t);
  const decide = useStore((s) => s.decide);
  const info = request.question ?? { questions: [] };
  const questions = useMemo(() => info.questions ?? [], [info.questions]);
  const [index, setIndex] = useState(0);
  const [answers, setAnswers] = useState<Record<string, Draft>>(() =>
    Object.fromEntries(questions.map((q) => [q.id, { selected: [], custom: '' } as Draft])),
  );
  const [error, setError] = useState(false);
  const [busy, setBusy] = useState(false);

  if (!questions.length) return null;
  const safeIndex = Math.min(index, questions.length - 1);
  const question = questions[safeIndex];
  const draft = answers[question.id] ?? { selected: [], custom: '' };
  const update = (next: Draft) => {
    setAnswers((prev) => ({ ...prev, [question.id]: next }));
  };

  const selectOption = (label: string) => {
    if (busy) return;
    setError(false);
    if (question.multi_select) {
      const has = draft.selected.includes(label);
      update({
        selected: has ? draft.selected.filter((item) => item !== label) : [...draft.selected, label],
        custom: draft.custom,
      });
    } else {
      const same = draft.selected[0] === label;
      update({ selected: same ? [] : [label], custom: same ? draft.custom : '' });
    }
  };

  const setCustom = (value: string) => {
    setError(false);
    if (question.multi_select) {
      update({ selected: draft.selected, custom: value });
    } else {
      update({ selected: value.trim() ? [] : draft.selected, custom: value });
    }
  };

  const currentAnswered = answerFor(question, draft) !== null;
  const isLast = safeIndex === questions.length - 1;

  const goNext = () => {
    if (!currentAnswered) {
      setError(true);
      return;
    }
    setError(false);
    setIndex(Math.min(safeIndex + 1, questions.length - 1));
  };

  const submit = async () => {
    if (busy) return;
    const firstMissing = questions.findIndex((item) => answerFor(item, answers[item.id]) === null);
    if (firstMissing >= 0) {
      setIndex(firstMissing);
      setError(true);
      return;
    }
    const payloadAnswers = questions.map((item) => ({
      question_id: item.id,
      answer: answerFor(item, answers[item.id]) as string | string[],
    }));
    setBusy(true);
    try {
      await decide({ v: 1, type: 'decision', request_id: request.id, decision: 'answer', answers: payloadAnswers });
    } finally {
      setBusy(false);
    }
  };

  const returnToClient = async () => {
    if (busy) return;
    setBusy(true);
    try {
      await decide({ v: 1, type: 'decision', request_id: request.id, decision: 'return_to_client' });
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="request question">
      <div className="request-head">
        <span className="eyebrow blue">
          <HelpCircle size={13} />
          {t('question.eyebrow')}
          {info.deferred && <span className="tool-chip">{t('question.deferred')}</span>}
        </span>
        <span className="head-right">
          <span className="mode-chip">{question.multi_select ? t('question.multi') : t('question.single')}</span>
          {questions.length > 1 && (
            <span className="step-chip">{t('question.step', { current: safeIndex + 1, total: questions.length })}</span>
          )}
        </span>
      </div>

      {question.header && <div className="q-header">{question.header}</div>}
      <div className="q-text">{question.question}</div>

      {(question.options ?? []).length > 0 && (
        <div className="options" role={question.multi_select ? 'group' : 'radiogroup'}>
          {(question.options ?? []).map((option: QuestionOption) => {
            const selected = draft.selected.includes(option.label);
            return (
              <button
                key={option.label}
                type="button"
                role={question.multi_select ? 'checkbox' : 'radio'}
                aria-checked={selected}
                className={`opt ${question.multi_select ? 'multi' : 'single'} ${selected ? 'selected' : ''}`}
                onClick={() => selectOption(option.label)}
              >
                <span className="mark" />
                <span className="opt-text">
                  <span className="opt-label">{option.label}</span>
                  {option.description && <span className="opt-desc">{option.description}</span>}
                </span>
              </button>
            );
          })}
        </div>
      )}

      {(question.allow_custom ?? true) && (
        <div className="custom-wrap">
          <label className="field-label" htmlFor={`custom-${question.id}`}>
            {t('question.customLabel')}
          </label>
          <textarea
            id={`custom-${question.id}`}
            className="input"
            rows={2}
            placeholder={t('question.customPlaceholder')}
            value={draft.custom}
            onChange={(event) => setCustom(event.target.value)}
          />
        </div>
      )}

      {error && <div className="form-error">{t('question.required')}</div>}

      <div className="actions">
        {safeIndex > 0 && (
          <button
            type="button"
            className="btn"
            disabled={busy}
            onClick={() => {
              setError(false);
              setIndex(Math.max(0, safeIndex - 1));
            }}
          >
            <ArrowLeft size={14} />
            {t('question.prev')}
          </button>
        )}
        {isLast ? (
          <button type="button" className="btn primary" disabled={busy} onClick={() => void submit()}>
            <Check size={14} strokeWidth={2.4} />
            {t('question.submit')}
          </button>
        ) : (
          <button type="button" className="btn primary" disabled={busy} onClick={goNext}>
            {t('question.next')}
            <ArrowRight size={14} />
          </button>
        )}
        <span className="spacer" />
        <button type="button" className="btn ghost" disabled={busy} onClick={() => void returnToClient()}>
          <Undo size={13} />
          {t('question.return')}
        </button>
      </div>
    </div>
  );
}

// ---------------------------------------------------------------------------
// Plan review
// ---------------------------------------------------------------------------

export function PlanCard({ request }: { request: PendingRequest }) {
  const t = useStore((s) => s.t);
  const decide = useStore((s) => s.decide);
  const plan = request.plan ?? { body: '' };
  const [feedback, setFeedback] = useState('');
  const [busy, setBusy] = useState(false);

  const send = async (kind: DecisionKind) => {
    if (busy) return;
    setBusy(true);
    try {
      const reason = feedback.trim();
      await decide({
        v: 1,
        type: 'decision',
        request_id: request.id,
        decision: kind,
        ...(reason ? { reason } : {}),
      });
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="request plan">
      <div className="request-head">
        <span className="eyebrow violet">
          <Sparkle size={13} />
          {t('plan.eyebrow')}
        </span>
      </div>
      {plan.title && <div className="request-title">{plan.title}</div>}
      <div className="plan-body">
        <Markdown>{plan.body || ''}</Markdown>
      </div>
      {plan.allow_feedback !== false && (
        <div className="custom-wrap">
          <label className="field-label" htmlFor={`plan-feedback-${request.id}`}>
            {t('plan.feedbackLabel')}
          </label>
          <textarea
            id={`plan-feedback-${request.id}`}
            className="input"
            rows={2}
            placeholder={t('plan.feedbackPlaceholder')}
            value={feedback}
            onChange={(event) => setFeedback(event.target.value)}
          />
        </div>
      )}
      <div className="actions">
        <button type="button" className="btn success" disabled={busy} onClick={() => void send('allow_once')}>
          <Check size={14} strokeWidth={2.4} />
          {t('plan.approve')}
        </button>
        <button type="button" className="btn danger-ghost" disabled={busy} onClick={() => void send('deny')}>
          <X size={14} />
          {t('plan.deny')}
        </button>
        <span className="spacer" />
        <button type="button" className="btn ghost" disabled={busy} onClick={() => void send('return_to_client')}>
          <Undo size={13} />
          {t('plan.return')}
        </button>
      </div>
    </div>
  );
}
