/**
 * Client push Eve Core Plans (étape 4) : canal WSS "plans", snapshot +
 * deltas plans.node_changed / plans.imported / plans.purged, reducer pur
 * testé, zéro polling. Lecture seule côté dashboard (scope plans:read) :
 * aucune écriture n'est envoyée depuis l'UI. La connexion est celle du
 * client monitor (sys + agents + monitor + plans, sidebar toujours
 * montée) ; ce module publie l'état dans un store pour la section Plans,
 * la recherche globale et le compteur sidebar, sans connexion en plus.
 * Progression officielle = points prouvés calculés par Core, affichée
 * telle quelle ; l'estimation déclarée reste séparée, jamais agrégée.
 */
import type { CoreEnvelope } from './eve-core-shadow';
import { normalizeCoreSearch } from './eve-core-agents.ts';
import { PanelApiError, getCorePanelTransport, validatePanelContent } from './eve-core-panel.ts';

export type CorePlanKind = 'plan' | 'etape' | 'point';

export interface CorePlanNode {
  id: string;
  parent_id?: string | null;
  kind: CorePlanKind | string;
  title: string;
  status: string;
  project_id?: string | null;
  description?: string | null;
  priority?: string | null;
  /** Dépendance texte libre historique, conservée telle quelle. */
  dependency?: string | null;
  depends_on?: string[];
  /** Agent lié, ID permanent du registre (0-60). */
  agent_id?: number | null;
  task_id?: string | null;
  weight?: number;
  proof?: string | null;
  /** Estimation déclarée 0-99, séparée de l'officielle. */
  declared_progress_pct?: number | null;
  progress_note?: string | null;
  source?: string | null;
  source_updated_at?: string | null;
  created_at?: string;
  updated_at?: string;
  finished_at?: string | null;
  position?: number;
  /** Officielle Core (points prouvés pondérés), null sans point. */
  progress_official_pct: number | null;
  proven_points: number;
  /** Terminés sans preuve (R4) : hors officielle, libellé distinct. */
  unproven_points?: number;
  done_unproven?: boolean;
  total_points: number;
  root_id?: string | null;
  children?: CorePlanNode[];
}

export interface CorePlansCounts {
  plans: number;
  nodes: number;
  etapes: number;
  points: number;
}

export interface CorePlansState {
  seqHead: number;
  connected: boolean;
  /** Vrai seulement après un plans.snapshot complet (jamais sur un delta seul). */
  snapshotReceived: boolean;
  generatedAt: string | null;
  source: string | null;
  /** Arbres racines plan -> étape -> point, tels que calculés par Core. */
  plans: CorePlanNode[];
  /** Vue plate des mêmes nœuds (recherche globale, compteurs). */
  nodes: CorePlanNode[];
  counts: CorePlansCounts;
  lastEvent: string | null;
  lastPurged: string[];
  lastError: string | null;
}

export const initialCorePlansState: CorePlansState = {
  seqHead: 0,
  connected: false,
  snapshotReceived: false,
  generatedAt: null,
  source: null,
  plans: [],
  nodes: [],
  counts: { plans: 0, nodes: 0, etapes: 0, points: 0 },
  lastEvent: null,
  lastPurged: [],
  lastError: null,
};

export const PLAN_STATUS_LABELS: Record<string, string> = {
  a_faire: 'À faire',
  en_cours: 'En cours',
  actif: 'Actif',
  bloque: 'Bloqué',
  parque: 'Parqué',
  termine: 'Terminé',
  a_trancher: 'À trancher',
  en_attente_decision: 'En attente de décision',
  failed: 'Échec',
};

export function planStatusLabel(status: string): string {
  return PLAN_STATUS_LABELS[status] ?? status;
}

/**
 * « Terminé (non prouvé) » (R4) : terminé sans preuve propre et sans
 * points tous prouvés. Champ Core `done_unproven` prioritaire ; repli
 * local même sémantique pour un ancien Core / le repli instantané.
 */
export function isDoneUnproven(node: CorePlanNode): boolean {
  if (typeof node.done_unproven === 'boolean') return node.done_unproven;
  if (node.status !== 'termine' || node.proof?.trim()) return false;
  return !(node.total_points > 0 && node.proven_points >= node.total_points);
}

