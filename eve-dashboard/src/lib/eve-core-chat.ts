/**
 * Client Chat Eve Core shadow (étape 5) : canal WSS "chat" sur la connexion
 * monitor existante (sys + agents + monitor + plans + chat), snapshot 100 +
 * deltas journalisés, reducer pur testé, zéro polling. Shadow strict :
 * l'onglet Core écrit dans Core uniquement (shadow: true), le chat v5 prod
 * reste inchangé jusqu'à la bascule étape 9. Auteur dérivé côté Core du kind
 * authentifié (dashboard-pc = mathieux), jamais envoyé par l'UI. Ids de
 * message et de commande stables : un renvoi après reconnexion rejoue les
 * mêmes ids, Core répond duplicate/replayed sans créer de doublon.
 */
import type { CoreEnvelope } from './eve-core-shadow';

export interface CoreChatAttachment {
  file_id: string;
  filename: string;
  content_type: string;
  size: number;
  sha256: string;
  uploaded_by: string;
  uploaded_at: string;
}

export interface CoreChatMessage {
  id: string;
  channel: string;
  /** mathieux | eve, dérivé du kind authentifié côté Core. */
  author: string;
  author_client_id?: string | null;
  text: string;
  created_at: string;
  edited_at?: string | null;
  deleted: boolean;
  deleted_at?: string | null;
  attachments: CoreChatAttachment[];
  /** v5-import | core-shadow */
  source: string;
  shadow: boolean;
}

export interface CoreChatCounts {
  total: number;
  imported: number;
  core_shadow: number;
  deleted: number;
  attachments: number;
}

export interface CoreChatPresence {
  client_id: string;
  client_kind: string;
  author: string;
  online: boolean;
  since?: string;
}

export interface CoreChatTyping {
  author: string;
  client_id: string;
  typing: boolean;
  /** Horodatage local de réception, pour expirer l'indicateur côté UI. */
  at: number;
}

export interface CoreChatState {
  seqHead: number;
  connected: boolean;
  /** Vrai seulement après un chat.snapshot complet. */
  snapshotReceived: boolean;
  shadow: boolean;
  channel: string;
  messages: CoreChatMessage[];
  counts: CoreChatCounts;
  reads: Record<string, string>;
  presence: CoreChatPresence[];
  typingByAuthor: Record<string, CoreChatTyping>;
  lastEvent: string | null;
  lastError: string | null;
  lastCommand: { type: string; duplicate: boolean; replayed: boolean; messageId: string | null } | null;
}

export const initialCoreChatState: CoreChatState = {
  seqHead: 0,
  connected: false,
  snapshotReceived: false,
  shadow: true,
  channel: 'main',
  messages: [],
  counts: { total: 0, imported: 0, core_shadow: 0, deleted: 0, attachments: 0 },
  reads: {},
  presence: [],
  typingByAuthor: {},
  lastEvent: null,
  lastError: null,
  lastCommand: null,
};

/**
 * Erreur chat Core en francais actionnable (iPhone surtout) : unauthorized
 * renvoie a l'appairage QR, un scope chat:write refuse explique que rien
 * n'est parti, not_author rappelle que seuls les messages propres se
 * modifient. Le code brut reste visible pour le diagnostic.
 */
export function chatErrorLabel(raw: string): string {
  if (raw.includes('unauthorized')) {
    return `Token refusé par Eve Core (unauthorized) : rescanne le QR affiché sur le PC ou colle le nouveau token. [${raw}]`;
  }
  if (raw.includes('not_author')) {
    return `Refusé par Eve Core : seuls tes propres messages peuvent être modifiés ou supprimés. [${raw}]`;
  }
  if (raw.includes('chat:write')) {
    return `Écriture chat refusée par Eve Core (scope chat:write manquant) : le message n'est pas parti, réessaie après la mise à jour de l'appairage iPhone. [${raw}]`;
  }
  if (raw.includes('forbidden')) {
    return `Action chat refusée par Eve Core. [${raw}]`;
  }
  return `Core : ${raw}`;
}

export function chatAuthorLabel(author: string): string {
  if (author === 'mathieux') return 'Mathieux';
  if (author === 'eve') return 'Eve';
  return author;
}

const byCreated = (a: CoreChatMessage, b: CoreChatMessage): number =>
  a.created_at.localeCompare(b.created_at) || a.id.localeCompare(b.id);

/** Fusion par id (upsert) triée chronologique : snapshot, delta rejoué et
 * pagination ancienne cohabitent sans doublon ni perte. */
