import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  RunApiError,
  activeRunLanes,
  agentRunCommands,
  cancelRun,
  deferredLabel,
  groupRunsPyramid,
  initialCoreRunState,
  reduceCoreRun,
  registerCoreRunTransport,
  runCounts,
  runHistoryGroups,
  submitRun,
} from '../src/lib/eve-core-run.ts';
import type { CoreEnvelope } from '../src/lib/eve-core-shadow.ts';

function env(type: string, payload: Record<string, unknown>, seq?: number): CoreEnvelope {
  return {
    v: 1, kind: 'event', type, id: '01J', seq: seq ?? null,
    ts: '2026-12-25T05:35:00+01:00', channel: 'run',
    correlation_id: null, actor: { client_id: 'eve-core' }, payload,
  };
}
const run = (id: string, status: string, extra: Record<string, unknown> = {}) => ({
  id, cmd_redacted: `Write-Output '${id}'`, cwd: null, lane: null, tags: [],
  heavy: false, gh: false, git_keys: [], status, exit_code: null,
  submitted_by: 'dashboard-pc', submitted_at: '2026-12-25T05:35:00+01:00',
  started_at: null, finished_at: null, timeout_s: 600,
  deferred_reason: null, dispatched: false, cancel_requested: false,
  output_tail: '', output_bytes: 0, output_truncated: false, shadow: true,
  ...extra,
});

test('snapshot WSS run : bridge/lanes/shadow/v5, runs parsés, compteurs réels', () => {
  let s = reduceCoreRun(initialCoreRunState, env('sys.welcome', { seq_head: 10, channels: ['sys', 'run'] }));
  assert.equal(s.connected, true);
  assert.equal(s.subscribed, true);
  s = reduceCoreRun(s, env('run.snapshot', {
    runs: [run('a', 'queued', { deferred_reason: 'mutex_git_repo:eve' }), run('b', 'running', { lane: 'w1' }), run('c', 'finished', { exit_code: 0, output_tail: 'ok\r\n' })],
    lanes: 3, bridge_online: true, bridge_pid: 1234,
    executor: 'core-shadow', v5_executor: 'prod-intacte', shadow: true,
  }, 10));
  assert.equal(s.snapshotReceived, true);
  assert.equal(s.bridgeOnline, true);
  assert.equal(s.bridgePid, 1234);
  assert.equal(s.lanes, 3);
  assert.equal(s.v5Executor, 'prod-intacte');
  assert.deepEqual(runCounts(s.runs), { queued: 1, running: 1, deferred: 1, finished: 1 });
  assert.equal(s.runs.find((r) => r.id === 'c')?.output, 'ok\r\n');
});

test('welcome sans canal run : abonnement refusé honnête', () => {
  const s = reduceCoreRun(initialCoreRunState, env('sys.welcome', { seq_head: 1, channels: ['sys', 'agents'] }));
  assert.equal(s.subscribed, false);
  assert.equal(s.bridgeOnline, null);
});

test('événements queued/deferred/started/output/finished/cancelled : delta live sans doublon', () => {
  let s = reduceCoreRun(initialCoreRunState, env('run.snapshot', { runs: [], lanes: 3, bridge_online: true, shadow: true }, 1));
  s = reduceCoreRun(s, env('run.queued', { run: run('x', 'queued'), shadow: true }, 2));
  s = reduceCoreRun(s, env('run.deferred', { run: run('x', 'queued', { deferred_reason: 'voies_pleines' }), reason: 'voies_pleines', shadow: true }, 3));
  assert.equal(s.runs.length, 1);
  assert.equal(s.runs[0].deferred_reason, 'voies_pleines');
  s = reduceCoreRun(s, env('run.started', { run: run('x', 'running', { dispatched: true }), shadow: true }, 4));
  s = reduceCoreRun(s, env('run.output', { id: 'x', chunk: 'bonjour-', offset: 8, shadow: true }, 5));
  s = reduceCoreRun(s, env('run.output', { id: 'x', chunk: 'shadow\r\n', offset: 16, shadow: true }, 6));
  assert.equal(s.runs[0].output, 'bonjour-shadow\r\n');
  s = reduceCoreRun(s, env('run.finished', { run: run('x', 'finished', { exit_code: 0, output_tail: 'bonjour-shadow\r\n' }), shadow: true }, 7));
  assert.equal(s.runs[0].status, 'finished');
  assert.equal(s.runs[0].output, 'bonjour-shadow\r\n');
  s = reduceCoreRun(s, env('run.cancelled', { run: run('y', 'cancelled', { exit_code: 130 }), shadow: true }, 8));
  assert.equal(s.runs[0].id, 'y');
  assert.deepEqual(runCounts(s.runs), { queued: 0, running: 0, deferred: 0, finished: 2 });
});