export function planNodeStatusLabel(node: CorePlanNode): string {
  return isDoneUnproven(node) ? 'Terminé (non prouvé)' : planStatusLabel(node.status);
}

/** Explication de l'officielle : jamais un 0 % inexpliqué (R4). */
export function planProgressExplanation(node: CorePlanNode): string {
  if (node.progress_official_pct === null) {
    return 'Progression officielle : — (aucun point compté)';
  }
  const unproven = node.unproven_points ?? 0;
  const base = `Officielle ${node.progress_official_pct} % · ${node.proven_points}/${node.total_points} points prouvés`;
  return unproven > 0
    ? `${base} · ${unproven} terminé(s) non prouvé(s) non compté(s) dans l'officielle`
    : base;
}

export function planKindLabel(kind: string): string {
  if (kind === 'plan') return 'Plan';
  if (kind === 'etape') return 'Étape';
  if (kind === 'point') return 'Point';
  return kind;
}

function flatten(plans: CorePlanNode[]): CorePlanNode[] {
  const out: CorePlanNode[] = [];
  const walk = (n: CorePlanNode) => {
    out.push(n);
    (n.children ?? []).forEach(walk);
  };
  plans.forEach(walk);
  return out;
}

function countsOf(plans: CorePlanNode[], nodes: CorePlanNode[]): CorePlansCounts {
  return {
    plans: plans.length,
    nodes: nodes.length,
    etapes: nodes.filter((n) => n.kind === 'etape').length,
    points: nodes.filter((n) => n.kind === 'point').length,
  };
}

function applySnapshot(
  state: CorePlansState,
  snap: Record<string, unknown>,
  seq: number,
  lastEvent: string,
): CorePlansState {
  const plans = Array.isArray(snap.plans) ? (snap.plans as CorePlanNode[]) : [];
  // Plat reconstruit depuis l'arbre : une seule source, jamais de divergence
  // entre nodes[] du payload et les enfants réellement affichés.
  const nodes = flatten(plans);
  return {
    ...state,
    seqHead: seq,
    snapshotReceived: true,
    generatedAt: typeof snap.generated_at === 'string' ? snap.generated_at : state.generatedAt,
    source: typeof snap.source === 'string' ? snap.source : state.source,
    plans,
    nodes,
    counts: countsOf(plans, nodes),
    lastEvent,
    lastError: null,
  };
}

/** Reducer snapshot + deltas Plans : pur, testé. Aucun polling, push WSS seul. */
export function reduceCorePlans(state: CorePlansState, env: CoreEnvelope): CorePlansState {
  const seq = typeof env.seq === 'number' ? Math.max(state.seqHead, env.seq) : state.seqHead;
  switch (env.type) {
    case 'sys.welcome':
      return {
        ...state,
        connected: true,
        seqHead: typeof env.payload.seq_head === 'number' ? env.payload.seq_head : seq,
      };
    case 'plans.snapshot':
      return applySnapshot(state, env.payload, seq, 'plans.snapshot');
    case 'plans.node_changed': {
      // Delta = nœud + plan racine recalculé par Core : on remplace l'arbre
      // racine entier, la progression officielle vient donc de Core, pas d'un
      // recalcul UI. Sans snapshot préalable, l'état reste étiqueté partiel.
      const plan = env.payload.plan as CorePlanNode | undefined;
      if (!plan?.id) return { ...state, seqHead: seq, lastEvent: env.type };
      const exists = state.plans.some((p) => p.id === plan.id);
      const plans = exists
        ? state.plans.map((p) => (p.id === plan.id ? plan : p))
        : [...state.plans, plan];
      const nodes = flatten(plans);
      return {
        ...state,
        seqHead: seq,
        generatedAt: env.ts || state.generatedAt,
        plans,
        nodes,
        counts: countsOf(plans, nodes),
        lastEvent: env.type,
        lastError: null,
      };
    }
    case 'plans.imported': {
      const snap = env.payload.snapshot as Record<string, unknown> | undefined;
      return snap
        ? applySnapshot(state, snap, seq, 'plans.imported')
        : { ...state, seqHead: seq, lastEvent: env.type };
    }
    case 'plans.purged': {
      const snap = env.payload.snapshot as Record<string, unknown> | undefined;
      const purged = Array.isArray(env.payload.purged)
        ? (env.payload.purged as string[])
        : [];
      const next = snap
        ? applySnapshot(state, snap, seq, 'plans.purged')
        : { ...state, seqHead: seq, lastEvent: env.type };
      return { ...next, lastPurged: purged };
    }
    case 'sys.resync_required':
      return { ...state, lastError: 'resync_required : snapshot Plans demandé à Core' };
    case 'sys.slow_consumer':
      return { ...state, connected: false, lastError: 'slow_consumer : reconnexion + resync' };
    case 'sys.error': {
      // Seules les erreurs du canal Plans nous concernent : un scope monitor
      // refusé ne doit pas salir l'état Plans (et inversement).
      const details = env.payload.details as Record<string, unknown> | undefined;
      const required = typeof details?.required_scope === 'string' ? details.required_scope : null;
      if (required && required !== 'plans:read' && required !== 'plans:write') return state;
      const code = typeof env.payload.code === 'string' ? env.payload.code : 'internal';
      return {
        ...state,
        lastError: required ? `${code} (${required})` : code,
      };
    }
    default:
      return state;
  }
}

