/**
 * Seam unique frontend <-> backend Eve (plan transposition, points 1.2 à 1.4).
 * Les sections ne connaissent que `EveClient`. Deux adapters :
 * - mock : données fictives du template Mix (hors Tauri, ou fallback étiqueté) ;
 *   PTY / Eve Run / chat y refusent honnêtement (aucun faux réel) ;
 * - Tauri IPC : commandes Rust `get_agents`, `pty_*` (proxy relay, token
 *   côté Rust jamais exposé ici), `eve_run_*` (enqueue file-queue, executor
 *   v5 seul claim) et `chat_*` (client Eve Chat, token côté Rust).
 * Sections encore mock derrière ce seam : Monitoring, Plans, Panneau et
 * l'historique Eve Run du template (étiquetage fictif conservé).
 */
import type { Agent, AgentStatus, ChatMessage } from '../data';

/** Import paresseux : le test Node du mapping charge ce module sans Vite. */
async function mockAgents(): Promise<Agent[]> {
  return (await import('../data')).agents;
}

/** Forme brute renvoyée par la commande Rust `get_agents` (miroir du status.json v5). */
export interface RawAgent {
  name: string;
  task: string;
  status: string;
  started_at: string | null;
  progress: string;
  kind: string;
  parent: string | null;
  command: string | null;
  worktree: string | null;
  branch: string | null;
  exit_code: number | null;
  duration_s: number | null;
  ssh_id: string | null;
  machine: string | null;
}

export interface AgentsSnapshot {
  generated_at: string | null;
  source_path: string;
  agents: RawAgent[];
}

export type AgentsSource = 'reel' | 'mock' | 'fallback';

export interface AgentsResult {
  agents: Agent[];
  source: AgentsSource;
  /** Libellé honnête affiché dans la section Sous-Agents. */
  detail: string;
}

export type PtyStateName = 'connecting' | 'waiting' | 'connected' | 'closed' | 'error';

/** Événement `pty-event` émis par le proxy Rust (jamais de token dedans). */
export interface PtyEvent {
  generation: number;
  kind: 'status' | 'output';
  state: PtyStateName | null;
  detail: string | null;
  code: number | null;
  data_b64: string | null;
}

/** Message chat brut renvoyé par Rust (miroir des enveloppes Eve Chat). */
export interface ChatWireMessage {
  id: string;
  from_eve: boolean;
  from: string;
  ts: string | null;
  text: string;
}

export type ChatStateName = 'connected' | 'disconnected' | 'error';

/** Événement `chat-event` émis par le client Rust (jamais de token dedans). */
export interface ChatEvent {
  generation: number;
  kind: 'status' | 'history' | 'msg' | 'presence' | 'typing' | 'send_ok' | 'send_failed';
  state: ChatStateName | null;
  detail: string | null;
  messages: ChatWireMessage[] | null;
  message: ChatWireMessage | null;
  eve: boolean | null;
  client: boolean | null;
  id: string | null;
}

export interface EveRunEnqueued {
  id: string;
  ts: string;
  cmd: string;
  lane: string;
}

export interface EveRunResult {
  id: string;
  state: 'pending' | 'done';
  exit_code: number | null;
  output: string;
  output_truncated: boolean;
  meta: Record<string, unknown> | null;
  pickup_ms: number | null;
}

export interface EveRunHistoryEntry {
  id: string;
  ts: string | null;
  cmd: string;
  state: 'pending' | 'done';
  exit_code: number | null;
  output: string;
  pickup_ms: number | null;
}

export interface EveClient {
  getAgents(): Promise<AgentsResult>;
  /** Ouvre le PTY via le proxy Rust ; retourne la génération des événements. */
  ptyConnect(cols: number, rows: number, onEvent: (e: PtyEvent) => void): Promise<number>;
  ptyWrite(data: string): Promise<void>;
  ptyResize(cols: number, rows: number): Promise<void>;
  ptyDisconnect(): Promise<void>;
  /** Enqueue réel dans la file Eve Run (executor v5 seul claim). */
  eveRunEnqueue(cmd: string): Promise<EveRunEnqueued>;
  eveRunResult(id: string): Promise<EveRunResult>;
  eveRunHistory(limit: number): Promise<EveRunHistoryEntry[]>;
  /** Connecte le chat réel (reconnexion auto côté Rust). */
  chatConnect(onEvent: (e: ChatEvent) => void): Promise<number>;
  chatSend(text: string): Promise<string>;
  chatTyping(): Promise<void>;
  chatDisconnect(): Promise<void>;
}

