/**
 * PTY branché Eve Core shadow (étape 8, UI Jade).
 * Contrat backend Roy bd86ed2 : canal WSS `pty` (pty.snapshot à
 * l'abonnement, pty.opened/exited/controller_detached/agent_online en
 * delta, pty.output unicast contrôleur uniquement), commandes
 * pty.open/input/resize/close -> pty.command_result corrélé, API
 * GET /api/v1/pty (snapshot agent/sessions). Shadow strict : shell VM
 * dans l'agent unique, relay 8767/8768 conservé en fallback prod
 * (onglet relay), v5 intacte et jamais fermée, iPhone aucun accès.
 * La sortie PTY ne passe jamais par le reducer ni l'état React :
 * canal latéral publishPtyOutput -> xterm directement (flood borné
 * côté backend, aucun re-render par chunk). Jeton en mémoire
 * seulement (transport enregistré par la connexion monitor).
 */
import type { CoreEnvelope } from './eve-core-shadow.ts';

export type CorePtySessionState = 'opening' | 'open' | 'closing' | 'exited';
export type CorePtyTarget = 'vm' | 'pc';

export interface CorePtySession {
  session_id: string;
  target: string;
  owner: string;
  cols: number;
  rows: number;
  pid: number | null;
  state: CorePtySessionState;
  exit_code: number | null;
  exit_reason: string | null;
  created_at: string | null;
  controller_attached: boolean;
  agent_online: boolean;
  executor_online: boolean;
  pty_seq: number;
  output_bytes: number;
  scrollback_bytes: number;
  shadow: true;
}

export interface CorePtyState {
  connected: boolean;
  /** null = pas encore de welcome ; false = canal pty refusé (scope). */
  subscribed: boolean | null;
  snapshotReceived: boolean;
  /** null = inconnu (pas de snapshot) : jamais inventé. */
  agentOnline: boolean | null;
  /** Pont session PC frais (heartbeat Core) ; null = inconnu. */
  pcBridgeOnline: boolean | null;
  agentClientId: string | null;
  relayFallback: string | null;
  sessions: CorePtySession[];
  /** Dernier rattachement confirmé par command_result (null = inconnu). */
  lastReattached: boolean | null;
  lastNotice: string | null;
  lastError: string | null;
  lastErrorCode: string | null;
  seqHead: number;
}

export const initialCorePtyState: CorePtyState = {
  connected: false,
  subscribed: null,
  snapshotReceived: false,
  agentOnline: null,
  pcBridgeOnline: null,
  agentClientId: null,
  relayFallback: null,
  sessions: [],
  lastReattached: null,
  lastNotice: null,
  lastError: null,
  lastErrorCode: null,
  seqHead: 0,
};

type Obj = Record<string, unknown>;
const obj = (v: unknown): Obj => (v && typeof v === 'object' ? (v as Obj) : {});
const str = (v: unknown): string | null => (typeof v === 'string' && v ? v : null);
const num = (v: unknown): number | null =>
  typeof v === 'number' && Number.isFinite(v) ? v : null;

const STATES: CorePtySessionState[] = ['opening', 'open', 'closing', 'exited'];

export function parseCorePtySession(raw: unknown): CorePtySession | null {
  const o = obj(raw);
  const id = str(o.session_id);
  if (!id) return null;
  return {
    session_id: id,
    target: str(o.target) ?? 'vm',
    owner: str(o.owner) ?? 'inconnu',
    cols: num(o.cols) ?? 80,
    rows: num(o.rows) ?? 24,
    pid: num(o.pid),
    state: STATES.includes(o.state as CorePtySessionState)
      ? (o.state as CorePtySessionState)
      : 'opening',
    exit_code: num(o.exit_code),
    exit_reason: str(o.exit_reason),
    created_at: str(o.created_at),
    controller_attached: o.controller_attached === true,
    agent_online: o.agent_online === true,
    executor_online: o.executor_online === true || o.agent_online === true,
    pty_seq: num(o.pty_seq) ?? 0,
    output_bytes: num(o.output_bytes) ?? 0,
    scrollback_bytes: num(o.scrollback_bytes) ?? 0,
    shadow: true,
  };
}