export function mergeChatMessages(
  existing: CoreChatMessage[],
  incoming: CoreChatMessage[],
): CoreChatMessage[] {
  const map = new Map(existing.map((m) => [m.id, m]));
  for (const m of incoming) if (m?.id) map.set(m.id, m);
  return [...map.values()].sort(byCreated);
}

function countsFrom(raw: unknown, fallback: CoreChatCounts): CoreChatCounts {
  if (!raw || typeof raw !== 'object') return fallback;
  const c = raw as Record<string, unknown>;
  const n = (k: string) => (typeof c[k] === 'number' ? (c[k] as number) : fallback[k as keyof CoreChatCounts]);
  return {
    total: n('total'), imported: n('imported'), core_shadow: n('core_shadow'),
    deleted: n('deleted'), attachments: n('attachments'),
  };
}

function upsertDelta(state: CoreChatState, env: CoreEnvelope, seq: number): CoreChatState {
  const message = env.payload.message as CoreChatMessage | undefined;
  if (!message?.id) return { ...state, seqHead: seq, lastEvent: env.type };
  const previous = state.messages.find((m) => m.id === message.id);
  const counts = { ...state.counts };
  if (!previous && env.type === 'chat.message_posted') {
    counts.total += 1;
    if (message.source === 'v5-import') counts.imported += 1;
    else counts.core_shadow += 1;
  }
  if (message.deleted && !previous?.deleted) counts.deleted += 1;
  return {
    ...state,
    seqHead: seq,
    messages: mergeChatMessages(state.messages, [message]),
    counts,
    typingByAuthor: message.author === 'eve' && env.type === 'chat.message_posted'
      ? { ...state.typingByAuthor, eve: { author: 'eve', client_id: '', typing: false, at: Date.now() } }
      : state.typingByAuthor,
    lastEvent: env.type,
    lastError: null,
  };
}

/** Reducer snapshot + deltas Chat : pur, testé. Aucun polling, push WSS seul. */
export function reduceCoreChat(state: CoreChatState, env: CoreEnvelope): CoreChatState {
  const seq = typeof env.seq === 'number' ? Math.max(state.seqHead, env.seq) : state.seqHead;
  switch (env.type) {
    case 'sys.welcome':
      return {
        ...state, connected: true,
        seqHead: typeof env.payload.seq_head === 'number' ? env.payload.seq_head : seq,
        lastError: null,
      };
    case 'chat.snapshot': {
      const messages = Array.isArray(env.payload.messages)
        ? (env.payload.messages as CoreChatMessage[]) : [];
      const presence = Array.isArray(env.payload.presence)
        ? (env.payload.presence as CoreChatPresence[]) : state.presence;
      const reads = env.payload.reads && typeof env.payload.reads === 'object'
        ? (env.payload.reads as Record<string, string>) : state.reads;
      return {
        ...state,
        seqHead: seq,
        snapshotReceived: true,
        shadow: env.payload.shadow !== false,
        channel: typeof env.payload.channel === 'string' ? env.payload.channel : state.channel,
        // Fusion, pas remplacement : l'historique paginé plus ancien survit
        // à un snapshot de resync (100 derniers) sans doublon.
        messages: mergeChatMessages(state.messages, messages),
        counts: countsFrom(env.payload.counts, state.counts),
        reads, presence,
        lastEvent: env.type,
        lastError: null,
      };
    }
    case 'chat.message_posted':
    case 'chat.message_edited':
    case 'chat.message_deleted':
      return upsertDelta(state, env, seq);
    case 'chat.command_result': {
      const message = env.payload.message as CoreChatMessage | undefined;
      const next = message?.id
        ? upsertDelta(state, { ...env, type: 'chat.message_posted' }, seq)
        : { ...state, seqHead: seq };
      return {
        ...next,
        lastEvent: env.type,
        lastError: null,
        lastCommand: {
          type: typeof env.payload.type === 'string' ? env.payload.type : '',
          duplicate: env.payload.duplicate === true,
          replayed: env.payload.replayed === true,
          messageId: message?.id ?? null,
        },
      };
    }
    case 'chat.typing_changed': {
      const author = typeof env.payload.author === 'string' ? env.payload.author : '';
      if (!author) return state;
      return {
        ...state,
        typingByAuthor: {
          ...state.typingByAuthor,
          [author]: {
            author,
            client_id: typeof env.payload.client_id === 'string' ? env.payload.client_id : '',
            typing: env.payload.typing === true,
            at: Date.now(),
          },
        },
        lastEvent: env.type,
      };
    }
    case 'chat.presence_changed': {
      const clientId = typeof env.payload.client_id === 'string' ? env.payload.client_id : '';
      if (!clientId) return state;
      const rest = state.presence.filter((p) => p.client_id !== clientId);
      const presence = env.payload.online === true
        ? [...rest, {
            client_id: clientId,
            client_kind: typeof env.payload.client_kind === 'string' ? env.payload.client_kind : '',
            author: typeof env.payload.author === 'string' ? env.payload.author : '',
            online: true,
          }]
        : rest;
      return { ...state, presence, lastEvent: env.type };
    }
    case 'chat.read_changed': {
      const clientId = typeof env.payload.client_id === 'string' ? env.payload.client_id : '';
      const upTo = typeof env.payload.up_to_message_id === 'string' ? env.payload.up_to_message_id : '';
      if (!clientId || !upTo) return state;
      return { ...state, reads: { ...state.reads, [clientId]: upTo }, lastEvent: env.type };
    }
    case 'sys.resync_required':
      return { ...state, lastError: 'resync_required : snapshot Chat demandé à Core' };
    case 'sys.slow_consumer':
      return { ...state, connected: false, lastError: 'slow_consumer : reconnexion + resync' };
    case 'sys.error': {
      // Seules les erreurs chat nous concernent : scope chat:* ou réponse
      // corrélée à une de nos commandes (préfixe chatcmd-).
      const details = env.payload.details as Record<string, unknown> | undefined;
      const required = typeof details?.required_scope === 'string' ? details.required_scope : null;
      const correlated = typeof env.correlation_id === 'string' && env.correlation_id.startsWith('chatcmd-');
      if (required && !required.startsWith('chat:') && !correlated) return state;
      if (!required && !correlated) return state;
      const code = typeof env.payload.code === 'string' ? env.payload.code : 'internal';
      const reason = typeof details?.reason === 'string' ? ` (${details.reason})` : '';
      return { ...state, lastError: required ? `${code} (${required})${reason}` : `${code}${reason}` };
    }
    default:
      return state;
  }
}

