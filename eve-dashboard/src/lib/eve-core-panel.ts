/**
 * Panneau Eve fichiers branché Eve Core shadow (étape 6, UI).
 * Contrat backend Sara e678bc5 : GET/PUT /api/v1/panel/files/{path_key},
 * canal WSS `panel` (panel.snapshot / panel.file_changed /
 * panel.write_conflict, métadonnées seules), CAS base_sha256 (409),
 * allowlist exacte des 7 fichiers, write-queue v5 fallback conservée.
 * Aucune écriture sans diff montré + confirmation explicite côté UI ;
 * ce module ne fait que transporter et réduire, il n'écrit jamais seul.
 * Jeton en mémoire seulement (transport enregistré par la connexion
 * monitor existante), jamais stocké ni journalisé.
 */
import type { CoreEnvelope } from './eve-core-shadow.ts';

export interface PanelFileMeta {
  path_key: string;
  file_name: string;
  display_path: string;
  exists: boolean | null;
  size: number | null;
  sha256: string | null;
  error: string | null;
}

const meta = (path_key: string, file_name: string): PanelFileMeta => ({
  path_key, file_name, display_path: `~/${file_name}`,
  exists: null, size: null, sha256: null, error: null,
});

/** Allowlist exacte backend (panel.rs ConfigKey) : aucun chemin libre. */
export const PANEL_ALLOWLIST: PanelFileMeta[] = [
  meta('agents', 'AGENTS.md'),
  meta('soul', 'SOUL.md'),
  meta('identity', 'IDENTITY.md'),
  meta('user', 'USER.md'),
  meta('memory', 'MEMORY.md'),
  meta('tools', 'TOOLS.md'),
  meta('proactive', 'PROACTIVE_PREFERENCES.md'),
];

export interface PanelEvent {
  type: 'file_changed' | 'write_conflict';
  path_key: string;
  new_sha256: string | null;
  current_sha256: string | null;
  backup_name: string | null;
  actor_client_id: string | null;
  ts: string;
}

export interface CorePanelState {
  connected: boolean;
  /** null = pas encore de welcome ; false = canal panel refusé (scope). */
  subscribed: boolean | null;
  snapshotReceived: boolean;
  /** null = inconnu (pas de snapshot) : jamais inventé. */
  agentOnline: boolean | null;
  shadow: boolean;
  writeQueueV5: string | null;
  files: PanelFileMeta[];
  lastEvent: PanelEvent | null;
  lastError: string | null;
  seqHead: number;
}

export const initialCorePanelState: CorePanelState = {
  connected: false,
  subscribed: null,
  snapshotReceived: false,
  agentOnline: null,
  shadow: true,
  writeQueueV5: null,
  files: PANEL_ALLOWLIST,
  lastEvent: null,
  lastError: null,
  seqHead: 0,
};

type Obj = Record<string, unknown>;
const obj = (v: unknown): Obj => (v && typeof v === 'object' ? (v as Obj) : {});
const str = (v: unknown): string | null => (typeof v === 'string' && v ? v : null);
const num = (v: unknown): number | null =>
  typeof v === 'number' && Number.isFinite(v) ? v : null;

export function parsePanelFile(raw: unknown): PanelFileMeta | null {
  const o = obj(raw);
  const pathKey = str(o.path_key);
  if (!pathKey || !PANEL_ALLOWLIST.some((f) => f.path_key === pathKey)) return null;
  const known = PANEL_ALLOWLIST.find((f) => f.path_key === pathKey) as PanelFileMeta;
  return {
    path_key: pathKey,
    file_name: str(o.file_name) ?? known.file_name,
    display_path: str(o.display_path) ?? known.display_path,
    exists: typeof o.exists === 'boolean' ? o.exists : null,
    size: num(o.size),
    sha256: str(o.sha256),
    error: str(o.error),
  };
}

