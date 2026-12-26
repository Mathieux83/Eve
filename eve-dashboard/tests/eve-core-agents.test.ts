import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  buildAgentsHello,
  buildCoreTree,
  coreAgentFilterOptions,
  coreAgentMetaLine,
  filterCoreAgents,
  initialCoreAgentsState,
  isActiveAgentCard,
  visibleAgentCards,
  reduceCoreAgents,
  type CoreAgentCard,
} from '../src/lib/eve-core-agents.ts';
import type { CoreEnvelope } from '../src/lib/eve-core-shadow.ts';

function card(partial: Partial<CoreAgentCard>): CoreAgentCard {
  return {
    agent_id: 1, name: 'Bob', role: 'coordinateur', category: 'coordinateurs',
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
    parent: { agent_id: 1, name: 'Bob', kind: 'coordinateurs' },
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
  assert.equal(coreAgentMetaLine(card({})), 'coordinateur');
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

test('compteurs accueil Core : vivant + terminés/échecs jour Paris + durée moyenne', async () => {
  const { coreAgentCounters } = await import('../src/lib/eve-core-agents.ts');
  const cards = [
    card({ agent_id: 2, name: 'Kevin', status: 'running' }),
    card({ agent_id: 29, name: 'Lola', status: 'blocked' }),
    card({ agent_id: 18, name: 'Tom', status: 'idle', job: null }),
  ];
  const assignments = [
    // Terminé le 25/12 à Paris (23:30Z = 00:30 Paris le 26 : hors jour).
    { assignment_id: 'a1', agent_id: 18, job: '0.3', status: 'done', outcome: 'done',
      started_at: '2026-12-25T09:00:00+00:00', ended_at: '2026-12-25T10:00:00+00:00' },
    { assignment_id: 'a2', agent_id: 40, job: '0.2', status: 'done', outcome: 'done',
      started_at: '2026-12-25T08:00:00+00:00', ended_at: '2026-12-25T10:00:00+00:00' },
    { assignment_id: 'a3', agent_id: 38, job: '0.1', status: 'failed', outcome: 'failed',
      started_at: '2026-12-25T09:30:00+00:00', ended_at: '2026-12-25T10:30:00+00:00' },
    { assignment_id: 'a4', agent_id: 7, job: 'hier', status: 'done', outcome: 'done',
      started_at: '2026-12-24T09:00:00+00:00', ended_at: '2026-12-24T10:00:00+00:00' },
    { assignment_id: 'a5', agent_id: 2, job: 'en cours', status: 'running', outcome: null,
      started_at: '2026-12-25T10:11:50+00:00', ended_at: null },
  ];
  // 25/12 12:00 Paris.
  const now = Date.parse('2026-12-25T11:00:00+00:00');
  const c = coreAgentCounters(cards, assignments as never, now);
  assert.equal(c.running, 1);
  assert.equal(c.blocked, 1);
  assert.equal(c.doneToday, 2);
  assert.equal(c.failedToday, 1);
  assert.equal(c.avgDoneSec, (3600 + 7200) / 2);
});

test('snapshot assignments/memory + delta unassign : historique sans re-snapshot', () => {
  let s = reduceCoreAgents(initialCoreAgentsState, env('agents.snapshot', {
    agents: [card({})],
    assignments: [{ assignment_id: 'a1', agent_id: 1, job: 'Supervision', status: 'running',
      outcome: null, started_at: '2026-12-25T09:00:00+00:00', ended_at: null }],
    memory: { '1': [{ kind: 'run', text: 'run précédent', ts: '2026-12-24T10:00:00+00:00' }] },
  }, 5));
  assert.equal(s.assignments.length, 1);
  assert.equal(s.memory['1'][0].text, 'run précédent');
  s = reduceCoreAgents(s, env('agents.unassigned', {
    card: card({ status: 'idle', job: null }),
    assignment: { assignment_id: 'a1', agent_id: 1, job: 'Supervision', status: 'done',
      outcome: 'done', summary: 'preuve', started_at: '2026-12-25T09:00:00+00:00',
      ended_at: '2026-12-25T10:00:00+00:00' },
    memory: [{ kind: 'run', text: 'Supervision — issue done. preuve', ts: '2026-12-25T10:00:00+00:00' }],
  }, 6));
  assert.equal(s.assignments.length, 1, 'upsert par assignment_id, pas de doublon');
  assert.equal(s.assignments[0].outcome, 'done');
  assert.equal(s.memory['1'][0].text, 'Supervision — issue done. preuve');
});

test('bloqués vivants Core : dédupliqués, archivés exclus, aucun mock', async () => {
  const { blockedCoreAgents } = await import('../src/lib/eve-core-agents.ts');
  const cards = [
    card({ agent_id: 29, name: 'Lola', status: 'blocked' }),
    card({ agent_id: 29, name: 'Lola', status: 'blocked' }),
    card({ agent_id: 2, name: 'Kevin', status: 'running' }),
    card({ agent_id: 99, name: 'Archive', status: 'blocked', archived: true }),
  ];
  assert.deepEqual(blockedCoreAgents(cards).map((c) => c.agent_id), [29]);
  assert.deepEqual(blockedCoreAgents([card({ status: 'running' })]), []);
});

test('journal agent Core : assignments + memory, chronologique, même ID', async () => {
  const { agentJournal } = await import('../src/lib/eve-core-agents.ts');
  const assignments = [
    { assignment_id: 'a1', agent_id: 29, job: '1.1 publication', status: 'done',
      outcome: 'done', summary: 'preuve live', started_at: '2026-12-25T10:20:00+00:00',
      ended_at: '2026-12-25T10:40:00+00:00' },
    { assignment_id: 'a2', agent_id: 2, job: 'autre agent', status: 'running',
      outcome: null, started_at: '2026-12-25T10:00:00+00:00', ended_at: null },
  ];
  const memory = { '29': [
    { kind: 'lesson', text: 'coalescing 1 s', ts: '2026-12-25T10:45:00+00:00' },
  ] };
  const entries = agentJournal(29, assignments as never, memory);
  assert.deepEqual(entries.map((e) => e.kind), ['assign', 'done', 'lesson']);
  assert.match(entries[0].text, /1\.1 publication/);
  assert.match(entries[1].text, /preuve live/);
  assert.deepEqual(agentJournal(51, assignments as never, memory), []);
});

test('filtres registre 3bis.6 : famille, sous-categorie, statut, tag (meme source push)', () => {
  const cards = [
    card({ agent_id: 2, name: 'Kevin', family: 'coordinateurs', subcategory: 'coordination', tags: ['api', 'websocket'], status: 'running' }),
    card({ agent_id: 28, name: 'Theo', role: 'worker', category: 'workers', family: 'workers', subcategory: 'backend/api-serveur', tags: ['api'], status: 'idle', job: null }),
    card({ agent_id: 53, name: 'Noah', role: 'testeur', category: 'testeurs', family: 'testeurs', subcategory: 'ui-responsive', tags: ['ui'], status: 'blocked' }),
  ];
  assert.deepEqual(filterCoreAgents(cards, { family: 'workers' }).map((c) => c.agent_id), [28]);
  assert.deepEqual(filterCoreAgents(cards, { subcategory: 'backend/api-serveur' }).map((c) => c.agent_id), [28]);
  assert.deepEqual(filterCoreAgents(cards, { status: 'idle' }).map((c) => c.agent_id), [28]);
  assert.deepEqual(filterCoreAgents(cards, { tag: 'api' }).map((c) => c.agent_id), [2, 28]);
  assert.deepEqual(filterCoreAgents(cards, { family: 'workers', tag: 'ui' }), []);
  assert.deepEqual(filterCoreAgents(cards, {}).map((c) => c.agent_id), [2, 28, 53]);
  const opts = coreAgentFilterOptions(cards);
  assert.deepEqual(opts.families, ['coordinateurs', 'testeurs', 'workers']);
  assert.ok(opts.subcategories.includes('backend/api-serveur'));
  assert.deepEqual(opts.tags, ['api', 'ui', 'websocket']);
  assert.deepEqual(opts.statuses, ['blocked', 'idle', 'running']);
});

test('badges famille/sous-categorie 3bis.6', async () => {
  const { coreAgentBadges } = await import('../src/lib/eve-core-agents.ts');
  assert.deepEqual(
    coreAgentBadges(card({ family: 'workers', subcategory: 'backend/api-serveur' })),
    ['workers', 'backend/api-serveur'],
  );
  assert.deepEqual(coreAgentBadges(card({})), ['coordinateurs']);
});

test('agents visibles: actifs seuls par defaut, inactifs sur demande explicite', () => {
  const cards = [
    card({ agent_id: 19, name: 'Jade', status: 'running' }),
    card({ agent_id: 20, name: 'Max', status: 'idle' }),
    card({ agent_id: 21, name: 'Zoe', status: 'blocked' }),
    card({ agent_id: 22, name: 'Eli', status: 'idle', archived: true }),
  ];
  assert.equal(isActiveAgentCard(cards[0]), true);
  assert.equal(isActiveAgentCard(cards[1]), false);
  assert.deepEqual(visibleAgentCards(cards, false).map((c) => c.agent_id), [19, 21]);
  assert.deepEqual(visibleAgentCards(cards, true).map((c) => c.agent_id), [19, 20, 21]);
});

test('carte agent: journal et commandes en bas, cartes scrollables bornees, filtre inactifs', () => {
  const src = (rel: string) => readFileSync(new URL('../src/' + rel, import.meta.url), 'utf8');
  const agents = src('CoreAgents.tsx');
  assert.match(agents, /showInactive/);
  assert.match(agents, /Afficher les inactifs/);
  assert.match(agents, /agent-journal/);
  assert.match(agents, /agent-commands/);
  assert.match(agents, /agentRunCommands/);
  assert.doesNotMatch(agents, /Journal de \{journalCard\.name\}/);
  const css = src('styles.css');
  assert.match(css, /\.agent-journal \{[^}]*max-height:/);
  assert.match(css, /\.agent-journal \{[^}]*overflow-y: auto/);
  assert.match(css, /\.agent-commands \{[^}]*max-height:/);
  assert.match(css, /\.agent-commands \{[^}]*overflow-y: auto/);
});

test('compteur Agents coherent sous recherche/filtre: affiches comptes sur matched', () => {
  const agents = readFileSync(new URL('../src/CoreAgents.tsx', import.meta.url), 'utf8');
  assert.match(agents, /displayedActive/);
  assert.match(agents, /displayedInactive/);
  assert.doesNotMatch(agents, /\{active\.length\} actif/);
});