/** Mapping pur message chat réel -> type ChatMessage du template. */
export function mapChatMessage(wire: ChatWireMessage): ChatMessage {
  const date = wire.ts ? new Date(wire.ts) : null;
  const valid = date && !Number.isNaN(date.getTime()) ? date : null;
  return {
    id: wire.id,
    author: wire.from_eve ? 'Eve' : 'Mathieux',
    text: wire.text,
    time: valid
      ? valid.toLocaleTimeString('fr-FR', { hour: '2-digit', minute: '2-digit' })
      : '-',
  };
}

/** Libellé pickup mesuré par l'executor (start - enqueue du .meta). */
export function formatPickup(pickupMs: number | null): string {
  if (pickupMs === null) return 'pickup non mesuré';
  if (pickupMs < 1000) return `pickup ${pickupMs} ms`;
  return `pickup ${(pickupMs / 1000).toFixed(1).replace('.', ',')} s`;
}

const STATUSES: AgentStatus[] = ['running', 'done', 'failed', 'blocked'];

/**
 * Mapping pur statut réel -> type Agent du template (look inchangé).
 * Aucune valeur inventée sans trace : progression lue dans le texte `progress`
 * si un pourcentage y figure (100 si terminé, 0 sinon), champs absents = « — »,
 * statut inconnu = « blocked » avec le statut brut dans la dernière étape.
 */
export function mapRawAgent(raw: RawAgent, index: number, now: Date = new Date()): Agent {
  const known = STATUSES.includes(raw.status as AgentStatus);
  const status: AgentStatus = known ? (raw.status as AgentStatus) : 'blocked';
  const pct = raw.progress.match(/(\d{1,3})\s*%/);
  const progress = pct ? Math.min(100, Number(pct[1])) : status === 'done' ? 100 : 0;
  const startedDate = raw.started_at ? new Date(raw.started_at) : null;
  const validStart = startedDate && !Number.isNaN(startedDate.getTime()) ? startedDate : null;
  const durationSec = raw.duration_s
    ?? (validStart ? Math.max(0, Math.round((now.getTime() - validStart.getTime()) / 1000)) : 0);
  const lastStep = raw.progress
    || (known ? raw.task : `Statut inconnu dans le fichier réel : « ${raw.status} »`);
  return {
    id: raw.ssh_id ?? `${raw.name}#${raw.started_at ?? index}`,
    name: raw.name,
    task: raw.task || raw.command || '—',
    status,
    progress,
    durationSec,
    worktree: raw.worktree ?? '—',
    branch: raw.branch ?? '—',
    parent: raw.parent ?? '—',
    lastStep: known ? lastStep : `${lastStep} (statut brut : ${raw.status})`,
    started: validStart
      ? validStart.toLocaleTimeString('fr-FR', { hour: '2-digit', minute: '2-digit' })
      : '—',
  };
}

const MOCK_REFUSAL = 'Indisponible hors de l\'exe Eve Dashboard : aucun backend réel '
  + 'dans le navigateur (mock du template, aucun token demandé ni stocké).';

export const mockClient: EveClient = {
  async getAgents(): Promise<AgentsResult> {
    return {
      agents: await mockAgents(),
      source: 'mock',
      detail: 'Données fictives du template (mock) : aucune connexion au statut réel.',
    };
  },
  async ptyConnect(): Promise<number> { throw new Error(MOCK_REFUSAL); },
  async ptyWrite(): Promise<void> { throw new Error(MOCK_REFUSAL); },
  async ptyResize(): Promise<void> { throw new Error(MOCK_REFUSAL); },
  async ptyDisconnect(): Promise<void> { /* rien à fermer en mock */ },
  async eveRunEnqueue(): Promise<EveRunEnqueued> { throw new Error(MOCK_REFUSAL); },
  async eveRunResult(): Promise<EveRunResult> { throw new Error(MOCK_REFUSAL); },
  async eveRunHistory(): Promise<EveRunHistoryEntry[]> { throw new Error(MOCK_REFUSAL); },
  async chatConnect(): Promise<number> { throw new Error(MOCK_REFUSAL); },
  async chatSend(): Promise<string> { throw new Error(MOCK_REFUSAL); },
  async chatTyping(): Promise<void> { /* frappe simulée : rien à signaler */ },
  async chatDisconnect(): Promise<void> { /* rien à fermer en mock */ },
};

