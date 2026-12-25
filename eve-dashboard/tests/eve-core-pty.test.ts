import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  buildPtyCommand,
  clampPtyDims,
  decodePtyOutput,
  encodePtyInput,
  fetchPtySnapshot,
  initialCorePtyState,
  isValidPtySessionId,
  newPtySessionId,
  publishPtyOutput,
  reduceCorePty,
  registerCorePtyTransport,
  subscribePtyOutput,
} from '../src/lib/eve-core-pty.ts';
import type { CoreEnvelope } from '../src/lib/eve-core-shadow.ts';

function env(type: string, payload: Record<string, unknown>, seq?: number): CoreEnvelope {
  return {
    v: 1, kind: 'event', type, id: '01J', seq: seq ?? null,
    ts: '2026-12-25T07:40:00+01:00', channel: 'pty',
    correlation_id: null, actor: { client_id: 'eve-core' }, payload,
  };
}
const session = (id: string, state: string, extra: Record<string, unknown> = {}) => ({
  session_id: id, target: 'vm', owner: 'dashboard-pc', cols: 100, rows: 30,
  pid: 4242, state, exit_code: null, exit_reason: null,
  created_at: '2026-12-25T07:40:00+01:00', controller_attached: true,
  agent_online: true, pty_seq: 3, output_bytes: 128, scrollback_bytes: 128,
  scrollback_dropped: 0, dropped_to_controller: 0, shadow: true, ...extra,
});

test('snapshot WSS pty : agent, sessions, relay fallback shadow', () => {
  let s = reduceCorePty(initialCorePtyState,
    env('sys.welcome', { seq_head: 10, channels: ['sys', 'pty'] }));
  assert.equal(s.connected, true);
  assert.equal(s.subscribed, true);
  s = reduceCorePty(s, env('pty.snapshot', {
    sessions: [session('dash-aaaa1111', 'open'),
      session('dash-bbbb2222', 'exited', { exit_code: 0, controller_attached: false })],
    agent_online: true, agent_client_id: 'agent-vm',
    relay_fallback: '8767/8768_conserve', shadow: true,
  }, 10));
  assert.equal(s.snapshotReceived, true);
  assert.equal(s.agentOnline, true);
  assert.equal(s.agentClientId, 'agent-vm');
  assert.equal(s.relayFallback, '8767/8768_conserve');
  assert.equal(s.sessions.length, 2);
  assert.equal(s.sessions[0].pid, 4242);
});

test('welcome sans canal pty : abonnement refusé honnête, agent inconnu', () => {
  const s = reduceCorePty(initialCorePtyState,
    env('sys.welcome', { seq_head: 1, channels: ['sys', 'agents'] }));
  assert.equal(s.subscribed, false);
  assert.equal(s.agentOnline, null);
});

test('agent offline snapshot + erreur typée pty_agent_offline', () => {
  let s = reduceCorePty(initialCorePtyState, env('pty.snapshot', {
    sessions: [], agent_online: false, agent_client_id: null,
    relay_fallback: '8767/8768_conserve', shadow: true,
  }, 1));
  assert.equal(s.agentOnline, false);
  s = reduceCorePty(s, env('sys.error', {
    code: 'pty_agent_offline',
    message: 'Agent VM hors ligne : PTY Core indisponible, relay 8767/8768 conserve en fallback',
    details: {},
  }));
  assert.equal(s.agentOnline, false);
  assert.equal(s.lastErrorCode, 'pty_agent_offline');
  assert.match(s.lastError ?? '', /relay/);
});

test('opened/exited/controller_detached/agent_online : delta sans doublon', () => {
  let s = reduceCorePty(initialCorePtyState, env('pty.snapshot', {
    sessions: [], agent_online: false, relay_fallback: '8767/8768_conserve', shadow: true,
  }, 1));
  s = reduceCorePty(s, env('pty.agent_online', { agent_online: true, sessions: 0, shadow: true }, 2));
  assert.equal(s.agentOnline, true);
  s = reduceCorePty(s, env('pty.opened', { session: session('dash-aaaa1111', 'open'), shadow: true }, 3));
  s = reduceCorePty(s, env('pty.opened', { session: session('dash-aaaa1111', 'open'), shadow: true }, 4));
  assert.equal(s.sessions.length, 1);
  s = reduceCorePty(s, env('pty.controller_detached',
    { session_id: 'dash-aaaa1111', reason: 'slow_consumer', shadow: true }, 5));
  assert.equal(s.sessions[0].controller_attached, false);
  assert.match(s.lastNotice ?? '', /slow_consumer/);
  s = reduceCorePty(s, env('pty.exited', {
    session: session('dash-aaaa1111', 'exited',
      { exit_code: 129, exit_reason: 'dashboard_close', controller_attached: false }),
    shadow: true,
  }, 6));
  assert.equal(s.sessions[0].state, 'exited');
  assert.equal(s.sessions[0].exit_code, 129);
});