/** Texte indexé d'un nœud : titre, id, type, statut, projet, source, agent lié. */
export function planNodeSearchText(node: CorePlanNode): string {
  const parts: Array<string | number | null | undefined> = [
    node.title,
    node.id,
    planKindLabel(node.kind),
    node.kind,
    planNodeStatusLabel(node),
    planStatusLabel(node.status),
    node.status,
    node.project_id,
    node.priority,
    node.dependency,
    node.description,
    node.source,
    node.task_id,
    node.agent_id !== null && node.agent_id !== undefined
      ? `agent id ${node.agent_id} id ${node.agent_id}`
      : null,
  ];
  return normalizeCoreSearch(
    parts.filter((p) => p !== null && p !== undefined && p !== '').join(' '),
  );
}

export function matchesPlanNode(node: CorePlanNode, query: string): boolean {
  const tokens = normalizeCoreSearch(query).split(/\s+/).filter(Boolean);
  if (!tokens.length) return true;
  const haystack = planNodeSearchText(node);
  return tokens.every((t) => haystack.includes(t));
}

/** Recherche globale : requête vide = aucun résultat (pas tout l'arbre). */
export function searchPlanNodes(nodes: CorePlanNode[], query: string): CorePlanNode[] {
  if (!query.trim()) return [];
  return nodes.filter((n) => matchesPlanNode(n, query));
}

export interface PlanTreeFilter {
  query: string;
  /** 'all' ou project_id exact. */
  project: string;
  /** 'all' ou statut exact. */
  status: string;
}

export interface PrunedPlanNode {
  node: CorePlanNode;
  children: PrunedPlanNode[];
}

/**
 * Recherche + filtres projet/statut dans tout l'arbre : un nœud reste
 * visible s'il correspond, si un descendant correspond (ancêtres
 * conservés), ou s'il descend d'un nœud trouvé par la recherche et passe
 * les filtres. Même sémantique que l'ancienne section instantané.
 */
export function prunePlanTree(
  plans: CorePlanNode[],
  filter: PlanTreeFilter,
  ancestorFound = false,
): PrunedPlanNode[] {
  const out: PrunedPlanNode[] = [];
  for (const node of plans) {
    const found = matchesPlanNode(node, filter.query);
    const children = prunePlanTree(
      node.children ?? [],
      filter,
      ancestorFound || (filter.query.trim() !== '' && found),
    );
    const passes =
      (filter.project === 'all' || node.project_id === filter.project) &&
      (filter.status === 'all' || node.status === filter.status);
    const self = passes && (found || ancestorFound);
    if (self || children.length) out.push({ node, children });
  }
  return out;
}

/** Ancêtres d'un nœud (racine -> parent), pour déplier avant navigation. */
export function planAncestors(plans: CorePlanNode[], id: string): string[] {
  const walk = (nodes: CorePlanNode[], trail: string[]): string[] | null => {
    for (const node of nodes) {
      if (node.id === id) return trail;
      const hit = walk(node.children ?? [], [...trail, node.id]);
      if (hit) return hit;
    }
    return null;
  };
  return walk(plans, []) ?? [];
}

