/**
 * Client push Eve Core monitoring (étape 3, point 3.3) : canal WSS
 * "monitor" (events monitor.pc_snapshot / monitor.vm_snapshot), abonnement
 * sys + agents + monitor + plans + chat + panel + run + pty en une connexion, reducer pur testé, zéro polling.
 * Les cartes agents sont déléguées au reducer registre existant : la Vue
 * d'ensemble et le Monitoring lisent la même source que Sous-Agents.
 * Payloads normalisés de façon tolérante (variantes de noms de champs des
 * points 3.1/3.2) ; RAM VM segmentée sur le total physique 8 Go, enveloppe
 * effective secondaire uniquement. Aucun token dans le code : l'appelant
 * fournit le jeton (localStorage de l'appareil ou VITE_EVE_CORE_TOKEN en dev,
 * scopes agents:read + monitor:read).
 */
import type { CoreEnvelope } from './eve-core-shadow';
import {
  initialCoreAgentsState,
  publishCoreAgentsState,
  reduceCoreAgents,
  type CoreAgentsState,
} from './eve-core-agents.ts';
import {
  initialCorePlansState,
  publishCorePlansState,
  reduceCorePlans,
  type CorePlansState,
} from './eve-core-plans.ts';
import {
  apiBaseFromWsUrl,
  buildChatCommand,
  initialCoreChatState,
  publishCoreChatState,
  reduceCoreChat,
  registerCoreChatTransport,
  type CoreChatState,
} from './eve-core-chat.ts';
import {
  initialCorePanelState,
  publishCorePanelState,
  reduceCorePanel,
  registerCorePanelTransport,
  type CorePanelState,
} from './eve-core-panel.ts';
import {
  initialCoreRunState,
  publishCoreRunState,
  reduceCoreRun,
  registerCoreRunTransport,
  type CoreRunState,
} from './eve-core-run.ts';
import {
  buildPtyCommand,
  initialCorePtyState,
  publishCorePtyState,
  publishPtyOutput,
  reduceCorePty,
  registerCorePtyTransport,
  type CorePtyState,
} from './eve-core-pty.ts';
import { forgetIphoneToken, IPHONE_CHANNELS, IPHONE_UNAUTHORIZED_EVENT } from "./iphone-mode.ts";


export interface MonitorDisk {
  name: string;
  usedBytes: number | null;
  totalBytes: number | null;
  pct: number | null;
}

export interface PcSnapshot {
  cpuPct: number | null;
  memoryUsedBytes: number | null;
  memoryTotalBytes: number | null;
  memoryPct: number | null;
  disks: MonitorDisk[];
  uptimeSeconds: number | null;
  processes: Array<{ name: string; pid: number | null; cpuPct: number | null; memoryBytes: number | null }>;
  services: Array<{ name: string; state: string }>;
  warnings: string[];
  collectedAt: string | null;
  stale: boolean;
}

export interface VmSnapshot {
  cpuPct: number | null;
  load: number[] | null;
  physicalBytes: number;
  workingBytes: number | null;
  availableBytes: number | null;
  balloonBytes: number | null;
  workingPct: number | null;
  availablePct: number | null;
  balloonPct: number | null;
  /** Enveloppe effective (secondaire, jamais le dénominateur principal). */
  envelopeBytes: number | null;
  psi: {
    memorySomeAvg10: number | null;
    memoryFullAvg10: number | null;
    cpuSomeAvg10: number | null;
    ioSomeAvg10: number | null;
  } | null;
  swapUsedBytes: number | null;
  swapTotalBytes: number | null;
  swapPct: number | null;
  disks: MonitorDisk[];
  /** Versions d'outils mesurées et publiées par l'agent VM (point 3.2) ;
      vide = pas encore publié, jamais inventé. */
  tools: Array<{ name: string; version: string }>;
  gpuPresent: boolean | null;
  collectedAt: string | null;
  stale: boolean;
}

export interface CoreMonitorState {
  seqHead: number;
  connected: boolean;
  pc: PcSnapshot | null;
  vm: VmSnapshot | null;
  agents: CoreAgentsState;
  plans: CorePlansState;
  chat: CoreChatState;
  panel: CorePanelState;
  run: CoreRunState;
  pty: CorePtyState;
  grantedChannels: string[];
  lastError: string | null;
}