/** Id client stable (message ou commande) : généré une fois par tentative,
 * réutilisé tel quel au renvoi après reconnexion. Format valid_id Core. */
export function newChatId(prefix: 'msg' | 'chatcmd'): string {
  const uuid = typeof crypto !== 'undefined' && 'randomUUID' in crypto
    ? crypto.randomUUID()
    : `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
  return `${prefix}-${uuid}`;
}

export function buildChatCommand(
  clientId: string,
  type: string,
  payload: Record<string, unknown>,
  commandId: string,
): CoreEnvelope {
  return {
    v: 1, kind: 'command', type, id: commandId,
    ts: new Date().toISOString(), channel: 'chat',
    actor: { client_id: clientId }, payload,
  };
}

/** Base API HTTPS dérivée de l'URL WSS Core (même hôte/port, /ws retiré). */
export function apiBaseFromWsUrl(url: string): string {
  const parsed = new URL(url);
  parsed.protocol = parsed.protocol === 'wss:' ? 'https:' : 'http:';
  parsed.pathname = parsed.pathname.replace(/\/ws\/?$/, '');
  parsed.search = '';
  parsed.hash = '';
  return parsed.toString().replace(/\/$/, '');
}

export const CHAT_ATTACHMENT_MAX_BYTES = 5 * 1024 * 1024;
export const CHAT_ATTACHMENT_TYPES = [
  'image/png', 'image/jpeg', 'image/gif', 'image/webp',
  'text/plain', 'application/pdf', 'audio/mpeg', 'audio/ogg', 'audio/wav',
];

/** Même allowlist que Core, vérifiée avant upload pour un refus immédiat. */
export function validateChatAttachment(file: { name: string; type: string; size: number }): string | null {
  if (!CHAT_ATTACHMENT_TYPES.includes(file.type)) {
    return `Type de pièce jointe refusé (${file.type || 'inconnu'}) : image, texte, PDF ou audio seulement.`;
  }
  if (file.size > CHAT_ATTACHMENT_MAX_BYTES) return 'Pièce jointe trop lourde : 5 Mio max.';
  if (file.size === 0) return 'Pièce jointe vide.';
  return null;
}

/**
 * Store module Chat (même patron que Plans) : la connexion monitor de la
 * sidebar publie l'état reçu en push ; l'onglet Core shadow le lit sans
 * connexion en plus. Le transport (envoi WSS + API) est enregistré par la
 * connexion monitor vivante ; jeton en mémoire seulement, jamais stocké.
 */
let chatState: CoreChatState = initialCoreChatState;
const chatListeners = new Set<(s: CoreChatState) => void>();

export function publishCoreChatState(state: CoreChatState): void {
  chatState = state;
  chatListeners.forEach((cb) => cb(state));
}
export function getCoreChatState(): CoreChatState {
  return chatState;
}
export function subscribeCoreChat(cb: (s: CoreChatState) => void): () => void {
  chatListeners.add(cb);
  return () => chatListeners.delete(cb);
}

export interface CoreChatTransport {
  clientId: string;
  apiBase: string;
  token: string;
  /** false si le WSS n'est pas ouvert : l'appelant garde l'id stable et renvoie. */
  sendCommand: (type: string, payload: Record<string, unknown>, commandId: string) => boolean;
  readOnly?: boolean;
}

let transport: CoreChatTransport | null = null;
// Pile restaurable (meme patron que run/pty) : sidebar + section montent
// chacune leur connexion monitor ; le demontage de la derniere restaure
// le transport de l autre au lieu de degrader l envoi chat.
const transportStack: CoreChatTransport[] = [];

export function registerCoreChatTransport(next: CoreChatTransport): () => void {
  transportStack.push(next);
  transport = next;
  return () => {
    const index = transportStack.indexOf(next);
    if (index >= 0) transportStack.splice(index, 1);
    transport = transportStack[transportStack.length - 1] ?? null;
  };
}
export function getCoreChatTransport(): CoreChatTransport | null {
  return transport;
}
export function sendCoreChatCommand(
  type: string,
  payload: Record<string, unknown>,
  commandId: string,
): boolean {
  if (!transport || transport.readOnly) return false;
  return transport.sendCommand(type, payload, commandId);
}

type FetchFn = (url: string, init?: RequestInit) => Promise<Response>;

async function chatApi(path: string, init: RequestInit, fetchFn?: FetchFn): Promise<Response> {
  if (!transport) throw new Error('Transport Core indisponible (connexion non provisionnée)');
  const doFetch = fetchFn ?? fetch;
  const response = await doFetch(`${transport.apiBase}${path}`, {
    ...init,
    headers: { authorization: `Bearer ${transport.token}`, ...(init.headers ?? {}) },
  });
  if (!response.ok) {
    let code = `HTTP ${response.status}`;
    try {
      const body = await response.json() as { code?: string; message?: string };
      if (body.code) code = body.message ? `${body.code} : ${body.message}` : body.code;
    } catch { /* corps non JSON : le statut suffit */ }
    throw new Error(code);
  }
  return response;
}

export interface OlderChatPage {
  messages: CoreChatMessage[];
  counts: CoreChatCounts;
}

/** Pagination historique : page juste avant before_id (scroll arrière). */
export async function fetchOlderChatMessages(
  beforeId: string,
  limit = 100,
  fetchFn?: FetchFn,
): Promise<OlderChatPage> {
  const response = await chatApi(
    `/api/v1/chat/main/messages?limit=${limit}&before_id=${encodeURIComponent(beforeId)}`,
    { method: 'GET' },
    fetchFn,
  );
  const body = await response.json() as { messages?: CoreChatMessage[]; counts?: unknown };
  return {
    messages: Array.isArray(body.messages) ? body.messages : [],
    counts: countsFrom(body.counts, chatState.counts),
  };
}

function bytesToBase64(bytes: Uint8Array): string {
  let binary = '';
  const step = 0x8000;
  for (let i = 0; i < bytes.length; i += step) {
    binary += String.fromCharCode(...bytes.subarray(i, i + step));
  }
  return btoa(binary);
}

/** Upload pièce jointe shadow (API Core, base64 borné 5 Mio). */
export async function uploadChatAttachment(
  file: { name: string; type: string; size: number; arrayBuffer: () => Promise<ArrayBuffer> },
  fetchFn?: FetchFn,
): Promise<CoreChatAttachment> {
  if (transport?.readOnly) throw new Error("Chat en lecture seule : aucun envoi de pièce jointe.");
  const invalid = validateChatAttachment(file);
  if (invalid) throw new Error(invalid);
  const bytes = new Uint8Array(await file.arrayBuffer());
  const response = await chatApi('/api/v1/chat/attachments', {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({
      filename: file.name, content_type: file.type, content_base64: bytesToBase64(bytes),
    }),
  }, fetchFn);
  const body = await response.json() as { attachment?: CoreChatAttachment };
  if (!body.attachment?.file_id) throw new Error('Réponse upload sans pièce jointe');
  return body.attachment;
}

/** Octets d'une pièce jointe (Bearer requis : pas d'URL directe affichable). */
export async function fetchChatAttachmentBlob(fileId: string, fetchFn?: FetchFn): Promise<Blob> {
  const response = await chatApi(
    `/api/v1/chat/attachments/${encodeURIComponent(fileId)}`,
    { method: 'GET' },
    fetchFn,
  );
  return response.blob();
}
