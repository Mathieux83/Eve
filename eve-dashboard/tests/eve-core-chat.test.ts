import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  apiBaseFromWsUrl,
  buildChatCommand,
  fetchOlderChatMessages,
  getCoreChatState,
  initialCoreChatState,
  mergeChatMessages,
  publishCoreChatState,
  reduceCoreChat,
  getCoreChatTransport,
  registerCoreChatTransport,
  sendCoreChatCommand,
  subscribeCoreChat,
  validateChatAttachment,
  type CoreChatMessage,
} from '../src/lib/eve-core-chat.ts';
import type { CoreEnvelope } from '../src/lib/eve-core-shadow.ts';

function msg(partial: Partial<CoreChatMessage>): CoreChatMessage {
  return {
    id: 'm1', channel: 'main', author: 'mathieux', author_client_id: 'dashboard-pc',
    text: 'bonjour', created_at: '2026-12-25T03:00:00+01:00', edited_at: null,
    deleted: false, deleted_at: null, attachments: [], source: 'core-shadow', shadow: true,
    ...partial,
  };
}
function env(type: string, payload: Record<string, unknown>, seq?: number, correlation?: string): CoreEnvelope {
  return {
    v: 1, kind: 'event', type, id: '01J', seq: seq ?? null,
    ts: '2026-12-25T03:00:00+01:00', channel: 'chat',
    correlation_id: correlation ?? null,
    actor: { client_id: 'eve-core' }, payload,
  };
}
const imported = msg({ id: 'v5-1', author: 'eve', source: 'v5-import', text: 'historique', created_at: '2026-12-20T10:00:00+01:00' });
function snapshot(messages: CoreChatMessage[]): Record<string, unknown> {
  return {
    source: 'eve-core-chat-shadow', shadow: true, channel: 'main', messages,
    counts: { total: 695, imported: 695, core_shadow: 0, deleted: 0, attachments: 0 },
    reads: { 'dashboard-pc': 'v5-1' },
    presence: [{ client_id: 'agent-vm', client_kind: 'agent-vm', author: 'eve', online: true }],
    seq_head: 3000,
  };
}

test('snapshot chat shadow : historique importé, compteurs, présence, lectures', () => {
  let s = reduceCoreChat(initialCoreChatState, env('sys.welcome', { seq_head: 3000, shadow: true }));
  assert.equal(s.connected, true);
  s = reduceCoreChat(s, env('chat.snapshot', snapshot([imported]), 3000));
  assert.equal(s.snapshotReceived, true);
  assert.equal(s.shadow, true);
  assert.equal(s.messages.length, 1);
  assert.equal(s.messages[0].source, 'v5-import');
  assert.deepEqual(s.counts, { total: 695, imported: 695, core_shadow: 0, deleted: 0, attachments: 0 });
  assert.equal(s.reads['dashboard-pc'], 'v5-1');
  assert.equal(s.presence[0].author, 'eve');
});

test('delta posté/édité/supprimé : upsert sans doublon, tombstone masqué', () => {
  let s = reduceCoreChat(initialCoreChatState, env('chat.snapshot', snapshot([imported]), 1));
  const posted = msg({ id: 'msg-stable-1', text: 'shadow' });
  s = reduceCoreChat(s, env('chat.message_posted', { channel: 'main', message: posted, shadow: true }, 2));
  s = reduceCoreChat(s, env('chat.message_posted', { channel: 'main', message: posted, shadow: true }, 2));
  assert.equal(s.messages.filter((m) => m.id === 'msg-stable-1').length, 1);
  assert.equal(s.counts.total, 696);
  assert.equal(s.counts.core_shadow, 1);
  s = reduceCoreChat(s, env('chat.message_edited', { message: { ...posted, text: 'édité', edited_at: '2026-12-25T03:01:00+01:00' } }, 3));
  assert.equal(s.messages.find((m) => m.id === 'msg-stable-1')?.text, 'édité');
  s = reduceCoreChat(s, env('chat.message_deleted', { message: { ...posted, text: '', deleted: true, deleted_at: '2026-12-25T03:02:00+01:00' } }, 4));
  const tomb = s.messages.find((m) => m.id === 'msg-stable-1');
  assert.equal(tomb?.deleted, true);
  assert.equal(tomb?.text, '');
  assert.equal(s.counts.deleted, 1);
});