export const initialCoreMonitorState: CoreMonitorState = {
  seqHead: 0,
  connected: false,
  pc: null,
  vm: null,
  agents: initialCoreAgentsState,
  plans: initialCorePlansState,
  chat: initialCoreChatState,
  panel: initialCorePanelState,
  run: initialCoreRunState,
  pty: initialCorePtyState,
  grantedChannels: [],
  lastError: null,
};

/** Total physique VM de référence (règle Mathieux : jauge sur 8 Go). */
export const VM_PHYSICAL_BYTES = 8 * 1024 ** 3;
/** Au-delà, un snapshot est affiché « périmé » même sans flag stale backend. */
export const STALE_AFTER_MS = 60_000;

type Obj = Record<string, unknown>;
const obj = (v: unknown): Obj => (v && typeof v === 'object' ? (v as Obj) : {});
function num(source: Obj, ...keys: string[]): number | null {
  for (const key of keys) {
    const v = source[key];
    if (typeof v === 'number' && Number.isFinite(v)) return v;
  }
  return null;
}
function str(source: Obj, ...keys: string[]): string | null {
  for (const key of keys) {
    const v = source[key];
    if (typeof v === 'string' && v) return v;
  }
  return null;
}
const pctOf = (used: number | null, total: number | null): number | null =>
  used !== null && total !== null && total > 0 ? (used / total) * 100 : null;

function parseDisks(raw: unknown): MonitorDisk[] {
  if (!Array.isArray(raw)) return [];
  return raw.map((entry) => {
    const d = obj(entry);
    const used = num(d, 'used_bytes', 'usedBytes');
    const total = num(d, 'total_bytes', 'totalBytes', 'size_bytes');
    return {
      name: str(d, 'name', 'mount', 'mount_point', 'path', 'drive') ?? 'disque',
      usedBytes: used,
      totalBytes: total,
      pct: num(d, 'pct', 'percent', 'used_pct', 'used_percent') ?? pctOf(used, total),
    };
  });
}

function snapshotPayload(env: CoreEnvelope): Obj {
  const payload = obj(env.payload);
  const nested = obj(payload.snapshot ?? payload.data);
  return Object.keys(nested).length ? nested : payload;
}

function parsePc(env: CoreEnvelope): PcSnapshot {
  const p = snapshotPayload(env);
  const cpu = obj(p.cpu);
  const memory = obj(p.memory ?? p.ram);
  const used = num(memory, 'used_bytes', 'usedBytes') ?? num(p, 'memory_used_bytes');
  const total = num(memory, 'total_bytes', 'totalBytes') ?? num(p, 'memory_total_bytes');
  const processes = Array.isArray(p.processes)
    ? p.processes.map((entry) => {
        const pr = obj(entry);
        return {
          name: str(pr, 'name', 'process', 'exe') ?? 'processus',
          pid: num(pr, 'pid'),
          cpuPct: num(pr, 'cpu_pct', 'cpu_percent', 'cpuPct'),
          memoryBytes: num(pr, 'memory_bytes', 'memoryBytes', 'rss_bytes'),
        };
      })
    : [];
  const services = Array.isArray(p.services)
    ? p.services.map((entry) => {
        const sv = obj(entry);
        return {
          name: str(sv, 'name', 'service') ?? 'service',
          state: str(sv, 'state', 'status') ?? 'inconnu',
        };
      })
    : [];
  const warnings = Array.isArray(p.warnings)
    ? p.warnings.map((w) => (typeof w === 'string' ? w : str(obj(w), 'message', 'label') ?? '')).filter(Boolean)
    : [];
  return {
    cpuPct: num(cpu, 'pct', 'percent', 'usage_pct', 'usage_percent') ?? num(p, 'cpu_pct', 'cpu_percent'),
    memoryUsedBytes: used,
    memoryTotalBytes: total,
    memoryPct: num(memory, 'pct', 'percent', 'used_pct') ?? pctOf(used, total),
    disks: parseDisks(p.disks),
    uptimeSeconds: num(p, 'uptime_seconds', 'uptimeSeconds', 'uptime_sec'),
    processes,
    services,
    warnings,
    collectedAt: str(p, 'collected_at', 'collectedAt', 'ts'),
    stale: p.stale === true,
  };
}

