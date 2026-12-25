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
  /** Processus agents 3bis : libre, identite chargee au spawn, skills injectes. */
  free?: boolean;
  identity_loaded?: boolean;
  injected_skills?: string[];
  stage?: string | null;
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


/** Badges famille/sous-categorie d'une carte (3bis.6, Liste et Pyramide). */
export function coreAgentBadges(card: CoreAgentCard): string[] {
  const family = card.family?.trim() || card.category?.trim();
  const sub = card.subcategory?.trim();
  return [...new Set([family, sub].filter((v): v is string => Boolean(v)))];
}

export interface CoreAgentFilters {
  family?: string;
  subcategory?: string;
  status?: string;
  tag?: string;
}

/** Filtres registre 3bis.6 sur la meme source push (zero polling). */
export function filterCoreAgents(
  cards: CoreAgentCard[],
  filters: CoreAgentFilters,
): CoreAgentCard[] {
  return cards.filter((card) => {
    const family = card.family?.trim() || card.category?.trim();
    if (filters.family && family !== filters.family) return false;
    if (filters.subcategory && card.subcategory !== filters.subcategory) return false;
    if (filters.status && card.status !== filters.status) return false;
    if (filters.tag && !(card.tags ?? []).includes(filters.tag)) return false;
    return true;
  });
}

/** Options de filtres presentes dans les cartes recues, triees. */
export function coreAgentFilterOptions(cards: CoreAgentCard[]): {
  families: string[]; subcategories: string[]; statuses: string[]; tags: string[];
} {
  const sorted = (values: Array<string | undefined>) =>
    [...new Set(values.map((v) => v?.trim()).filter((v): v is string => Boolean(v)))]
      .sort((a, b) => a.localeCompare(b, 'fr'));
  return {
    families: sorted(cards.map((c) => c.family?.trim() || c.category)),
    subcategories: sorted(cards.map((c) => c.subcategory)),
    statuses: sorted(cards.map((c) => c.status)),
    tags: sorted(cards.flatMap((c) => c.tags ?? [])),
  };
}

export interface CoreAssignment {
  assignment_id: string;
  agent_id: number;
  job: string;
  task?: string;
  parent_agent_id?: number | null;
  project_id?: string;
  repo_id?: string;
  status: string;
  status_reason?: string;
  started_at: string;
  ended_at: string | null;
  outcome: string | null;
  summary?: string;
}

export interface CoreMemoryEntry {
  kind: string;
  text: string;
  project_id?: string;
  repo_id?: string;
  ts: string;
}

export interface CoreAgentsState {
  seqHead: number;
  cards: CoreAgentCard[];
  /** Historique borné Core (snapshot + delta) : compteurs jour + journal. */
  assignments: CoreAssignment[];
  memory: Record<string, CoreMemoryEntry[]>;
  connected: boolean;
  tls: string | null;
  writePolicy: string | null;
  lastError: string | null;
}

