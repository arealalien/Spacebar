import { invoke } from '@tauri-apps/api/core';
import { Bell, Settings2, Timer, X } from 'lucide-react';
import { useCallback, useEffect, useLayoutEffect, useRef, useState, type CSSProperties } from 'react';
import { Calendar } from './Calendar';
import { CountdownWidget } from './CountdownTimer';
import { useDockAppearance } from './dockAppearance';
import { contrastingInk, defaults, type Settings } from './model';
import { AgendaPanel, QuickNote } from './PersonalPanels';
import { DrawingPad } from './DrawingPad';
import { QuickTasks, ScreenColors } from './UtilityPanels';
import { PersonalGlyph, isPersonalWidget } from './PersonalWidgets';
import { SurfaceSnow } from './SurfaceSnow';
import { useSurfacePayload } from './useSurfacePayload';
import { QuickSettings } from './QuickSettings';
import { SystemTray } from './SystemTray';

type PanelKind = 'tray' | 'quick-settings' | 'audio-output' | 'microphone' | 'notifications' | 'quick-note' | 'drawing-pad' | 'agenda' | 'quick-tasks' | 'countdown-timer' | 'color-picker' | 'spacebar-start';

const names: Record<PanelKind, string> = {
  tray: 'System tray', 'quick-settings': 'Quick settings', notifications: 'Notifications', 'spacebar-start': 'Spacebar Start',
  'quick-note': 'Quick Note', 'drawing-pad': 'Drawing Pad', agenda: 'Agenda',
  'quick-tasks': 'Quick Tasks', 'countdown-timer': 'Countdown Timer', 'color-picker': 'Color Picker',
  'audio-output': 'Audio output', microphone: 'Microphone',
};

function PanelBackdrop() {
  const backdrop = useSurfacePayload<string>('start-backdrop-changed', 'read_start_backdrop');
  return backdrop && <img className="start-backdrop" src={backdrop} alt="" draggable={false} decoding="async" />;
}

export function SystemPanel() {
  const panel = useSurfacePayload<PanelKind>('system-panel-changed', 'read_system_panel');
  const panelSettings = useSurfacePayload<Settings>('settings-changed', 'read_settings');
  const closing = useSurfacePayload<boolean>('start-closing-changed', 'read_start_closing') === true;
  const settings = panelSettings ?? defaults;
  const { tint, material, ...appearance } = useDockAppearance(settings, !!panel);
  const [StartLauncher, setStartLauncher] = useState<typeof import('./StartLauncher').StartLauncher>();
  const content = useRef<HTMLElement>(null);
  const activePanel = useRef(panel);
  const wasClosing = useRef(false);
  const [error, setError] = useState('');
  const report = useCallback((error: unknown) => {
    if (activePanel.current === panel) setError(String(error));
  }, [panel]);
  const close = () => void invoke('close_system_panel').catch(report);
  const action = (action: string) => void invoke('system_action', { action }).catch(report);
  useEffect(() => {
    let mounted = true;
    void import('./StartLauncher').then(({ StartLauncher }) => {
      if (mounted) setStartLauncher(() => StartLauncher);
    }).catch(console.error);
    return () => { mounted = false; };
  }, []);
  useEffect(() => { setError(''); if (panel !== 'spacebar-start') content.current?.focus(); }, [panel]);
  useLayoutEffect(() => { activePanel.current = panel; }, [panel]);
  useLayoutEffect(() => {
    if (panel === 'spacebar-start' && wasClosing.current && !closing) {
      const search = content.current?.querySelector<HTMLInputElement>('.start-search input');
      if (search?.offsetWidth) search.focus({ preventScroll: true });
      else content.current?.focus({ preventScroll: true });
    }
    wasClosing.current = panel === 'spacebar-start' && closing;
  }, [panel, closing]);

  if (!panel || (panel === 'spacebar-start' && (!panelSettings || !StartLauncher))) return null;
  const personal = isPersonalWidget(panel);
  const countdown = panel === 'countdown-timer';
  const quick = panel === 'quick-settings' || panel === 'audio-output' || panel === 'microphone';
  const utility = panel === 'quick-tasks' || countdown || panel === 'color-picker';
  const start = panel === 'spacebar-start';
  const fullScreen = start && settings.startMenuLayout === 'full-screen';
  const snow = settings.dockSnow && <SurfaceSnow key={panel} />;
  return <main className={`system-panel${utility ? ' utility-panel' : ''}`} data-panel={panel} data-quick={quick || undefined} data-personal={personal || countdown || undefined} data-material={material} {...appearance} data-edge={settings.edge}
    data-full-screen={fullScreen || undefined} data-start-closing={fullScreen && closing || undefined}
    inert={fullScreen && closing} role={utility || start ? 'dialog' : undefined}
    aria-labelledby="system-panel-title" tabIndex={-1} ref={content}
    style={{ '--dock-tint': tint, '--calendar-day-ink': material === 'tinted' ? contrastingInk(tint) : undefined } as CSSProperties}
    onKeyDown={(event) => { if (event.key === 'Escape') close(); }}>
    {!start && <>{snow}{(quick || panel === 'tray') && <PanelBackdrop key={panel} />}</>}
    {start ? panelSettings && StartLauncher && <StartLauncher key={settings.startMenuLayout} fullScreen={fullScreen} onClose={close} onError={report} error={error}
      decoration={(pickerOpen) => <>{settings.dockSnow && <SurfaceSnow inline={!fullScreen && pickerOpen} />}<PanelBackdrop /></>} />
      : quick ? <QuickSettings key={panel} initial={panel === 'microphone' ? 'input' : panel === 'audio-output' ? 'output' : 'overview'}
      onClose={close} onError={report} /> : panel === 'tray' ? <SystemTray onClose={close} onError={report} /> : <>
      <header className="system-panel-header">
        {personal && <span className="personal-panel-icon"><PersonalGlyph kind={panel} /></span>}
        {countdown && <span className="personal-panel-icon"><Timer size={17} aria-hidden="true" /></span>}
        <h1 id="system-panel-title">{names[panel]}</h1>
        {(personal || countdown) && <button type="button" className="personal-panel-close" aria-label={`Close ${names[panel]}`} onClick={close}><X size={16} /></button>}
      </header>
      <div className="system-panel-body">
        {panel === 'notifications' && <>
          <div className="system-notification-links"><button type="button" onClick={() => action('notifications')}><Bell size={15} />Windows notifications</button>
            <button type="button" title="Notification settings" aria-label="Notification settings" onClick={() => action('notification-settings')}><Settings2 size={15} /></button></div>
          <Calendar />
        </>}
        {panel === 'quick-note' && <QuickNote onError={report} />}
        {panel === 'drawing-pad' && <DrawingPad onError={report} />}
        {panel === 'agenda' && <AgendaPanel onError={report} />}
        {panel === 'quick-tasks' && <QuickTasks onError={report} />}
        {countdown && <CountdownWidget surface="panel" onError={report} />}
        {panel === 'color-picker' && <ScreenColors onError={report} />}
      </div>
    </>}
    {error && !start && <p className="system-panel-error" role="alert">{error}</p>}
  </main>;
}