function parseVm(env: CoreEnvelope): VmSnapshot {
  const p = snapshotPayload(env);
  const cpu = obj(p.cpu);
  const memory = obj(p.memory ?? p.ram);
  const physical =
    num(memory, 'physical_total_bytes', 'physical_bytes', 'physicalTotalBytes') ??
    num(p, 'physical_total_bytes') ??
    VM_PHYSICAL_BYTES;
  const segment = (bytesKeys: string[], pctKeys: string[]) => {
    const bytes = num(memory, ...bytesKeys);
    const pct = num(memory, ...pctKeys) ?? pctOf(bytes, physical);
    return { bytes: bytes ?? (pct !== null ? (pct / 100) * physical : null), pct };
  };
  const working = segment(['working_bytes', 'workingBytes', 'used_bytes'], ['working_pct', 'working_percent']);
  const available = segment(['available_bytes', 'availableBytes'], ['available_pct', 'available_percent']);
  const balloon = segment(
    ['balloon_host_bytes', 'balloon_bytes', 'balloonHostBytes'],
    ['balloon_host_pct', 'balloon_pct', 'balloon_percent'],
  );
  const psiRaw = obj(p.psi);
  const psi = Object.keys(psiRaw).length
    ? {
        memorySomeAvg10: num(psiRaw, 'memory_some_avg10', 'memorySomeAvg10'),
        memoryFullAvg10: num(psiRaw, 'memory_full_avg10', 'memoryFullAvg10'),
        cpuSomeAvg10: num(psiRaw, 'cpu_some_avg10', 'cpuSomeAvg10'),
        ioSomeAvg10: num(psiRaw, 'io_some_avg10', 'ioSomeAvg10'),
      }
    : null;
  const swap = obj(p.swap);
  const swapUsed = num(swap, 'used_bytes', 'usedBytes');
  const swapTotal = num(swap, 'total_bytes', 'totalBytes');
  const loadRaw = cpu.load ?? p.load ?? p.load_average ?? p.loadAverage;
  const gpu = obj(p.gpu);
  return {
    cpuPct: num(cpu, 'pct', 'percent', 'usage_pct', 'usage_percent') ?? num(p, 'cpu_pct', 'cpu_percent'),
    load: Array.isArray(loadRaw) ? loadRaw.filter((v): v is number => typeof v === 'number') : null,
    physicalBytes: physical,
    workingBytes: working.bytes,
    availableBytes: available.bytes,
    balloonBytes: balloon.bytes,
    workingPct: working.pct,
    availablePct: available.pct,
    balloonPct: balloon.pct,
    envelopeBytes:
      num(memory, 'envelope_bytes', 'envelope_total_bytes', 'effective_total_bytes', 'envelopeBytes') ??
      num(p, 'envelope_bytes'),
    psi,
    swapUsedBytes: swapUsed,
    swapTotalBytes: swapTotal,
    swapPct: num(swap, 'pct', 'percent', 'used_pct') ?? pctOf(swapUsed, swapTotal),
    disks: parseDisks(p.disks),
    tools: Array.isArray(p.tools)
      ? p.tools.flatMap((entry) => {
          const t = obj(entry);
          const name = str(t, 'name');
          const version = str(t, 'version');
          return name && version ? [{ name, version }] : [];
        })
      : [],
    gpuPresent:
      typeof gpu.present === 'boolean' ? gpu.present
      : typeof p.gpu_present === 'boolean' ? p.gpu_present
      : null,
    collectedAt: str(p, 'collected_at', 'collectedAt', 'ts'),
    stale: p.stale === true,
  };
}

/** Segments RAM VM : pourcentages toujours sur le total physique (8 Go). */
export function vmMemorySegments(vm: VmSnapshot) {
  return {
    physicalBytes: vm.physicalBytes,
    workingBytes: vm.workingBytes,
    availableBytes: vm.availableBytes,
    balloonBytes: vm.balloonBytes,
    workingPct: vm.workingPct,
    availablePct: vm.availablePct,
    balloonPct: vm.balloonPct,
  };
}

export type SnapshotFreshness = 'empty' | 'live' | 'stale' | 'offline';

/** Fraîcheur honnête : jamais « live » sans connexion ni snapshot récent. */
export function snapshotFreshness(
  snapshot: { collectedAt: string | null; stale: boolean } | null,
  connected: boolean,
  nowMs: number,
): SnapshotFreshness {
  if (!snapshot) return 'empty';
  if (!connected) return 'offline';
  if (snapshot.stale) return 'stale';
  const collected = snapshot.collectedAt ? Date.parse(snapshot.collectedAt) : NaN;
  if (!Number.isNaN(collected) && nowMs - collected > STALE_AFTER_MS) return 'stale';
  return 'live';
}

