/**
 * Eve Run branché Eve Core shadow (étape 7, UI Jade).
 * Contrat backend Owen 717f0db : canal WSS `run` (run.snapshot 50
 * derniers, run.queued/deferred/started/output/finished/cancelled),
 * API POST /api/v1/run/commands (run.submit|run.cancel|run.get|run.list),
 * health run{bridge_online,queued,running}. Shadow strict : executor
 * Core shadow + pont session, bascule préparée non appliquée, executor
 * v5 prod intacte et jamais fermée. Commande/sortie affichées rédigées
 * uniquement (cmd_redacted du backend). Jeton en mémoire seulement
 * (transport enregistré par la connexion monitor existante).
 */
import type { CoreEnvelope } from './eve-core-shadow.ts';

export type RunStatus =
  | 'queued' | 'running' | 'finished' | 'failed'
  | 'cancelled' | 'timeout' | 'interrupted';

export interface CoreRun {
  id: string;
  cmd_redacted: string;
  cwd: string | null;
  lane: string | null;
  tags: string[];
  heavy: boolean;
  gh: boolean;
  git_keys: string[];
  status: RunStatus;
  exit_code: number | null;
  submitted_by: string;
  submitted_at: string | null;
  started_at: string | null;
  finished_at: string | null;
  timeout_s: number | null;
  deferred_reason: string | null;
  dispatched: boolean;
  cancel_requested: boolean;
  /** Sortie rédigée accumulée (output_tail snapshot + chunks live). */
  output: string;
  output_truncated: boolean;
  shadow: true;
}

export interface CoreRunState {
  connected: boolean;
  /** null = pas encore de welcome ; false = canal run refusé (scope). */
  subscribed: boolean | null;
  snapshotReceived: boolean;
  /** null = inconnu (pas de snapshot) : jamais inventé. */
  bridgeOnline: boolean | null;
  bridgePid: number | null;
  lanes: number | null;
  executor: string | null;
  v5Executor: string | null;
  runs: CoreRun[];
  lastError: string | null;
  seqHead: number;
}

export const initialCoreRunState: CoreRunState = {
  connected: false,
  subscribed: null,
  snapshotReceived: false,
  bridgeOnline: null,
  bridgePid: null,
  lanes: null,
  executor: null,
  v5Executor: null,
  runs: [],
  lastError: null,
  seqHead: 0,
};

type Obj = Record<string, unknown>;
const obj = (v: unknown): Obj => (v && typeof v === 'object' ? (v as Obj) : {});
const str = (v: unknown): string | null => (typeof v === 'string' && v ? v : null);
const num = (v: unknown): number | null =>
  typeof v === 'number' && Number.isFinite(v) ? v : null;
const strs = (v: unknown): string[] =>
  Array.isArray(v) ? v.filter((x): x is string => typeof x === 'string') : [];

const STATUSES: RunStatus[] = [
  'queued', 'running', 'finished', 'failed', 'cancelled', 'timeout', 'interrupted',
];

export function parseCoreRun(raw: unknown, previous?: CoreRun): CoreRun | null {
  const o = obj(raw);
  const id = str(o.id);
  if (!id) return null;
  const status = STATUSES.includes(o.status as RunStatus)
    ? (o.status as RunStatus)
    : 'queued';
  const tail = typeof o.output_tail === 'string' ? o.output_tail
    : typeof o.output === 'string' ? o.output : '';
  // Le tail snapshot est borné (4096 car.) : garder la sortie live plus
  // longue déjà accumulée par chunks, sinon prendre le tail.
  const output = previous && previous.output.length > tail.length
    ? previous.output
    : tail || previous?.output || '';
  return {
    id,
    cmd_redacted: str(o.cmd_redacted) ?? previous?.cmd_redacted ?? '(commande rédigée)',
    cwd: str(o.cwd),
    lane: str(o.lane),
    tags: strs(o.tags),
    heavy: o.heavy === true,
    gh: o.gh === true,
    git_keys: strs(o.git_keys),
    status,
    exit_code: num(o.exit_code),
    submitted_by: str(o.submitted_by) ?? previous?.submitted_by ?? 'inconnu',
    submitted_at: str(o.submitted_at),
    started_at: str(o.started_at),
    finished_at: str(o.finished_at),
    timeout_s: num(o.timeout_s),
    deferred_reason: str(o.deferred_reason),
    dispatched: o.dispatched === true,
    cancel_requested: o.cancel_requested === true,
    output,
    output_truncated: o.output_truncated === true,
    shadow: true,
  };
}