/** Reducer push panneau : snapshot + événements, aucun polling. */
export function reduceCorePanel(state: CorePanelState, env: CoreEnvelope): CorePanelState {
  const seq = typeof env.seq === 'number' ? Math.max(state.seqHead, env.seq) : state.seqHead;
  const p = env.payload;
  switch (env.type) {
    case 'sys.welcome': {
      const channels = Array.isArray(p.channels) ? p.channels : null;
      return {
        ...state,
        connected: true,
        subscribed: channels ? channels.includes('panel') : state.subscribed,
        seqHead: num(p.seq_head) ?? seq,
      };
    }
    case 'panel.snapshot': {
      const files = Array.isArray(p.files)
        ? p.files.map(parsePanelFile).filter((f): f is PanelFileMeta => f !== null)
        : state.files;
      return {
        ...state,
        seqHead: seq,
        snapshotReceived: true,
        subscribed: true,
        agentOnline: typeof p.agent_online === 'boolean' ? p.agent_online : state.agentOnline,
        shadow: p.shadow !== false,
        writeQueueV5: str(p.write_queue_v5) ?? state.writeQueueV5,
        files: files.length ? files : state.files,
        lastError: null,
      };
    }
    case 'panel.file_changed':
    case 'panel.write_conflict': {
      const pathKey = str(p.path_key) ?? '';
      const event: PanelEvent = {
        type: env.type === 'panel.file_changed' ? 'file_changed' : 'write_conflict',
        path_key: pathKey,
        new_sha256: str(p.new_sha256),
        current_sha256: str(p.current_sha256),
        backup_name: str(p.backup_name),
        actor_client_id: str(p.actor_client_id),
        ts: env.ts,
      };
      const files = event.type === 'file_changed' && event.new_sha256
        ? state.files.map((f) => (f.path_key === pathKey
          ? { ...f, sha256: event.new_sha256, exists: true, size: null }
          : f))
        : state.files;
      return { ...state, seqHead: seq, files, lastEvent: event };
    }
    case 'sys.error': {
      const details = obj(p.details);
      const required = str(details.required_scope);
      if (required === 'panel:read' || required === 'panel:write' || str(details.reason)?.includes('panel')) {
        return {
          ...state,
          seqHead: seq,
          subscribed: required === 'panel:read' ? false : state.subscribed,
          lastError: `forbidden_scope : scope ${required ?? 'panel'} absent (provisionnement Core prod requis)`,
        };
      }
      return { ...state, seqHead: seq };
    }
    default:
      return { ...state, seqHead: seq };
  }
}

/* Diff ligne à ligne avant écriture (LCS borné, repli préfixe/suffixe). */

export interface PanelDiffRow {
  kind: 'ctx' | 'del' | 'add' | 'gap';
  text: string;
  beforeNo: number | null;
  afterNo: number | null;
}
export interface PanelDiff { rows: PanelDiffRow[]; added: number; removed: number }

const splitLines = (content: string): string[] => content.split('\n');

export function diffPanelContent(before: string, after: string): PanelDiff {
  const a = splitLines(before);
  const b = splitLines(after);
  let rows: PanelDiffRow[];
  if (a.length * b.length > 4_000_000) {
    // Repli borné : préfixe/suffixe communs, bloc supprimé puis ajouté.
    let start = 0;
    while (start < a.length && start < b.length && a[start] === b[start]) start += 1;
    let endA = a.length;
    let endB = b.length;
    while (endA > start && endB > start && a[endA - 1] === b[endB - 1]) { endA -= 1; endB -= 1; }
    rows = [
      ...a.slice(0, start).map((text, i) => ({ kind: 'ctx' as const, text, beforeNo: i + 1, afterNo: i + 1 })),
      ...a.slice(start, endA).map((text, i) => ({ kind: 'del' as const, text, beforeNo: start + i + 1, afterNo: null })),
      ...b.slice(start, endB).map((text, i) => ({ kind: 'add' as const, text, beforeNo: null, afterNo: start + i + 1 })),
      ...a.slice(endA).map((text, i) => ({ kind: 'ctx' as const, text, beforeNo: endA + i + 1, afterNo: endB + i + 1 })),
    ];
  } else {
    const dp: Uint32Array[] = Array.from({ length: a.length + 1 }, () => new Uint32Array(b.length + 1));
    for (let i = a.length - 1; i >= 0; i -= 1) {
      for (let j = b.length - 1; j >= 0; j -= 1) {
        dp[i][j] = a[i] === b[j] ? dp[i + 1][j + 1] + 1 : Math.max(dp[i + 1][j], dp[i][j + 1]);
      }
    }
    rows = [];
    let i = 0;
    let j = 0;
    while (i < a.length && j < b.length) {
      if (a[i] === b[j]) {
        rows.push({ kind: 'ctx', text: a[i], beforeNo: i + 1, afterNo: j + 1 });
        i += 1; j += 1;
      } else if (dp[i + 1][j] >= dp[i][j + 1]) {
        rows.push({ kind: 'del', text: a[i], beforeNo: i + 1, afterNo: null });
        i += 1;
      } else {
        rows.push({ kind: 'add', text: b[j], beforeNo: null, afterNo: j + 1 });
        j += 1;
      }
    }
    while (i < a.length) { rows.push({ kind: 'del', text: a[i], beforeNo: i + 1, afterNo: null }); i += 1; }
    while (j < b.length) { rows.push({ kind: 'add', text: b[j], beforeNo: null, afterNo: j + 1 }); j += 1; }
  }
  const added = rows.filter((r) => r.kind === 'add').length;
  const removed = rows.filter((r) => r.kind === 'del').length;
  // Contexte borné : 3 lignes autour des changements, trous étiquetés.
  const keep = rows.map((r, idx) => r.kind !== 'ctx'
    || rows.slice(Math.max(0, idx - 3), idx + 4).some((x) => x.kind !== 'ctx'));
  const trimmed: PanelDiffRow[] = [];
  let gap = 0;
  rows.forEach((row, idx) => {
    if (keep[idx]) {
      if (gap > 0) trimmed.push({ kind: 'gap', text: `… ${gap} ligne(s) inchangée(s)`, beforeNo: null, afterNo: null });
      gap = 0;
      trimmed.push(row);
    } else gap += 1;
  });
  if (gap > 0) trimmed.push({ kind: 'gap', text: `… ${gap} ligne(s) inchangée(s)`, beforeNo: null, afterNo: null });
  return { rows: trimmed, added, removed };
}