export function reduceCoreMonitor(state: CoreMonitorState, env: CoreEnvelope): CoreMonitorState {
  const seq = typeof env.seq === 'number' ? Math.max(state.seqHead, env.seq) : state.seqHead;
  const agents = reduceCoreAgents(state.agents, env);
  const plans = reduceCorePlans(state.plans, env);
  const chat = reduceCoreChat(state.chat, env);
  const panel = reduceCorePanel(state.panel, env);
  const run = reduceCoreRun(state.run, env);
  const pty = reduceCorePty(state.pty, env);
  switch (env.type) {
    case 'sys.welcome':
      return {
        ...state,
        agents,
        plans,
        chat,
        panel,
        run,
        pty,
        connected: true,
        grantedChannels: Array.isArray(env.payload.channels) ? env.payload.channels.filter((c): c is string => typeof c === "string") : state.grantedChannels,
        seqHead: typeof env.payload.seq_head === 'number' ? env.payload.seq_head : seq,
        lastError: null,
      };
    case 'monitor.pc_snapshot':
      return { ...state, agents, plans, chat, panel, run, pty, seqHead: seq, pc: parsePc(env) };
    case 'monitor.vm_snapshot':
      return { ...state, agents, plans, chat, panel, run, pty, seqHead: seq, vm: parseVm(env) };
    case 'sys.resync_required':
      return { ...state, agents, plans, chat, panel, run, pty, lastError: 'resync_required : snapshot demandé à Core' };
    case 'sys.slow_consumer':
      return { ...state, agents, plans, chat, panel, run, pty, connected: false, lastError: 'slow_consumer : reconnexion + resync' };
    case 'sys.error': {
      const code = typeof env.payload.code === 'string' ? env.payload.code : 'internal';
      const details = env.payload.details as Record<string, unknown> | undefined;
      const required = typeof details?.required_scope === 'string' ? details.required_scope : null;
      const reason = typeof details?.reason === 'string' ? details.reason : null;
      if (reason !== null && reason.startsWith('iphone_')) {
        return { ...state, agents, plans, chat, panel, run, pty };
      }
      if (required === 'plans:read' || required === 'plans:write'
        || required === 'chat:read' || required === 'chat:write'
        || required === 'panel:read' || required === 'panel:write'
        || required === 'run:read' || required === 'run:write'
        || required === 'pty:read' || required === 'pty:write') {
        return { ...state, agents, plans, chat, panel, run, pty };
      }
      return { ...state, agents, plans, chat, panel, run, pty, connected: code === 'unauthorized' ? false : state.connected, lastError: code };
    }
    default:
      return { ...state, agents, plans, chat, panel, run, pty, seqHead: seq };
  }
}

export function buildMonitorHello(clientId: string, token: string, lastSeq: number, kind: "dashboard-pc" | "iphone" = "dashboard-pc"): CoreEnvelope {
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
      client_kind: kind,
      last_seq: lastSeq,
      token,
      channels: kind === "iphone" ? IPHONE_CHANNELS : ['sys', 'agents', 'monitor', 'plans', 'chat', 'panel', 'run', 'pty'],
    },
  };
}

export interface CoreMonitorOptions { kind?: "dashboard-pc" | "iphone"; readOnly?: boolean; chatWrite?: boolean }

/**
 * Droit d'ecriture chat, decouple de la lecture seule globale iPhone :
 * chatWrite deverrouille le seul transport chat (envoi/edition/suppression
 * douce, scope chat:write cote Core) ; Panneau, Eve Run et PTY restent
 * refuses en lecture seule, aucun canal panel/pty demande.
 */
export function chatTransportReadOnly(options: CoreMonitorOptions): boolean {
  return Boolean(options.readOnly) && !options.chatWrite;
}
export interface CoreMonitorConnection {
  close(): void;
  resync(): void;
}

/**
 * Connexion push unique (aucun polling) ; reconnexion automatique avec
 * backoff borné, hello avec le dernier seq connu (resync snapshot + delta).
 */
