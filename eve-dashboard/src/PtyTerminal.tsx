import { useCallback, useEffect, useRef, useState } from 'react';
import { Plug, PlugZap, RotateCcw, Square } from 'lucide-react';
import { Terminal } from '@xterm/xterm';
import type { ITheme } from '@xterm/xterm';
import { FitAddon } from '@xterm/addon-fit';
import '@xterm/xterm/css/xterm.css';
import { ToneBadge } from './components';
import type { Tone } from './components';

/**
 * Shell PTY réel via le relay local.
 * Protocole (frames JSON) :
 *   envoi  : {type:'auth', role:'browser', token} en toute première frame,
 *            puis {type:'open'|'resize', cols, rows},
 *            {type:'input', data_b64}, {type:'close'}
 *   réception : {type:'auth_ok'}, {type:'output', data_b64},
 *            {type:'exit', code?}, {type:'error', message?}
 * Le token n'est jamais affiché, journalisé ni persisté hors sessionStorage.
 */
const RELAY_URL = 'ws://127.0.0.1:8767';
const TOKEN_KEY = 'eve-pty-relay-token';
const AUTH_TIMEOUT_MS = 10_000;
/** Taille maximale d'une frame JSON envoyée au relay (octets). */
const MAX_FRAME = 4096;
/**
 * Octets bruts par frame input : 2048 octets -> 2732 caractères base64,
 * plus l'enveloppe JSON {"type":"input","data_b64":""} = frame < MAX_FRAME.
 * Un collage long est donc découpé en plusieurs frames data_b64 ordonnées ;
 * le shell reçoit le flux d'octets réassemblé dans l'ordre.
 */
const INPUT_CHUNK_BYTES = 2048;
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