export const PANEL_MAX_BYTES = 512 * 1024;

/** Même validation que le backend, avant envoi (UTF-8 explicite). */
export function validatePanelContent(content: string): string | null {
  if (!content) return 'Contenu vide refusé (panneau) : rien à écrire.';
  const bytes = new TextEncoder().encode(content).length;
  if (bytes > PANEL_MAX_BYTES) return `Contenu trop gros : ${bytes} octets UTF-8, plafond 512 Kio.`;
  return null;
}

export function formatPanelBytes(size: number | null): string {
  if (size === null) return 'taille inconnue';
  if (size < 1024) return `${size} o`;
  return `${(size / 1024).toLocaleString('fr-FR', { maximumFractionDigits: 1 })} Kio`;
}

export const shortSha = (sha: string | null): string =>
  sha ? `${sha.slice(0, 12)}…` : 'sha inconnu';

/* Store module (même patron que Chat/Plans) : publié par la connexion
 * monitor de la sidebar, lu par la section Panneau sans connexion en plus. */
let panelState: CorePanelState = initialCorePanelState;
const panelListeners = new Set<(s: CorePanelState) => void>();
export function publishCorePanelState(state: CorePanelState): void {
  panelState = state;
  panelListeners.forEach((cb) => cb(state));
}
export function getCorePanelState(): CorePanelState { return panelState; }
export function subscribeCorePanel(cb: (s: CorePanelState) => void): () => void {
  panelListeners.add(cb);
  return () => panelListeners.delete(cb);
}

/* Transport API panneau : enregistré par la connexion monitor vivante. */
export interface CorePanelTransport { apiBase: string; token: string; readOnly?: boolean }
let transport: CorePanelTransport | null = null;
// Pile restaurable (meme patron que run/pty) : sidebar + section montent
// chacune leur connexion monitor ; le demontage de la derniere restaure
// le transport de l autre au lieu de laisser le panneau hors ligne.
const transportStack: CorePanelTransport[] = [];
export function registerCorePanelTransport(next: CorePanelTransport): () => void {
  transportStack.push(next);
  transport = next;
  return () => {
    const index = transportStack.indexOf(next);
    if (index >= 0) transportStack.splice(index, 1);
    transport = transportStack[transportStack.length - 1] ?? null;
  };
}
export function getCorePanelTransport(): CorePanelTransport | null { return transport; }

export class PanelApiError extends Error {
  status: number;
  code: string;
  details: unknown;
  constructor(status: number, code: string, message: string, details: unknown) {
    super(message);
    this.status = status;
    this.code = code;
    this.details = details;
  }
}