export function connectCoreMonitor(
  url: string,
  clientId: string,
  token: string,
  onState: (s: CoreMonitorState) => void,
  options: CoreMonitorOptions = {},
): CoreMonitorConnection {
  let state: CoreMonitorState = initialCoreMonitorState;
  let ws: WebSocket | null = null;
  let closed = false;
  // unauthorized = token definitivement refuse : aucun retry avec le
  // meme token (boucle 18:23 compteurs 0), appairage a refaire.
  let authFailed = false;
  let retryMs = 1000;
  let retryTimer: number | undefined;
  // Transport Chat shadow (étape 5) : envoi de commandes sur ce WSS +
  // API pièces jointes/pagination. Jeton en mémoire, jamais stocké.
  // Transport Panneau shadow (étape 6) : API fichiers sur la même base
  // HTTPS, jeton en mémoire seulement, jamais stocké.
  const unregisterPanelTransport = registerCorePanelTransport({
    apiBase: apiBaseFromWsUrl(url),
    token,
    readOnly: options.readOnly,
  });
  // Transport Eve Run shadow (étape 7) : API run sur la même base HTTPS,
  // jeton en mémoire seulement, executor v5 prod jamais touché.
  const unregisterRunTransport = registerCoreRunTransport({
    apiBase: apiBaseFromWsUrl(url),
    token,
    readOnly: options.readOnly,
  });
  // Transport PTY Core shadow (étape 8) : commandes sur ce même WSS
  // (connexion contrôleur, sortie unicast reçue ici), jeton en mémoire
  // seulement, relay 8767/8768 fallback jamais touché.
  const unregisterPtyTransport = options.readOnly ? () => {} : registerCorePtyTransport({
    clientId,
    apiBase: apiBaseFromWsUrl(url),
    token,
    sendCommand: (type, payload, commandId) => {
      if (!ws || ws.readyState !== WebSocket.OPEN) return false;
      ws.send(JSON.stringify(buildPtyCommand(clientId, type, payload, commandId)));
      return true;
    },
  });
  const unregisterChatTransport = registerCoreChatTransport({
    clientId,
    apiBase: apiBaseFromWsUrl(url),
    token,
    readOnly: chatTransportReadOnly(options),
    sendCommand: (type, payload, commandId) => {
      if (!ws || ws.readyState !== WebSocket.OPEN) return false;
      ws.send(JSON.stringify(buildChatCommand(clientId, type, payload, commandId)));
      return true;
    },
  });

  const send = (type: string, payload: Record<string, unknown>) => {
    if (ws && ws.readyState === WebSocket.OPEN) {
      ws.send(JSON.stringify({
        v: 1, kind: 'control', type, id: `${type}-${Date.now()}`,
        ts: new Date().toISOString(), channel: 'sys',
        actor: { client_id: clientId }, payload,
      }));
    }
  };
  const resync = () => {
    send('sys.resync', { channel: 'monitor', since_seq: 0 });
    send('sys.resync', { channel: 'agents', since_seq: 0 });
    send('sys.resync', { channel: 'plans', since_seq: 0 });
    send('sys.resync', { channel: 'chat', since_seq: 0 });
    if (!options.readOnly) send('sys.resync', { channel: 'panel', since_seq: 0 });
    send('sys.resync', { channel: 'run', since_seq: 0 });
    if (!options.readOnly) send('sys.resync', { channel: 'pty', since_seq: 0 });
  };

  const connect = () => {
    if (closed) return;
    ws = new WebSocket(url);
    ws.onopen = () => {
      retryMs = 1000;
      ws?.send(JSON.stringify(buildMonitorHello(clientId, token, state.seqHead, options.kind)));
    };
    ws.onmessage = (event) => {
      try {
        const env = JSON.parse(String(event.data)) as CoreEnvelope;
        // Sortie PTY unicast : canal latéral direct vers xterm, aucun
        // passage par l'état React (flood sans re-render).
        if (env.type === 'pty.output') {
          publishPtyOutput(env);
          return;
        }
        state = reduceCoreMonitor(state, env);
        if (env.type === 'sys.error' && env.payload.code === 'unauthorized') {
          authFailed = true;
          state = { ...state, connected: false, lastError: 'unauthorized' };
          if (options.kind === 'iphone') {
            forgetIphoneToken();
            window.dispatchEvent(new Event(IPHONE_UNAUTHORIZED_EVENT));
          }
          onState(state);
          ws?.close();
          return;
        }
        if (env.type === 'sys.heartbeat') send('sys.heartbeat', {});
        if (env.type === 'sys.resync_required') resync();
        onState(state);
      } catch {
        state = { ...state, lastError: 'enveloppe illisible' };
        onState(state);
      }
    };
    ws.onclose = () => {
      state = {
        ...state,
        connected: false,
        agents: { ...state.agents, connected: false },
        plans: { ...state.plans, connected: false },
        chat: { ...state.chat, connected: false },
        panel: { ...state.panel, connected: false },
        run: { ...state.run, connected: false },
        pty: { ...state.pty, connected: false },
      };
      onState(state);
      if (!closed && !authFailed) {
        retryTimer = window.setTimeout(connect, retryMs);
        retryMs = Math.min(retryMs * 2, 15_000);
      }
    };
    ws.onerror = () => {
      state = { ...state, connected: false, lastError: authFailed ? 'unauthorized' : 'connexion Eve Core échouée (port 2027 ?)' };
      onState(state);
    };
  };
  connect();

  return {
    close: () => {
      closed = true;
      unregisterChatTransport();
      unregisterPanelTransport();
      unregisterRunTransport();
      unregisterPtyTransport();
      if (retryTimer !== undefined) window.clearTimeout(retryTimer);
      ws?.close();
    },
    resync,
  };
}


