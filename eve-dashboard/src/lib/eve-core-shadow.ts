/**
 * Client WSS Eve Core en mode shadow (étape 1, point 1.3).
 * Seam à côté de `eve-client.ts` : le réel v5 existant n'est pas touché,
 * ce client ne sert qu'à comparer compteurs v5/Core et prouver le push.
 * Aucun token stocké ici : l'appelant le fournit, il part dans le hello.
 * TLS : wss:// dès que le certificat Tailscale est actif (D2) ; en shadow
 * loopback/tailnet, ws:// explicite, jamais d'exposition LAN/public.
 */

export interface CoreCounters {
  agents_total: number;
  running: number;
  done: number;
  failed: number;
  blocked: number;
  other_status: number;
  ssh_sessions: number;
  chat_messages: number;
  commands_total: number;
}

export interface CoreEnvelope {
  v: number;
  kind: 'command' | 'event' | 'response' | 'error' | 'control';
  type: string;
  id: string;
  seq?: number | null;
  ts: string;
  channel: string;
  correlation_id?: string | null;
  actor: { client_id: string; agent_id?: number | null };
  payload: Record<string, unknown>;
}

export interface ShadowState {
  seqHead: number;
  counters: CoreCounters | null;
  generatedAt: string | null;
  connected: boolean;
  tls: string | null;
  lastError: string | null;
}

export const initialShadowState: ShadowState = {
  seqHead: 0,
  counters: null,
  generatedAt: null,
  connected: false,
  tls: null,
  lastError: null,
};

/** Reducer snapshot + delta partagé (spec §4) : pur, testé. */
export function reduceShadow(state: ShadowState, env: CoreEnvelope): ShadowState {
  const seq = typeof env.seq === 'number' ? Math.max(state.seqHead, env.seq) : state.seqHead;
  switch (env.type) {
    case 'sys.welcome':
      return {
        ...state,
        connected: true,
        seqHead: typeof env.payload.seq_head === 'number' ? env.payload.seq_head : seq,
        tls: typeof env.payload.tls === 'string' ? env.payload.tls : state.tls,
        lastError: null,
      };
    case 'sys.snapshot':
      return {
        ...state,
        seqHead: seq,
        counters: (env.payload.counters as CoreCounters) ?? state.counters,
        generatedAt: (env.payload.generated_at as string | null) ?? state.generatedAt,
      };
    case 'sys.shadow_delta':
      return {
        ...state,
        seqHead: seq,
        counters: (env.payload.counters as CoreCounters) ?? state.counters,
        generatedAt: (env.payload.generated_at as string | null) ?? state.generatedAt,
      };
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

export interface CounterRow {
  label: string;
  v5: number;
  core: number;
  match: boolean;
}

/** Comparaison compteurs v5/Core (point 1.3) : écarts visibles, jamais masqués. */
export function compareCounters(v5: CoreCounters, core: CoreCounters): CounterRow[] {
  const rows: Array<[string, keyof CoreCounters]> = [
    ['Agents total', 'agents_total'],
    ['En cours', 'running'],
    ['Terminés', 'done'],
    ['Échoués', 'failed'],
    ['Bloqués', 'blocked'],
    ['Sessions SSH', 'ssh_sessions'],
    ['Messages chat', 'chat_messages'],
    ['Commandes Eve Run', 'commands_total'],
  ];
  return rows.map(([label, key]) => ({
    label,
    v5: v5[key],
    core: core[key],
    match: v5[key] === core[key],
  }));
}

export function buildHello(clientId: string, token: string, lastSeq: number): CoreEnvelope {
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
      channels: ['sys'],
    },
  };
}

export interface ShadowConnection {
  close(): void;
}

/**
 * Connexion shadow unique (pas de polling, spec §1) : hello, snapshot,
 * deltas poussés, heartbeat applicatif. Reconnexion = nouvel appel avec
 * le dernier seq connu (resync par replay ou snapshot côté Core).
 */
export function connectShadowCore(
  url: string,
  clientId: string,
  token: string,
  lastSeq: number,
  onState: (s: ShadowState) => void,
): ShadowConnection {
  let state: ShadowState = { ...initialShadowState, seqHead: lastSeq };
  const ws = new WebSocket(url);
  ws.onopen = () => ws.send(JSON.stringify(buildHello(clientId, token, lastSeq)));
  ws.onmessage = (event) => {
    try {
      const env = JSON.parse(String(event.data)) as CoreEnvelope;
      state = reduceShadow(state, env);
      if (env.type === 'sys.heartbeat') {
        ws.send(JSON.stringify({
          v: 1, kind: 'control', type: 'sys.heartbeat', id: `hb-${Date.now()}`,
          ts: new Date().toISOString(), channel: 'sys',
          actor: { client_id: clientId }, payload: {},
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
    state = { ...state, connected: false, lastError: 'connexion Core shadow échouée' };
    onState(state);
  };
  return { close: () => ws.close() };
}
