import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  acquireCoreMonitor,
  buildMonitorHello,
  initialCoreMonitorState,
  reduceCoreMonitor,
  snapshotFreshness,
  vmMemorySegments,
} from '../src/lib/eve-core-monitor.ts';
import { getCoreChatState } from '../src/lib/eve-core-chat.ts';
import type { CoreEnvelope } from '../src/lib/eve-core-shadow.ts';

const GIB = 1024 ** 3;
function env(type: string, payload: Record<string, unknown>, seq?: number): CoreEnvelope {
  return {
    v: 1, kind: 'event', type, id: '01J', seq: seq ?? null,
    ts: '2026-12-24T23:00:00+01:00', channel: 'monitor',
    actor: { client_id: 'eve-core' }, payload,
  };
}

test('hello monitor : canaux sys + agents + monitor + plans + chat + panel + run + pty, last_seq transmis', () => {
  const hello = buildMonitorHello('dashboard-pc', 'jeton-test', 42);
  assert.deepEqual(hello.payload.channels, ['sys', 'agents', 'monitor', 'plans', 'chat', 'panel', 'run', 'pty']);
  assert.equal(hello.payload.last_seq, 42);
});

test('snapshot PC normalise (cpu/memory/disks/processes/services/warnings)', () => {
  const s = reduceCoreMonitor(initialCoreMonitorState, env('monitor.pc_snapshot', {
    cpu: { percent: 37.5 },
    memory: { used_bytes: 10 * GIB, total_bytes: 16 * GIB },
    disks: [{ name: 'C:', used_bytes: 300 * GIB, total_bytes: 500 * GIB }],
    uptime_seconds: 90061,
    processes: [{ name: 'eve-core.exe', pid: 1234, cpu_percent: 2.5, memory_bytes: 80 * 1024 ** 2 }],
    services: [{ name: 'EveChatServer', state: 'running' }],
    warnings: ['disque D: presque plein'],
    collected_at: '2026-12-24T23:00:00+01:00',
    stale: false,
  }, 10));
  assert.equal(s.seqHead, 10);
  assert.equal(s.pc?.cpuPct, 37.5);
  assert.equal(s.pc?.memoryUsedBytes, 10 * GIB);
  assert.equal(s.pc?.memoryPct, 62.5);
  assert.equal(s.pc?.disks[0].pct, 60);
  assert.equal(s.pc?.uptimeSeconds, 90061);
  assert.equal(s.pc?.processes[0].name, 'eve-core.exe');
  assert.equal(s.pc?.services[0].state, 'running');
  assert.deepEqual(s.pc?.warnings, ['disque D: presque plein']);
  assert.equal(s.pc?.stale, false);
});

test('snapshot VM : RAM segmentee sur 8 Go physiques, enveloppe secondaire, GPU absent', () => {
  const s = reduceCoreMonitor(initialCoreMonitorState, env('monitor.vm_snapshot', {
    cpu: { percent: 55, load: [1.5, 1.2, 0.9] },
    memory: {
      physical_total_bytes: 8 * GIB,
      working_bytes: 2 * GIB,
      available_bytes: 0.5 * GIB,
      balloon_host_bytes: 5.5 * GIB,
      envelope_bytes: 2.5 * GIB,
    },
    psi: { memory_some_avg10: 0.4, memory_full_avg10: 0.1, cpu_some_avg10: 3.2 },
    swap: { used_bytes: 0.25 * GIB, total_bytes: 1 * GIB },
    disks: [{ mount: '/', used_bytes: 40 * GIB, total_bytes: 80 * GIB }],
    gpu: { present: false },
    collected_at: '2026-12-24T23:00:00+01:00',
    stale: false,
  }));
  const vm = s.vm!;
  assert.equal(vm.cpuPct, 55);
  assert.deepEqual(vm.load, [1.5, 1.2, 0.9]);
  const seg = vmMemorySegments(vm);
  assert.equal(seg.workingPct, 25);
  assert.equal(seg.availablePct, 6.25);
  assert.equal(seg.balloonPct, 68.75);
  assert.equal(seg.physicalBytes, 8 * GIB);
  assert.equal(vm.envelopeBytes, 2.5 * GIB);
  assert.equal(vm.psi?.memorySomeAvg10, 0.4);
  assert.equal(vm.swapPct, 25);
  assert.equal(vm.gpuPresent, false);
});