const upsert = (runs: CoreRun[], next: CoreRun): CoreRun[] => {
  const index = runs.findIndex((r) => r.id === next.id);
  if (index < 0) return [next, ...runs].slice(0, 200);
  const copy = [...runs];
  copy[index] = next;
  return copy;
};

/** Reducer push run : snapshot + événements, aucun polling. */
export function reduceCoreRun(state: CoreRunState, env: CoreEnvelope): CoreRunState {
  const seq = typeof env.seq === 'number' ? Math.max(state.seqHead, env.seq) : state.seqHead;
  const p = env.payload;
  switch (env.type) {
    case 'sys.welcome': {
      const channels = Array.isArray(p.channels) ? p.channels : null;
      return {
        ...state,
        connected: true,
        subscribed: channels ? channels.includes('run') : state.subscribed,
        seqHead: num(p.seq_head) ?? seq,
      };
    }
    case 'run.snapshot': {
      const byId = new Map(state.runs.map((r) => [r.id, r]));
      const runs = Array.isArray(p.runs)
        ? p.runs
          .map((raw) => parseCoreRun(raw, byId.get(str(obj(raw).id) ?? '')))
          .filter((r): r is CoreRun => r !== null)
        : state.runs;
      return {
        ...state,
        seqHead: seq,
        snapshotReceived: true,
        subscribed: true,
        bridgeOnline: typeof p.bridge_online === 'boolean' ? p.bridge_online : state.bridgeOnline,
        bridgePid: num(p.bridge_pid) ?? state.bridgePid,
        lanes: num(p.lanes) ?? state.lanes,
        executor: str(p.executor) ?? state.executor,
        v5Executor: str(p.v5_executor) ?? state.v5Executor,
        runs,
        lastError: null,
      };
    }
    case 'run.queued':
    case 'run.deferred':
    case 'run.started':
    case 'run.finished':
    case 'run.cancelled': {
      const previous = state.runs.find((r) => r.id === str(obj(p.run).id));
      const next = parseCoreRun(p.run, previous);
      if (!next) return { ...state, seqHead: seq };
      if (env.type === 'run.deferred' && !next.deferred_reason) {
        next.deferred_reason = str(p.reason);
      }
      return { ...state, seqHead: seq, runs: upsert(state.runs, next), lastError: null };
    }
    case 'run.output': {
      const id = str(p.id);
      const chunk = typeof p.chunk === 'string' ? p.chunk : '';
      if (!id || !chunk) return { ...state, seqHead: seq };
      return {
        ...state,
        seqHead: seq,
        runs: state.runs.map((r) => (r.id === id
          ? { ...r, output: (r.output + chunk).slice(-256 * 1024) }
          : r)),
      };
    }
    case 'run.command_result': {
      const result = obj(p.result);
      const previous = state.runs.find((r) => r.id === str(obj(result.run).id));
      const next = parseCoreRun(result.run, previous);
      return next
        ? { ...state, seqHead: seq, runs: upsert(state.runs, next) }
        : { ...state, seqHead: seq };
    }
    case 'sys.error': {
      const details = obj(p.details);
      const required = str(details.required_scope);
      if (required === 'run:read' || required === 'run:write'
        || str(details.reason)?.includes('run')) {
        return {
          ...state,
          seqHead: seq,
          subscribed: required === 'run:read' ? false : state.subscribed,
          lastError: `forbidden_scope : scope ${required ?? 'run'} absent (provisionnement Core prod requis)`,
        };
      }
      return { ...state, seqHead: seq };
    }
    default:
      return { ...state, seqHead: seq };
  }
}

/** Commandes Eve Run liees a un agent : voie = nom de l'agent (label
 * worker send-command --lane) ou tag agent:<id>. Aucun lien invente :
 * sans voie ni tag, la commande n'est attribuee a personne. */
