import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  buildAgentsHello,
  buildCoreTree,
  coreAgentMetaLine,
  initialCoreAgentsState,
  reduceCoreAgents,
  type CoreAgentCard,
} from '../src/lib/eve-core-agents.ts';
import type { CoreEnvelope } from '../src/lib/eve-core-shadow.ts';

function card(partial: Partial<CoreAgentCard>): CoreAgentCard {
  return {
    agent_id: 1, name: 'Bob', role: 'superviseur', category: 'superviseurs',
    archived: false, parent: { agent_id: 0, name: 'Eve', kind: 'direction' },
    job: 'Supervision', task: 'Supervision', task_id: 't1', status: 'running',
    status_reason: '', progress_official_pct: 60, progress_own_pct: 60,
    progress_estimate_pct: 80, progress_estimate_label: 'estimation déclarée',
    points_proven_weight: 30, points_total_weight: 50, validated: false,
    frozen: false, started_at: '2026-12-24T22:00:00+01:00',
    project_id: 'eve-core', repo_id: 'Eve', sub_workers: [], sub_worker_count: 0,
    ...partial,
  };
}
function env(type: string, payload: Record<string, unknown>, seq?: number): CoreEnvelope {
  return {
    v: 1, kind: 'event', type, id: '01J', seq: seq ?? null,
    ts: '2026-12-24T22:00:00+01:00', channel: 'agents',
    actor: { client_id: 'eve-core' }, payload,
  };
}

test('snapshot + delta carte complète, même source Liste/Pyramide', () => {
  const bob = card({});
  const theo = card({
    agent_id: 28, name: 'Théo', role: 'worker', category: 'workers',
    parent: { agent_id: 1, name: 'Bob', kind: 'superviseurs' },
    progress_official_pct: 99, progress_estimate_pct: null,
  });
  const idle = card({ agent_id: 2, name: 'Kevin', status: 'idle', job: null, progress_official_pct: null });
  let s = reduceCoreAgents(initialCoreAgentsState, env('agents.snapshot', { agents: [theo, bob, idle] }, 5));
  assert.deepEqual(s.cards.map((c) => c.agent_id), [1, 2, 28]);
  // Delta progression : mise à jour en place, estimation séparée conservée.
  s = reduceCoreAgents(s, env('agents.progress_changed', {
    card: card({ progress_official_pct: 99, progress_estimate_pct: 80 }),
  }, 6));
  assert.equal(s.seqHead, 6);
  assert.equal(s.cards.find((c) => c.agent_id === 1)?.progress_official_pct, 99);
  assert.equal(s.cards.find((c) => c.agent_id === 1)?.progress_estimate_pct, 80);
  // Pyramide : Bob racine (Eve inactive), Théo enfant, Kevin inactif hors pyramide.
  const tree = buildCoreTree(s.cards);
  assert.equal(tree.length, 1);
  assert.equal(tree[0].card.name, 'Bob');
  assert.equal(tree[0].children[0].card.name, 'Théo');
});

test('hello agents + resync/erreur dans le reducer', () => {
  const hello = buildAgentsHello('dashboard-pc', 'jeton-test', 7);
  assert.deepEqual(hello.payload.channels, ['sys', 'agents']);
  assert.equal(hello.payload.last_seq, 7);
  let s = reduceCoreAgents(initialCoreAgentsState, env('sys.resync_required', {}));
  assert.match(s.lastError ?? '', /resync/);
  s = reduceCoreAgents(s, { ...env('sys.error', { code: 'forbidden_scope' }), kind: 'error' });
  assert.equal(s.lastError, 'forbidden_scope');
});

test('carte 61 : rôle · famille/sous-catégorie, spécialité, tags, skills résumé', () => {
  const iris = card({
    agent_id: 37, name: 'Iris', role: 'worker', category: 'workers',
    family: 'workers', subcategory: 'backend/jobs-integrations',
    specialty: 'jobs et intégrations', tags: ['jobs', 'intégrations', 'files'],
    skills: { model_invoked: ['mp-tdd', 'ponytail'], manual_named: ['security-audit'], user_invoked_on_mathieux_demand: [] },
  });
  const line = coreAgentMetaLine(iris);
  assert.match(line, /worker · workers\/backend\/jobs-integrations/);
  assert.match(line, /jobs et intégrations/);
  assert.match(line, /jobs, intégrations, files/);
  assert.match(line, /skills 2 model · 1 manuel/);
  // Carte héritée sans métadonnées 61 : rôle seul, aucun crash.
  assert.equal(coreAgentMetaLine(card({})), 'superviseur');
});

