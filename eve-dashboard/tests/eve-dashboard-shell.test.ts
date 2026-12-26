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

import { registrySkills } from '../src/lib/eve-core-agents.ts';
import { initialCoreMonitorState, reduceCoreMonitor } from '../src/lib/eve-core-monitor.ts';
import type { CoreEnvelope } from '../src/lib/eve-core-shadow.ts';

test('3.2 Skills réels : union dédupliquée du registre Core, modes et porteurs comptés', () => {
  const card = (id: number, skills: Record<string, string[]>) => ({ agent_id: id, skills }) as never;
  const skills = registrySkills([
    card(0, { core_socle: ['mp-tdd'], model_invoked: ['ui-review'] }),
    card(16, { model_invoked: ['mp-tdd', 'ui-review'], manual_named: ['ponytail-help'] }),
    card(17, { user_invoked_on_mathieux_demand: ['mp-tdd'] }),
  ]);
  assert.deepEqual(skills.map((s) => s.name), ['mp-tdd', 'ponytail-help', 'ui-review']);
  const tdd = skills[0];
  assert.equal(tdd.agents, 3);
  assert.deepEqual(tdd.modes, ['socle', 'model', 'Mathieux']);
});

test('3.2 Outils réels : versions publiées par agent VM dans vm_snapshot, absence honnête', () => {
  const env = (payload: Record<string, unknown>): CoreEnvelope => ({
    v: 1, kind: 'event', type: 'monitor.vm_snapshot', id: '01J', seq: 1,
    ts: '2026-12-25T12:00:00+01:00', channel: 'monitor',
    actor: { client_id: 'eve-core' }, payload,
  });
  const base = { collected_at: '2026-12-25T12:00:00+01:00', cpu: {}, memory: {}, disks: [] };
  const withTools = reduceCoreMonitor(initialCoreMonitorState, env({
    ...base, tools: [{ name: 'Node.js', version: 'v24.11.1' }, { name: 'Git', version: 'git version 2.55.0' }, { name: '', version: 'x' }],
  }));
  assert.deepEqual(withTools.vm?.tools, [
    { name: 'Node.js', version: 'v24.11.1' },
    { name: 'Git', version: 'git version 2.55.0' },
  ]);
  const without = reduceCoreMonitor(initialCoreMonitorState, env(base));
  assert.deepEqual(without.vm?.tools, []);
});

test('3.2 Panneau : grille 2 colonnes équilibrée, aucun doublon template, sources réelles', () => {
  const panel = src('sections/PanelSection.tsx');
  assert.doesNotMatch(panel, /from "\.\.\/data"|template fictif|\(template\)/);
  const order = ["title='Réglages interface'", "title='Réglages'", 'Skills du registre Core', 'Outils VM (versions mesurées)']
    .map((t) => panel.indexOf(t));
  assert.ok(order.every((i) => i >= 0), `titres présents: ${order}`);
  assert.ok(order[0] < order[1] && order[1] < order[2] && order[2] < order[3], 'ordre grille');
  assert.match(panel, /registrySkills/);
  assert.match(panel, /vm\?\.tools|vm\.tools/);
});

test('3.3 Éditeur fichier fermable : bouton Fermer, garde brouillon, retour focus', () => {
  const panel = src('CorePanel.tsx');
  assert.match(panel, /data-testid='core-panel-close'/);
  assert.match(panel, />\s*Fermer\s*</);
  assert.match(panel, /core-panel-close-confirm/);
  assert.match(panel, /brouillon.*perdu|perdre.*brouillon/i);
  assert.match(panel, /core-panel-open-\$\{.*\}.*focus|focus\(\)/);
  assert.match(panel, /setLoaded\(null\)/);
});

test('3.4 Sidebar sobre : pastilles + libellés courts Eve Run/VM/Core, détail en tooltip', () => {
  const overview = src('CoreOverview.tsx');
  const sidebar = overview.slice(overview.indexOf('export function SidebarStatus'));
  assert.match(sidebar, /Eve Run/);
  assert.match(sidebar, />\s*VM\s*</);
  assert.match(sidebar, />\s*Core\s*</);
  assert.doesNotMatch(sidebar, /Eve Run shadow <span/);
  assert.match(sidebar, /title=\{`Eve Run : \$\{runLabel\}`\}/);
  assert.match(sidebar, /title=\{`VM : \$\{vmLabel\}`\}/);
  assert.match(sidebar, /title=\{`Eve Core : \$\{runShadowLabel\}`\}/);
  assert.match(sidebar, /aria-label=/);
});