test('raisons deferred traduites, inconnue conservée telle quelle', () => {
  assert.match(deferredLabel('bridge_offline'), /pont/);
  assert.match(deferredLabel('mutex_git_repo:eve'), /mutex git/);
  assert.match(deferredLabel('mutex_gh'), /gh/);
  assert.match(deferredLabel('cpu_92_heavy_differee'), /CPU/);
  assert.match(deferredLabel('voies_pleines'), /voies/);
  assert.match(deferredLabel('voie_w1_occupee'), /voie/);
  assert.equal(deferredLabel('raison_future'), 'raison_future');
  assert.equal(deferredLabel(null), null);
});

test('pyramide exécuté par > voie/tâche > commande, sans inventer de tâche', () => {
  const runs = [
    run('1', 'running', { submitted_by: 'agent-vm', lane: 'jade' }),
    run('2', 'queued', { submitted_by: 'agent-vm', lane: 'jade' }),
    run('3', 'finished', { submitted_by: 'dashboard-pc', lane: null }),
  ].map((r) => reduceCoreRun(initialCoreRunState, env('run.queued', { run: r })).runs[0]);
  const groups = groupRunsPyramid(runs);
  assert.equal(groups.length, 2);
  const vm = groups.find((g) => g.executor === 'agent-vm');
  assert.equal(vm?.lanes[0].lane, 'jade');
  assert.equal(vm?.lanes[0].runs.length, 2);
  const dash = groups.find((g) => g.executor === 'dashboard-pc');
  assert.equal(dash?.lanes[0].lane, 'sans voie');
});

test('API submit/cancel : POST /api/v1/run/commands, id idempotence, erreurs typées', async () => {
  const calls: Array<{ url: string; init?: RequestInit }> = [];
  const fetchFn = async (url: string, init?: RequestInit) => {
    calls.push({ url, init });
    const body = JSON.parse(String(init?.body ?? '{}'));
    if (body.type === 'run.submit') {
      return new Response(JSON.stringify({ ok: true, run: run(body.id, 'queued'), shadow: true }), { status: 200 });
    }
    return new Response(JSON.stringify({ ok: true, run: run(body.payload.id, 'cancelled', { exit_code: 130 }), shadow: true }), { status: 200 });
  };
  const unregister = registerCoreRunTransport({ apiBase: 'https://core:2027', token: 'jeton-test' });
  try {
    const submitted = await submitRun("Write-Output 'echo-shadow'", 'run-ui-test-1', fetchFn);
    assert.equal(submitted.status, 'queued');
    assert.equal(calls[0].url, 'https://core:2027/api/v1/run/commands');
    assert.deepEqual(JSON.parse(String(calls[0].init?.body)), {
      type: 'run.submit', id: 'run-ui-test-1',
      payload: { cmd: "Write-Output 'echo-shadow'", lane: 'dashboard-ui' },
    });
    const cancelled = await cancelRun('run-ui-test-1', fetchFn);
    assert.equal(cancelled.status, 'cancelled');
    assert.equal(JSON.parse(String(calls[1].init?.body)).type, 'run.cancel');
    await assert.rejects(() => submitRun('   ', 'x', fetchFn), RunApiError);
  } finally {
    unregister();
  }
  await assert.rejects(() => submitRun('hostname', 'x', fetchFn), /indisponible/);
});

test('transport pile : fermeture Overview restaure le transport sidebar', async () => {
  const urls: string[] = [];
  const fetchFn = async (url: string) => {
    urls.push(url);
    return new Response(JSON.stringify({ ok: true, run: run('pile', 'queued'), shadow: true }), { status: 200 });
  };
  const unregisterSidebar = registerCoreRunTransport({ apiBase: 'https://sidebar:2027', token: 'a' });
  const unregisterOverview = registerCoreRunTransport({ apiBase: 'https://overview:2027', token: 'b' });
  unregisterOverview();
  await submitRun('hostname', 'pile', fetchFn);
  assert.equal(urls[0], 'https://sidebar:2027/api/v1/run/commands');
  unregisterSidebar();
  await assert.rejects(() => submitRun('hostname', 'pile', fetchFn), /indisponible/);
});

