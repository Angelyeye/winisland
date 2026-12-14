import { useEffect, useState, type ReactNode } from 'react';
import { api, isTauri, listeners } from '../api';
import { useStore } from '../store';
import type { AgentSource, IntegrationStatus, Lang, UpdateInfo } from '../types';
import { AgentBadge } from './Bits';
import { Folder, Sparkle } from './Icons';

function Section({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section className="set-section">
      <h3 className="set-title">{title}</h3>
      <div className="set-card">{children}</div>
    </section>
  );
}

function Row({ label, hint, children }: { label: string; hint?: string; children: ReactNode }) {
  return (
    <div className="set-row">
      <div className="set-label-wrap">
        <span className="set-label">{label}</span>
        {hint && <span className="set-hint">{hint}</span>}
      </div>
      <div className="set-control">{children}</div>
    </div>
  );
}

function Toggle({
  checked,
  onChange,
  label,
}: {
  checked: boolean;
  onChange: (next: boolean) => void;
  label: string;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      className={`switch ${checked ? 'on' : ''}`}
      onClick={() => onChange(!checked)}
    >
      <span className="switch-knob" />
    </button>
  );
}

function minutesToTime(total: number): string {
  const minutes = ((Math.round(total) % 1440) + 1440) % 1440;
  return `${String(Math.floor(minutes / 60)).padStart(2, '0')}:${String(minutes % 60).padStart(2, '0')}`;
}

function timeToMinutes(value: string, fallback: number): number {
  const match = /^(\d{1,2}):(\d{2})/.exec(value);
  if (!match) return fallback;
  const hours = Math.min(23, Number(match[1]));
  const minutes = Math.min(59, Number(match[2]));
  return hours * 60 + minutes;
}

