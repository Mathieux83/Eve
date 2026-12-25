import { useCallback, useEffect, useRef, useState } from 'react';
import { Plug, PlugZap, RotateCcw, Square } from 'lucide-react';
import { Terminal } from '@xterm/xterm';
import type { ITheme } from '@xterm/xterm';
import { FitAddon } from '@xterm/addon-fit';
import '@xterm/xterm/css/xterm.css';
import { ToneBadge } from './components';
import type { Tone } from './components';
import { eveClient, isTauri } from './lib/eve-client';
import type { PtyEvent } from './lib/eve-client';

/**
 * Shell PTY réel via le proxy Rust de l'exe (point 1.3) : le frontend ne
 * connaît ni le token du relay ni l'adresse WebSocket. Rust lit le token
 * dans son fichier, se connecte au relay local en rôle browser, et relaie
 * saisie/sortie/resize par commandes et événements Tauri derrière le seam.
 * Hors exe (navigateur/template), la connexion refuse honnêtement : aucun
 * token n'est demandé, saisi ni stocké côté navigateur.
 */
const MIN_COLS = 20;
const MAX_COLS = 300;
const MIN_ROWS = 5;
const MAX_ROWS = 100;

function clampSize(cols: number, rows: number): { cols: number; rows: number } {
  const safeCols = Number.isFinite(cols) ? Math.trunc(cols) : 80;
  const safeRows = Number.isFinite(rows) ? Math.trunc(rows) : 24;
  return {
    cols: Math.min(MAX_COLS, Math.max(MIN_COLS, safeCols)),
    rows: Math.min(MAX_ROWS, Math.max(MIN_ROWS, safeRows)),
  };
}

function decodeB64(data: string): Uint8Array | null {
  try {
    const binary = atob(data);
    const bytes = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i);
    return bytes;
  } catch {
    return null;
  }
}

export type PtyTheme = 'dark' | 'light';
type PtyState = 'disconnected' | 'connecting' | 'waiting' | 'connected' | 'error' | 'closed';

const stateMeta: Record<PtyState, { label: string; tone: Tone }> = {
  disconnected: { label: 'Déconnecté', tone: 'neutral' },
  connecting: { label: 'Connexion…', tone: 'info' },
  waiting: { label: 'En attente du shell', tone: 'info' },
  connected: { label: 'Connecté', tone: 'success' },
  error: { label: 'Erreur', tone: 'error' },
  closed: { label: 'Fermé', tone: 'warning' },
};

/** Palettes alignées sur les tokens --term-bg/--term-text de styles.css (Look inchangé). */
export const ptyTermThemes: Record<PtyTheme, ITheme> = {
  dark: {
    background: '#0A0D11', foreground: '#D6E4F0', cursor: '#6EA8FE', cursorAccent: '#0A0D11',
    selectionBackground: '#2A3A4D',
    black: '#1C232D', red: '#F08A8A', green: '#4CC38A', yellow: '#E5B567',
    blue: '#6EA8FE', magenta: '#C792EA', cyan: '#7DC4E4', white: '#E6E9EF',
    brightBlack: '#66788C', brightRed: '#FFB3B3', brightGreen: '#7EE2B8', brightYellow: '#F5D08A',
    brightBlue: '#9CC2FF', brightMagenta: '#DDB8FF', brightCyan: '#A5DDF5', brightWhite: '#FFFFFF',
  },
  light: {
    background: '#EEF1F5', foreground: '#17202B', cursor: '#2159D6', cursorAccent: '#EEF1F5',
    selectionBackground: '#C9D8F2',
    black: '#17202B', red: '#C0392B', green: '#157347', yellow: '#8A5806',
    blue: '#2159D6', magenta: '#7B2D8E', cyan: '#1D6FA5', white: '#5A6675',
    brightBlack: '#5A6675', brightRed: '#D64541', brightGreen: '#1E9E63', brightYellow: '#B7791F',
    brightBlue: '#2E6BE6', brightMagenta: '#9B4DCA', brightCyan: '#2A86C4', brightWhite: '#17202B',
  },
};

export const ptyTouchKeys: { label: string; aria: string; seq: string }[] = [
  { label: 'Ctrl+C', aria: 'Envoyer Ctrl+C (interrompre)', seq: '\x03' },
  { label: 'Ctrl+L', aria: 'Envoyer Ctrl+L (effacer l’écran)', seq: '\x0c' },
  { label: 'Tab', aria: 'Envoyer Tab (complétion)', seq: '\t' },
  { label: '↑', aria: 'Flèche haut (historique précédent)', seq: '\x1b[A' },
  { label: '↓', aria: 'Flèche bas (historique suivant)', seq: '\x1b[B' },
  { label: '←', aria: 'Flèche gauche', seq: '\x1b[D' },
  { label: '→', aria: 'Flèche droite', seq: '\x1b[C' },
];