test('variantes de champs backend tolérées (pct directs, snapshot imbrique)', () => {
  const s = reduceCoreMonitor(initialCoreMonitorState, env('monitor.vm_snapshot', {
    snapshot: {
      cpu_percent: 20,
      load_average: [0.5, 0.4, 0.3],
      memory: {
        physical_bytes: 8 * GIB,
        working_pct: 50, available_pct: 10, balloon_host_pct: 40,
        envelope_total_bytes: 4 * GIB,
      },
      gpu_present: false,
      collected_at: '2026-12-24T23:00:00+01:00',
      stale: true,
    },
  }));
  assert.equal(s.vm?.cpuPct, 20);
  assert.equal(s.vm?.stale, true);
  const seg = vmMemorySegments(s.vm!);
  assert.equal(seg.workingPct, 50);
  assert.equal(seg.balloonPct, 40);
});

test('agents delegues au reducer registre + etats connexion/erreur', () => {
  let s = reduceCoreMonitor(initialCoreMonitorState, env('sys.welcome', { seq_head: 3, tls: 'tailscale' }));
  assert.equal(s.connected, true);
  assert.equal(s.agents.connected, true);
  s = reduceCoreMonitor(s, env('agents.snapshot', { agents: [] }, 4));
  assert.deepEqual(s.agents.cards, []);
  s = reduceCoreMonitor(s, env('sys.resync_required', {}));
  assert.match(s.lastError ?? '', /resync/);
  s = reduceCoreMonitor(s, { ...env('sys.error', { code: 'forbidden_scope' }), kind: 'error' });
  assert.equal(s.lastError, 'forbidden_scope');
});

test('fraicheur honnete : vide, live, stale (flag ou age), offline', () => {
  const now = Date.parse('2026-12-24T23:01:00+01:00');
  assert.equal(snapshotFreshness(null, true, now), 'empty');
  const fresh = { collectedAt: '2026-12-24T23:00:30+01:00', stale: false };
  assert.equal(snapshotFreshness(fresh, true, now), 'live');
  assert.equal(snapshotFreshness(fresh, false, now), 'offline');
  assert.equal(snapshotFreshness({ ...fresh, stale: true }, true, now), 'stale');
  assert.equal(
    snapshotFreshness({ collectedAt: '2026-12-24T22:55:00+01:00', stale: false }, true, now),
    'stale',
  );
});


// Regression race multi-instances (25/12/2026) : sidebar + Vue d'ensemble +
// Monitoring montaient chacune leur connexion monitor dashboard-pc et
// publiaient chacune dans les stores partages (chat/plans/panel/run/pty).
// Le demontage d'une vue fermait son socket, publiait connected:false
// (last-writer-wins), et le pc_snapshot suivant de la vue restante ne
// republicait pas le chat (reducer : meme objet, effet [state.chat] muet).
// Correctif attendu : singleton refcount, un socket, un publieur.
class FakeWebSocket {
  static OPEN = 1;
  static instances: FakeWebSocket[] = [];
  readyState = 0;
  sent: string[] = [];
  onopen: (() => void) | null = null;
  onmessage: ((e: { data: string }) => void) | null = null;
  onclose: (() => void) | null = null;
  onerror: (() => void) | null = null;
  url: string;
  constructor(url: string) {
    this.url = url;
    FakeWebSocket.instances.push(this);
  }
  send(data: string) { this.sent.push(data); }
  close() {
    if (this.readyState === 3) return;
    this.readyState = 3;
    this.onclose?.();
  }
  open() { this.readyState = 1; this.onopen?.(); }
  emit(type: string, payload: Record<string, unknown>, seq?: number) {
    this.onmessage?.({ data: JSON.stringify(env(type, payload, seq)) });
  }
}