export const initialCoreAgentsState: CoreAgentsState = {
  seqHead: 0,
  cards: [],
  assignments: [],
  memory: {},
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
      return {
        ...state,
        seqHead: seq,
        cards: [...cards].sort((a, b) => a.agent_id - b.agent_id),
        assignments: (env.payload.assignments as CoreAssignment[]) ?? state.assignments,
        memory: (env.payload.memory as Record<string, CoreMemoryEntry[]>) ?? state.memory,
      };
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
      const assignment = env.payload.assignment as CoreAssignment | undefined;
      const assignments = assignment?.assignment_id
        ? state.assignments.some((a) => a.assignment_id === assignment.assignment_id)
          ? state.assignments.map((a) => (a.assignment_id === assignment.assignment_id ? assignment : a))
          : [...state.assignments, assignment].slice(-500)
        : state.assignments;
      const memoryEntries = env.payload.memory as CoreMemoryEntry[] | undefined;
      const memory = memoryEntries
        ? { ...state.memory, [String(card.agent_id)]: memoryEntries }
        : state.memory;
      return { ...state, seqHead: seq, cards, assignments, memory };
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

/** Ordre pyramidal des familles du registre final (inconnues ensuite, alpha). */
const CORE_FAMILY_ORDER = ['direction', 'coordinateurs', 'superviseurs', 'workers', 'reviewers', 'testeurs'];

export interface CoreRegistrySubgroup {
  key: string;
  label: string;
  cards: CoreAgentCard[];
  active: number;
  free: number;
}

export interface CoreRegistryGroup {
  key: string;
  family: string;
  total: number;
  active: number;
  free: number;
  subgroups: CoreRegistrySubgroup[];
}

/**
 * Pyramide du registre permanent : famille -> sous-catégorie (ou rôle) ->
 * identités, toutes affichées même sans affectation (état « Libre »
 * honnête, ID permanent). Les affectations actives restent sur la carte
 * (statut, job, parent). Archivées exclues (visibles en Liste).
 * Complète buildCoreTree (plans actifs de la Vue d'ensemble), qui reste
 * vide sans affectation par construction.
 */
export function buildCoreRegistryPyramid(cards: CoreAgentCard[]): CoreRegistryGroup[] {
  const visible = cards.filter((c) => !c.archived);
  const byFamily = new Map<string, Map<string, CoreAgentCard[]>>();
  for (const card of visible) {
    const family = card.family?.trim() || card.category?.trim() || card.role;
    const sub = card.subcategory?.trim() || card.role;
    if (!byFamily.has(family)) byFamily.set(family, new Map());
    const subs = byFamily.get(family)!;
    if (!subs.has(sub)) subs.set(sub, []);
    subs.get(sub)!.push(card);
  }
  const familyRank = (f: string) => {
    const i = CORE_FAMILY_ORDER.indexOf(f);
    return i === -1 ? CORE_FAMILY_ORDER.length : i;
  };
  return [...byFamily.entries()]
    .sort(([a], [b]) => familyRank(a) - familyRank(b) || a.localeCompare(b, 'fr'))
    .map(([family, subs]) => {
      const subgroups = [...subs.entries()]
        .sort(([a], [b]) => a.localeCompare(b, 'fr'))
        .map(([label, list]) => {
          const sorted = [...list].sort((x, y) => x.agent_id - y.agent_id);
          const active = sorted.filter((c) => c.status !== 'idle').length;
          return {
            key: `${family}/${label}`,
            label,
            cards: sorted,
            active,
            free: sorted.length - active,
          };
        });
      const total = subgroups.reduce((n, s) => n + s.cards.length, 0);
      const active = subgroups.reduce((n, s) => n + s.active, 0);
      return { key: family, family, total, active, free: total - active, subgroups };
    });
}

/** Normalisation recherche : minuscules, accents retirés (Théo = theo). */
export function normalizeCoreSearch(text: string): string {
  return text
    .normalize('NFD')
    .replace(/[\u0300-\u036f]/g, '')
    .toLowerCase();
}

/**
 * Texte indexé d'une identité pour la recherche globale : nom, ID
 * permanent (« 19 », « id 19 »), rôle, famille, sous-catégorie,
 * spécialité, tags, skills (tous modes), statut/libre, job/tâche,
 * parent, projet/repo.
 */
export function coreAgentSearchText(card: CoreAgentCard): string {
  const sk = card.skills;
  const parts: Array<string | number | null | undefined> = [
    card.agent_id,
    `id ${card.agent_id}`,
    card.name,
    card.role,
    card.category,
    card.family,
    card.subcategory,
    card.specialty,
    ...(card.tags ?? []),
    ...(sk?.model_invoked ?? []),
    ...(sk?.manual_named ?? []),
    ...(sk?.user_invoked_on_mathieux_demand ?? []),
    ...(sk?.core_socle ?? []),
    ...(card.injected_skills ?? []),
    sk?.transversal_access,
    card.status,
    card.status === 'idle' ? 'libre' : 'affectation active',
    card.job,
    card.task,
    card.parent ? `${card.parent.name} id ${card.parent.agent_id}` : null,
    card.project_id,
    card.repo_id,
    card.directory,
  ];
  return normalizeCoreSearch(parts.filter((p) => p !== null && p !== undefined && p !== '').join(' '));
}

/** Tous les mots de la requête doivent matcher (ET), accents ignorés. */
export function matchesCoreAgent(card: CoreAgentCard, query: string): boolean {
  const tokens = normalizeCoreSearch(query).split(/\s+/).filter(Boolean);
  if (!tokens.length) return true;
  const haystack = coreAgentSearchText(card);
  return tokens.every((t) => haystack.includes(t));
}

export function searchCoreAgents(cards: CoreAgentCard[], query: string): CoreAgentCard[] {
  return cards.filter((c) => !c.archived && matchesCoreAgent(c, query));
}

/**
 * Store module du registre Core (même patron que nav-target) : les
 * connexions existantes (sidebar toujours montée, Vue d'ensemble,
 * Sous-Agents) publient leurs cartes ; la recherche globale de l'en-tête
 * les indexe sans ouvrir de connexion supplémentaire.
 */
let registryCards: CoreAgentCard[] = [];
const registryListeners = new Set<(cards: CoreAgentCard[]) => void>();

export function publishCoreRegistryCards(cards: CoreAgentCard[]): void {
  registryCards = cards;
  registryListeners.forEach((cb) => cb(cards));
}

export function getCoreRegistryCards(): CoreAgentCard[] {
  return registryCards;
}

export function subscribeCoreRegistry(cb: (cards: CoreAgentCard[]) => void): () => void {
  registryListeners.add(cb);
  return () => registryListeners.delete(cb);
}

/** Jour calendaire Europe/Paris d'un instant (spec R2). */
export function parisDayKey(ms: number): string {
  return new Intl.DateTimeFormat('fr-CA', {
    timeZone: 'Europe/Paris', year: 'numeric', month: '2-digit', day: '2-digit',
  }).format(new Date(ms));
}

export interface CoreAgentCounters {
  running: number;
  blocked: number;
  doneToday: number;
  failedToday: number;
  avgDoneSec: number | null;
}

/**
 * Compteurs accueil depuis Core seul : en cours/bloqués vivants (cartes),
 * terminés/échecs du jour Paris et durée moyenne (historique assignments).
 */
export function coreAgentCounters(
  cards: CoreAgentCard[],
  assignments: CoreAssignment[],
  nowMs: number,
): CoreAgentCounters {
  const today = parisDayKey(nowMs);
  const endedToday = assignments.filter(
    (a) => a.ended_at && parisDayKey(Date.parse(a.ended_at)) === today,
  );
  const done = endedToday.filter((a) => a.outcome === 'done');
  const durations = done
    .map((a) => (Date.parse(a.ended_at!) - Date.parse(a.started_at)) / 1000)
    .filter((d) => Number.isFinite(d) && d >= 0);
  return {
    running: cards.filter((c) => c.status === 'running' && !c.archived).length,
    blocked: cards.filter((c) => c.status === 'blocked' && !c.archived).length,
    doneToday: done.length,
    failedToday: endedToday.filter((a) => a.outcome === 'failed').length,
    avgDoneSec: durations.length
      ? durations.reduce((sum, d) => sum + d, 0) / durations.length
      : null,
  };
}

/** Agents bloqués vivants Core, dédupliqués par identité (spec R3). */
export function blockedCoreAgents(cards: CoreAgentCard[]): CoreAgentCard[] {
  const seen = new Set<number>();
  return cards.filter((c) => {
    if (c.status !== 'blocked' || c.archived || seen.has(c.agent_id)) return false;
    seen.add(c.agent_id);
    return true;
  });
}

export interface CoreJournalEntry {
  ts: string;
  kind: string;
  text: string;
}

/**
 * Journal réel d'un agent (point 15, spec R5) : historique assignments
 * Core + entrées mémoire du registre, même ID permanent que la carte,
 * ordre chronologique. Aucune entrée fictive : vide = liste vide.
 */
export function agentJournal(
  agentId: number,
  assignments: CoreAssignment[],
  memory: Record<string, CoreMemoryEntry[]>,
): CoreJournalEntry[] {
  const entries: CoreJournalEntry[] = [];
  for (const a of assignments.filter((x) => x.agent_id === agentId)) {
    entries.push({
      ts: a.started_at,
      kind: 'assign',
      text: `Affectation : ${a.job}${a.project_id ? ` (${a.project_id})` : ''}`,
    });
    if (a.ended_at) {
      entries.push({
        ts: a.ended_at,
        kind: a.outcome ?? a.status,
        text: `Issue ${a.outcome ?? a.status} : ${a.job}${a.summary ? ` — ${a.summary}` : ''}`,
      });
    } else if (a.status_reason) {
      entries.push({
        ts: a.started_at,
        kind: a.status,
        text: `Statut ${a.status} : ${a.status_reason}`,
      });
    }
  }
  for (const m of memory[String(agentId)] ?? []) {
    entries.push({ ts: m.ts, kind: m.kind, text: m.text });
  }
  return entries.sort((a, b) => Date.parse(a.ts) - Date.parse(b.ts));
}

let agentsState: CoreAgentsState = initialCoreAgentsState;
const agentsStateListeners = new Set<(s: CoreAgentsState) => void>();

/** Publieur unique (R1) : seul le singleton monitor appelle ceci. */
export function publishCoreAgentsState(state: CoreAgentsState): void {
  agentsState = state;
  agentsStateListeners.forEach((cb) => cb(state));
  publishCoreRegistryCards(state.cards);
}

export function getCoreAgentsState(): CoreAgentsState {
  return agentsState;
}

export function subscribeCoreAgentsState(cb: (s: CoreAgentsState) => void): () => void {
  agentsStateListeners.add(cb);
  return () => agentsStateListeners.delete(cb);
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

export interface RegistrySkill {
  name: string;
  /** Modes d'invocation présents dans le registre, ordre stable. */
  modes: string[];
  /** Nombre d'identités du registre portant ce skill. */
  agents: number;
}

const SKILL_MODES: Array<[keyof CoreAgentSkills, string]> = [
  ['core_socle', 'socle'],
  ['model_invoked', 'model'],
  ['manual_named', 'manuel'],
  ['user_invoked_on_mathieux_demand', 'Mathieux'],
];

/**
 * Skills réels du registre Core (point 3.2) : union dédupliquée des
 * skills des cartes du registre (93 au registre 61 du 25/12/2026),
 * jamais une liste template. Tri alphabétique stable.
 */
export function registrySkills(cards: CoreAgentCard[]): RegistrySkill[] {
  const byName = new Map<string, { modes: Set<string>; agents: Set<number> }>();
  for (const card of cards) {
    if (!card.skills) continue;
    for (const [key, label] of SKILL_MODES) {
      const list = card.skills[key];
      if (!Array.isArray(list)) continue;
      for (const name of list) {
        if (typeof name !== 'string' || !name.trim()) continue;
        let entry = byName.get(name);
        if (!entry) {
          entry = { modes: new Set(), agents: new Set() };
          byName.set(name, entry);
        }
        entry.modes.add(label);
        entry.agents.add(card.agent_id);
      }
    }
  }
  return [...byName.entries()]
    .map(([name, e]) => ({
      name,
      modes: SKILL_MODES.map(([, label]) => label).filter((label) => e.modes.has(label)),
      agents: e.agents.size,
    }))
    .sort((a, b) => a.name.localeCompare(b.name));
}