export function PtyTerminal({ theme, active }: { theme: PtyTheme; active: boolean }) {
  const [state, setState] = useState<PtyState>('disconnected');
  const [detail, setDetail] = useState(isTauri()
    ? 'Aucune session ouverte. Token géré par l\'app : clique Connecter.'
    : 'Aucune session ouverte. Le shell réel passe par l\'exe Eve Dashboard (token géré par l\'app).');
  const hostRef = useRef<HTMLDivElement>(null);
  const termRef = useRef<Terminal | null>(null);
  const fitRef = useRef<FitAddon | null>(null);
  const openedRef = useRef(false);
  const stateRef = useRef<PtyState>('disconnected');
  const lastSizeRef = useRef<{ cols: number; rows: number } | null>(null);

  const setPtyState = useCallback((next: PtyState, message: string) => {
    stateRef.current = next;
    setState(next);
    setDetail(message);
  }, []);

  const sendInput = useCallback((data: string) => {
    if (!openedRef.current) return;
    // Le découpage en frames et l'encodage base64 vivent côté Rust.
    eveClient.ptyWrite(data).catch(() => { /* état porté par les événements */ });
  }, []);

  /** Ajuste xterm au host et rend la taille clampée (cols 20-300, rows 5-100). */
  const fitTerminal = useCallback((): { cols: number; rows: number } | null => {
    const term = termRef.current;
    const fit = fitRef.current;
    const host = hostRef.current;
    if (!term || !fit || !host || host.clientWidth === 0 || host.clientHeight === 0) return null;
    try { fit.fit(); } catch { return null; }
    return clampSize(term.cols, term.rows);
  }, []);

  const fitAndNotify = useCallback(() => {
    const size = fitTerminal();
    if (!size) return;
    const last = lastSizeRef.current;
    // resize seulement après open : jamais de resize avant l'ouverture.
    if (openedRef.current && (!last || last.cols !== size.cols || last.rows !== size.rows)) {
      lastSizeRef.current = size;
      eveClient.ptyResize(size.cols, size.rows).catch(() => { /* session fermée entre-temps */ });
    }
  }, [fitTerminal]);

  /* Création xterm une seule fois ; saisie directe (Ctrl+C/Z/L natifs via onData). */
  useEffect(() => {
    const host = hostRef.current;
    if (!host) return;
    const term = new Terminal({
      cursorBlink: true,
      fontFamily: '"Cascadia Mono", Consolas, monospace',
      fontSize: 13,
      lineHeight: 1.25,
      scrollback: 5000,
      theme: ptyTermThemes[theme],
      allowProposedApi: true,
    });
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(host);
    termRef.current = term;
    fitRef.current = fit;
    const dataSub = term.onData(sendInput);
    const resizeSub = term.onResize(() => fitAndNotify());
    const observer = new ResizeObserver(() => fitAndNotify());
    observer.observe(host);
    fitAndNotify();
    return () => {
      observer.disconnect();
      dataSub.dispose();
      resizeSub.dispose();
      openedRef.current = false;
      // Fermeture de l'app/onglet : le proxy Rust envoie close au relay,
      // aucun shell orphelin côté VM.
      eveClient.ptyDisconnect().catch(() => { /* déjà fermée */ });
      term.dispose();
      termRef.current = null;
      fitRef.current = null;
    };
    // theme/sendInput/fitAndNotify sont stables ou gérés par l'effet suivant.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  /* Thème sombre/clair synchronisé avec le dashboard, sans recréer le terminal. */
  useEffect(() => {
    if (termRef.current) termRef.current.options.theme = ptyTermThemes[theme];
  }, [theme]);

  /* Onglet ré-affiché : recalculer cols/rows (le fit vaut 0 quand masqué). */
  useEffect(() => {
    if (!active) return;
    const raf = window.requestAnimationFrame(() => fitAndNotify());
    return () => window.cancelAnimationFrame(raf);
  }, [active, fitAndNotify]);

  const closeSession = useCallback(() => {
    openedRef.current = false;
    lastSizeRef.current = null;
    eveClient.ptyDisconnect().catch(() => { /* déjà fermée */ });
    setPtyState('closed', 'Session fermée par toi.');
  }, [setPtyState]);

  const onPtyEvent = useCallback((event: PtyEvent) => {
    if (event.kind === 'output') {
      if (event.data_b64) {
        const bytes = decodeB64(event.data_b64);
        if (bytes && bytes.length > 0) termRef.current?.write(bytes);
      }
      return;
    }
    const next = event.state ?? 'error';
    if (next === 'waiting' || next === 'connected') {
      openedRef.current = true;
      if (next === 'connected') termRef.current?.focus();
    } else if (next === 'closed' || next === 'error') {
      const wasOpen = openedRef.current;
      openedRef.current = false;
      lastSizeRef.current = null;
      if (next === 'closed' && wasOpen && event.code !== null) {
        termRef.current?.write(`\r\n[processus terminé, code ${event.code}]\r\n`);
      }
    }
    setPtyState(next, event.detail ?? '');
    if (next === 'waiting') fitAndNotify();
  }, [fitAndNotify, setPtyState]);

  const connect = useCallback(() => {
    if (stateRef.current === 'connecting' || stateRef.current === 'waiting' || stateRef.current === 'connected') return;
    openedRef.current = false;
    lastSizeRef.current = null;
    setPtyState('connecting', 'Connexion au relay local via l\'app (token géré par l\'app).');
    termRef.current?.reset();
    const term = termRef.current;
    const size = fitTerminal() ?? clampSize(term?.cols ?? 80, term?.rows ?? 24);
    lastSizeRef.current = size;
    eveClient.ptyConnect(size.cols, size.rows, onPtyEvent).catch((e: unknown) => {
      openedRef.current = false;
      setPtyState('error', String(e instanceof Error ? e.message : e));
    });
  }, [fitTerminal, onPtyEvent, setPtyState]);

  const busy = state === 'connecting' || state === 'waiting' || state === 'connected';
  const meta = stateMeta[state];

  return <div className="pty">
    <p className="muted small vm-note">
      Shell PTY <strong>réel</strong> sur ta VM via le relay local <span className="mono">ws://127.0.0.1:8767</span> :
      ce que tu tapes ici s'exécute pour de vrai. Rien n'est connecté tant que tu n'as pas cliqué Connecter.
    </p>
    <form className="pty-form" onSubmit={e => { e.preventDefault(); if (!busy) connect(); }}>
      <label className="vm-label" htmlFor="pty-token">Token du relay (géré par l'app)</label>
      <div className="vm-form-row">
        <input
          id="pty-token"
          className="vm-input mono pty-token"
          type="password"
          value=""
          disabled
          autoComplete="off"
          spellCheck={false}
          placeholder="token géré par l'app"
          aria-describedby="pty-token-help pty-status"
        />
        {state === 'disconnected' && (
          <button type="submit" className="btn btn-accent vm-btn">
            <Plug size={16} aria-hidden="true" />Connecter
          </button>
        )}
        {(state === 'error' || state === 'closed') && (
          <button type="submit" className="btn btn-accent vm-btn">
            <RotateCcw size={16} aria-hidden="true" />Reconnecter
          </button>
        )}
        {busy && (
          <button type="button" className="btn vm-btn vm-stop" onClick={() => closeSession()}>
            <Square size={15} aria-hidden="true" />Fermer
          </button>
        )}
      </div>
      <p id="pty-token-help" className="muted small pty-help">
        Le token est lu côté Rust dans le fichier C:\Users\Public\eve-chat\pty-token.txt sur ton PC :
        il n'est jamais affiché, saisi, stocké ni exposé dans cette page. Hors de l'exe
        Eve Dashboard, la connexion refuse honnêtement sans rien demander.
      </p>
    </form>
    <p id="pty-status" className="pty-status" role="status" aria-live="polite">
      <ToneBadge tone={meta.tone}>{meta.label}</ToneBadge>
      <span className="muted small">{detail}</span>
      {state === 'connected' && <PlugZap size={14} aria-hidden="true" className="pty-live" />}
    </p>
    <div
      ref={hostRef}
      className="pty-host"
      role="application"
      aria-label="Terminal shell PTY réel. Clique puis tape tes commandes ; Ctrl+C, Ctrl+Z et Ctrl+L sont envoyés au shell."
      onClick={() => termRef.current?.focus()}
    />
    <div className="pty-keys" role="group" aria-label="Touches tactiles du terminal">
      {ptyTouchKeys.map(k => (
        <button
          key={k.label}
          type="button"
          className="chip mono pty-key"
          aria-label={k.aria}
          disabled={state !== 'connected'}
          onMouseDown={e => e.preventDefault()}
          onClick={() => { sendInput(k.seq); termRef.current?.focus(); }}
        >{k.label}</button>
      ))}
    </div>
    <p className="muted small pty-help">
      Viewport tactile étroit sur ce PC : touche le terminal pour ouvrir le clavier virtuel,
      puis utilise les boutons Ctrl+C / Ctrl+L / Tab / flèches ci-dessus. Ce n'est pas un accès
      depuis un téléphone distant : le relay écoute en localhost (127.0.0.1), donc cette page
      doit tourner sur le PC où tourne le relay - sur un téléphone, 127.0.0.1 désignerait le
      téléphone lui-même, pas ton PC.
    </p>
  </div>;
}