export function agentRunCommands(
  runs: CoreRun[], agentName: string, agentId: number, limit = 8,
): CoreRun[] {
  const name = agentName.trim().toLowerCase();
  return runs
    .filter((r) => (r.lane ?? '').trim().toLowerCase() === name
      || r.tags.some((t) => t === 'agent:' + agentId || t.toLowerCase() === 'agent:' + name))
    .sort((a, b) => (b.submitted_at ?? '').localeCompare(a.submitted_at ?? ''))
    .slice(0, limit);
}

export interface RunCounts { queued: number; running: number; deferred: number; finished: number }

export function runCounts(runs: CoreRun[]): RunCounts {
  return {
    queued: runs.filter((r) => r.status === 'queued').length,
    running: runs.filter((r) => r.status === 'running').length,
    deferred: runs.filter((r) => r.status === 'queued' && r.deferred_reason).length,
    finished: runs.filter((r) => r.status !== 'queued' && r.status !== 'running').length,
  };
}

/** Raison de report backend traduite ; inconnue = conservée telle quelle. */
export function deferredLabel(reason: string | null): string | null {
  if (!reason) return null;
  if (reason === 'bridge_offline') return 'pont session hors ligne';
  if (reason.startsWith('mutex_git')) return `mutex git (${reason.replace(/^mutex_git_?/, '') || 'repo'})`;
  if (reason === 'mutex_gh') return 'mutex gh global';
  if (reason.startsWith('cpu_')) return `CPU ≥ 85 % : commande lourde différée (${reason})`;
  if (reason === 'voies_pleines') return 'voies pleines';
  if (reason.startsWith('voie_') && reason.endsWith('_occupee')) {
    return `voie ${reason.slice(5, -8)} occupée (ordre intra-worker)`;
  }
  return reason;
}

export const runStatusLabel = (status: RunStatus): string => ({
  queued: 'en file',
  running: 'en cours',
  finished: 'terminée',
  failed: 'échec',
  cancelled: 'annulée',
  timeout: 'timeout',
  interrupted: 'interrompue',
}[status]);

export interface ActiveRunLane {
  lane: string;
  queued: number;
  running: number;
  deferred: number;
  runs: CoreRun[];
}

/**
 * Voies actives reelles pour la carte accueil : uniquement les commandes
 * en file ou en cours, groupees par voie (lane du run, 'sans voie' si
 * absente, jamais inventee). Aucune commande active = tableau vide :
 * l'etat vide honnete est affiche par la vue, pas de voie fictive.
 */
export function activeRunLanes(runs: CoreRun[]): ActiveRunLane[] {
  const lanes: ActiveRunLane[] = [];
  for (const run of runs) {
    if (run.status !== 'queued' && run.status !== 'running') continue;
    const name = run.lane ?? 'sans voie';
    let lane = lanes.find((l) => l.lane === name);
    if (!lane) {
      lane = { lane: name, queued: 0, running: 0, deferred: 0, runs: [] };
      lanes.push(lane);
    }
    lane.runs.push(run);
    if (run.status === 'running') lane.running += 1;
    else {
      lane.queued += 1;
      if (run.deferred_reason) lane.deferred += 1;
    }
  }
  return lanes;
}

export interface RunPyramidLane { lane: string; runs: CoreRun[] }
export interface RunPyramidGroup { executor: string; lanes: RunPyramidLane[]; total: number }

/**
 * Pyramide réelle si données : exécuté par (submitted_by) > voie
 * (lane = label worker/tâche, « sans voie » si absent, jamais inventée)
 * > commande. Ordre d'apparition conservé (plus récentes d'abord).
 */
export function groupRunsPyramid(runs: CoreRun[]): RunPyramidGroup[] {
  const groups: RunPyramidGroup[] = [];
  for (const run of runs) {
    let group = groups.find((g) => g.executor === run.submitted_by);
    if (!group) {
      group = { executor: run.submitted_by, lanes: [], total: 0 };
      groups.push(group);
    }
    const laneName = run.lane ?? 'sans voie';
    let lane = group.lanes.find((l) => l.lane === laneName);
    if (!lane) {
      lane = { lane: laneName, runs: [] };
      group.lanes.push(lane);
    }
    lane.runs.push(run);
    group.total += 1;
  }
  return groups;
}

/**
 * Historique allege (point 2.2) : groupes execute-par > tache/voie des
 * seules commandes terminees ; file et en cours restent visibles a part,
 * jamais melangees a l'historique.
 */
