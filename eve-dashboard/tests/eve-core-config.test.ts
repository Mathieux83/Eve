import { test } from 'node:test';
import assert from 'node:assert/strict';
import { DEFAULT_CORE_URL, resolveCoreConfig } from '../src/lib/eve-core-config.ts';

test('profil vierge : token absent du stockage local, provisionné par Rust (invoke)', async () => {
  const calls: string[] = [];
  const config = await resolveCoreConfig({
    invoke: async (cmd: string) => {
      calls.push(cmd);
      return {
        url: 'wss://pc.exemple.ts.net:2027/ws',
        client_id: 'dashboard-pc',
        token: 'jeton-fichier',
      };
    },
    stored: () => '',
    env: {},
  });
  assert.deepEqual(calls, ['core_config']);
  assert.equal(config.url, 'wss://pc.exemple.ts.net:2027/ws');
  assert.equal(config.clientId, 'dashboard-pc');
  assert.equal(config.token, 'jeton-fichier');
});

test('fichier token absent côté Rust : erreur honnête propagée, aucun repli silencieux', async () => {
  await assert.rejects(
    resolveCoreConfig({
      invoke: async () => {
        throw 'token Core introuvable : dashboard-pc.token absent (aucun token créé)';
      },
      stored: () => 'ancien-jeton-local',
      env: {},
    }),
    /dashboard-pc\.token absent/,
  );
});

test('hors Tauri (dev navigateur) : repli stockage/env, défaut WSS tailnet', async () => {
  const config = await resolveCoreConfig({ stored: () => '', env: {} });
  assert.equal(config.url, DEFAULT_CORE_URL);
  assert.equal(DEFAULT_CORE_URL, 'ws://127.0.0.1:2027/ws'); // sans VITE_EVE_CORE_HOST au build
  assert.equal(config.clientId, 'dashboard-pc');
  assert.equal(config.token, '');
});