test('voies actives accueil : file/en cours par voie reelle, terminees exclues, vide honnete', () => {
  const runs = [
    run('1', 'running', { lane: 'bob' }),
    run('2', 'queued', { lane: 'bob', deferred_reason: 'voies_pleines' }),
    run('3', 'queued', { lane: null }),
    run('4', 'finished', { lane: 'bob', exit_code: 0 }),
  ].map((r) => reduceCoreRun(initialCoreRunState, env('run.queued', { run: r })).runs[0]);
  const lanes = activeRunLanes(runs);
  assert.deepEqual(lanes.map((l) => [l.lane, l.running, l.queued, l.deferred]), [
    ['bob', 1, 1, 1],
    ['sans voie', 0, 1, 0],
  ]);
  assert.equal(lanes[0].runs.length, 2);
  assert.deepEqual(activeRunLanes([]), []);
});
test('historique Eve Run allege : groupes execute-par > tache, file/en cours exclus', () => {
  const runs = [
    run('1', 'running', { submitted_by: 'bob', lane: '2.2' }),
    run('2', 'queued', { submitted_by: 'bob', lane: '2.2' }),
    run('3', 'finished', { submitted_by: 'bob', lane: '2.2', exit_code: 0 }),
    run('4', 'failed', { submitted_by: 'eli', lane: null, exit_code: 1 }),
  ].map((r) => reduceCoreRun(initialCoreRunState, env('run.queued', { run: r })).runs[0]);
  const groups = runHistoryGroups(runs);
  assert.deepEqual(groups.map((g) => [g.executor, g.total, g.lanes.map((l) => l.lane)]), [
    ['bob', 1, ['2.2']],
    ['eli', 1, ['sans voie']],
  ]);
  assert.deepEqual(runHistoryGroups([]), []);
});

test('commandes agent: liees par voie nom ou tag agent, recentes dabord, bornees', () => {
  let state = reduceCoreRun(initialCoreRunState, env('run.snapshot', { runs: [
    run('r1', 'finished', { lane: 'Jade', submitted_by: 'eve-run-v5', submitted_at: '2026-12-26T10:00:00+01:00', exit_code: 0 }),
    run('r2', 'running', { lane: 'Bob', submitted_by: 'eve-run-v5', submitted_at: '2026-12-26T10:05:00+01:00' }),
    run('r3', 'queued', { lane: null, tags: ['agent:19'], submitted_by: 'eve-run-v5', submitted_at: '2026-12-26T10:10:00+01:00' }),
    run('r4', 'finished', { lane: 'jade', submitted_by: 'eve-run-v5', submitted_at: '2026-12-26T09:00:00+01:00', exit_code: 1 }),
  ] }, 1));
  const cmds = agentRunCommands(state.runs, 'Jade', 19);
  assert.deepEqual(cmds.map((r) => r.id), ['r3', 'r1', 'r4']);
  assert.equal(agentRunCommands(state.runs, 'Jade', 19, 2).length, 2);
  assert.deepEqual(agentRunCommands(state.runs, 'Kevin', 2), []);
});

test('run live: delta queued puis finished sans reload, statut a jour', () => {
  let state = reduceCoreRun(initialCoreRunState, env('run.snapshot', { runs: [] }, 1));
  state = reduceCoreRun(state, env('run.queued', { run: run('live1', 'queued', { lane: 'Jade', submitted_by: 'eve-run-v5' }) }, 2));
  assert.equal(state.runs[0].status, 'queued');
  state = reduceCoreRun(state, env('run.started', { run: run('live1', 'running', { lane: 'Jade', submitted_by: 'eve-run-v5' }) }, 3));
  assert.equal(state.runs[0].status, 'running');
  state = reduceCoreRun(state, env('run.finished', { run: run('live1', 'finished', { lane: 'Jade', submitted_by: 'eve-run-v5', exit_code: 0, output_tail: 'ok-live' }) }, 4));
  assert.equal(state.runs[0].status, 'finished');
  assert.equal(state.runs[0].exit_code, 0);
  assert.match(state.runs[0].output, /ok-live/);
});