export function runHistoryGroups(runs: CoreRun[]): RunPyramidGroup[] {
  return groupRunsPyramid(
    runs.filter((r) => r.status !== 'queued' && r.status !== 'running'),
  );
}

/* Store module (même patron que Panneau/Chat) : publié par la connexion
 * monitor de la sidebar, lu par la section Eve Run et l'indicateur. */
let runState: CoreRunState = initialCoreRunState;
const runListeners = new Set<(s: CoreRunState) => void>();
export function publishCoreRunState(state: CoreRunState): void {
  runState = state;
  runListeners.forEach((cb) => cb(state));
}
export function getCoreRunState(): CoreRunState { return runState; }
export function subscribeCoreRun(cb: (s: CoreRunState) => void): () => void {
  runListeners.add(cb);
  return () => runListeners.delete(cb);
}

/* Transport API run : enregistré par la connexion monitor vivante. */
export interface CoreRunTransport { apiBase: string; token: string; readOnly?: boolean }
let transport: CoreRunTransport | null = null;
// Pile : plusieurs connexions monitor coexistent (sidebar toujours
// montée, Vue d'ensemble) ; la fermeture de l'une restaure le
// transport de l'autre au lieu de laisser l'API hors ligne.
const transportStack: CoreRunTransport[] = [];
export function registerCoreRunTransport(next: CoreRunTransport): () => void {
  transportStack.push(next);
  transport = next;
  return () => {
    const index = transportStack.indexOf(next);
    if (index >= 0) transportStack.splice(index, 1);
    transport = transportStack[transportStack.length - 1] ?? null;
  };
}

export class RunApiError extends Error {
  status: number;
  code: string;
  constructor(status: number, code: string, message: string) {
    super(message);
    this.status = status;
    this.code = code;
  }
}

type FetchFn = (url: string, init?: RequestInit) => Promise<Response>;

async function runCommand(
  type: string,
  id: string,
  payload: Record<string, unknown>,
  fetchFn?: FetchFn,
): Promise<CoreRun> {
  if (!transport) {
    throw new RunApiError(0, 'transport_indisponible',
      'Transport Core indisponible (connexion non provisionnée) : Eve Run Core prod hors ligne.');
  }
  const doFetch = fetchFn ?? fetch;
  let response: Response;
  try {
    response = await doFetch(`${transport.apiBase}/api/v1/run/commands`, {
      method: 'POST',
      headers: {
        authorization: `Bearer ${transport.token}`,
        'content-type': 'application/json',
      },
      body: JSON.stringify({ type, id, payload }),
    });
  } catch (e) {
    throw new RunApiError(0, 'core_injoignable',
      `Eve Core injoignable : ${e instanceof Error ? e.message : 'erreur réseau'}`);
  }
  const body = obj(await response.json().catch(() => null));
  if (!response.ok) {
    throw new RunApiError(
      response.status,
      str(body.code) ?? `http_${response.status}`,
      str(body.message) ?? `HTTP ${response.status}`,
    );
  }
  const parsed = parseCoreRun(body.run);
  if (!parsed) throw new RunApiError(0, 'reponse_invalide', 'Réponse run illisible (run absent).');
  return parsed;
}

/** Id d'idempotence stable par soumission (replay backend sans ré-exécution). */
export function newRunId(): string {
  const uuid = typeof crypto !== 'undefined' && 'randomUUID' in crypto
    ? crypto.randomUUID()
    : `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
  return `run-ui-${uuid}`;
}

export async function submitRun(
  cmd: string,
  id: string,
  fetchFn?: FetchFn,
  lane = 'dashboard-ui',
): Promise<CoreRun> {
  if (transport?.readOnly) throw new RunApiError(403, "lecture_seule", "Eve Run en lecture seule sur iPhone : aucun lancement.");
  if (!cmd.trim()) {
    throw new RunApiError(422, 'validation_failed', 'Commande vide refusée : rien à soumettre.');
  }
  return runCommand('run.submit', id, { cmd, lane }, fetchFn);
}

export async function cancelRun(id: string, fetchFn?: FetchFn): Promise<CoreRun> {
  if (transport?.readOnly) throw new RunApiError(403, "lecture_seule", "Eve Run en lecture seule sur iPhone : aucune annulation.");
  return runCommand('run.cancel', `cancel-${id}`, { id }, fetchFn);
}