export const tauriClient: EveClient = {
  async getAgents(): Promise<AgentsResult> {
    try {
      const { invoke } = await import('@tauri-apps/api/core');
      const snap = await invoke<AgentsSnapshot>('get_agents');
      const now = new Date();
      return {
        agents: snap.agents.map((a, i) => mapRawAgent(a, i, now)),
        source: 'reel',
        detail: `Données réelles : ${snap.source_path}`
          + (snap.generated_at ? ` (généré à ${new Date(snap.generated_at).toLocaleTimeString('fr-FR')})` : ''),
      };
    } catch (e) {
      // Fallback honnête : mock affiché, mais étiqueté comme tel avec la cause.
      return {
        agents: await mockAgents(),
        source: 'fallback',
        detail: `Statut réel illisible (${String(e)}) : données fictives du template affichées en repli.`,
      };
    }
  },
  async ptyConnect(cols, rows, onEvent) {
    return connectWithEvents<PtyEvent>('pty-event', 'pty_connect', { cols, rows }, onEvent, 'pty');
  },
  async ptyWrite(data) { await invokeCmd('pty_write', { data }); },
  async ptyResize(cols, rows) { await invokeCmd('pty_resize', { cols, rows }); },
  async ptyDisconnect() {
    try { await invokeCmd('pty_disconnect'); } finally { clearListener('pty'); }
  },
  async eveRunEnqueue(cmd) { return invokeCmd<EveRunEnqueued>('eve_run_enqueue', { cmd }); },
  async eveRunResult(id) { return invokeCmd<EveRunResult>('eve_run_result', { id }); },
  async eveRunHistory(limit) { return invokeCmd<EveRunHistoryEntry[]>('eve_run_history', { limit }); },
  async chatConnect(onEvent) {
    return connectWithEvents<ChatEvent>('chat-event', 'chat_connect', undefined, onEvent, 'chat');
  },
  async chatSend(text) { return invokeCmd<string>('chat_send', { text }); },
  async chatTyping() { await invokeCmd('chat_typing'); },
  async chatDisconnect() {
    try { await invokeCmd('chat_disconnect'); } finally { clearListener('chat'); }
  },
};

async function invokeCmd<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  const { invoke } = await import('@tauri-apps/api/core');
  return invoke<T>(cmd, args);
}

/**
 * Écoute d'événements Tauri avec génération : le listener est posé AVANT
 * l'invoke de connexion (aucun événement perdu), les événements arrivés
 * avant le retour de génération sont rejoués filtrés, les générations
 * périmées sont ignorées. Un seul listener par canal (pty/chat).
 */
const listeners: Record<'pty' | 'chat', (() => void) | null> = { pty: null, chat: null };

function clearListener(channel: 'pty' | 'chat'): void {
  listeners[channel]?.();
  listeners[channel] = null;
}

async function connectWithEvents<E extends { generation: number }>(
  eventName: string,
  command: string,
  args: Record<string, unknown> | undefined,
  onEvent: (e: E) => void,
  channel: 'pty' | 'chat',
): Promise<number> {
  clearListener(channel);
  const { listen } = await import('@tauri-apps/api/event');
  let generation: number | null = null;
  const buffered: E[] = [];
  const unlisten = await listen<E>(eventName, (event) => {
    if (generation === null) buffered.push(event.payload);
    else if (event.payload.generation === generation) onEvent(event.payload);
  });
  listeners[channel] = unlisten;
  try {
    generation = await invokeCmd<number>(command, args);
  } catch (e) {
    clearListener(channel);
    throw e;
  }
  for (const event of buffered) {
    if (event.generation === generation) onEvent(event);
  }
  return generation;
}

/** Détection Tauri v2 : le runtime injecte __TAURI_INTERNALS__ dans la webview. */
export function isTauri(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

export const eveClient: EveClient = isTauri() ? tauriClient : mockClient;