export function SettingsPanel() {
  const t = useStore((s) => s.t);
  const prefs = useStore((s) => s.prefs);
  const updatePrefs = useStore((s) => s.updatePrefs);
  const backend = useStore((s) => s.backendPrefs);
  const commitBackendPrefs = useStore((s) => s.commitBackendPrefs);
  const info = useStore((s) => s.appInfo);
  const demo = useStore((s) => s.demo);
  const openDataDir = useStore((s) => s.openDataDir);
  const toggleStartup = useStore((s) => s.toggleStartup);
  const showToast = useStore((s) => s.showToast);
  const integrations = useStore((s) => s.integrations);
  const loadIntegrations = useStore((s) => s.loadIntegrations);

  const [panelHeight, setPanelHeight] = useState(backend.panel_height);
  const [topOffset, setTopOffset] = useState(backend.top_offset);
  const [startup, setStartup] = useState(false);
  const [ruleInput, setRuleInput] = useState('');
  const [updateState, setUpdateState] = useState<{
    phase: 'idle' | 'checking' | 'done' | 'error' | 'downloading' | 'ready' | 'installing';
    info?: UpdateInfo;
    progress?: number | null;
    path?: string;
  }>({ phase: 'idle' });

  useEffect(() => {
    setPanelHeight(backend.panel_height);
    setTopOffset(backend.top_offset);
  }, [backend.panel_height, backend.top_offset]);

  useEffect(() => {
    void loadIntegrations();
    if (demo) return;
    let alive = true;
    void api.getStartupEnabled().then((value) => {
      if (alive && value != null) setStartup(value);
    });
    return () => {
      alive = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const commit = (next?: { panelHeight?: number; topOffset?: number }) => {
    void commitBackendPrefs({
      panel_height: next?.panelHeight ?? panelHeight,
      top_offset: next?.topOffset ?? topOffset,
    });
  };

  const setLanguage = (lang: Lang) => updatePrefs({ lang });

  const addRule = () => {
    const value = ruleInput.trim().slice(0, 80);
    if (!value) return;
    const exists = prefs.silentRules.some((rule) => rule.toLowerCase() === value.toLowerCase());
    if (!exists) updatePrefs({ silentRules: [...prefs.silentRules, value] });
    setRuleInput('');
  };

  const removeRule = (rule: string) => {
    updatePrefs({ silentRules: prefs.silentRules.filter((item) => item !== rule) });
  };

  const openLink = (url: string) => {
    if (isTauri) {
      void api.openExternal(url);
    } else {
      window.open(url, '_blank', 'noopener,noreferrer');
    }
  };

  const checkUpdate = async () => {
    setUpdateState({ phase: 'checking' });
    if (demo) {
      const version = info?.version ?? '0.7.1';
      const next = version === '0.7.2' ? version : '0.7.2';
      setUpdateState({
        phase: 'done',
        info: {
          current: version,
          latest: next,
          update_available: true,
          url: `https://github.com/Angelyeye/winisland/releases/tag/v${next}`,
          download_url: `https://github.com/Angelyeye/winisland/releases/download/v${next}/WinIsland_${next}_x64-setup.exe`,
        },
      });
      return;
    }
    const result = await api.checkForUpdate();
    if (result) {
      setUpdateState({ phase: 'done', info: result });
    } else {
      setUpdateState({ phase: 'error' });
    }
  };

  useEffect(() => {
    if (updateState.phase !== 'downloading') return;
    let alive = true;
    let unlisten: (() => void) | undefined;
    void listeners
      .updateProgress((progress) => {
        if (!alive) return;
        setUpdateState((state) =>
          state.phase === 'downloading' ? { ...state, progress: progress.percent ?? null } : state,
        );
      })
      .then((fn) => {
        if (alive) unlisten = fn;
        else fn();
      });
    return () => {
      alive = false;
      unlisten?.();
    };
  }, [updateState.phase]);

  const startDownload = async () => {
    const info = updateState.info;
    if (!info?.download_url) return;
    if (demo) {
      showToast(t('settings.updateDemoToast'), 'success');
      setUpdateState({ phase: 'downloading', info, progress: 0 });
      let percent = 0;
      const timer = window.setInterval(() => {
        percent += 17;
        if (percent >= 100) {
          window.clearInterval(timer);
          setUpdateState((state) => ({ ...state, phase: 'ready', progress: 100 }));
        } else {
          setUpdateState((state) => (state.phase === 'downloading' ? { ...state, progress: percent } : state));
        }
      }, 170);
      return;
    }
    setUpdateState({ phase: 'downloading', info, progress: 0 });
    const path = await api.downloadUpdate(info.latest);
    if (path) {
      setUpdateState({ phase: 'ready', info, path, progress: 100 });
    } else {
      setUpdateState({ phase: 'error', info });
    }
  };

  const runInstaller = async () => {
    const info = updateState.info;
    const path = updateState.path;
    if (!info || !path) return;
    if (demo) {
      showToast(t('settings.updateDemoToast'), 'success');
      return;
    }
    setUpdateState({ phase: 'installing', info, path, progress: 100 });
    const ok = await api.installUpdate(path);
    if (!ok) setUpdateState({ phase: 'ready', info, path, progress: 100 });
  };

  const onStartup = async (next: boolean) => {
    setStartup(next);
    const ok = await toggleStartup(next);
    if (!ok) {
      setStartup(!next);
      showToast(t('toast.startupFailed'), 'error');
    } else {
      showToast(t(next ? 'toast.startupOn' : 'toast.startupOff'), 'success');
    }
  };

  return (
    <div className="settings-panel">
      <Section title={t('settings.language')}>
        <div className="seg">
          <button
            type="button"
            className={`seg-btn ${prefs.lang === 'zh' ? 'active' : ''}`}
            onClick={() => setLanguage('zh')}
          >
            简体中文
          </button>
          <button
            type="button"
            className={`seg-btn ${prefs.lang === 'en' ? 'active' : ''}`}
            onClick={() => setLanguage('en')}
          >
            English
          </button>
        </div>
      </Section>

      <Section title={t('settings.panel')}>
        <Row label={t('settings.hoverDelay')} hint={t('settings.hoverDelayHint')}>
          <div className="slider-wrap">
            <input
              type="range"
              min={100}
              max={1500}
              step={20}
              value={prefs.hoverDelay}
              onChange={(event) => updatePrefs({ hoverDelay: Number(event.target.value) })}
              aria-label={t('settings.hoverDelay')}
            />
            <span className="slider-value">{t('settings.ms', { n: prefs.hoverDelay })}</span>
          </div>
        </Row>
        <Row label={t('settings.panelHeight')}>
          <div className="slider-wrap">
            <input
              type="range"
              min={460}
              max={820}
              step={20}
              value={panelHeight}
              onChange={(event) => setPanelHeight(Number(event.target.value))}
              onPointerUp={() => commit({ panelHeight })}
              onKeyUp={() => commit({ panelHeight })}
              onBlur={() => commit({ panelHeight })}
              aria-label={t('settings.panelHeight')}
            />
            <span className="slider-value">{t('settings.px', { n: panelHeight })}</span>
          </div>
        </Row>
        <Row label={t('settings.topOffset')}>
          <div className="slider-wrap">
            <input
              type="range"
              min={0}
              max={28}
              step={1}
              value={topOffset}
              onChange={(event) => setTopOffset(Number(event.target.value))}
              onPointerUp={() => commit({ topOffset })}
              onKeyUp={() => commit({ topOffset })}
              onBlur={() => commit({ topOffset })}
              aria-label={t('settings.topOffset')}
            />
            <span className="slider-value">{t('settings.px', { n: topOffset })}</span>
          </div>
        </Row>
        <Row label={t('settings.hotkey')} hint={t('settings.hotkeyHint')}>
          <span className="kbd">Ctrl + Alt + I</span>
        </Row>
        <Row label={t('settings.switcherHotkey')} hint={t('settings.switcherHotkeyHint')}>
          <span className="kbd">Ctrl + Alt + O</span>
        </Row>
      </Section>

      <Section title={t('settings.display')}>
        <Row label={t('settings.showModel')}>
          <Toggle
            checked={prefs.showModel}
            onChange={(next) => updatePrefs({ showModel: next })}
            label={t('settings.showModel')}
          />
        </Row>
        <Row label={t('settings.showSpeed')}>
          <Toggle
            checked={prefs.showSpeed}
            onChange={(next) => updatePrefs({ showSpeed: next })}
            label={t('settings.showSpeed')}
          />
        </Row>
      </Section>

      <Section title={t('settings.experience')}>
        <Row label={t('settings.sound')}>
          <Toggle
            checked={prefs.sound}
            onChange={(next) => updatePrefs({ sound: next })}
            label={t('settings.sound')}
          />
        </Row>
        <Row label={t('settings.notifications')} hint={t('settings.notificationsHint')}>
          <Toggle
            checked={prefs.notifications}
            onChange={(next) => updatePrefs({ notifications: next })}
            label={t('settings.notifications')}
          />
        </Row>
        <Row label={t('settings.glance')} hint={t('settings.glanceHint')}>
          <Toggle
            checked={prefs.glance}
            onChange={(next) => updatePrefs({ glance: next })}
            label={t('settings.glance')}
          />
        </Row>
        <Row label={t('settings.reduceMotion')}>
          <Toggle
            checked={prefs.reduceMotion}
            onChange={(next) => updatePrefs({ reduceMotion: next })}
            label={t('settings.reduceMotion')}
          />
        </Row>
        <Row label={t('settings.startup')}>
          <Toggle checked={startup} onChange={(next) => void onStartup(next)} label={t('settings.startup')} />
        </Row>
      </Section>

      <Section title={t('settings.quietHours')}>
        <Row label={t('settings.quietHours')} hint={t('settings.quietHoursHint')}>
          <Toggle
            checked={prefs.quietHours}
            onChange={(next) => updatePrefs({ quietHours: next })}
            label={t('settings.quietHours')}
          />
        </Row>
        <Row label={t('settings.quietHoursStart')}>
          <input
            type="time"
            className="time-input"
            aria-label={t('settings.quietHoursStart')}
            value={minutesToTime(prefs.quietStart)}
            disabled={!prefs.quietHours}
            onChange={(event) => updatePrefs({ quietStart: timeToMinutes(event.target.value, prefs.quietStart) })}
          />
        </Row>
        <Row label={t('settings.quietHoursEnd')}>
          <input
            type="time"
            className="time-input"
            aria-label={t('settings.quietHoursEnd')}
            value={minutesToTime(prefs.quietEnd)}
            disabled={!prefs.quietHours}
            onChange={(event) => updatePrefs({ quietEnd: timeToMinutes(event.target.value, prefs.quietEnd) })}
          />
        </Row>
      </Section>

      <Section title={t('settings.silentRules')}>
        <div className="rules-edit">
          <div className="set-note">
            <Sparkle size={14} />
            <span>{t('settings.silentRulesHint')}</span>
          </div>
          {prefs.silentRules.length > 0 ? (
            <div className="rule-list">
              {prefs.silentRules.map((rule) => (
                <span className="rule-chip" key={rule}>
                  {rule}
                  <button
                    type="button"
                    className="rule-remove"
                    title={rule}
                    onClick={() => removeRule(rule)}
                  >
                    ×
                  </button>
                </span>
              ))}
            </div>
          ) : (
            <div className="rule-empty">{t('settings.silentRulesEmpty')}</div>
          )}
          <div className="rule-input-row">
            <input
              type="text"
              className="input rule-input"
              value={ruleInput}
              placeholder={t('settings.silentRulesPlaceholder')}
              onChange={(event) => setRuleInput(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === 'Enter') {
                  event.preventDefault();
                  addRule();
                }
              }}
            />
            <button type="button" className="btn tiny primary" onClick={addRule} disabled={!ruleInput.trim()}>
              {t('settings.silentRulesAdd')}
            </button>
          </div>
        </div>
      </Section>

      <Section title={t('settings.integrations')}>
        <div className="int-list">
          {integrations.length === 0 && (
            <div className="set-note">
              <Sparkle size={14} />
              <span>{t('settings.integrationsHint')}</span>
            </div>
          )}
          {integrations.map((item) => (
            <IntegrationRow key={item.agent} item={item} />
          ))}
        </div>
      </Section>

      <Section title={t('settings.about')}>
        <Row label={t('settings.version')}>
          <span className="set-value">
            {info?.version ?? '0.7.1'}
            {demo ? ' · preview' : ''}
          </span>
        </Row>
        <Row label={t('settings.update')} hint={t('settings.updateHint')}>
          <div className="update-check">
            {updateState.phase === 'checking' && (
              <span className="set-value">{t('settings.checkingUpdate')}</span>
            )}
            {updateState.phase === 'done' && updateState.info && !updateState.info.update_available && (
              <span className="set-value update-ok">
                {t('settings.upToDate', { v: updateState.info.current })}
              </span>
            )}
            {updateState.phase === 'done' && updateState.info && updateState.info.update_available && (
              <>
                <span className="set-value update-ok">
                  {t('settings.updateAvailable', { v: updateState.info.latest })}
                </span>
                {updateState.info.download_url && (
                  <button type="button" className="btn tiny primary" onClick={() => void startDownload()}>
                    {t('settings.downloadUpdate', { v: updateState.info.latest })}
                  </button>
                )}
                <button
                  type="button"
                  className="btn tiny ghost"
                  onClick={() => openLink(updateState.info!.url)}
                >
                  {t('settings.linkReleases')}
                </button>
              </>
            )}
            {updateState.phase === 'error' && (
              <span className="set-value update-error">{t('settings.updateFailed')}</span>
            )}
            {updateState.phase === 'downloading' && (
              <>
                <span className="set-value update-ok">
                  {t('settings.downloading', { p: Math.round(updateState.progress ?? 0) })}
                </span>
                <button type="button" className="btn tiny" disabled>
                  {t('settings.downloading', { p: Math.round(updateState.progress ?? 0) })}
                </button>
              </>
            )}
            {updateState.phase === 'ready' && updateState.info && (
              <>
                <span className="set-value update-ok">{t('settings.downloadReady')}</span>
                <button type="button" className="btn tiny primary" onClick={() => void runInstaller()}>
                  {t('settings.installNow')}
                </button>
              </>
            )}
            {updateState.phase === 'installing' && (
              <span className="set-value update-ok">{t('settings.updateStarting')}</span>
            )}
            {(updateState.phase === 'idle' ||
              updateState.phase === 'error' ||
              (updateState.phase === 'done' && updateState.info && !updateState.info.update_available)) && (
              <button type="button" className="btn tiny" onClick={() => void checkUpdate()}>
                {t('settings.checkUpdate')}
              </button>
            )}
          </div>
        </Row>
        <Row label={t('settings.links')}>
          <div className="link-row">
            <button
              type="button"
              className="btn tiny ghost"
              onClick={() => openLink('https://github.com/Angelyeye/winisland')}
            >
              {t('settings.linkRepo')}
            </button>
            <button
              type="button"
              className="btn tiny ghost"
              onClick={() => openLink('https://github.com/Angelyeye/winisland/releases')}
            >
              {t('settings.linkReleases')}
            </button>
            <button
              type="button"
              className="btn tiny ghost"
              onClick={() => openLink('https://github.com/Angelyeye/winisland/issues')}
            >
              {t('settings.linkIssues')}
            </button>
          </div>
        </Row>
        {!demo && info && (
          <>
            <Row label={t('settings.protocol')}>
              <span className="set-value">v{info.protocol}</span>
            </Row>
            <Row label={t('settings.dataDir')}>
              <div className="path-wrap">
                <code className="path" title={info.data_dir}>
                  {info.data_dir}
                </code>
                <button type="button" className="icon-btn" title={t('settings.openDataDir')} onClick={() => void openDataDir()}>
                  <Folder size={15} />
                </button>
              </div>
            </Row>
            <Row label={t('settings.runtime')}>
              <span className="set-value">
                {info.port ? `127.0.0.1:${info.port}` : '—'}
                {info.pipe ? ` · ${info.pipe}` : ''}
              </span>
            </Row>
          </>
        )}
      </Section>
    </div>
  );
}

function IntegrationRow({ item }: { item: IntegrationStatus }) {
  const t = useStore((s) => s.t);
  const installIntegration = useStore((s) => s.installIntegration);
  const uninstallIntegration = useStore((s) => s.uninstallIntegration);
  const [busy, setBusy] = useState(false);

  const caps = item.capabilities;
  const capLabels: string[] = [];
  if (!caps.approvals && !caps.questions) capLabels.push(t('integration.cap.status'));
  if (caps.approvals) capLabels.push(t('integration.cap.approvals'));
  if (caps.questions) capLabels.push(t('integration.cap.questions'));
  if (caps.usage) capLabels.push(t('integration.cap.usage'));
  if (caps.jump) capLabels.push(t('integration.cap.jump'));

  const stateLabel = item.installed
    ? item.up_to_date
      ? t('integration.upToDate')
      : t('integration.updateAvailable')
    : item.detected
      ? t('integration.notInstalled')
      : t('integration.notDetected');
  const stateClass = item.installed ? (item.up_to_date ? 'ok' : 'warn') : item.detected ? 'muted' : 'dim';

  const run = async (action: () => Promise<void>) => {
    if (busy) return;
    setBusy(true);
    try {
      await action();
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="int-row" data-agent={item.agent}>
      <div className="int-head">
        <AgentBadge agent={item.agent as AgentSource} size="sm" />
        <span className="int-name">{item.display_name}</span>
        <span className={`int-state state-${stateClass}`}>{stateLabel}</span>
        <span className="spacer" />
        {item.installable && item.installed && (
          <button
            type="button"
            className="btn tiny ghost"
            disabled={busy}
            onClick={() => void run(() => uninstallIntegration(item.agent))}
          >
            {t('integration.uninstall')}
          </button>
        )}
        {item.installable && !item.up_to_date && (
          <button
            type="button"
            className="btn tiny primary"
            disabled={busy || !item.helper_exists}
            onClick={() => void run(() => installIntegration(item.agent))}
          >
            {busy ? t('integration.working') : item.installed ? t('integration.update') : t('integration.install')}
          </button>
        )}
      </div>
      <div className="int-chips">
        {capLabels.map((label) => (
          <span className="int-chip" key={label}>
            {label}
          </span>
        ))}
        {item.agent === 'antigravity' && <span className="int-chip native">{t('integration.nativeOnly')}</span>}
        {item.other_handlers > 0 && (
          <span className="int-chip dim">{t('integration.others', { n: item.other_handlers })}</span>
        )}
      </div>
      {item.agent === 'dsh' && <div className="int-note">{t('integration.dshHint')}</div>}
      {item.installable && !item.helper_exists && <div className="int-note warn">{t('integration.helperMissing')}</div>}
      {item.needs_trust && <div className="int-note warn">{t('integration.codexTrust')}</div>}
      {item.note && item.agent !== 'dsh' && <div className="int-note warn">{item.note}</div>}
      {item.installable && (item.installed || item.config_exists) && (
        <code className="int-path" title={item.config_path}>
          {item.config_path}
        </code>
      )}
    </div>
  );
}