test('command_result open rattachement + close, sys.error scope', () => {
  let s = reduceCorePty(initialCorePtyState, env('pty.command_result', {
    ok: true, session: session('dash-aaaa1111', 'open'), reattached: true,
    replay_chunks: 2, shadow: true,
  }));
  assert.equal(s.sessions.length, 1);
  assert.equal(s.lastReattached, true);
  assert.equal(s.agentOnline, true);
  s = reduceCorePty(s, env('sys.error', {
    code: 'forbidden_scope', message: 'scope absent',
    details: { required_scope: 'pty:write' },
  }));
  assert.match(s.lastError ?? '', /pty:write/);
  // Une erreur d'un autre canal ne pollue pas l'état PTY.
  const before = s.lastError;
  s = reduceCorePty(s, env('sys.error', {
    code: 'forbidden_scope', message: 'x', details: { required_scope: 'run:write' },
  }));
  assert.equal(s.lastError, before);
});

test('output unicast hors reducer : decode + canal latéral, jamais stocké', () => {
  const s = reduceCorePty(initialCorePtyState, env('pty.output', {
    session_id: 'dash-aaaa1111', pty_seq: 4,
    data_b64: Buffer.from('bonjour\r\n').toString('base64'),
    replay: true, shadow: true,
  }));
  assert.deepEqual(s.sessions, []);
  const chunk = decodePtyOutput({
    session_id: 'dash-aaaa1111', pty_seq: 4,
    data_b64: Buffer.from('bonjour\r\n').toString('base64'), replay: true,
  });
  assert.equal(new TextDecoder().decode(chunk?.bytes), 'bonjour\r\n');
  assert.equal(chunk?.replay, true);
  assert.equal(decodePtyOutput({ session_id: 'x', data_b64: '!!!' }), null);
  const seen: string[] = [];
  const off = subscribePtyOutput((c) => seen.push(c.session_id));
  publishPtyOutput(env('pty.output', {
    session_id: 'dash-aaaa1111', pty_seq: 5,
    data_b64: Buffer.from('x').toString('base64'), replay: false, shadow: true,
  }));
  off();
  publishPtyOutput(env('pty.output', {
    session_id: 'dash-aaaa1111', pty_seq: 6,
    data_b64: Buffer.from('y').toString('base64'), replay: false, shadow: true,
  }));
  assert.deepEqual(seen, ['dash-aaaa1111']);
});

test('commandes : enveloppe canal pty, input base64 UTF-8, dims clampées, id valide', () => {
  const cmd = buildPtyCommand('dashboard-pc', 'pty.input',
    { session_id: 'dash-aaaa1111', data_b64: encodePtyInput('echo é\r') }, 'ptycmd-1');
  assert.equal(cmd.channel, 'pty');
  assert.equal(cmd.kind, 'command');
  assert.equal(cmd.id, 'ptycmd-1');
  assert.equal(
    Buffer.from(String(cmd.payload.data_b64), 'base64').toString('utf8'), 'echo é\r');
  assert.deepEqual(clampPtyDims(1000, 2), { cols: 300, rows: 5 });
  assert.deepEqual(clampPtyDims(Number.NaN, Number.NaN), { cols: 80, rows: 24 });
  assert.equal(isValidPtySessionId('dash-aaaa1111'), true);
  assert.equal(isValidPtySessionId('court'), false);
  assert.equal(isValidPtySessionId('avec espace!!'), false);
  assert.equal(isValidPtySessionId(newPtySessionId()), true);
});

test('API GET /api/v1/pty : snapshot agent/sessions, erreurs typées', async () => {
  const off = registerCorePtyTransport({
    clientId: 'dashboard-pc', apiBase: 'https://core.test', token: 'jeton-test',
    sendCommand: () => true,
  });
  try {
    const okFetch = async (url: string, init?: RequestInit) => {
      assert.equal(url, 'https://core.test/api/v1/pty');
      assert.match(String((init?.headers as Record<string, string>).authorization),
        /^Bearer /);
      // Forme réelle backend : liste {ok, sessions, shadow}, pas
      // d'agent_online global (déduit des sessions).
      return new Response(JSON.stringify({
        ok: true,
        sessions: [session('dash-aaaa1111', 'open', { agent_online: false })],
        shadow: true,
      }), { status: 200, headers: { 'content-type': 'application/json' } });
    };
    const snap = await fetchPtySnapshot(okFetch as never);
    assert.equal(snap.agentOnline, false);
    assert.equal(snap.sessions[0].session_id, 'dash-aaaa1111');
    const koFetch = async () => new Response(
      JSON.stringify({ code: 'forbidden_scope', message: 'pty:read absent' }),
      { status: 403, headers: { 'content-type': 'application/json' } });
    await assert.rejects(fetchPtySnapshot(koFetch as never), /forbidden_scope/);
  } finally {
    off();
  }
  await assert.rejects(fetchPtySnapshot(), /indisponible/);
});

test('snapshot 8.2 : pont PC ConPTY visible, session cible pc', () => {
  const s = reduceCorePty(initialCorePtyState, env('pty.snapshot', {
    sessions: [session('dash-pc111111', 'open', { target: 'pc', executor_online: true })],
    agent_online: false, pc_bridge_online: true,
    relay_fallback: '8767/8768_conserve', shadow: true,
  }, 1));
  assert.equal(s.pcBridgeOnline, true);
  assert.equal(s.agentOnline, false);
  assert.equal(s.sessions[0].target, 'pc');
  assert.equal(s.sessions[0].executor_online, true);
  const off = reduceCorePty(s, env('pty.snapshot', {
    sessions: [], agent_online: false, pc_bridge_online: false, shadow: true,
  }, 2));
  assert.equal(off.pcBridgeOnline, false);
});
