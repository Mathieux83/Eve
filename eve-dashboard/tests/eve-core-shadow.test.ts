import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  buildHello,
  compareCounters,
  initialShadowState,
  reduceShadow,
  type CoreCounters,
  type CoreEnvelope,
} from '../src/lib/eve-core-shadow.ts';

const counters: CoreCounters = {
  agents_total: 138, running: 5, done: 128, failed: 1, blocked: 4,
  other_status: 0, ssh_sessions: 21, chat_messages: 310, commands_total: 1936,
};

function env(type: string, payload: Record<string, unknown>, seq?: number): CoreEnvelope {
  return {
    v: 1, kind: 'event', type, id: '01J', seq: seq ?? null,
    ts: '2026-12-24T22:00:00+01:00', channel: 'sys',
    actor: { client_id: 'eve-core' }, payload,
  };
}

test('reducer welcome + snapshot + delta, seq monotone', () => {
  let s = reduceShadow(initialShadowState, {
    ...env('sys.welcome', { seq_head: 10, tls: 'pending_tailscale_dashboard' }),
    kind: 'control',
  });
  assert.equal(s.connected, true);
  assert.equal(s.seqHead, 10);
  assert.equal(s.tls, 'pending_tailscale_dashboard');
  s = reduceShadow(s, env('sys.snapshot', { counters, generated_at: '2026-12-24T22:00:00+01:00' }, 10));
  assert.equal(s.counters?.agents_total, 138);
  s = reduceShadow(s, env('sys.shadow_delta', { counters: { ...counters, running: 6 } }, 11));
  assert.equal(s.counters?.running, 6);
  assert.equal(s.seqHead, 11);
});

test('comparaison v5/Core : écarts visibles ligne par ligne', () => {
  const rows = compareCounters(counters, { ...counters, running: 6, chat_messages: 311 });
  assert.equal(rows.length, 8);
  assert.equal(rows.find((r) => r.label === 'En cours')?.match, false);
  assert.equal(rows.find((r) => r.label === 'Messages chat')?.match, false);
  assert.equal(rows.find((r) => r.label === 'Agents total')?.match, true);
});

test('hello v1 scopé, resync et erreur typée dans le reducer', () => {
  const hello = buildHello('dashboard-pc', 'jeton-test', 42);
  assert.equal(hello.type, 'sys.hello');
  assert.deepEqual(hello.payload.protocol_versions, [1]);
  assert.equal(hello.payload.last_seq, 42);
  let s = reduceShadow(initialShadowState, env('sys.resync_required', {}));
  assert.match(s.lastError ?? '', /resync/);
  s = reduceShadow(s, { ...env('sys.error', { code: 'unauthorized' }), kind: 'error' });
  assert.equal(s.lastError, 'unauthorized');
});
