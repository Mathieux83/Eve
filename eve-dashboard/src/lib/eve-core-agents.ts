/**
 * Client push Eve Core registre (étape 2) : même source pour Liste et Pyramide.
 * Snapshot agents.snapshot + deltas agents.* (carte complète), reducer pur testé.
 * Lecture seule côté dashboard ; aucun token stocké dans le code : l'appelant
 * fournit le jeton (localStorage de l'appareil ou VITE_EVE_CORE_TOKEN en dev).
 * Écritures : jamais depuis le dashboard/tailnet tant que le certificat
 * Tailscale est absent — Core refuse, ce client n'envoie que hello/heartbeat/resync.
 */
import type { CoreEnvelope } from './eve-core-shadow';

export type CoreAgentStatus = 'running' | 'blocked' | 'failed' | 'done' | 'idle';

export interface CoreAgentSkills {
  model_invoked?: string[];
  manual_named?: string[];
  user_invoked_on_mathieux_demand?: string[];
  /** Socle Eve ID 0 + accès transversal selon chantier (registre 61). */
  core_socle?: string[];
  transversal_access?: string;
  user_invoked_condition?: string;
}

export interface CoreAgentCard {
  agent_id: number;
  name: string;
  role: string;
  category: string;
  /** Registre final 61 (optionnels : cartes héritées 51 sans métadonnées). */
  family?: string;
  subcategory?: string;
  specialty?: string;
  tags?: string[];
  skills?: CoreAgentSkills;
  directory?: string;
  archived: boolean;
  parent: { agent_id: number; name: string; kind: string } | null;
  job: string | null;
  task: string | null;
  task_id: string | null;
  status: CoreAgentStatus;
  status_reason: string;
  /** Officielle calculée par Core (points prouvés), entier ou null (« — »). */
  progress_official_pct: number | null;
  progress_own_pct: number | null;
  /** Estimation déclarée séparée, 0-99, jamais agrégée. */
  progress_estimate_pct: number | null;
  progress_estimate_label: string | null;
  points_proven_weight: number;
  points_total_weight: number;
  validated: boolean;
  frozen: boolean;
  started_at: string | null;
  project_id: string | null;
  repo_id: string | null;
  sub_workers: Array<{ agent_id: number; name: string; status: string }>;
  sub_worker_count: number;
}

/**
 * Ligne métadonnées 61 : rôle · famille/sous-catégorie · spécialité ·
 * tags · skills résumé (comptes par mode d'invocation). Carte héritée
 * sans métadonnées : rôle seul.
 */
export function coreAgentMetaLine(card: CoreAgentCard): string {
  const parts: string[] = [card.role];
  const family = card.family?.trim();
  const sub = card.subcategory?.trim();
  if (family) parts.push(sub && sub !== family ? `${family}/${sub}` : family);
  else if (sub) parts.push(sub);
  if (card.specialty?.trim()) parts.push(card.specialty.trim());
  if (card.tags?.length) parts.push(card.tags.join(', '));
  const sk = card.skills;
  if (sk) {
    const bits: string[] = [];
    if (sk.core_socle?.length) bits.push(`socle ${sk.core_socle.length}`);
    if (sk.model_invoked?.length) bits.push(`${sk.model_invoked.length} model`);
    if (sk.manual_named?.length) bits.push(`${sk.manual_named.length} manuel${sk.manual_named.length > 1 ? 's' : ''}`);
    if (sk.user_invoked_on_mathieux_demand?.length) {
      bits.push(`${sk.user_invoked_on_mathieux_demand.length} Mathieux`);
    }
    if (bits.length) parts.push(`skills ${bits.join(' · ')}`);
  }
  return parts.join(' · ');
}

export interface CoreAgentsState {
  seqHead: number;
  cards: CoreAgentCard[];
  connected: boolean;
  tls: string | null;
  writePolicy: string | null;
  lastError: string | null;
}

export const initialCoreAgentsState: CoreAgentsState = {
  seqHead: 0,
  cards: [],
  connected: false,
  tls: null,
  writePolicy: null,
  lastError: null,
};

/** Reducer snapshot + delta partagé Liste/Pyramide : mise à jour en place par ID. */
export function reduceCoreAgents(state: CoreAgentsState, env: CoreEnvelope): CoreAgentsState {
  const seq = typeof env.seq === 'number' ? Math.max(state.seqHead, env.seq) : state.seqHead;
  switch (env.type) {
    case 'sys.welcome':
      return {
        ...state,
        connected: true,
        seqHead: typeof env.payload.seq_head === 'number' ? env.payload.seq_head : seq,
        tls: typeof env.payload.tls === 'string' ? env.payload.tls : state.tls,
        writePolicy:
          typeof env.payload.write_policy === 'string' ? env.payload.write_policy : state.writePolicy,
        lastError: null,
      };
    case 'agents.snapshot': {
      const cards = (env.payload.agents as CoreAgentCard[]) ?? [];
      return { ...state, seqHead: seq, cards: [...cards].sort((a, b) => a.agent_id - b.agent_id) };
    }
    case 'agents.created':
    case 'agents.updated':
    case 'agents.assigned':
    case 'agents.progress_changed':
    case 'agents.status_changed':
    case 'agents.archived':
    case 'agents.unassigned':
    case 'agents.orphan_detected': {
      const card = env.payload.card as CoreAgentCard | undefined;
      if (!card) return { ...state, seqHead: seq };
      const exists = state.cards.some((c) => c.agent_id === card.agent_id);
      const cards = exists
        ? state.cards.map((c) => (c.agent_id === card.agent_id ? card : c))
        : [...state.cards, card].sort((a, b) => a.agent_id - b.agent_id);
      return { ...state, seqHead: seq, cards };
    }
    case 'sys.resync_required':
      return { ...state, lastError: 'resync_required : snapshot demandé à Core' };
    case 'sys.slow_consumer':
      return { ...state, connected: false, lastError: 'slow_consumer : reconnexion + resync' };
    case 'sys.error': {
      const code = typeof env.payload.code === 'string' ? env.payload.code : 'internal';
      return { ...state, lastError: code };
    }
    default:
      return { ...state, seqHead: seq };
  }
}

