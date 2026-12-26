import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mapRawAgent } from '../src/lib/eve-client.ts';

const now = new Date('2026-12-24T15:00:00+01:00');

test('mappe un agent réel en cours vers le type Agent du template', () => {
  const a = mapRawAgent({
    name: 'Superviseur shell seam prototype Tauri',
    task: 'Prototype Tauri',
    status: 'running',
    started_at: '2026-12-24T14:50:00+01:00',
    progress: 'Étape 1.1 en cours (40 %)',
    kind: 'agent',
    parent: null,
    command: null,
    worktree: 'mix-tauri-console',
    branch: 'feat/mix-tauri-console',
    exit_code: null,
    duration_s: null,
    ssh_id: null,
    machine: null,
  }, 0, now);
  assert.equal(a.name, 'Superviseur shell seam prototype Tauri');
  assert.equal(a.status, 'running');
  assert.equal(a.progress, 40);
  assert.equal(a.durationSec, 600);
  assert.equal(a.worktree, 'mix-tauri-console');
  assert.equal(a.branch, 'feat/mix-tauri-console');
  assert.equal(a.parent, '—');
  assert.equal(a.lastStep, 'Étape 1.1 en cours (40 %)');
  // Heure locale utilisateur (produit : toLocaleTimeString fr-FR sans
  // timeZone, eve-client.ts) : l'attendu est calculé dans le fuseau local
  // explicite du processus, jamais supposé Europe/Paris — vert en UTC
  // (runner CI, 13:50 pour cet instant) comme à Paris (14:50).
  const expectedStarted = new Intl.DateTimeFormat('fr-FR', {
    hour: '2-digit', minute: '2-digit',
    timeZone: Intl.DateTimeFormat().resolvedOptions().timeZone,
  }).format(new Date('2026-12-24T14:50:00+01:00'));
  assert.equal(a.started, expectedStarted);
});

test('statut inconnu et champs absents : fallback honnête, aucun crash', () => {
  const a = mapRawAgent({
    name: 'Session SSH', task: '', status: 'weird', started_at: null,
    progress: '', kind: 'ssh', parent: 'Parent X', command: 'git status',
    worktree: null, branch: null, exit_code: 0, duration_s: 12,
    ssh_id: 'ssh-1', machine: 'pc-cible',
  }, 3, now);
  assert.equal(a.id, 'ssh-1');
  assert.equal(a.status, 'blocked');
  assert.equal(a.progress, 0);
  assert.equal(a.durationSec, 12);
  assert.equal(a.worktree, '—');
  assert.match(a.lastStep, /weird/);
});

test('agent terminé sans pourcentage : progression 100', () => {
  const a = mapRawAgent({
    name: 'Fini', task: 'T', status: 'done', started_at: null,
    progress: 'Rapport livré', kind: 'agent', parent: null, command: null,
    worktree: null, branch: null, exit_code: null, duration_s: 90,
    ssh_id: null, machine: null,
  }, 1, now);
  assert.equal(a.progress, 100);
  assert.equal(a.durationSec, 90);
});

import { formatPickup, mapChatMessage, mockClient } from '../src/lib/eve-client.ts';

test('mappe un message chat réel vers le type du template', () => {
  const eve = mapChatMessage({
    id: 'm1', from_eve: true, from: 'agent',
    ts: '2026-12-24T16:05:00+01:00', text: 'reçu café',
  });
  assert.equal(eve.id, 'm1');
  assert.equal(eve.author, 'Eve');
  assert.equal(eve.text, 'reçu café');
  const user = mapChatMessage({ id: 'm2', from_eve: false, from: 'user', ts: null, text: 'yo' });
  assert.equal(user.author, 'Mathieux');
  assert.equal(user.time, '-');
});

test('pickup Eve Run formaté honnêtement', () => {
  assert.equal(formatPickup(null), 'pickup non mesuré');
  assert.equal(formatPickup(250), 'pickup 250 ms');
  assert.equal(formatPickup(1500), 'pickup 1,5 s');
});

test('mock PTY/Eve Run/chat : refus explicite, aucun faux réel', async () => {
  await assert.rejects(() => mockClient.ptyConnect(80, 24, () => {}), /Indisponible/);
  await assert.rejects(() => mockClient.eveRunEnqueue('hostname'), /Indisponible/);
  await assert.rejects(() => mockClient.chatConnect(() => {}), /Indisponible/);
  await assert.rejects(() => mockClient.chatSend('yo'), /Indisponible/);
});
