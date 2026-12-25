import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  fallbackPlanNodes,
  fetchPlanSourceFile,
  fetchPlanSourceFiles,
  matchPlanSourceFile,
  writePlanSourceFile,
  getCorePlansState,
  initialCorePlansState,
  isDoneUnproven,
  planAncestors,
  planNodeStatusLabel,
  planProgressExplanation,
  planStatusLabel,
  prunePlanTree,
  publishCorePlansState,
  reduceCorePlans,
  searchPlanNodes,
  subscribeCorePlans,
  type CorePlanNode,
} from '../src/lib/eve-core-plans.ts';
import type { CoreEnvelope } from '../src/lib/eve-core-shadow.ts';
import { PanelApiError, registerCorePanelTransport } from '../src/lib/eve-core-panel.ts';

function node(partial: Partial<CorePlanNode>): CorePlanNode {
  return {
    id: 'plan-eve-core',
    parent_id: null,
    kind: 'plan',
    title: 'Plan Eve Core',
    status: 'actif',
    project_id: 'eve-core',
    depends_on: [],
    weight: 1,
    progress_official_pct: 5,
    proven_points: 3,
    total_points: 58,
    root_id: 'plan-eve-core',
    position: 0,
    children: [],
    ...partial,
  };
}

const point = node({
  id: 'etape-4-ui-jade-id19',
  parent_id: 'etape-4',
  kind: 'point',
  title: 'Plans live UI (Jade ID19)',
  status: 'en_cours',
  agent_id: 19,
  task_id: 'etape4-plans-ui',
  declared_progress_pct: 40,
  progress_official_pct: 0,
  proven_points: 0,
  total_points: 1,
  source: 'etape4-jade-id19',
  updated_at: '2026-12-25T02:46:49+01:00',
});
const etape = node({
  id: 'etape-4',
  parent_id: 'plan-eve-core',
  kind: 'etape',
  title: 'Étape 4 — Plans live',
  status: 'en_cours',
  progress_official_pct: 50,
  proven_points: 1,
  total_points: 2,
  children: [point],
});
const root = node({ children: [etape] });
const otherRoot = node({
  id: 'plan-audit',
  title: "Plan d'audit",
  project_id: 'eve',
  progress_official_pct: null,
  proven_points: 0,
  total_points: 0,
  root_id: 'plan-audit',
});

function env(type: string, payload: Record<string, unknown>, seq?: number): CoreEnvelope {
  return {
    v: 1, kind: 'event', type, id: '01J', seq: seq ?? null,
    ts: '2026-12-25T03:00:00+01:00', channel: 'plans',
    actor: { client_id: 'eve-core' }, payload,
  };
}

function snapshotPayload(plans: CorePlanNode[]): Record<string, unknown> {
  const flat: CorePlanNode[] = [];
  const walk = (n: CorePlanNode) => { flat.push(n); (n.children ?? []).forEach(walk); };
  plans.forEach(walk);
  return {
    source: 'eve-core-plans',
    generated_at: '2026-12-25T03:00:00+01:00',
    plans,
    nodes: flat,
    counts: {
      plans: plans.length,
      nodes: flat.length,
      etapes: flat.filter((n) => n.kind === 'etape').length,
      points: flat.filter((n) => n.kind === 'point').length,
    },
    seq_head: 2408,
  };
}

test('snapshot plans : arbre, plat, compteurs, progression officielle distincte de l’estimation', () => {
  let s = reduceCorePlans(initialCorePlansState, env('sys.welcome', { seq_head: 2408 }));
  assert.equal(s.connected, true);
  s = reduceCorePlans(s, env('plans.snapshot', snapshotPayload([root, otherRoot]), 2408));
  assert.equal(s.snapshotReceived, true);
  assert.equal(s.plans.length, 2);
  assert.equal(s.nodes.length, 4);
  assert.deepEqual(s.counts, { plans: 2, nodes: 4, etapes: 1, points: 1 });
  assert.equal(s.plans[0].progress_official_pct, 5);
  assert.equal(s.plans[0].proven_points, 3);
  assert.equal(s.plans[0].total_points, 58);
  const jade = s.nodes.find((n) => n.id === 'etape-4-ui-jade-id19');
  assert.equal(jade?.agent_id, 19);
  assert.equal(jade?.declared_progress_pct, 40);
  assert.equal(jade?.progress_official_pct, 0);
});