/**
 * Publieur unique R1 (spec source unique) : un seul socket monitor par
 * (url, clientId), refcount des consommateurs (sidebar, Vue d'ensemble,
 * Monitoring, Sous-Agents). Le singleton publie dans tous les stores
 * partagés ; les vues consomment, ne republient jamais. Démontage
 * partiel : ni fermeture ni connected:false. Dernier démontage :
 * fermeture réelle + publication disconnected. Montage en cours de
 * flux : état courant livré immédiatement.
 */
interface MonitorSingleton {
  key: string;
  state: CoreMonitorState;
  consumers: Set<(s: CoreMonitorState) => void>;
  connection: CoreMonitorConnection;
}

let monitorSingleton: MonitorSingleton | null = null;

function publishMonitorStores(state: CoreMonitorState): void {
  publishCoreAgentsState(state.agents);
  publishCorePlansState(state.plans);
  publishCoreChatState(state.chat);
  publishCorePanelState(state.panel);
  publishCoreRunState(state.run);
  publishCorePtyState(state.pty);
}

/**
 * Cle du singleton : inclut une empreinte du token (jamais le token en
 * clair). Sans elle, un nouvel appairage reutilisait la connexion de
 * l'ancien token (meme url/client/kind) et restait unauthorized.
 */
export function monitorSingletonKey(url: string, clientId: string, kind: string, token: string): string {
  let hash = 0x811c9dc5;
  for (let i = 0; i < token.length; i += 1) {
    hash ^= token.charCodeAt(i);
    hash = Math.imul(hash, 0x01000193) >>> 0;
  }
  return `${url}|${clientId}|${kind}|${token.length}:${hash.toString(16)}`;
}

export function acquireCoreMonitor(
  url: string,
  clientId: string,
  token: string,
  onState: (s: CoreMonitorState) => void,
  options: CoreMonitorOptions = {},
): CoreMonitorConnection {
  const key = monitorSingletonKey(url, clientId, options.kind ?? "dashboard-pc", token);
  if (monitorSingleton && monitorSingleton.key !== key) {
    // Cible changée : fermer proprement l'ancien singleton.
    const old = monitorSingleton;
    monitorSingleton = null;
    old.connection.close();
  }
  if (!monitorSingleton) {
    const singleton: MonitorSingleton = {
      key,
      state: initialCoreMonitorState,
      consumers: new Set(),
      connection: null as unknown as CoreMonitorConnection,
    };
    singleton.connection = connectCoreMonitor(url, clientId, token, (state) => {
      singleton.state = state;
      publishMonitorStores(state);
      singleton.consumers.forEach((cb) => cb(state));
    }, options);
    monitorSingleton = singleton;
  }
  const singleton = monitorSingleton;
  singleton.consumers.add(onState);
  onState(singleton.state);
  let closed = false;
  return {
    close: () => {
      if (closed) return;
      closed = true;
      singleton.consumers.delete(onState);
      if (singleton.consumers.size === 0 && monitorSingleton === singleton) {
        monitorSingleton = null;
        singleton.connection.close();
        const disconnected: CoreMonitorState = {
          ...singleton.state,
          connected: false,
          agents: { ...singleton.state.agents, connected: false },
          plans: { ...singleton.state.plans, connected: false },
          chat: { ...singleton.state.chat, connected: false },
          panel: { ...singleton.state.panel, connected: false },
          run: { ...singleton.state.run, connected: false },
          pty: { ...singleton.state.pty, connected: false },
        };
        singleton.state = disconnected;
        publishMonitorStores(disconnected);
      }
    },
    resync: () => singleton.connection.resync(),
  };
}
