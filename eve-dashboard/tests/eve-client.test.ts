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
  assert.equal(a.started, '14:50');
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