export interface CoreTreeNode {
  card: CoreAgentCard;
  children: CoreTreeNode[];
}

/**
 * Pyramide depuis les mêmes cartes : racines = affectés sans parent affecté
 * (ou Eve ID 0 si affectée), enfants via parent.agent_id. Les identités
 * inactives restent dans la Liste, pas dans la Pyramide des plans actifs.
 */
export function buildCoreTree(cards: CoreAgentCard[]): CoreTreeNode[] {
  const active = cards.filter((c) => c.status !== 'idle' && !c.archived);
  const byId = new Map(active.map((c) => [c.agent_id, c]));
  const nodes = new Map<number, CoreTreeNode>(active.map((c) => [c.agent_id, { card: c, children: [] }]));
  const roots: CoreTreeNode[] = [];
  for (const card of active) {
    const node = nodes.get(card.agent_id)!;
    const parentId = card.parent?.agent_id;
    if (parentId !== undefined && parentId !== null && byId.has(parentId) && parentId !== card.agent_id) {
      nodes.get(parentId)!.children.push(node);
    } else {
      roots.push(node);
    }
  }
  const sortTree = (list: CoreTreeNode[]) => {
    list.sort((a, b) => a.card.agent_id - b.card.agent_id);
    list.forEach((n) => sortTree(n.children));
  };
  sortTree(roots);
  return roots;
}

export function buildAgentsHello(clientId: string, token: string, lastSeq: number): CoreEnvelope {
  return {
    v: 1,
    kind: 'control',
    type: 'sys.hello',
    id: `hello-${Date.now()}`,
    ts: new Date().toISOString(),
    channel: 'sys',
    actor: { client_id: clientId },
    payload: {
      protocol_versions: [1],
      client_id: clientId,
      client_kind: 'dashboard-pc',
      last_seq: lastSeq,
      token,
      channels: ['sys', 'agents'],
    },
  };
}

export interface CoreAgentsConnection {
  close(): void;
  resync(): void;
}

/** Connexion push unique (pas de polling) ; reconnexion = nouvel appel avec le dernier seq. */
export function connectCoreAgents(
  url: string,
  clientId: string,
  token: string,
  lastSeq: number,
  onState: (s: CoreAgentsState) => void,
): CoreAgentsConnection {
  let state: CoreAgentsState = { ...initialCoreAgentsState, seqHead: lastSeq };
  const ws = new WebSocket(url);
  ws.onopen = () => ws.send(JSON.stringify(buildAgentsHello(clientId, token, lastSeq)));
  ws.onmessage = (event) => {
    try {
      const env = JSON.parse(String(event.data)) as CoreEnvelope;
      state = reduceCoreAgents(state, env);
      if (env.type === 'sys.heartbeat') {
        ws.send(JSON.stringify({
          v: 1, kind: 'control', type: 'sys.heartbeat', id: `hb-${Date.now()}`,
          ts: new Date().toISOString(), channel: 'sys',
          actor: { client_id: clientId }, payload: {},
        }));
      }
      if (env.type === 'sys.resync_required') {
        ws.send(JSON.stringify({
          v: 1, kind: 'control', type: 'sys.resync', id: `resync-${Date.now()}`,
          ts: new Date().toISOString(), channel: 'sys',
          actor: { client_id: clientId },
          payload: { channel: 'agents', since_seq: 0 },
        }));
      }
      onState(state);
    } catch {
      state = { ...state, lastError: 'enveloppe illisible' };
      onState(state);
    }
  };
  ws.onclose = () => {
    state = { ...state, connected: false };
    onState(state);
  };
  ws.onerror = () => {
    state = { ...state, connected: false, lastError: 'connexion Eve Core échouée (port 2027 ?)' };
    onState(state);
  };
  return {
    close: () => ws.close(),
    resync: () => {
      if (ws.readyState === WebSocket.OPEN) {
        ws.send(JSON.stringify({
          v: 1, kind: 'control', type: 'sys.resync', id: `resync-${Date.now()}`,
          ts: new Date().toISOString(), channel: 'sys',
          actor: { client_id: clientId },
          payload: { channel: 'agents', since_seq: 0 },
        }));
      }
    },
  };
}