test('node_changed : racine recalculée remplacée, plat et compteurs resynchronisés sans refresh', () => {
  let s = reduceCorePlans(initialCorePlansState, env('plans.snapshot', snapshotPayload([root, otherRoot]), 10));
  const donePoint = { ...point, status: 'termine', proof: 'tests verts + exe validé', progress_official_pct: 100, proven_points: 1 };
  const newEtape = { ...etape, status: 'termine', progress_official_pct: 100, proven_points: 2, children: [donePoint] };
  const newRoot = { ...root, progress_official_pct: 7, proven_points: 4, children: [newEtape] };
  s = reduceCorePlans(s, env('plans.node_changed', { node: donePoint, plan: newRoot }, 11));
  assert.equal(s.seqHead, 11);
  assert.equal(s.plans[0].progress_official_pct, 7);
  assert.equal(s.nodes.find((n) => n.id === point.id)?.status, 'termine');
  assert.equal(s.nodes.find((n) => n.id === point.id)?.proof, 'tests verts + exe validé');
  assert.equal(s.counts.nodes, 4);
  assert.equal(s.lastEvent, 'plans.node_changed');
});

test('imported et purged : snapshot appliqué, purge rapportée', () => {
  let s = reduceCorePlans(initialCorePlansState, env('plans.snapshot', snapshotPayload([root, otherRoot]), 10));
  s = reduceCorePlans(s, env('plans.imported', {
    report: { imported: 1 },
    snapshot: snapshotPayload([root]),
  }, 12));
  assert.equal(s.plans.length, 1);
  assert.equal(s.lastEvent, 'plans.imported');
  s = reduceCorePlans(s, env('plans.purged', {
    purged: ['plan-audit'],
    snapshot: snapshotPayload([root]),
  }, 13));
  assert.deepEqual(s.lastPurged, ['plan-audit']);
  assert.equal(s.lastEvent, 'plans.purged');
});

test('erreur scope plans et resync : état honnête, snapshot précédent conservé étiqueté', () => {
  let s = reduceCorePlans(initialCorePlansState, env('plans.snapshot', snapshotPayload([root]), 10));
  s = reduceCorePlans(s, {
    ...env('sys.error', { code: 'forbidden_scope', details: { required_scope: 'plans:read' } }),
    kind: 'error',
  });
  assert.match(s.lastError ?? '', /plans:read/);
  assert.equal(s.plans.length, 1);
  s = reduceCorePlans(s, env('sys.resync_required', {}));
  assert.match(s.lastError ?? '', /resync/);
  const before = s.lastError;
  s = reduceCorePlans(s, {
    ...env('sys.error', { code: 'forbidden_scope', details: { required_scope: 'monitor:read' } }),
    kind: 'error',
  });
  assert.equal(s.lastError, before);
});

test('recherche et filtres projet/statut : ancêtres conservés, accents ignorés', () => {
  const tree = [root, otherRoot];
  const bySearch = prunePlanTree(tree, { query: 'etape 4 ui jade', project: 'all', status: 'all' });
  assert.equal(bySearch.length, 1);
  assert.equal(bySearch[0].node.id, 'plan-eve-core');
  assert.equal(bySearch[0].children[0].children[0].node.id, point.id);
  const byProject = prunePlanTree(tree, { query: '', project: 'eve', status: 'all' });
  assert.deepEqual(byProject.map((i) => i.node.id), ['plan-audit']);
  const byStatus = prunePlanTree(tree, { query: '', project: 'all', status: 'en_cours' });
  assert.equal(byStatus[0].children[0].node.id, 'etape-4');
  const none = prunePlanTree(tree, { query: 'introuvable', project: 'all', status: 'all' });
  assert.equal(none.length, 0);
});