test('3.5 Mix seul : plus de Variant ni sélecteurs Continuité/SaaS, thème découplé conservé', () => {
  const app = src('App.tsx');
  assert.doesNotMatch(app, /Variant|variantFromPath|switchVariant|variant-switch|Continuité|SaaS moderne/);
  assert.match(app, /data-variant='mix'/);
  assert.match(app, /toggleTheme/);
  assert.match(app, /data-theme=\{theme\}/);
  const css = src('styles.css');
  assert.doesNotMatch(css, /data-variant="continuite"|data-variant="saas"|\.variant-switch/);
  assert.match(css, /data-variant="mix"/);
  assert.match(css, /data-theme="dark"/);
  assert.match(css, /data-theme="light"/);
});

test('3.6 Résidus É2 : compteurs/recherche App hors template, data/shared morts supprimés, nav run-real réparée', () => {
  const app = src('App.tsx');
  assert.doesNotMatch(app, /runPlans|commands,|runCommandCount/);
  assert.match(app, /runState\.runs\.filter/);
  const data = src('data.ts');
  assert.doesNotMatch(data, /export const (lanes|nextSteps|runPlans|commands|agents|agentPlans|gauges|metrics|skills|tools|configEntries|configFiles)\b/);
  const shared = src('sections/shared.ts');
  assert.doesNotMatch(shared, /runPlan|laneProgress|laneStatus|runCounters|nodeProgress|flattenNodes|formatSimDuration|useNavHighlight/);
  const coreRun = src('CoreRun.tsx');
  assert.match(coreRun, /peekNavTarget\("run-real"\)/);
  assert.match(coreRun, /data-nav-target=\{`run-real:/);
  assert.match(coreRun, /eveRunHistory/);
});

test('5.3 En-tete chat v5 lisible : detail sur sa ligne, retour a la ligne, aucun texte superpose (point 11)', () => {
  const app = src('App.tsx');
  assert.match(app, /chat-head-detail/);
  const css = src('styles.css');
  const head = css.slice(css.indexOf('.chat-head {'), css.indexOf('.chat-list {'));
  assert.match(head, /flex-wrap:\s*wrap/);
  assert.match(head, /\.chat-head-detail\s*\{[^}]*flex:\s*1 1 100%/s);
  assert.match(head, /\.chat-head-detail\s*\{[^}]*min-width:\s*0/s);
  assert.match(head, /\.chat-head-detail\s*\{[^}]*overflow-wrap:\s*anywhere/s);
  assert.match(head, /\.chat-head strong\s*\{[^}]*min-width:\s*0/s);
});

test('6.x Residus template : sidebar sans Template, Eve Run sans presets test, chat mock hors exe seulement', () => {
  const app = src('App.tsx');
  assert.doesNotMatch(app, /Template dashboard/);
  assert.match(app, /useState<ChatMessage\[\]>\(isTauri\(\) \|\| iphone \? \[\] : initialMessages\)/);
  const run = src('CoreRun.tsx');
  assert.doesNotMatch(run, /PRESETS|vm-presets|echo-shadow/);
});

test('audit bundle : sections lourdes en lazy, Overview eager, aucun import statique xterm via App', () => {
  const app = src('App.tsx');
  // Landing eager, import direct (pas le barrel qui tirait toutes les sections).
  assert.match(app, /import \{ Overview \} from "\.\/sections\/Overview"/);
  assert.doesNotMatch(app, /from "\.\/sections"/);
  // Sections non landing + chat Core : chunks separes charges a la demande.
  for (const [name, path] of [
    ['Agents', './sections/Agents'],
    ['EveRun', './sections/EveRun'],
    ['Monitoring', './sections/Monitoring'],
    ['PanelSection', './sections/PanelSection'],
    ['Plans', './CorePlans'],
    ['CoreChat', './CoreChat'],
  ]) {
    assert.match(app, new RegExp(`const ${name} = lazy\\(\\(\\) => import\\("${path.replaceAll('/', '\\/')}"\\)`), `${name} lazy`);
    assert.doesNotMatch(app, new RegExp(`^import \\{[^}]*\\b${name}\\b[^}]*\\} from`, 'm'), `${name} pas statique`);
  }
  // Fallback accessible pendant le chargement d'un chunk (iPhone/desktop).
  assert.match(app, /<Suspense fallback=\{<SectionFallback \/>\}>/);
  assert.match(app, /role='status' aria-live='polite'/);
  assert.match(app, /Chargement de la section/);
});

test('audit Nice Monitoring : xterm seulement terminal ouvert, chunk Monitoring allege', () => {
  const monitoring = src('sections/Monitoring.tsx');
  // Aucun import statique des terminaux (donc aucun xterm) dans Monitoring.
  assert.doesNotMatch(monitoring, /^import \{[^}]*\b(CorePty|PtyTerminal)\b[^}]*\} from/m);
  assert.doesNotMatch(monitoring, /@xterm/);
  // Chaque terminal est un chunk dynamique charge a sa premiere ouverture.
  assert.match(monitoring, /const CorePty = lazy\(\(\) => import\("\.\.\/CorePty"\)/);
  assert.match(monitoring, /const PtyTerminal = lazy\(\(\) => import\("\.\.\/PtyTerminal"\)/);
  assert.match(monitoring, /<Suspense fallback=\{<TerminalFallback \/>\}>/);
  assert.match(monitoring, /Chargement du terminal/);
  // Defaut pty-core ouvert, relay monte seulement apres selection, puis conserve.
  assert.match(monitoring, /useState<ReadonlySet<VmTab>>\(\(\) => new Set\(\["pty-core"\]\)\)/);
  assert.match(monitoring, /opened\.has\("pty-core"\)/);
  assert.match(monitoring, /opened\.has\("pty"\)/);
  assert.match(monitoring, /setOpened/);
  // iPhone lecture seule : aucun terminal monte, donc aucun chunk xterm demande.
  assert.match(monitoring, /readOnly \? null : <VmConsole/);
  // Le partage themes/touches ne tire ni l'autre terminal ni xterm en runtime.
  const corePty = src('CorePty.tsx');
  assert.doesNotMatch(corePty, /from "\.\/PtyTerminal"/);
  assert.match(corePty, /from "\.\/pty-shared"/);
  const shared = src('pty-shared.ts');
  assert.doesNotMatch(shared, /^import \{(?! type)/m);
  assert.match(shared, /import type \{ ITheme \} from "@xterm\/xterm"/);
});

test('Nice UI Noah : recherche mobile seconde ligne topbar, cible tactile 44px minimum', () => {
  const css = src('styles.css');
  const mobile = css.slice(css.indexOf('@media (max-width: 640px)'));
  // Le conteneur reel dans la topbar est .search-wrap (App.tsx) : sans
  // order/flex mobile il reste en premiere ligne, ecrase a 43px par le
  // titre et les boutons 44px (mesure Noah 390x844). Il doit prendre la
  // seconde ligne prevue (order 7), pleine largeur disponible.
  assert.match(mobile, /\.search-wrap\s*\{[^}]*order:\s*7;[^}]*flex:\s*1 1 120px;[^}]*max-width:\s*none;/s);
  assert.match(mobile, /\.search\s*\{[^}]*height:\s*44px;/s);
});

test('prod labels : aucun shadow visible Dashboard, Core prod affiche', () => {
  const visible = ['App.tsx', 'CoreChat.tsx', 'CorePty.tsx', 'CoreRun.tsx', 'sections/Monitoring.tsx']
    .map((f) => src(f)).join('\n');
  assert.doesNotMatch(visible, /Core shadow|Eve Core shadow|canal shadow|Shadow uniquement|\(shadow\)| shadow,|provisionnement shadow|PTY Core shadow|Eve Run Core shadow|snapshot Core shadow|run-shadow/i);
  const lib = ['lib/eve-core-panel.ts', 'lib/eve-core-pty.ts', 'lib/eve-core-run.ts']
    .map((f) => src(f)).join('\n');
  assert.doesNotMatch(lib, /provisionnement shadow|shadow hors ligne/i);
  assert.match(src('App.tsx'), /Eve Core prod/);
  assert.match(src('App.tsx'), />Core prod</);
  assert.match(src('CoreChat.tsx'), /"Core prod"/);
  assert.match(src('sections/Monitoring.tsx'), />Core prod</);
});