test('singleton monitor : deux consommateurs, un socket, demontage sans deconnecter le chat', () => {
  const g = globalThis as Record<string, unknown>;
  const prevWs = g.WebSocket;
  const prevWindow = g.window;
  g.WebSocket = FakeWebSocket;
  g.window = globalThis;
  FakeWebSocket.instances = [];
  try {
    const url = 'wss://core.invalid/ws';
    const seenA: boolean[] = [];
    const seenB: boolean[] = [];
    const a = acquireCoreMonitor(url, 'dashboard-pc', 'jeton-test', (s) => seenA.push(s.connected));
    const b = acquireCoreMonitor(url, 'dashboard-pc', 'jeton-test', (s) => seenB.push(s.connected));
    assert.equal(FakeWebSocket.instances.length, 1, 'un seul socket dashboard-pc');
    const ws = FakeWebSocket.instances[0];
    ws.open();
    assert.equal(ws.sent.length, 1, 'un seul hello');
    const hello = JSON.parse(ws.sent[0]);
    assert.equal(hello.payload.client_id, 'dashboard-pc');
    ws.emit('sys.welcome', { seq_head: 10, tls: 'tls', shadow: true });
    ws.emit('chat.snapshot', { messages: [], presence: [], shadow: true }, 11);
    ws.emit('monitor.pc_snapshot', { cpu: { percent: 10 }, collected_at: '2026-12-25T10:00:00+01:00', stale: false }, 12);
    assert.equal(seenA.at(-1), true);
    assert.equal(seenB.at(-1), true);
    assert.equal(getCoreChatState().connected, true);

    // Demontage d'une vue pendant le flux pc_snapshot : le socket partage
    // reste ouvert, le chat publie reste connected:true.
    b.close();
    b.close();
    assert.equal(ws.readyState, 1, 'socket partage toujours ouvert apres demontage partiel');
    ws.emit('monitor.pc_snapshot', { cpu: { percent: 11 }, collected_at: '2026-12-25T10:00:03+01:00', stale: false }, 13);
    assert.equal(seenA.at(-1), true);
    assert.equal(getCoreChatState().connected, true, 'chat toujours connecte apres demontage + pc_snapshot');

    // Montage d'une vue en cours de flux : etat courant immediat, pas de
    // flash disconnected, toujours un seul socket.
    const seenC: boolean[] = [];
    const c = acquireCoreMonitor(url, 'dashboard-pc', 'jeton-test', (s) => seenC.push(s.connected));
    assert.equal(FakeWebSocket.instances.length, 1);
    assert.equal(seenC.at(-1), true, 'etat courant livre au montage');
    ws.emit('monitor.pc_snapshot', { cpu: { percent: 12 }, collected_at: '2026-12-25T10:00:06+01:00', stale: false }, 14);
    assert.equal(seenC.at(-1), true);
    assert.equal(getCoreChatState().connected, true);

    // Dernier demontage : fermeture reelle + publication disconnected.
    a.close();
    assert.equal(ws.readyState, 1, 'encore un consommateur');
    c.close();
    assert.equal(ws.readyState, 3, 'socket ferme au dernier demontage');
    assert.equal(getCoreChatState().connected, false);

    // Remontage apres fermeture complete : nouveau socket propre.
    const d = acquireCoreMonitor(url, 'dashboard-pc', 'jeton-test', () => {});
    assert.equal(FakeWebSocket.instances.length, 2);
    d.close();
    assert.equal(FakeWebSocket.instances[1].readyState, 3);
  } finally {
    g.WebSocket = prevWs;
    g.window = prevWindow;
  }
});
