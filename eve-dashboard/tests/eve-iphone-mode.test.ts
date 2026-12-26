import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { IPHONE_CHANNELS, decideIphoneFragment, isIphonePath, normalizeIphoneTokenInput, sameOriginWsUrl, tokenFromFragment } from "../src/lib/iphone-mode.ts";
import { resolveCoreConfig } from "../src/lib/eve-core-config.ts";
import { buildMonitorHello, chatTransportReadOnly, initialCoreMonitorState, monitorSingletonKey, reduceCoreMonitor } from "../src/lib/eve-core-monitor.ts";
import { fetchPanelFile, fetchPanelFiles, registerCorePanelTransport, writePanelFile } from "../src/lib/eve-core-panel.ts";
import { fetchPlanSourceFiles } from "../src/lib/eve-core-plans.ts";
import { cancelRun, registerCoreRunTransport, submitRun } from "../src/lib/eve-core-run.ts";
import { chatErrorLabel, registerCoreChatTransport, sendCoreChatCommand, uploadChatAttachment } from "../src/lib/eve-core-chat.ts";
const src = (rel: string) => readFileSync(new URL("../src/" + rel, import.meta.url), "utf8");
test("iphone mode: chemin /iphone seul, fragment token= ou brut, jamais query", () => {
  assert.equal(isIphonePath("/iphone"), true);
  assert.equal(isIphonePath("/iphone/"), true);
  assert.equal(isIphonePath("/"), false);
  assert.equal(isIphonePath("/iphone-autre"), false);
  assert.equal(tokenFromFragment("#abc123"), "abc123");
  assert.equal(tokenFromFragment("#token=abc123"), "abc123");
  assert.equal(tokenFromFragment("#"), "");
  assert.equal(tokenFromFragment(""), "");
});
test("iphone mode: WSS meme origine, canaux lecture sans panel ni pty, run accorde", () => {
  assert.equal(sameOriginWsUrl({ protocol: "https:", host: "pc.exemple.ts.net:2027" }), "wss://pc.exemple.ts.net:2027/ws");
  assert.equal(sameOriginWsUrl({ protocol: "http:", host: "127.0.0.1:2027" }), "ws://127.0.0.1:2027/ws");
  assert.deepEqual(IPHONE_CHANNELS, ["sys", "agents", "monitor", "plans", "chat", "run"]);
  assert.ok(!IPHONE_CHANNELS.includes("panel"));
  assert.ok(!IPHONE_CHANNELS.includes("pty"));
  assert.ok(IPHONE_CHANNELS.includes("run"));
});
test("config iphone: meme origine + client iphone + lecture seule sauf chat", async () => {
  const config = await resolveCoreConfig({
    stored: () => "ancien",
    env: { VITE_EVE_CORE_URL: "wss://ailleurs/ws" },
    iphone: { url: "wss://pc.exemple.ts.net:2027/ws", token: "tok-iphone" },
  });
  assert.equal(config.url, "wss://pc.exemple.ts.net:2027/ws");
  assert.equal(config.clientId, "iphone");
  assert.equal(config.token, "tok-iphone");
  assert.equal(config.kind, "iphone");
  assert.equal(config.readOnly, true);
  assert.equal(config.chatWrite, true);
});
test("hello iphone: client_kind iphone, canaux sans panel/pty; dashboard inchange", () => {
  const iphone = buildMonitorHello("iphone", "tok", 7, "iphone");
  assert.equal(iphone.payload.client_kind, "iphone");
  assert.deepEqual(iphone.payload.channels, IPHONE_CHANNELS);
  const dash = buildMonitorHello("dashboard-pc", "tok", 7);
  assert.equal(dash.payload.client_kind, "dashboard-pc");
  assert.deepEqual(dash.payload.channels, ["sys", "agents", "monitor", "plans", "chat", "panel", "run", "pty"]);
});test("welcome: canaux accordes par Core exposes (run lecture accorde)", () => {
  const s = reduceCoreMonitor(initialCoreMonitorState, {
    v: 1, kind: "control", type: "sys.welcome", id: "w", seq: 3,
    ts: "2026-12-25T17:00:00+01:00", channel: "sys",
    actor: { client_id: "eve-core" },
    payload: { seq_head: 3, channels: ["sys", "agents", "chat"] },
  });
  assert.equal(s.connected, true);
  assert.deepEqual(s.grantedChannels, ["sys", "agents", "chat"]);
});
test("lecture seule: transports panel/run/chat refusent toute ecriture sans fetch", async () => {
  let fetches = 0;
  const fetchFn = async () => { fetches += 1; throw new Error("fetch interdit"); };
  const offPanel = registerCorePanelTransport({ apiBase: "https://x", token: "t", readOnly: true });
  const offRun = registerCoreRunTransport({ apiBase: "https://x", token: "t", readOnly: true });
  const offChat = registerCoreChatTransport({
    clientId: "iphone", apiBase: "https://x", token: "t", readOnly: true,
    sendCommand: () => { throw new Error("envoi interdit"); },
  });
  try {
    await assert.rejects(writePanelFile("agents", "x", "sha", "cmd", fetchFn as never), /lecture seule/i);
    await assert.rejects(fetchPanelFiles(fetchFn as never), /refuse sur iPhone/i);
    await assert.rejects(fetchPanelFile("agents", fetchFn as never), /refuse sur iPhone/i);
    await assert.rejects(fetchPlanSourceFiles(fetchFn as never), /refuses sur iPhone/i);
    await assert.rejects(submitRun("echo x", "id", fetchFn as never), /lecture seule/i);
    await assert.rejects(cancelRun("id", fetchFn as never), /lecture seule/i);
    await assert.rejects(uploadChatAttachment(
      { name: "a.txt", type: "text/plain", size: 1, arrayBuffer: async () => new ArrayBuffer(1) },
      fetchFn as never,
    ), /lecture seule/i);
    assert.equal(sendCoreChatCommand("chat.post", { text: "x" }, "id"), false);
    assert.equal(fetches, 0);
  } finally {
    offChat(); offRun(); offPanel();
  }
});
test("shell iphone: sections completes, chat Core actionnable, aucun PTY ni action run/panel", () => {
  const app = src("App.tsx");
  assert.match(app, /isIphoneMode/);
  assert.match(app, /mobile-tabs/);
  assert.match(app, /section === "chat"/);
  assert.match(app, /CoreChat iphone/);
  assert.match(app, /iphone-pairing/);
  const monitoring = src("sections/Monitoring.tsx");
  assert.match(monitoring, /readOnly \? null : <VmConsole/);
  const run = src("CoreRun.tsx");
  assert.match(run, /readOnly/);
  assert.match(run, /!readOnly && \(/);
  const panel = src("CorePanel.tsx");
  assert.match(panel, /readOnly/);
  const panelSection = src("sections/PanelSection.tsx");
  assert.match(panelSection, /Panneau Eve refus\u00e9 sur iPhone/);
  const plans = src("CorePlans.tsx");
  assert.match(plans, /isIphoneMode\(\) \?/);
  assert.match(plans, /fichiers source non demandes/);
  const iphoneMode = src("lib/iphone-mode.ts");
  assert.ok(
    iphoneMode.indexOf("replaceState") < iphoneMode.indexOf("storeIphoneToken(token)"),
    "fragment QR efface de l URL avant stockage",
  );
  const monitor = src("lib/eve-core-monitor.ts");
  assert.match(monitor, /if \(!options\.readOnly\) send\('sys\.resync', \{ channel: 'panel'/);
  const chat = src("CoreChat.tsx");
  assert.match(chat, /data-testid="core-chat-send"/);
  assert.match(chat, /data-testid="core-chat-edit"/);
  assert.match(chat, /data-testid="core-chat-delete"/);
  assert.match(chat, /!iphone && \(/);
  assert.doesNotMatch(chat, /Lecture seule iPhone : historique/);
  const css = src("styles.css");
  assert.match(css, /\.mobile-tabs/);
  assert.match(css, /env\(safe-area-inset-bottom\)/);
});
test("fragment QR robuste: parametres apres token ignores, URL collee normalisee", () => {
  assert.equal(tokenFromFragment("#token=abc123&x=1"), "abc123");
  assert.equal(tokenFromFragment("#abc123&x=1"), "abc123");
  assert.equal(normalizeIphoneTokenInput(" https://pc.exemple.ts.net:2027/iphone#token=abc123 "), "abc123");
  assert.equal(normalizeIphoneTokenInput("https://pc.exemple.ts.net:2027/iphone#abc123"), "abc123");
  assert.equal(normalizeIphoneTokenInput(" abc123\n"), "abc123");
});
test("QR scanne onglet deja ouvert: nouveau fragment remplace ancien token, meme token efface seul", () => {
  assert.deepEqual(decideIphoneFragment("#nouveau", "ancien"), { action: "store-reload", token: "nouveau" });
  assert.deepEqual(decideIphoneFragment("#token=nouveau&x=1", "ancien"), { action: "store-reload", token: "nouveau" });
  assert.deepEqual(decideIphoneFragment("#ancien", "ancien"), { action: "erase", token: "ancien" });
  assert.deepEqual(decideIphoneFragment("", "ancien"), { action: "ignore", token: "" });
  assert.deepEqual(decideIphoneFragment("#", "ancien"), { action: "ignore", token: "" });
});
test("singleton monitor: un nouveau token ne reutilise jamais la connexion ancien token", () => {
  const a = monitorSingletonKey("wss://pc/ws", "iphone", "iphone", "token-ancien-secret");
  const b = monitorSingletonKey("wss://pc/ws", "iphone", "iphone", "token-nouveau-secret");
  assert.notEqual(a, b);
  assert.equal(a, monitorSingletonKey("wss://pc/ws", "iphone", "iphone", "token-ancien-secret"));
  assert.ok(!a.includes("token-ancien-secret"), "cle singleton sans token en clair");
});
test("unauthorized iphone: retry coupe, token oublie, retour appairage, hashchange surveille", () => {
  const monitor = src("lib/eve-core-monitor.ts");
  assert.match(monitor, /authFailed/);
  assert.match(monitor, /IPHONE_UNAUTHORIZED_EVENT/);
  const main = src("main.tsx");
  assert.match(main, /watchIphoneFragment/);
  const app = src("App.tsx");
  assert.match(app, /IPHONE_UNAUTHORIZED_EVENT/);
  assert.match(app, /normalizeIphoneTokenInput/);
});

test("chat iPhone actionnable: transport chat ecrit, panel/run/pty restent lecture seule", () => {
  assert.equal(chatTransportReadOnly({ readOnly: true, chatWrite: true }), false);
  assert.equal(chatTransportReadOnly({ readOnly: true }), true);
  assert.equal(chatTransportReadOnly({ readOnly: false }), false);
  const sent: string[] = [];
  const offChat = registerCoreChatTransport({
    clientId: "iphone", apiBase: "https://x", token: "t",
    readOnly: chatTransportReadOnly({ readOnly: true, chatWrite: true }),
    sendCommand: (type) => { sent.push(type); return true; },
  });
  try {
    assert.equal(sendCoreChatCommand("chat.post", { text: "x" }, "chatcmd-1"), true);
    assert.equal(sendCoreChatCommand("chat.edit", { message_id: "m1", text: "y" }, "chatcmd-2"), true);
    assert.equal(sendCoreChatCommand("chat.delete", { message_id: "m1" }, "chatcmd-3"), true);
    assert.deepEqual(sent, ["chat.post", "chat.edit", "chat.delete"]);
  } finally { offChat(); }
  const monitor = src("lib/eve-core-monitor.ts");
  assert.match(monitor, /readOnly: options\.readOnly,\s*\n\s*\}\);\s*\n\s*\/\/ Transport Eve Run/);
  assert.match(monitor, /options\.readOnly \? \(\) => \{\} : registerCorePtyTransport/);
});
test("erreurs chat iPhone: unauthorized et scope refuses en francais actionnable", () => {
  assert.match(chatErrorLabel("unauthorized"), /unauthorized/);
  assert.match(chatErrorLabel("unauthorized"), /QR/);
  assert.match(chatErrorLabel("forbidden_scope (chat:write)"), /chat:write/);
  assert.match(chatErrorLabel("forbidden_scope (chat:write) (not_author)"), /propres messages/);
  assert.match(chatErrorLabel("internal"), /internal/);
});

test("chat iPhone: vue bornee viewport, liste scroll interne, composer sticky safe-area", () => {
  const css = src("styles.css");
  assert.match(css, /\.app \{[^}]*height: 100dvh/);
  assert.match(css, /\.app\[data-iphone\] \.content-chat-iphone \{[^}]*overflow: hidden/);
  assert.match(css, /\.app\[data-iphone\] \.content-chat-iphone \{[^}]*env\(safe-area-inset-bottom\)/);
  assert.match(css, /\.iphone-chat-section \{[^}]*min-height: 0/);
  assert.match(css, /\.iphone-chat-section \.core-chat \{[^}]*min-height: 0/);
  assert.doesNotMatch(css, /min-height: 60dvh/);
  assert.match(css, /\.app\[data-iphone\] \.core-chat-list \{[^}]*overflow-y: auto/);
  assert.match(css, /\.app\[data-iphone\] \.core-chat-list \{[^}]*min-height: 0/);
  assert.match(css, /\.app\[data-iphone\] \.core-chat-form \{[^}]*position: sticky/);
  const app = src("App.tsx");
  assert.match(app, /content-chat-iphone/);
  const chat = src("CoreChat.tsx");
  assert.match(chat, /stickToBottom/);
  assert.match(chat, /onScroll=/);
});
test("panneau: aucun wording template/shadow/navigateur, refus accentue, reglages locaux conserves", () => {
  const panelSection = src("sections/PanelSection.tsx");
  assert.doesNotMatch(panelSection, /template|shadow|navigateur/i);
  assert.match(panelSection, /Panneau Eve refus\u00e9 sur iPhone/);
  assert.match(panelSection, /lecture seule/);
  assert.match(panelSection, /r\u00e9glages ci-dessous restent locaux \u00e0 cet appareil/);
  assert.match(panelSection, /R\u00e9glages interface/);
  assert.match(panelSection, /<Toggle/);
  const corePanel = src("CorePanel.tsx");
  assert.doesNotMatch(corePanel, /shadow/i);
});