test('snapshot de resync fusionné : pagination ancienne conservée, pas de doublon', () => {
  const older = msg({ id: 'v5-0', source: 'v5-import', created_at: '2026-12-19T10:00:00+01:00' });
  const merged = mergeChatMessages([older, imported], [imported, msg({ id: 'm2' })]);
  assert.deepEqual(merged.map((m) => m.id), ['v5-0', 'v5-1', 'm2']);
  let s = reduceCoreChat(initialCoreChatState, env('chat.snapshot', snapshot([imported]), 1));
  s = { ...s, messages: mergeChatMessages(s.messages, [older]) };
  s = reduceCoreChat(s, env('chat.snapshot', snapshot([imported]), 5));
  assert.deepEqual(s.messages.map((m) => m.id), ['v5-0', 'v5-1']);
});

test('typing, présence et lecture éphémères', () => {
  let s = reduceCoreChat(initialCoreChatState, env('chat.snapshot', snapshot([]), 1));
  s = reduceCoreChat(s, env('chat.typing_changed', { channel: 'main', author: 'eve', client_id: 'agent-vm', typing: true }));
  assert.equal(s.typingByAuthor.eve?.typing, true);
  s = reduceCoreChat(s, env('chat.typing_changed', { channel: 'main', author: 'eve', client_id: 'agent-vm', typing: false }));
  assert.equal(s.typingByAuthor.eve?.typing, false);
  s = reduceCoreChat(s, env('chat.presence_changed', { client_id: 'dashboard-pc', client_kind: 'dashboard-pc', author: 'mathieux', online: true }));
  assert.equal(s.presence.some((p) => p.client_id === 'dashboard-pc'), true);
  s = reduceCoreChat(s, env('chat.presence_changed', { client_id: 'dashboard-pc', client_kind: 'dashboard-pc', author: 'mathieux', online: false }));
  assert.equal(s.presence.some((p) => p.client_id === 'dashboard-pc'), false);
  s = reduceCoreChat(s, env('chat.read_changed', { channel: 'main', client_id: 'agent-vm', up_to_message_id: 'm9' }));
  assert.equal(s.reads['agent-vm'], 'm9');
});

test('command_result duplicate/replayed et erreurs scopées chat seulement', () => {
  let s = reduceCoreChat(initialCoreChatState, env('chat.snapshot', snapshot([]), 1));
  s = reduceCoreChat(s, env('chat.command_result', { ok: true, type: 'chat.post', duplicate: true, message: msg({ id: 'msg-stable-1' }) }));
  assert.equal(s.messages.length, 1);
  assert.equal(s.lastCommand?.duplicate, true);
  const other = reduceCoreChat(s, env('sys.error', { code: 'forbidden_scope', details: { required_scope: 'plans:read' } }));
  assert.equal(other.lastError, null);
  const mine = reduceCoreChat(s, env('sys.error', { code: 'forbidden_scope', details: { required_scope: 'chat:write', reason: 'not_author' } }, undefined, 'chatcmd-1'));
  assert.match(mine.lastError ?? '', /chat:write/);
  const offline = reduceCoreChat({ ...s, connected: true }, env('sys.slow_consumer', {}));
  assert.equal(offline.connected, false);
});

test('commande chat : id stable réutilisable, canal et auteur jamais dans le payload', () => {
  const cmd = buildChatCommand('dashboard-pc', 'chat.post', { channel: 'main', id: 'msg-stable-1', text: 'x' }, 'chatcmd-stable-1');
  assert.equal(cmd.kind, 'command');
  assert.equal(cmd.channel, 'chat');
  assert.equal(cmd.id, 'chatcmd-stable-1');
  assert.equal(cmd.payload.id, 'msg-stable-1');
  assert.equal('author' in cmd.payload, false);
  const retry = buildChatCommand('dashboard-pc', 'chat.post', { channel: 'main', id: 'msg-stable-1', text: 'x' }, 'chatcmd-stable-1');
  assert.equal(retry.id, cmd.id);
  assert.equal(retry.payload.id, cmd.payload.id);
});

