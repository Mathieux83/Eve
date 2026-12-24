/**
 * Seam unique frontend <-> backend Eve (plan transposition, étape 1.2).
 * Les sections ne connaissent que `EveClient`. Deux adapters :
 * - mock : données fictives du template Mix (hors Tauri, ou fallback étiqueté) ;
 * - Tauri IPC : commande Rust `get_agents` lisant le status.json réel de la v5.
 * Prototype : seule la section Sous-Agents est branchée en réel ; les autres
 * sections restent mock derrière ce seam (étiquetage fictif du template conservé).
 */
import type { Agent, AgentStatus } from '../data';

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

export interface EveClient {
  getAgents(): Promise<AgentsResult>;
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

export const mockClient: EveClient = {
  async getAgents(): Promise<AgentsResult> {
    return {
      agents: await mockAgents(),
      source: 'mock',
      detail: 'Données fictives du template (mock) : aucune connexion au statut réel.',
    };
  },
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
};

/** Détection Tauri v2 : le runtime injecte __TAURI_INTERNALS__ dans la webview. */
export function isTauri(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

export const eveClient: EveClient = isTauri() ? tauriClient : mockClient;