test('pyramide registre : 61 identités libres affichées par famille/sous-catégorie, affectation active conservée', async () => {
  const { buildCoreRegistryPyramid } = await import('../src/lib/eve-core-agents.ts');
  const eve = card({ agent_id: 0, name: 'Eve', role: 'direction', category: 'direction', family: 'direction', subcategory: 'orchestration', specialty: 'orchestration', status: 'idle', job: null, parent: null });
  const jade = card({ agent_id: 19, name: 'Jade', role: 'worker', category: 'workers', family: 'workers', subcategory: 'frontend/composants-interactions', specialty: 'composants et interactions', tags: ['composants', 'interactions'], skills: { model_invoked: ['mp-tdd', 'frontend-ui-engineering'] }, status: 'idle', job: null, parent: null });
  const tom = card({ agent_id: 18, name: 'Tom', role: 'worker', category: 'workers', family: 'workers', subcategory: 'frontend/composants-interactions', specialty: 'composants et interactions', status: 'running', job: 'Pyramide Core', parent: { agent_id: 10, name: 'Otto', kind: 'superviseurs' } });
  const otto = card({ agent_id: 10, name: 'Otto', role: 'superviseur', category: 'superviseurs', family: 'superviseurs', subcategory: 'supervision', status: 'idle', job: null, parent: null });
  const archived = card({ agent_id: 99, name: 'Archive', archived: true, status: 'idle', job: null });
  const groups = buildCoreRegistryPyramid([jade, archived, tom, otto, eve]);
  assert.deepEqual(groups.map((g) => g.family), ['direction', 'superviseurs', 'workers']);
  const workers = groups.find((g) => g.family === 'workers')!;
  assert.equal(workers.total, 2);
  assert.equal(workers.active, 1);
  assert.equal(workers.free, 1);
  assert.equal(workers.subgroups[0].label, 'frontend/composants-interactions');
  assert.deepEqual(workers.subgroups[0].cards.map((c) => c.agent_id), [18, 19]);
  // Sans aucune affectation, la pyramide registre n'est jamais vide.
  const idleOnly = buildCoreRegistryPyramid([eve, jade, otto]);
  assert.equal(idleOnly.reduce((n, g) => n + g.total, 0), 3);
  assert.equal(idleOnly.every((g) => g.active === 0 && g.free === g.total), true);
});

test('recherche registre Core : nom, ID, famille, spécialité, tags, skills, accents ignorés', async () => {
  const { searchCoreAgents, matchesCoreAgent } = await import('../src/lib/eve-core-agents.ts');
  const jade = card({ agent_id: 19, name: 'Jade', role: 'worker', family: 'workers', subcategory: 'frontend/composants-interactions', specialty: 'composants et interactions', tags: ['ergonomie'], skills: { model_invoked: ['mp-tdd'], manual_named: ['security-audit'] }, status: 'idle', job: null });
  const theo = card({ agent_id: 28, name: 'Théo', role: 'worker', family: 'workers', subcategory: 'backend/api-serveur', specialty: 'API serveur', tags: ['api'], skills: { model_invoked: ['rest-api-design'] }, status: 'idle', job: null });
  assert.deepEqual(searchCoreAgents([jade, theo], 'jade').map((c) => c.agent_id), [19]);
  assert.deepEqual(searchCoreAgents([jade, theo], '19').map((c) => c.agent_id), [19]);
  assert.deepEqual(searchCoreAgents([jade, theo], 'id 28').map((c) => c.agent_id), [28]);
  assert.deepEqual(searchCoreAgents([jade, theo], 'theo').map((c) => c.agent_id), [28]);
  assert.deepEqual(searchCoreAgents([jade, theo], 'composants-interactions').map((c) => c.agent_id), [19]);
  assert.deepEqual(searchCoreAgents([jade, theo], 'ergonomie').map((c) => c.agent_id), [19]);
  assert.deepEqual(searchCoreAgents([jade, theo], 'security-audit').map((c) => c.agent_id), [19]);
  assert.deepEqual(searchCoreAgents([jade, theo], 'workers').map((c) => c.agent_id), [19, 28]);
  assert.deepEqual(searchCoreAgents([jade, theo], 'libre').map((c) => c.agent_id), [19, 28]);
  assert.equal(matchesCoreAgent(jade, 'jade mp-tdd'), true);
  assert.equal(matchesCoreAgent(jade, 'jade rest-api'), false);
  assert.deepEqual(searchCoreAgents([jade, theo], '  ').map((c) => c.agent_id), [19, 28]);
});

test('store registre Core : publication et abonnement pour la recherche globale', async () => {
  const { publishCoreRegistryCards, getCoreRegistryCards, subscribeCoreRegistry } = await import('../src/lib/eve-core-agents.ts');
  const seen: number[] = [];
  const unsub = subscribeCoreRegistry((cards) => seen.push(cards.length));
  publishCoreRegistryCards([card({ agent_id: 19, name: 'Jade' })]);
  assert.equal(getCoreRegistryCards().length, 1);
  assert.deepEqual(seen, [1]);
  unsub();
  publishCoreRegistryCards([]);
  assert.deepEqual(seen, [1]);
});