test('API pagination before_id et base HTTPS dérivée du WSS', async () => {
  assert.equal(apiBaseFromWsUrl('wss://pc.exemple.ts.net:2027/ws'), 'https://pc.exemple.ts.net:2027');
  assert.equal(apiBaseFromWsUrl('ws://127.0.0.1:2027/ws'), 'http://127.0.0.1:2027');
  const seen: Array<{ url: string; auth: string | null }> = [];
  const unregister = registerCoreChatTransport({
    clientId: 'dashboard-pc', apiBase: 'https://core.test:2027', token: 'jeton-test',
    sendCommand: () => true,
  });
  try {
    const page = await fetchOlderChatMessages('v5-100', 100, async (url, init) => {
      seen.push({ url: String(url), auth: new Headers(init?.headers).get('authorization') });
      return new Response(JSON.stringify({ shadow: true, messages: [imported], counts: { total: 695, imported: 695, core_shadow: 0, deleted: 0, attachments: 0 } }), { status: 200, headers: { 'content-type': 'application/json' } });
    });
    assert.equal(page.messages[0].id, 'v5-1');
    assert.match(seen[0].url, /\/api\/v1\/chat\/main\/messages\?limit=100&before_id=v5-100$/);
    assert.equal(seen[0].auth, 'Bearer jeton-test');
  } finally { unregister(); }
});

test('pièces jointes : allowlist et plafond 5 Mio côté client', () => {
  assert.equal(validateChatAttachment({ name: 'a.png', type: 'image/png', size: 1024 }), null);
  assert.match(validateChatAttachment({ name: 'a.exe', type: 'application/octet-stream', size: 10 }) ?? '', /type/i);
  assert.match(validateChatAttachment({ name: 'a.pdf', type: 'application/pdf', size: 5 * 1024 * 1024 + 1 }) ?? '', /5/);
});

test('store chat publié sans connexion supplémentaire', () => {
  const seen: number[] = [];
  const off = subscribeCoreChat((s) => seen.push(s.messages.length));
  publishCoreChatState({ ...initialCoreChatState, messages: [imported] });
  assert.equal(getCoreChatState().messages.length, 1);
  off();
  publishCoreChatState(initialCoreChatState);
  assert.deepEqual(seen, [1]);
});

test("transport pile navigation : demontage section restaure envoi chat sidebar", () => {
  const sent: string[] = [];
  const mk = (name: string) => ({
    clientId: name, apiBase: "https://" + name + ".test:2027", token: name,
    sendCommand: () => { sent.push(name); return true; },
  });
  const offSidebar = registerCoreChatTransport(mk("sidebar"));
  const offSection = registerCoreChatTransport(mk("section"));
  offSection();
  assert.equal(getCoreChatTransport()?.clientId, "sidebar");
  assert.equal(sendCoreChatCommand("chat.post", { text: "x" }, "cmd-pile-1"), true);
  assert.deepEqual(sent, ["sidebar"]);
  offSidebar();
  assert.equal(getCoreChatTransport(), null);
  assert.equal(sendCoreChatCommand("chat.post", { text: "x" }, "cmd-pile-2"), false);
});
test("transport pile navigation : demontage sidebar d abord garde envoi section", () => {
  const sent: string[] = [];
  const mk = (name: string) => ({
    clientId: name, apiBase: "https://" + name + ".test:2027", token: name,
    sendCommand: () => { sent.push(name); return true; },
  });
  const offSidebar = registerCoreChatTransport(mk("sidebar"));
  const offSection = registerCoreChatTransport(mk("section"));
  offSidebar();
  assert.equal(sendCoreChatCommand("chat.post", { text: "x" }, "cmd-pile-3"), true);
  assert.deepEqual(sent, ["section"]);
  offSection();
  assert.equal(getCoreChatTransport(), null);
});