const upsert = (sessions: CorePtySession[], next: CorePtySession): CorePtySession[] => {
  const index = sessions.findIndex((s) => s.session_id === next.session_id);
  if (index < 0) return [...sessions, next].slice(-32);
  const copy = [...sessions];
  copy[index] = next;
  return copy;
};

function snapshotPatch(state: CorePtyState, p: Obj): CorePtyState {
  const sessions = Array.isArray(p.sessions)
    ? p.sessions
      .map((raw) => parseCorePtySession(raw))
      .filter((s): s is CorePtySession => s !== null)
    : state.sessions;
  return {
    ...state,
    snapshotReceived: true,
    subscribed: true,
    // GET /api/v1/pty (liste) n'a pas d'agent_online global : le
    // déduire des sessions, sinon garder l'état connu (jamais écraser).
    agentOnline: typeof p.agent_online === 'boolean'
      ? p.agent_online
      : sessions.length > 0 ? sessions[0].agent_online : state.agentOnline,
    pcBridgeOnline: typeof p.pc_bridge_online === 'boolean' ? p.pc_bridge_online : state.pcBridgeOnline,
    agentClientId: str(p.agent_client_id) ?? (p.agent_online === false ? null : state.agentClientId),
    relayFallback: str(p.relay_fallback) ?? state.relayFallback,
    sessions,
    lastError: null,
    lastErrorCode: null,
  };
}

/** Reducer push pty : état des sessions/agent, jamais le contenu. */
export function reduceCorePty(state: CorePtyState, env: CoreEnvelope): CorePtyState {
  const seq = typeof env.seq === 'number' ? Math.max(state.seqHead, env.seq) : state.seqHead;
  const p = env.payload;
  switch (env.type) {
    case 'sys.welcome': {
      const channels = Array.isArray(p.channels) ? p.channels : null;
      return {
        ...state,
        connected: true,
        subscribed: channels ? channels.includes('pty') : state.subscribed,
        seqHead: num(p.seq_head) ?? seq,
      };
    }
    case 'pty.snapshot':
      return { ...snapshotPatch(state, p), seqHead: seq };
    case 'pty.opened':
    case 'pty.exited': {
      const session = parseCorePtySession(p.session);
      if (!session) return { ...state, seqHead: seq };
      return {
        ...state,
        seqHead: seq,
        sessions: upsert(state.sessions, session),
        agentOnline: session.agent_online,
        lastNotice: env.type === 'pty.exited'
          ? `Session ${session.session_id} terminée`
            + `${session.exit_code !== null ? ` (code ${session.exit_code})` : ''}`
            + `${session.exit_reason ? ` : ${session.exit_reason}` : ''}.`
          : state.lastNotice,
        lastError: null,
        lastErrorCode: null,
      };
    }
    case 'pty.controller_detached': {
      const id = str(p.session_id);
      const reason = str(p.reason) ?? 'détaché';
      return {
        ...state,
        seqHead: seq,
        sessions: state.sessions.map((s) => (s.session_id === id
          ? { ...s, controller_attached: false }
          : s)),
        lastNotice: `Contrôleur détaché (${reason}) : session et scrollback conservés, `
          + 'reconnecter le même id pour rattacher.',
      };
    }
    case 'pty.agent_online':
      return {
        ...state,
        seqHead: seq,
        agentOnline: typeof p.agent_online === 'boolean' ? p.agent_online : true,
        lastError: null,
        lastErrorCode: null,
      };
    case 'pty.error': {
      const code = str(p.code) ?? 'internal';
      return {
        ...state,
        seqHead: seq,
        lastError: `Erreur PTY agent (${code})${str(p.session_id) ? ` sur ${str(p.session_id)}` : ''}.`,
        lastErrorCode: code,
      };
    }
    case 'pty.command_result': {
      // Payload direct backend : {ok, session?, reattached?, ...} ou
      // {ok, session_id, closing} pour close, {ok, sessions} pour list.
      const session = parseCorePtySession(p.session);
      const listed = Array.isArray(p.sessions)
        ? p.sessions
          .map((raw) => parseCorePtySession(raw))
          .filter((s): s is CorePtySession => s !== null)
        : null;
      return {
        ...state,
        seqHead: seq,
        sessions: listed ?? (session ? upsert(state.sessions, session) : state.sessions),
        agentOnline: session
          ? session.agent_online
          : typeof p.agent_online === 'boolean' ? p.agent_online : state.agentOnline,
        lastReattached: typeof p.reattached === 'boolean' ? p.reattached : state.lastReattached,
        lastError: null,
        lastErrorCode: null,
      };
    }
    case 'sys.error': {
      const code = str(p.code) ?? 'internal';
      const details = obj(p.details);
      const required = str(details.required_scope);
      const reason = str(details.reason);
      const isPty = required?.startsWith('pty:')
        || code === 'pty_agent_offline'
        || code === 'pty_timeout'
        || reason === 'single_controller'
        || reason === 'no_controller'
        || reason === 'iphone_aucun_acces_pty';
      if (!isPty) return { ...state, seqHead: seq };
      return {
        ...state,
        seqHead: seq,
        subscribed: required === 'pty:read' ? false : state.subscribed,
        agentOnline: code === 'pty_agent_offline' ? false : state.agentOnline,
        lastError: required
          ? `forbidden_scope : scope ${required} absent (provisionnement shadow requis)`
          : `${code} : ${str(p.message) ?? 'erreur PTY'}`,
        lastErrorCode: code,
      };
    }
    default:
      // pty.output notamment : contenu unicast, jamais dans l'état.
      return { ...state, seqHead: seq };
  }
}

