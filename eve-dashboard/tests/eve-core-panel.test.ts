import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  PANEL_ALLOWLIST,
  PanelApiError,
  diffPanelContent,
  fetchPanelFile,
  fetchPanelFiles,
  initialCorePanelState,
  reduceCorePanel,
  registerCorePanelTransport,
  validatePanelContent,
  writePanelFile,
} from '../src/lib/eve-core-panel.ts';
import type { CoreEnvelope } from '../src/lib/eve-core-shadow.ts';

function env(type: string, payload: Record<string, unknown>, seq?: number): CoreEnvelope {
  return {
    v: 1, kind: 'event', type, id: '01J', seq: seq ?? null,
    ts: '2026-12-25T04:40:00+01:00', channel: 'panel',
    correlation_id: null, actor: { client_id: 'eve-core' }, payload,
  };
}
const SHA_A = 'a'.repeat(64);
const SHA_B = 'b'.repeat(64);

test('allowlist panneau : 7 fichiers exacts, aucun chemin libre', () => {
  assert.deepEqual(
    PANEL_ALLOWLIST.map((f) => f.path_key),
    ['agents', 'soul', 'identity', 'user', 'memory', 'tools', 'proactive'],
  );
  assert.deepEqual(
    PANEL_ALLOWLIST.map((f) => f.display_path),
    ['~/AGENTS.md', '~/SOUL.md', '~/IDENTITY.md', '~/USER.md', '~/MEMORY.md', '~/TOOLS.md', '~/PROACTIVE_PREFERENCES.md'],
  );
});

test('snapshot WSS panneau : agent online, shadow, fallback v5, aucun contenu', () => {
  let s = reduceCorePanel(initialCorePanelState, env('sys.welcome', { seq_head: 42, channels: ['sys', 'panel'] }));
  assert.equal(s.connected, true);
  assert.equal(s.subscribed, true);
  s = reduceCorePanel(s, env('panel.snapshot', {
    files: PANEL_ALLOWLIST.map((f) => ({ path_key: f.path_key, file_name: f.file_name, display_path: f.display_path })),
    agent_online: true, shadow: true, write_queue_v5: 'fallback_conserve',
  }, 42));
  assert.equal(s.snapshotReceived, true);
  assert.equal(s.agentOnline, true);
  assert.equal(s.shadow, true);
  assert.equal(s.writeQueueV5, 'fallback_conserve');
  assert.equal(s.files.length, 7);
  assert.equal(s.files[0].sha256, null);
});

test('welcome sans canal panel : abonnement refusé honnête, pas de faux online', () => {
  const s = reduceCorePanel(initialCorePanelState, env('sys.welcome', { seq_head: 1, channels: ['sys', 'agents'] }));
  assert.equal(s.connected, true);
  assert.equal(s.subscribed, false);
  assert.equal(s.agentOnline, null);
});

test('file_changed / write_conflict : métadonnées seules, sha liste mis à jour', () => {
  let s = reduceCorePanel(initialCorePanelState, env('panel.snapshot', {
    files: PANEL_ALLOWLIST, agent_online: true, shadow: true, write_queue_v5: 'fallback_conserve',
  }, 1));
  s = reduceCorePanel(s, env('panel.file_changed', {
    path_key: 'soul', base_sha256: SHA_A, new_sha256: SHA_B,
    backup_name: 'SOUL.md.bak-20261225-044000', actor_client_id: 'dashboard-pc', shadow: true,
  }, 2));
  assert.equal(s.files.find((f) => f.path_key === 'soul')?.sha256, SHA_B);
  assert.equal(s.lastEvent?.type, 'file_changed');
  assert.equal(s.lastEvent?.backup_name, 'SOUL.md.bak-20261225-044000');
  s = reduceCorePanel(s, env('panel.write_conflict', {
    path_key: 'soul', current_sha256: SHA_B, actor_client_id: 'dashboard-pc', shadow: true,
  }, 3));
  assert.equal(s.lastEvent?.type, 'write_conflict');
  assert.equal(s.lastEvent?.current_sha256, SHA_B);
});

test('scope panel refusé : erreur typée gardée dans l état panneau', () => {
  const s = reduceCorePanel(initialCorePanelState, env('sys.error', {
    code: 'forbidden_scope', message: 'scope requis',
    details: { required_scope: 'panel:read', reason: 'panel_scope_absent' },
  }));
  assert.match(s.lastError ?? '', /panel:read/);
});

test('diff avant écriture : ajouts/suppressions comptés, contexte borné, accents UTF-8', () => {
  const before = ['# Titre', 'ligne café', 'à supprimer', 'fin'].join('\n');
  const after = ['# Titre', 'ligne café crème', 'fin', 'ajout é'].join('\n');
  const diff = diffPanelContent(before, after);
  assert.equal(diff.added, 2);
  assert.equal(diff.removed, 2);
  assert.ok(diff.rows.some((r) => r.kind === 'add' && r.text === 'ajout é'));
  assert.ok(diff.rows.some((r) => r.kind === 'del' && r.text === 'à supprimer'));
  const same = diffPanelContent(before, before);
  assert.equal(same.added, 0);
  assert.equal(same.removed, 0);
});

test('validation contenu : vide et >512 Kio refusés avant envoi', () => {
  assert.match(validatePanelContent('') ?? '', /vide/i);
  assert.match(validatePanelContent('é'.repeat(300_000)) ?? '', /512/);
  assert.equal(validatePanelContent('# café\n'), null);
});

function fakeFetch(handler: (url: string, init?: RequestInit) => Response) {
  const calls: Array<{ url: string; init?: RequestInit }> = [];
  const fn = async (url: string, init?: RequestInit) => {
    calls.push({ url, init });
    return handler(url, init);
  };
  return { fn, calls };
}
const json = (status: number, body: unknown) => new Response(JSON.stringify(body), {
  status, headers: { 'content-type': 'application/json' },
});