/** Traduction des codes d'erreur connus du relay (jamais affichés tels quels). */
function translateRelayError(raw: string): string {
  if (raw.includes('agent_offline')) {
    return 'L’agent PTY est hors ligne : le relay local répond, mais aucun agent/shell '
      + 'ne répond côté VM. Vérifie que l’agent tourne, puis Reconnecter.';
  }
  return raw ? `Le relay a renvoyé une erreur : ${raw}` : '';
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
const termThemes: Record<PtyTheme, ITheme> = {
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

function encodeBytesB64(bytes: Uint8Array): string {
  let binary = '';
  for (let i = 0; i < bytes.length; i += 0x8000) {
    binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  }
  return btoa(binary);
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

function readStoredToken(): string {
  try { return window.sessionStorage.getItem(TOKEN_KEY) ?? ''; } catch { return ''; }
}

const touchKeys: { label: string; aria: string; seq: string }[] = [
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
  const [detail, setDetail] = useState('Aucune session ouverte. Saisis le token du relay puis Connecter.');
  const [token, setToken] = useState<string>(readStoredToken);
  const hostRef = useRef<HTMLDivElement>(null);
  const termRef = useRef<Terminal | null>(null);
  const fitRef = useRef<FitAddon | null>(null);
  const wsRef = useRef<WebSocket | null>(null);
  const authedRef = useRef(false);
  const openedRef = useRef(false);
  /** Génération de socket : incrémentée à chaque connexion/fermeture. Un handler
   *  d'une ancienne socket (génération périmée) ne touche jamais la nouvelle. */
  const generationRef = useRef(0);
  const intentionalRef = useRef(false);
  const stateRef = useRef<PtyState>('disconnected');
  const authTimerRef = useRef<number | null>(null);
  const lastSizeRef = useRef<{ cols: number; rows: number } | null>(null);

  const setPtyState = useCallback((next: PtyState, message: string) => {
    stateRef.current = next;
    setState(next);
    setDetail(message);
  }, []);

  const sendFrame = useCallback((frame: Record<string, unknown>): boolean => {
    const ws = wsRef.current;
    if (!ws || ws.readyState !== WebSocket.OPEN) return false;
    ws.send(JSON.stringify(frame));
    return true;
  }, []);

  const sendInput = useCallback((data: string) => {
    if (!authedRef.current || !openedRef.current) return;
    const ws = wsRef.current;
    const generation = generationRef.current;
    const bytes = new TextEncoder().encode(data);
    // Collage long : frames data_b64 successives, chacune sous MAX_FRAME.
    for (let offset = 0; offset < bytes.length; offset += INPUT_CHUNK_BYTES) {
      if (wsRef.current !== ws || generationRef.current !== generation) return;
      const chunk = bytes.subarray(offset, offset + INPUT_CHUNK_BYTES);
      if (!sendFrame({ type: 'input', data_b64: encodeBytesB64(chunk) })) return;
    }
  }, [sendFrame]);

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
    // resize seulement après open : jamais de resize avant l'ouverture de session.
    if (authedRef.current && openedRef.current
      && (!last || last.cols !== size.cols || last.rows !== size.rows)) {
      if (sendFrame({ type: 'resize', cols: size.cols, rows: size.rows })) {
        lastSizeRef.current = size;
      }
    }
  }, [fitTerminal, sendFrame]);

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
      theme: termThemes[theme],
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
      if (authTimerRef.current !== null) window.clearTimeout(authTimerRef.current);
      generationRef.current += 1;
      openedRef.current = false;
      const ws = wsRef.current;
      if (ws) {
        intentionalRef.current = true;
        try {
          if (ws.readyState === WebSocket.OPEN) ws.send(JSON.stringify({ type: 'close' }));
        } catch { /* socket déjà fermée */ }
        ws.close();
        wsRef.current = null;
      }
      authedRef.current = false;
      term.dispose();
      termRef.current = null;
      fitRef.current = null;
    };
    // theme/sendInput/fitAndNotify sont stables ou gérés par l'effet suivant.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  /* Thème sombre/clair synchronisé avec le dashboard, sans recréer le terminal. */
  useEffect(() => {
    if (termRef.current) termRef.current.options.theme = termThemes[theme];
  }, [theme]);

  /* Onglet ré-affiché : recalculer cols/rows (le fit vaut 0 quand masqué). */
  useEffect(() => {
    if (!active) return;
    const raf = window.requestAnimationFrame(() => fitAndNotify());
    return () => window.cancelAnimationFrame(raf);
  }, [active, fitAndNotify]);

  const closeSession = useCallback((message = 'Session fermée par toi.') => {
    const ws = wsRef.current;
    generationRef.current += 1; // les handlers de cette socket deviennent inertes
    intentionalRef.current = true;
    authedRef.current = false;
    openedRef.current = false;
    if (authTimerRef.current !== null) {
      window.clearTimeout(authTimerRef.current);
      authTimerRef.current = null;
    }
    if (ws) {
      try {
        if (ws.readyState === WebSocket.OPEN) ws.send(JSON.stringify({ type: 'close' }));
      } catch { /* socket déjà fermée */ }
      ws.close();
      wsRef.current = null;
    }
    lastSizeRef.current = null;
    setPtyState('closed', message);
  }, [setPtyState]);

  const connect = useCallback(() => {
    const value = token.trim();
    if (!value) {
      setPtyState('error', 'Token requis : colle le token du relay avant de te connecter.');
      return;
    }
    if (stateRef.current === 'connecting' || stateRef.current === 'waiting' || stateRef.current === 'connected') return;
    try { window.sessionStorage.setItem(TOKEN_KEY, value); } catch { /* stockage indisponible : session mémoire seulement */ }
    intentionalRef.current = false;
    authedRef.current = false;
    openedRef.current = false;
    lastSizeRef.current = null;
    setPtyState('connecting', 'Connexion au relay local et authentification…');
    termRef.current?.reset();

    let ws: WebSocket;
    try {
      ws = new WebSocket(RELAY_URL);
    } catch {
      setPtyState('error', 'Impossible d’ouvrir la connexion au relay local (ws://127.0.0.1:8767). Vérifie que le relay tourne sur ton PC.');
      return;
    }
    wsRef.current = ws;
    const generation = ++generationRef.current;
    /** Vrai seulement si cette socket est encore la socket courante. */
    const isCurrent = () => wsRef.current === ws && generationRef.current === generation;
    const markShellReady = () => {
      if (stateRef.current !== 'waiting') return;
      const size = lastSizeRef.current;
      setPtyState('connected', size
        ? `Session shell réelle ouverte (${size.cols}×${size.rows}). Clique dans le terminal et tape directement.`
        : 'Session shell réelle ouverte. Clique dans le terminal et tape directement.');
    };

    authTimerRef.current = window.setTimeout(() => {
      if (!isCurrent() || authedRef.current) return;
      generationRef.current += 1;
      intentionalRef.current = true;
      authedRef.current = false;
      openedRef.current = false;
      ws.close();
      wsRef.current = null;
      setPtyState('error', 'Délai dépassé : le relay n’a pas confirmé l’authentification. Vérifie le token et que le relay tourne.');
    }, AUTH_TIMEOUT_MS);

    ws.onopen = () => {
      if (!isCurrent()) return;
      // Première frame obligatoire : auth, avant tout open/input.
      ws.send(JSON.stringify({ type: 'auth', role: 'browser', token: value }));
    };

    ws.onmessage = (event: MessageEvent) => {
      if (!isCurrent()) return; // ancienne socket : aucun effet sur la nouvelle
      if (typeof event.data !== 'string') return;
      let frame: Record<string, unknown>;
      try {
        const parsed: unknown = JSON.parse(event.data);
        if (!parsed || typeof parsed !== 'object') return;
        frame = parsed as Record<string, unknown>;
      } catch { return; }

      switch (frame.type) {
        case 'auth_ok': {
          if (openedRef.current) break; // auth_ok en double : pas de second open
          authedRef.current = true;
          if (authTimerRef.current !== null) {
            window.clearTimeout(authTimerRef.current);
            authTimerRef.current = null;
          }
          const term = termRef.current;
          const size = fitTerminal() ?? clampSize(term?.cols ?? 80, term?.rows ?? 24);
          // open d'abord ; un éventuel resize ne part qu'après (fitAndNotify).
          if (!sendFrame({ type: 'open', cols: size.cols, rows: size.rows })) {
            generationRef.current += 1;
            intentionalRef.current = true;
            authedRef.current = false;
            ws.close();
            wsRef.current = null;
            setPtyState('error', 'Connexion établie mais ouverture de session impossible. Reconnecter pour réessayer.');
            break;
          }
          openedRef.current = true;
          lastSizeRef.current = size;
          // Protocole sans acquittement d'ouverture : pas encore « Connecté ».
          // L'état connecté n'arrive qu'au premier output (prompt du shell).
          setPtyState('waiting',
            `Connexion établie au relay, en attente du shell (${size.cols}×${size.rows})…`);
          fitAndNotify();
          term?.focus();
          break;
        }
        case 'open_ok':
        case 'opened':
        case 'ready': {
          // Acquittement d'ouverture si le relay en envoie un un jour.
          markShellReady();
          break;
        }
        case 'output': {
          if (typeof frame.data_b64 === 'string') {
            const bytes = decodeB64(frame.data_b64);
            if (bytes && bytes.length > 0) {
              termRef.current?.write(bytes);
              markShellReady(); // premier output/prompt : shell réellement prêt
            }
          }
          break;
        }
        case 'exit': {
          const code = typeof frame.code === 'number' ? frame.code
            : typeof frame.exit_code === 'number' ? frame.exit_code : null;
          generationRef.current += 1;
          intentionalRef.current = true;
          authedRef.current = false;
          openedRef.current = false;
          termRef.current?.write(`\r\n[processus terminé${code !== null ? `, code ${code}` : ''}]\r\n`);
          if (wsRef.current === ws) wsRef.current = null;
          ws.close();
          setPtyState('closed', code !== null
            ? `Le shell s’est terminé (code ${code}). Reconnecter rouvre une session.`
            : 'Le shell s’est terminé. Reconnecter rouvre une session.');
          break;
        }
        case 'error': {
          const raw = [frame.message, frame.error, frame.code]
            .filter((v): v is string => typeof v === 'string')
            .join(' ').trim().slice(0, 200);
          const message = translateRelayError(raw);
          generationRef.current += 1;
          intentionalRef.current = true;
          authedRef.current = false;
          openedRef.current = false;
          if (authTimerRef.current !== null) {
            window.clearTimeout(authTimerRef.current);
            authTimerRef.current = null;
          }
          if (wsRef.current === ws) wsRef.current = null;
          ws.close();
          setPtyState('error', message
            || 'Le relay a renvoyé une erreur (token refusé ou session impossible). Vérifie le token puis Reconnecter.');
          break;
        }
        default:
          break;
      }
    };

    ws.onerror = () => {
      if (!isCurrent()) return;
      // Le navigateur ne donne aucun détail : onclose tranchera l’état final.
    };

    ws.onclose = () => {
      if (!isCurrent()) return; // fermeture d'une ancienne socket : ignorée
      wsRef.current = null;
      openedRef.current = false;
      if (authTimerRef.current !== null) {
        window.clearTimeout(authTimerRef.current);
        authTimerRef.current = null;
      }
      const wasAuthed = authedRef.current;
      authedRef.current = false;
      if (intentionalRef.current) return; // état déjà posé par Fermer / exit / error
      if (wasAuthed) {
        setPtyState('error', 'Connexion fermée par le relay de façon inattendue. Reconnecter pour rouvrir une session.');
      } else {
        setPtyState('error', 'Connexion impossible au relay local (ws://127.0.0.1:8767) : relay arrêté, token refusé ou port injoignable.');
      }
    };
  }, [token, fitAndNotify, fitTerminal, sendFrame, setPtyState]);

  const busy = state === 'connecting' || state === 'waiting' || state === 'connected';
  const meta = stateMeta[state];

  return <div className="pty">
    <p className="muted small vm-note">
      Shell PTY <strong>réel</strong> sur ta VM via le relay local <span className="mono">ws://127.0.0.1:8767</span> :
      ce que tu tapes ici s’exécute pour de vrai. Rien n’est connecté tant que tu n’as pas cliqué Connecter.
    </p>
    <form className="pty-form" onSubmit={e => { e.preventDefault(); if (!busy) connect(); }}>
      <label className="vm-label" htmlFor="pty-token">Token du relay (requis)</label>
      <div className="vm-form-row">
        <input
          id="pty-token"
          className="vm-input mono pty-token"
          type="password"
          value={token}
          onChange={e => setToken(e.target.value)}
          disabled={busy}
          autoComplete="off"
          spellCheck={false}
          placeholder="Coller le token du relay"
          aria-describedby="pty-token-help pty-status"
          required
        />
        {state === 'disconnected' && (
          <button type="submit" className="btn btn-accent vm-btn" disabled={!token.trim()}>
            <Plug size={16} aria-hidden="true" />Connecter
          </button>
        )}
        {(state === 'error' || state === 'closed') && (
          <button type="submit" className="btn btn-accent vm-btn" disabled={!token.trim()}>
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
        Où trouver le token : dans le fichier C:\Users\Public\eve-chat\pty-token.txt sur ton PC.
        Il n’est jamais généré ni affiché au démarrage du relay : ouvre ce fichier, copie son
        contenu et colle-le ici. Il reste dans l’onglet du navigateur (sessionStorage),
        n’est jamais affiché en clair ni journalisé.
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
      {touchKeys.map(k => (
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
      puis utilise les boutons Ctrl+C / Ctrl+L / Tab / flèches ci-dessus. Ce n’est pas un accès
      depuis un téléphone distant : le relay écoute en localhost (127.0.0.1), donc cette page
      doit tourner sur le PC où tourne le relay — sur un téléphone, 127.0.0.1 désignerait le
      téléphone lui-même, pas ton PC.
    </p>
  </div>;
}