/** Forme structurelle de l'instantané data.ts (repli étiqueté, non-live). */
export interface FallbackPlanInput {
  id: string;
  title: string;
  status: string;
  priority?: string;
  dependency?: string;
  progress?: string;
  source?: string;
  updated?: string;
  description?: string;
  children?: FallbackPlanInput[];
}

/**
 * Repli instantané 24/12/2026 converti dans la même forme d'affichage,
 * sans progression officielle inventée (null partout, note conservée).
 * Utilisé uniquement quand Core n'a encore rien envoyé, et étiqueté.
 */
export function fallbackPlanNodes(input: FallbackPlanInput[]): CorePlanNode[] {
  const convert = (n: FallbackPlanInput, depth: number, parentId: string | null): CorePlanNode => ({
    id: n.id,
    parent_id: parentId,
    kind: depth === 0 ? 'plan' : depth === 1 ? 'etape' : 'point',
    title: n.title,
    status: n.status,
    priority: n.priority ?? null,
    dependency: n.dependency ?? null,
    depends_on: [],
    progress_note: n.progress ?? null,
    source: n.source ?? null,
    source_updated_at: n.updated ?? null,
    description: n.description ?? null,
    progress_official_pct: null,
    proven_points: 0,
    unproven_points: 0,
    done_unproven: n.status === 'termine',
    total_points: 0,
    root_id: null,
    children: (n.children ?? []).map((c) => convert(c, depth + 1, n.id)),
  });
  return input.map((n) => convert(n, 0, null));
}

/**
 * Store module Plans (même patron que le registre Core) : la connexion
 * monitor de la sidebar publie l'état reçu en push ; section Plans,
 * recherche globale et compteur sidebar le lisent sans connexion en plus.
 */
let plansState: CorePlansState = initialCorePlansState;
const plansListeners = new Set<(s: CorePlansState) => void>();

export function publishCorePlansState(state: CorePlansState): void {
  plansState = state;
  plansListeners.forEach((cb) => cb(state));
}

export function getCorePlansState(): CorePlansState {
  return plansState;
}

export function subscribeCorePlans(cb: (s: CorePlansState) => void): () => void {
  plansListeners.add(cb);
  return () => plansListeners.delete(cb);
}

/**
 * Fichiers source déclarés des plans (point 4.2) : allowlist backend
 * EVE_CORE_PLANS_FILES, clé opaque, CAS base_sha256, .bak daté +
 * journal cote Core PC, reimport après écriture. Meme transport et
 * mêmes erreurs typées que le Panneau Eve ; aucune écriture sans
 * diff + confirmation cote UI (CorePlans).
 */
export interface PlanSourceFile {
  source_key: string;
  file_name: string;
  display_path: string;
  project_id: string | null;
  exists: boolean | null;
  size: number | null;
  sha256: string | null;
  error: string | null;
}
export interface PlanSourceContent extends PlanSourceFile { content: string }
export interface PlanSourceWriteResult {
  source_key: string;
  file_name: string | null;
  base_sha256: string | null;
  new_sha256: string | null;
  backup_name: string | null;
  size: number | null;
  replayed: boolean;
}

type SourceFetchFn = (url: string, init?: RequestInit) => Promise<Response>;
type Obj = Record<string, unknown>;
const objOf = (v: unknown): Obj => (v && typeof v === 'object' ? (v as Obj) : {});
const strOf = (v: unknown): string | null => (typeof v === 'string' && v ? v : null);
const numOf = (v: unknown): number | null =>
  typeof v === 'number' && Number.isFinite(v) ? v : null;

function parsePlanSourceFile(raw: unknown): PlanSourceFile | null {
  const o = objOf(raw);
  const key = strOf(o.source_key);
  const name = strOf(o.file_name);
  if (!key || !name) return null;
  return {
    source_key: key, file_name: name,
    display_path: strOf(o.display_path) ?? name,
    project_id: strOf(o.project_id),
    exists: typeof o.exists === 'boolean' ? o.exists : null,
    size: numOf(o.size), sha256: strOf(o.sha256), error: strOf(o.error),
  };
}