test('API liste/lecture : Bearer, result déballé, hash/taille conservés', async () => {
  const unregister = registerCorePanelTransport({ apiBase: 'https://core.test:2027', token: 'jeton-test' });
  try {
    const list = fakeFetch(() => json(200, {
      ok: true, type: 'panel.list', shadow: true, seq_head: 7,
      result: { files: [{ path_key: 'soul', file_name: 'SOUL.md', display_path: '~/SOUL.md', exists: true, size: 7663, sha256: SHA_A }], executor: 'agent-vm', shadow: true },
    }));
    const files = await fetchPanelFiles(list.fn);
    assert.equal(files.length, 1);
    assert.equal(files[0].size, 7663);
    assert.equal(files[0].sha256, SHA_A);
    assert.equal(list.calls[0].url, 'https://core.test:2027/api/v1/panel/files');
    assert.equal((list.calls[0].init?.headers as Record<string, string>).authorization, 'Bearer jeton-test');

    const read = fakeFetch(() => json(200, {
      ok: true, type: 'panel.read', shadow: true,
      result: { path_key: 'soul', file_name: 'SOUL.md', display_path: '~/SOUL.md', content: '# café\n', sha256: SHA_A, size: 8, executor: 'agent-vm', shadow: true },
    }));
    const file = await fetchPanelFile('soul', read.fn);
    assert.equal(file.content, '# café\n');
    assert.equal(read.calls[0].url, 'https://core.test:2027/api/v1/panel/files/soul');
  } finally { unregister(); }
});

test('API écriture CAS : PUT id+content+base_sha256+If-Match, backup/journal retour', async () => {
  const unregister = registerCorePanelTransport({ apiBase: 'https://core.test:2027', token: 'jeton-test' });
  try {
    const write = fakeFetch(() => json(200, {
      ok: true, type: 'panel.write', shadow: true,
      result: { path_key: 'soul', base_sha256: SHA_A, new_sha256: SHA_B, backup_name: 'SOUL.md.bak-20261225-044100', size: 9, replayed: false, executor: 'agent-vm', shadow: true },
    }));
    const result = await writePanelFile('soul', '# café2\n', SHA_A, 'panelcmd-test-1', write.fn);
    assert.equal(result.new_sha256, SHA_B);
    assert.equal(result.backup_name, 'SOUL.md.bak-20261225-044100');
    assert.equal(write.calls[0].init?.method, 'PUT');
    const headers = write.calls[0].init?.headers as Record<string, string>;
    assert.equal(headers['if-match'], SHA_A);
    assert.deepEqual(JSON.parse(String(write.calls[0].init?.body)), {
      id: 'panelcmd-test-1', content: '# café2\n', base_sha256: SHA_A,
    });
  } finally { unregister(); }
});

test('API conflit 409 et agent offline 503 : erreurs typées, jamais de faux succès', async () => {
  const unregister = registerCorePanelTransport({ apiBase: 'https://core.test:2027', token: 'jeton-test' });
  try {
    const conflict = fakeFetch(() => json(409, {
      code: 'conflict', message: 'Conflit CAS panneau', retryable: true,
      details: { path_key: 'soul', base_sha256: SHA_A, current_sha256: SHA_B },
    }));
    await assert.rejects(
      writePanelFile('soul', '# x\n', SHA_A, 'panelcmd-test-2', conflict.fn),
      (e: unknown) => e instanceof PanelApiError && e.status === 409 && e.code === 'conflict'
        && (e.details as { current_sha256?: string }).current_sha256 === SHA_B,
    );
    const offline = fakeFetch(() => json(503, {
      code: 'panel_agent_offline', message: 'Agent VM déconnecté', retryable: true, details: null,
    }));
    await assert.rejects(
      fetchPanelFiles(offline.fn),
      (e: unknown) => e instanceof PanelApiError && e.status === 503 && e.code === 'panel_agent_offline',
    );
  } finally { unregister(); }
});

test("transport pile navigation : demontage section restaure sidebar (lecture panneau)", async () => {
  const urls: string[] = [];
  const fetchFn = async (url: string) => {
    urls.push(url);
    return new Response(JSON.stringify({ ok: true, shadow: true, result: { files: [{
      path_key: "soul", label: "SOUL.md", size: 9, sha256: SHA_A, exists: true,
    }] } }), { status: 200 });
  };
  const offSidebar = registerCorePanelTransport({ apiBase: "https://sidebar.test:2027", token: "a" });
  const offSection = registerCorePanelTransport({ apiBase: "https://section.test:2027", token: "b" });
  offSection();
  assert.equal((await fetchPanelFiles(fetchFn)).length, 1);
  assert.equal(urls[0], "https://sidebar.test:2027/api/v1/panel/files");
  offSidebar();
  await assert.rejects(() => fetchPanelFiles(fetchFn), /indisponible/);
});
test("transport pile navigation : demontage sidebar d abord garde section", async () => {
  const urls: string[] = [];
  const fetchFn = async (url: string) => {
    urls.push(url);
    return new Response(JSON.stringify({ ok: true, shadow: true, result: { files: [{
      path_key: "soul", label: "SOUL.md", size: 9, sha256: SHA_A, exists: true,
    }] } }), { status: 200 });
  };
  const offSidebar = registerCorePanelTransport({ apiBase: "https://sidebar.test:2027", token: "a" });
  const offSection = registerCorePanelTransport({ apiBase: "https://section.test:2027", token: "b" });
  offSidebar();
  await fetchPanelFiles(fetchFn);
  assert.equal(urls[0], "https://section.test:2027/api/v1/panel/files");
  offSection();
});