type FetchFn = (url: string, init?: RequestInit) => Promise<Response>;

async function panelApi(path: string, init: RequestInit, fetchFn?: FetchFn): Promise<Obj> {
  if (!transport) {
    throw new PanelApiError(0, 'transport_indisponible',
      'Transport Core indisponible (connexion non provisionnée) : panneau hors ligne.', null);
  }
  const doFetch = fetchFn ?? fetch;
  let response: Response;
  try {
    response = await doFetch(`${transport.apiBase}${path}`, {
      ...init,
      headers: { authorization: `Bearer ${transport.token}`, ...(init.headers ?? {}) },
    });
  } catch (e) {
    throw new PanelApiError(0, 'core_injoignable',
      `Eve Core injoignable : ${e instanceof Error ? e.message : 'erreur réseau'}`, null);
  }
  const body = obj(await response.json().catch(() => null));
  if (!response.ok) {
    throw new PanelApiError(
      response.status,
      str(body.code) ?? `http_${response.status}`,
      str(body.message) ?? `HTTP ${response.status}`,
      body.details ?? null,
    );
  }
  return obj(body.result);
}

export async function fetchPanelFiles(fetchFn?: FetchFn): Promise<PanelFileMeta[]> {
  if (transport?.readOnly) throw new PanelApiError(403, "lecture_seule", "Panneau refuse sur iPhone : aucun acces, aucune requete.", null);
  const result = await panelApi('/api/v1/panel/files', { method: 'GET' }, fetchFn);
  const files = Array.isArray(result.files)
    ? result.files.map(parsePanelFile).filter((f): f is PanelFileMeta => f !== null)
    : [];
  if (!files.length) throw new PanelApiError(0, 'reponse_invalide', 'Liste panneau vide ou illisible.', null);
  return files;
}

export interface PanelFileContent extends PanelFileMeta { content: string }
export async function fetchPanelFile(pathKey: string, fetchFn?: FetchFn): Promise<PanelFileContent> {
  if (transport?.readOnly) throw new PanelApiError(403, "lecture_seule", "Panneau refuse sur iPhone : aucun acces, aucune requete.", null);
  const result = await panelApi(
    `/api/v1/panel/files/${encodeURIComponent(pathKey)}`, { method: 'GET' }, fetchFn,
  );
  const fileMeta = parsePanelFile(result);
  if (!fileMeta || typeof result.content !== 'string') {
    throw new PanelApiError(0, 'reponse_invalide', 'Lecture panneau illisible (contenu absent).', null);
  }
  return { ...fileMeta, content: result.content };
}

export interface PanelWriteResult {
  path_key: string;
  base_sha256: string | null;
  new_sha256: string | null;
  backup_name: string | null;
  size: number | null;
  replayed: boolean;
}

/** Id de commande stable par tentative confirmée (idempotence backend). */
export function newPanelCommandId(): string {
  const uuid = typeof crypto !== 'undefined' && 'randomUUID' in crypto
    ? crypto.randomUUID()
    : `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
  return `panelcmd-${uuid}`;
}

/**
 * Écriture CAS : PUT {id, content, base_sha256} + If-Match.
 * 409 = conflit (rien écrit), 503 = agent VM hors ligne : erreurs typées.
 */
export async function writePanelFile(
  pathKey: string,
  content: string,
  baseSha256: string,
  commandId: string,
  fetchFn?: FetchFn,
): Promise<PanelWriteResult> {
  if (transport?.readOnly) throw new PanelApiError(403, "lecture_seule", "Panneau en lecture seule sur iPhone : aucune ecriture.", null);
  const invalid = validatePanelContent(content);
  if (invalid) throw new PanelApiError(422, 'validation_failed', invalid, null);
  const result = await panelApi(`/api/v1/panel/files/${encodeURIComponent(pathKey)}`, {
    method: 'PUT',
    headers: { 'content-type': 'application/json', 'if-match': baseSha256 },
    body: JSON.stringify({ id: commandId, content, base_sha256: baseSha256 }),
  }, fetchFn);
  return {
    path_key: str(result.path_key) ?? pathKey,
    base_sha256: str(result.base_sha256),
    new_sha256: str(result.new_sha256) ?? str(result.sha256),
    backup_name: str(result.backup_name),
    size: num(result.size),
    replayed: result.replayed === true,
  };
}