async function planSourceApi(path: string, init: RequestInit, fetchFn?: SourceFetchFn): Promise<Obj> {
  const transport = getCorePanelTransport();
  if (transport?.readOnly) {
    throw new PanelApiError(403, 'lecture_seule',
      'Fichiers source des plans refuses sur iPhone : lecture de l arbre seule, aucune requete.', null);
  }
  if (!transport) {
    throw new PanelApiError(0, 'transport_indisponible',
      'Transport Core indisponible (connexion non provisionnée) : source plans hors ligne.', null);
  }
  let response: Response;
  try {
    response = await (fetchFn ?? fetch)(`${transport.apiBase}${path}`, {
      ...init,
      headers: { authorization: `Bearer ${transport.token}`, ...(init.headers ?? {}) },
    });
  } catch (e) {
    throw new PanelApiError(0, 'core_injoignable',
      `Eve Core injoignable : ${e instanceof Error ? e.message : 'erreur réseau'}`, null);
  }
  const body = objOf(await response.json().catch(() => null));
  if (!response.ok) {
    throw new PanelApiError(response.status, strOf(body.code) ?? `http_${response.status}`,
      strOf(body.message) ?? `HTTP ${response.status}`, body.details ?? null);
  }
  return objOf(body.result);
}

export async function fetchPlanSourceFiles(fetchFn?: SourceFetchFn): Promise<PlanSourceFile[]> {
  const result = await planSourceApi('/api/v1/plans/source-files', { method: 'GET' }, fetchFn);
  return Array.isArray(result.files)
    ? result.files.map(parsePlanSourceFile).filter((f): f is PlanSourceFile => f !== null)
    : [];
}

export async function fetchPlanSourceFile(key: string, fetchFn?: SourceFetchFn): Promise<PlanSourceContent> {
  const result = await planSourceApi(
    `/api/v1/plans/source-files/${encodeURIComponent(key)}`, { method: 'GET' }, fetchFn);
  const meta = parsePlanSourceFile(result);
  if (!meta || typeof result.content !== 'string') {
    throw new PanelApiError(0, 'reponse_invalide', 'Lecture source plans illisible (contenu absent).', null);
  }
  return { ...meta, content: result.content };
}

/** Écriture CAS : PUT {id, content, base_sha256} + If-Match, 409 = conflit. */
export async function writePlanSourceFile(
  key: string, content: string, baseSha256: string, commandId: string,
  fetchFn?: SourceFetchFn,
): Promise<PlanSourceWriteResult> {
  const invalid = validatePanelContent(content);
  if (invalid) throw new PanelApiError(422, 'validation_failed', invalid, null);
  const result = await planSourceApi(`/api/v1/plans/source-files/${encodeURIComponent(key)}`, {
    method: 'PUT',
    headers: { 'content-type': 'application/json', 'if-match': baseSha256 },
    body: JSON.stringify({ id: commandId, content, base_sha256: baseSha256 }),
  }, fetchFn);
  return {
    source_key: strOf(result.source_key) ?? key,
    file_name: strOf(result.file_name),
    base_sha256: strOf(result.base_sha256),
    new_sha256: strOf(result.new_sha256) ?? strOf(result.sha256),
    backup_name: strOf(result.backup_name),
    size: numOf(result.size),
    replayed: result.replayed === true,
  };
}

/**
 * Nœud → fichier source déclaré : correspondance unique par nom de
 * fichier (source importee) et projet si connu. Ambiguïté (même nom,
 * projets différents, projet du nœud inconnu) = null, jamais un choix
 * deviné : l'utilisateur ouvre alors depuis la liste déclarée.
 */
export function matchPlanSourceFile(
  files: PlanSourceFile[],
  node: { source?: string | null; project_id?: string | null },
): PlanSourceFile | null {
  if (!node.source) return null;
  const byName = files.filter((f) => f.file_name === node.source);
  if (byName.length <= 1) return byName[0] ?? null;
  const byProject = node.project_id
    ? byName.filter((f) => f.project_id === node.project_id) : [];
  return byProject.length === 1 ? byProject[0] : null;
}