test('recherche globale plans : titre, projet, statut, agent ID permanent, source', () => {
  const nodes = [root, etape, point, otherRoot];
  assert.deepEqual(searchPlanNodes(nodes, 'jade id 19').map((n) => n.id), [point.id]);
  assert.deepEqual(searchPlanNodes(nodes, 'eve-core en cours').map((n) => n.id), ['etape-4', point.id]);
  assert.deepEqual(searchPlanNodes(nodes, 'audit').map((n) => n.id), ['plan-audit']);
  assert.equal(searchPlanNodes(nodes, '').length, 0);
});

test('ancêtres pour navigation ciblée et libellés de statut', () => {
  assert.deepEqual(planAncestors([root, otherRoot], point.id), ['plan-eve-core', 'etape-4']);
  assert.deepEqual(planAncestors([root], 'plan-eve-core'), []);
  assert.deepEqual(planAncestors([root], 'inconnu'), []);
  assert.equal(planStatusLabel('en_attente_decision'), 'En attente de décision');
  assert.equal(planStatusLabel('bloque'), 'Bloqué');
  assert.equal(planStatusLabel('failed'), 'Échec');
});

test('repli instantané : conversion étiquetée, aucune progression officielle inventée', () => {
  const fallback = fallbackPlanNodes([
    {
      id: 'plan-audit', title: "Plan d'audit", status: 'actif',
      source: '~/workspace/plans/plan-audit.md', updated: '24 déc. 2026, 01:50',
      children: [{ id: 'audit-x', title: 'Audit X', status: 'termine', progress: 'Must fermé' }],
    },
  ]);
  assert.equal(fallback.length, 1);
  assert.equal(fallback[0].kind, 'plan');
  assert.equal(fallback[0].progress_official_pct, null);
  assert.equal(fallback[0].children?.[0].kind, 'etape');
  assert.equal(fallback[0].children?.[0].parent_id, 'plan-audit');
  assert.equal(fallback[0].children?.[0].progress_note, 'Must fermé');
  assert.equal(fallback[0].children?.[0].progress_official_pct, null);
});

test('terminé importé sans preuve : libellé distinct, officielle expliquée, jamais vert implicite', () => {
  const unproven = node({
    id: 'point-importe', kind: 'point', status: 'termine', proof: null,
    progress_official_pct: 0, proven_points: 0, unproven_points: 1, total_points: 1,
    done_unproven: true,
  });
  assert.equal(isDoneUnproven(unproven), true);
  assert.equal(planNodeStatusLabel(unproven), 'Terminé (non prouvé)');
  assert.match(planProgressExplanation(unproven), /Officielle 0 %/);
  assert.match(planProgressExplanation(unproven), /0\/1 points prouvés/);
  assert.match(planProgressExplanation(unproven), /1 terminé\(s\) non prouvé\(s\) non compté\(s\)/);
  const proven = { ...unproven, proof: 'cargo test vert', progress_official_pct: 100, proven_points: 1, unproven_points: 0, done_unproven: false };
  assert.equal(isDoneUnproven(proven), false);
  assert.equal(planNodeStatusLabel(proven), 'Terminé');
  assert.doesNotMatch(planProgressExplanation(proven), /non prouvé/);
  // Ancien Core sans champs : repli local même sémantique.
  const legacy = node({ kind: 'point', status: 'termine', proof: null, proven_points: 0, total_points: 1 });
  assert.equal(isDoneUnproven(legacy), true);
  assert.equal(planNodeStatusLabel(legacy), 'Terminé (non prouvé)');
  // Étape terminée dont tous les points sont prouvés : pas non prouvée.
  const etapeProuvee = node({ kind: 'etape', status: 'termine', proof: null, proven_points: 2, total_points: 2 });
  assert.equal(isDoneUnproven(etapeProuvee), false);
  assert.deepEqual(searchPlanNodes([unproven], 'non prouvé').map((n) => n.id), ['point-importe']);
});