/* --- Sortie unicast : canal latéral direct vers xterm --- */

export interface CorePtyOutputChunk {
  session_id: string;
  pty_seq: number;
  bytes: Uint8Array;
  replay: boolean;
}

export function decodePtyOutput(payload: Obj): CorePtyOutputChunk | null {
  const sessionId = str(payload.session_id);
  const data = typeof payload.data_b64 === 'string' ? payload.data_b64 : null;
  if (!sessionId || data === null) return null;
  try {
    const binary = atob(data);
    const bytes = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i);
    return {
      session_id: sessionId,
      pty_seq: num(payload.pty_seq) ?? 0,
      bytes,
      replay: payload.replay === true,
    };
  } catch {
    return null;
  }
}

const outputListeners = new Set<(c: CorePtyOutputChunk) => void>();
export function subscribePtyOutput(cb: (c: CorePtyOutputChunk) => void): () => void {
  outputListeners.add(cb);
  return () => outputListeners.delete(cb);
}
/** Appelé par la connexion monitor pour chaque enveloppe pty.output. */
export function publishPtyOutput(env: CoreEnvelope): void {
  if (env.type !== 'pty.output') return;
  const chunk = decodePtyOutput(env.payload);
  if (chunk && chunk.bytes.length > 0) {
    outputListeners.forEach((cb) => cb(chunk));
  }
}

/* --- Commandes --- */

export function clampPtyDims(cols: number, rows: number): { cols: number; rows: number } {
  const safeCols = Number.isFinite(cols) ? Math.trunc(cols) : 80;
  const safeRows = Number.isFinite(rows) ? Math.trunc(rows) : 24;
  return {
    cols: Math.min(300, Math.max(20, safeCols)),
    rows: Math.min(100, Math.max(5, safeRows)),
  };
}

/** Id de session backend : 8-64 caractères [A-Za-z0-9_-]. */
export function isValidPtySessionId(id: string): boolean {
  return /^[A-Za-z0-9_-]{8,64}$/.test(id);
}

export function newPtySessionId(): string {
  const uuid = typeof crypto !== 'undefined' && 'randomUUID' in crypto
    ? crypto.randomUUID().replace(/-/g, '')
    : `${Date.now().toString(36)}${Math.random().toString(36).slice(2, 12)}`;
  return `dash-${uuid.slice(0, 24)}`;
}

export function encodePtyInput(data: string): string {
  const bytes = new TextEncoder().encode(data);
  let binary = '';
  bytes.forEach((b) => { binary += String.fromCharCode(b); });
  return btoa(binary);
}

