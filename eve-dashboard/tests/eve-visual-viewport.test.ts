import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { computeVisualViewportLayout, installVisualViewportSync } from "../src/lib/visual-viewport.ts";
const src = (rel: string) => readFileSync(new URL("../src/" + rel, import.meta.url), "utf8");

// Boucle rouge diagnostic (mp-diagnosing-bugs) : iOS Safari, clavier ouvert,
// le visual viewport retrecit (844 -> 460) et se decale (offsetTop 384)
// alors que le layout viewport (100dvh) ne bouge pas. Sans synchronisation
// visualViewport, l'app garde 844px : composer en haut de la zone visible,
// nav fixe au milieu, vide noir dessous, messages hors zone visible.
test("visualViewport clavier ouvert: hauteur app = zone visible, offset suivi", () => {
  const layout = computeVisualViewportLayout({ layoutHeight: 844, visualHeight: 460, visualOffsetTop: 384 });
  assert.equal(layout.appHeight, 460);
  assert.equal(layout.offsetTop, 384);
  assert.equal(layout.keyboardOpen, true);
  assert.equal(layout.keyboardHeight, 384);
});
test("visualViewport clavier ferme / barre Safari / pinch-zoom: pas de faux clavier", () => {
  assert.equal(computeVisualViewportLayout({ layoutHeight: 844, visualHeight: 844, visualOffsetTop: 0 }).keyboardOpen, false);
  assert.equal(computeVisualViewportLayout({ layoutHeight: 844, visualHeight: 780, visualOffsetTop: 0 }).keyboardOpen, false);
  assert.equal(computeVisualViewportLayout({ layoutHeight: 844, visualHeight: 422, visualOffsetTop: 0, scale: 2 }).keyboardOpen, false);
  const closed = computeVisualViewportLayout({ layoutHeight: 844, visualHeight: 844, visualOffsetTop: 0 });
  assert.equal(closed.appHeight, 844);
  assert.equal(closed.offsetTop, 0);
});
test("installer: resize/scroll visualViewport publient vars CSS + data-keyboard, cleanup retire tout", () => {
  const listeners = new Map<string, Set<() => void>>();
  const on = (t: string, cb: () => void) => { if (!listeners.has(t)) listeners.set(t, new Set()); listeners.get(t)!.add(cb); };
  const off = (t: string, cb: () => void) => { listeners.get(t)?.delete(cb); };
  const fire = (t: string) => { for (const cb of [...(listeners.get(t) ?? [])]) cb(); };
  const vv = { height: 844, offsetTop: 0, scale: 1, addEventListener: on, removeEventListener: off };
  const win = { innerHeight: 844, visualViewport: vv, addEventListener: on, removeEventListener: off };
  const props = new Map<string, string>();
  const root = {
    style: {
      setProperty: (n: string, v: string) => { props.set(n, v); },
      removeProperty: (n: string) => { props.delete(n); },
    },
    dataset: {} as Record<string, string | undefined>,
  };
  const cleanup = installVisualViewportSync(win, root);
  assert.equal(props.get("--vv-height"), "844px");
  assert.equal(root.dataset.keyboard, "closed");
  vv.height = 460; vv.offsetTop = 384; fire("resize");
  assert.equal(props.get("--vv-height"), "460px");
  assert.equal(props.get("--vv-offset-top"), "384px");
  assert.equal(root.dataset.keyboard, "open");
  vv.offsetTop = 320; fire("scroll");
  assert.equal(props.get("--vv-offset-top"), "320px");
  vv.height = 844; vv.offsetTop = 0; fire("resize");
  assert.equal(props.get("--vv-height"), "844px");
  assert.equal(root.dataset.keyboard, "closed");
  cleanup();
  assert.equal(props.has("--vv-height"), false);
  assert.equal(root.dataset.keyboard, undefined);
  vv.height = 460; fire("resize");
  assert.equal(props.has("--vv-height"), false, "aucun listener apres cleanup");
});
test("CSS iPhone: app bornee au visual viewport, nav masquee clavier ouvert, aucun vide", () => {
  const css = src("styles.css");
  assert.match(css, /\.app\[data-iphone\] \{[^}]*position: fixed/);
  assert.match(css, /\.app\[data-iphone\] \{[^}]*height: var\(--vv-height, 100dvh\)/);
  assert.match(css, /\.app\[data-iphone\] \{[^}]*transform: translateY\(var\(--vv-offset-top, 0px\)\)/);
  assert.match(css, /html\[data-keyboard="open"\] \.app\[data-iphone\] \.mobile-tabs \{ display: none; \}/);
  assert.match(css, /html\[data-keyboard="open"\] \.app\[data-iphone\] \.content-chat-iphone \{[^}]*padding-bottom: 0/);
  assert.match(css, /html\[data-keyboard\] body \{[^}]*overflow: hidden/);
  assert.match(css, /\.app\[data-iphone\] \.core-chat-banner \{[^}]*white-space: nowrap/);
  assert.match(css, /\.app\[data-iphone\] \.core-chat-foot \{ display: none; \}/);
  assert.match(css, /\.app \{[^}]*height: 100dvh/);
});
test("cablage: App installe la synchro iPhone seul, CoreChat recolle en bas au resize clavier", () => {
  const app = src("App.tsx");
  assert.match(app, /installVisualViewportSync/);
  assert.match(app, /if \(!iphone\) return;/);
  const chat = src("CoreChat.tsx");
  assert.match(chat, /visualViewport/);
  assert.match(chat, /stickToBottom\.current/);
  assert.match(chat, /iphone \? `\$\{statusLabel\} · Eve \$\{eveOnline/);
});
test("clavier ouvert: aucun conteneur d'input focalisable masque sans garde focus-within (Must Vera)", () => {
  const css = src("styles.css").replace(/\/\*[\s\S]*?\*\//g, "");
  // Conteneurs connus d'un input/textarea focalisable, verifies dans le JSX :
  // masquer l'un d'eux en display:none pendant que son champ a le focus
  // (clavier ouvert) fait perdre le focus et referme le clavier iOS.
  assert.match(src("App.tsx"), /search-wrap[\s\S]{0,800}type='search'/);
  assert.match(src("CoreChat.tsx"), /core-chat-form[\s\S]{0,200}<textarea/);
  const inputContainers = ["search-wrap", "core-chat-form"];
  const hiding = [...css.matchAll(/([^{}]+)\{([^{}]*)\}/g)]
    .filter(([, sel, body]) => sel.includes('data-keyboard="open"') && /display:\s*none/.test(body));
  assert.ok(hiding.length > 0, "regles de masquage clavier ouvert presentes");
  for (const [, sel] of hiding) {
    for (const cls of inputContainers) {
      if (new RegExp("\\." + cls + "(?![\\w-])").test(sel)) {
        assert.ok(
          sel.includes(":not(:focus-within)"),
          sel.trim() + " masque ." + cls + " sans :not(:focus-within)",
        );
      }
    }
  }
  // Intention conservee : recherche masquee quand le composer chat a le focus.
  assert.match(css, /html\[data-keyboard="open"\] \.app\[data-iphone\] \.search-wrap:not\(:focus-within\) \{ display: none; \}/);
});
test("pinch-zoom: geometrie non publiee, vars precedentes gardees (scale > 1.01)", () => {
  assert.equal(computeVisualViewportLayout({ layoutHeight: 844, visualHeight: 422, visualOffsetTop: 100, scale: 2 }).zoomed, true);
  assert.equal(computeVisualViewportLayout({ layoutHeight: 844, visualHeight: 844, visualOffsetTop: 0, scale: 1.01 }).zoomed, false);
  const listeners = new Map<string, Set<() => void>>();
  const on = (t: string, cb: () => void) => { if (!listeners.has(t)) listeners.set(t, new Set()); listeners.get(t)!.add(cb); };
  const off = (t: string, cb: () => void) => { listeners.get(t)?.delete(cb); };
  const fire = (t: string) => { for (const cb of [...(listeners.get(t) ?? [])]) cb(); };
  const vv = { height: 844, offsetTop: 0, scale: 1, addEventListener: on, removeEventListener: off };
  const win = { innerHeight: 844, visualViewport: vv, addEventListener: on, removeEventListener: off };
  const props = new Map<string, string>();
  const root = {
    style: {
      setProperty: (n: string, v: string) => { props.set(n, v); },
      removeProperty: (n: string) => { props.delete(n); },
    },
    dataset: {} as Record<string, string | undefined>,
  };
  const cleanup = installVisualViewportSync(win, root);
  assert.equal(props.get("--vv-height"), "844px");
  // Pinch-zoom clavier ferme : la geometrie zoomee ne doit pas etre publiee.
  vv.scale = 2; vv.height = 422; vv.offsetTop = 100; fire("resize"); fire("scroll");
  assert.equal(props.get("--vv-height"), "844px", "vars gardees pendant le pinch-zoom");
  assert.equal(props.get("--vv-offset-top"), "0px");
  assert.equal(root.dataset.keyboard, "closed");
  // Clavier ouvert, puis zoom : geometrie clavier gardee telle quelle.
  vv.scale = 1; vv.height = 460; vv.offsetTop = 384; fire("resize");
  assert.equal(props.get("--vv-height"), "460px");
  assert.equal(root.dataset.keyboard, "open");
  vv.scale = 1.5; vv.height = 307; vv.offsetTop = 200; fire("resize"); fire("scroll");
  assert.equal(props.get("--vv-height"), "460px", "vars clavier gardees pendant le pinch-zoom");
  assert.equal(props.get("--vv-offset-top"), "384px");
  assert.equal(root.dataset.keyboard, "open");
  // Retour scale 1 : publication reprise.
  vv.scale = 1; vv.height = 844; vv.offsetTop = 0; fire("resize");
  assert.equal(props.get("--vv-height"), "844px");
  assert.equal(root.dataset.keyboard, "closed");
  cleanup();
});
