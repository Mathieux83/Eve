/**
 * Garde-fous shell Eve Dashboard (Étape 3, review 15 points 7/9/10/13/14
 * + résidus É2) : assertions sur les sources, aucun mock d'exécution.
 * Chaque point ajoute ses assertions avant implémentation (rouge -> vert).
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const src = (rel: string) => readFileSync(new URL(`../src/${rel}`, import.meta.url), 'utf8');

test('3.1 Monitoring : plus de simulation VM, PTY Core premier et par défaut, relay fallback second', () => {
  const monitoring = src('sections/Monitoring.tsx');
  assert.doesNotMatch(monitoring, /VmSimulation|simulatedResult|VM_PRESETS|simulation/i);
  const coreIdx = monitoring.indexOf('"pty-core"');
  const relayIdx = monitoring.indexOf('"pty"');
  assert.ok(coreIdx >= 0 && relayIdx > coreIdx, 'onglet PTY Core avant relay');
  assert.match(monitoring, /useState<VmTab>\("pty-core"\)/);
  assert.match(monitoring, /Shell PTY Core/);
  assert.match(monitoring, /fallback/);
});