test('store plans : publication et abonnement pour recherche globale et sidebar', () => {
  const seen: number[] = [];
  const unsubscribe = subscribeCorePlans((s) => seen.push(s.nodes.length));
  const s = reduceCorePlans(initialCorePlansState, env('plans.snapshot', snapshotPayload([root]), 1));
  publishCorePlansState(s);
  assert.equal(getCorePlansState().nodes.length, 3);
  assert.deepEqual(seen, [3]);
  unsubscribe();
  publishCorePlansState(initialCorePlansState);
  assert.deepEqual(seen, [3]);
});

test('source plans 4.2 : liste/lecture/ecriture CAS via transport panneau, conflit 409 type', async () => {
  const off = registerCorePanelTransport({ apiBase: 'https://core.test:2027', token: 'jeton-test' });
  const calls: Array<{ url: string; init?: RequestInit }> = [];
  const meta = { source_key: 'abc123', file_name: 'plan-audit.md', display_path: 'C:/plans/plan-audit.md',
    project_id: 'eve-core', exists: true, size: 12, sha256: 'a'.repeat(64), error: null };
  const fetchFn = async (url: string, init?: RequestInit) => {
    calls.push({ url, init });
    const body = init?.method === 'PUT'
      ? { ok: true, result: { source_key: 'abc123', file_name: 'plan-audit.md', base_sha256: 'a'.repeat(64),
          new_sha256: 'b'.repeat(64), backup_name: 'plan-audit.md.bak-20261225-140000', size: 20, replayed: false } }
      : url.endsWith('/source-files')
        ? { ok: true, result: { files: [meta] } }
        : { ok: true, result: { ...meta, content: '# Plan\n' } };
    return new Response(JSON.stringify(body), { status: 200, headers: { 'content-type': 'application/json' } });
  };
  try {
    const files = await fetchPlanSourceFiles(fetchFn);
    assert.equal(files[0].file_name, 'plan-audit.md');
    const read = await fetchPlanSourceFile('abc123', fetchFn);
    assert.equal(read.content, '# Plan\n');
    const written = await writePlanSourceFile('abc123', '# Plan v2\n', 'a'.repeat(64), 'srccmd-1', fetchFn);
    assert.match(written.backup_name ?? '', /\.bak-/);
    const put = calls.find((c) => c.init?.method === 'PUT');
    assert.equal(put?.url, 'https://core.test:2027/api/v1/plans/source-files/abc123');
    assert.equal((put?.init?.headers as Record<string, string>)['if-match'], 'a'.repeat(64));
    assert.equal((put?.init?.headers as Record<string, string>).authorization, 'Bearer jeton-test');
    const conflict = async () => new Response(JSON.stringify(
      { code: 'conflict', message: 'CAS', details: { current_sha256: 'c'.repeat(64) } }), { status: 409 });
    await assert.rejects(() => writePlanSourceFile('abc123', '# x\n', 'a'.repeat(64), 'srccmd-2', conflict),
      (e: unknown) => e instanceof PanelApiError && e.status === 409 && e.code === 'conflict');
    // Matching noeud -> fichier declare : unique seulement, ambiguite refusee.
    assert.equal(matchPlanSourceFile(files, { source: 'plan-audit.md', project_id: 'eve-core' })?.source_key, 'abc123');
    assert.equal(matchPlanSourceFile(files, { source: 'autre.md', project_id: null }), null);
    const dup = [...files, { ...files[0], source_key: 'def456', project_id: 'autre' }];
    assert.equal(matchPlanSourceFile(dup, { source: 'plan-audit.md', project_id: null }), null);
    assert.equal(matchPlanSourceFile(dup, { source: 'plan-audit.md', project_id: 'autre' })?.source_key, 'def456');
  } finally { off(); }
});