export function buildPtyCommand(
  clientId: string,
  type: string,
  payload: Record<string, unknown>,
  commandId: string,
): CoreEnvelope {
  return {
    v: 1, kind: 'command', type, id: commandId,
    ts: new Date().toISOString(), channel: 'pty',
    actor: { client_id: clientId }, payload,
  };
}

/* Store module (même patron que Run/Panel) : publié par la connexion
 * monitor, lu par l'onglet PTY Core. */
let ptyState: CorePtyState = initialCorePtyState;
const ptyListeners = new Set<(s: CorePtyState) => void>();
export function publishCorePtyState(state: CorePtyState): void {
  ptyState = state;
  ptyListeners.forEach((cb) => cb(state));
}
export function getCorePtyState(): CorePtyState { return ptyState; }
export function subscribeCorePty(cb: (s: CorePtyState) => void): () => void {
  ptyListeners.add(cb);
  return () => ptyListeners.delete(cb);
}

/* Transport PTY : enregistré par la connexion monitor vivante (même
 * WSS = connexion contrôleur, sortie unicast reçue ici). */
export interface CorePtyTransport {
  clientId: string;
  apiBase: string;
  token: string;
  /** false si le WSS n'est pas ouvert. */
  sendCommand: (type: string, payload: Record<string, unknown>, commandId: string) => boolean;
}
let transport: CorePtyTransport | null = null;
const transportStack: CorePtyTransport[] = [];
export function registerCorePtyTransport(next: CorePtyTransport): () => void {
  transportStack.push(next);
  transport = next;
  return () => {
    const index = transportStack.indexOf(next);
    if (index >= 0) transportStack.splice(index, 1);
    transport = transportStack[transportStack.length - 1] ?? null;
  };
}
export function getCorePtyTransport(): CorePtyTransport | null { return transport; }
export function sendCorePtyCommand(
  type: string,
  payload: Record<string, unknown>,
  commandId: string,
): boolean {
  return transport ? transport.sendCommand(type, payload, commandId) : false;
}

export interface CorePtySnapshot {
  agentOnline: boolean | null;
  pcBridgeOnline: boolean | null;
  agentClientId: string | null;
  relayFallback: string | null;
  sessions: CorePtySession[];
}

type FetchFn = (url: string, init?: RequestInit) => Promise<Response>;

/**
 * GET /api/v1/pty : rafraîchit agent/sessions à l'activation de
 * l'onglet et avant connexion (aucun polling ; le snapshot WSS
 * n'arrive qu'à l'abonnement initial, l'agent peut mourir ensuite
 * sans événement offline backend).
 */
export async function fetchPtySnapshot(fetchFn?: FetchFn): Promise<CorePtySnapshot> {
  if (!transport) {
    throw new Error('Transport Core indisponible (connexion non provisionnée) : PTY shadow hors ligne.');
  }
  const doFetch = fetchFn ?? fetch;
  let response: Response;
  try {
    response = await doFetch(`${transport.apiBase}/api/v1/pty`, {
      headers: { authorization: `Bearer ${transport.token}` },
    });
  } catch (e) {
    throw new Error(`Eve Core injoignable : ${e instanceof Error ? e.message : 'erreur réseau'}`);
  }
  const body = obj(await response.json().catch(() => null));
  if (!response.ok) {
    throw new Error(
      `${str(body.code) ?? `http_${response.status}`} : ${str(body.message) ?? `HTTP ${response.status}`}`,
    );
  }
  const patch = snapshotPatch(initialCorePtyState, body);
  return {
    agentOnline: patch.agentOnline,
    pcBridgeOnline: patch.pcBridgeOnline,
    agentClientId: patch.agentClientId,
    relayFallback: patch.relayFallback,
    sessions: patch.sessions,
  };
}

/** Applique un snapshot API au store (même forme que pty.snapshot). */
export function applyPtySnapshot(snap: CorePtySnapshot): void {
  publishCorePtyState({
    ...ptyState,
    snapshotReceived: true,
    agentOnline: snap.agentOnline ?? ptyState.agentOnline,
    pcBridgeOnline: snap.pcBridgeOnline ?? ptyState.pcBridgeOnline,
    agentClientId: snap.agentClientId,
    relayFallback: snap.relayFallback ?? ptyState.relayFallback,
    sessions: snap.sessions,
  });
}
