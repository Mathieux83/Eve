export type AgentStatus = 'running' | 'done' | 'failed' | 'blocked';
export type SectionId = 'overview' | 'agents' | 'run' | 'monitoring' | 'plans' | 'panel';
export interface Agent { id: string; name: string; task: string; status: AgentStatus; progress: number; durationSec: number; worktree: string; branch: string; parent: string; lastStep: string; started: string; }
export interface CommandRun { id: string; command: string; lane: string; worker: string; duration: string; exitCode: number; time: string; output: string; }
export interface ChatMessage { id: string; author: 'Eve' | 'Mathieux'; text: string; time: string; pending?: boolean; failed?: boolean; }
export interface GaugeData { label: string; value: number; detail: string; }
export const agents: Agent[] = [
  { id: 'a1', name: 'Audit interface', task: 'Vérifier les contrastes et les états de focus du dashboard', status: 'running', progress: 68, durationSec: 252, worktree: 'dashboard-w1', branch: 'feat/dashboard', parent: 'Coordinateur Étape 2', lastStep: 'Contraste des badges vérifié', started: '10:14' },
  { id: 'a2', name: 'Revue standards', task: 'Relire la structure des composants partagés', status: 'running', progress: 42, durationSec: 167, worktree: 'dashboard-w2', branch: 'feat/dashboard', parent: 'Coordinateur Étape 2', lastStep: 'Lecture des composants en cours', started: '10:16' },
  { id: 'a3', name: 'Spec monitoring', task: 'Décrire les jauges et seuils de la VM', status: 'done', progress: 100, durationSec: 363, worktree: 'monitoring-w1', branch: 'docs/monitoring', parent: 'Coordinateur Étape 1', lastStep: 'Rapport livré et validé', started: '09:41' },
  { id: 'a4', name: 'Prototype navigation', task: 'Tester la navigation latérale sur petit écran', status: 'done', progress: 100, durationSec: 499, worktree: 'nav-w1', branch: 'proto/navigation', parent: 'Coordinateur Étape 1', lastStep: 'Prototype validé', started: '09:22' },
  { id: 'a5', name: 'Tests accessibilité', task: 'Parcours clavier complet des cinq sections', status: 'failed', progress: 57, durationSec: 211, worktree: 'a11y-w1', branch: 'test/accessibilite', parent: 'Coordinateur Étape 2', lastStep: 'Échec : focus perdu après fermeture du chat', started: '10:02' },
  { id: 'a6', name: 'Intégration données', task: 'Brancher les données réelles des agents', status: 'blocked', progress: 25, durationSec: 118, worktree: 'data-w1', branch: 'feat/donnees', parent: 'Coordinateur Étape 2', lastStep: 'En attente du format de données validé', started: '10:05' },
  { id: 'a7', name: 'Documentation tokens', task: 'Documenter les tokens de la variante Mix', status: 'done', progress: 100, durationSec: 344, worktree: 'docs-w1', branch: 'docs/tokens', parent: 'Coordinateur Étape 1', lastStep: 'Page tokens publiée en local', started: '08:57' },
];
/** Sortie longue simulée du build (Eve Run) : même texte en Pyramide et en Liste. */
const buildOutput = [
	"> eve-console-dashboard-template@0.1.0 build",
	"> tsc -b && vite build",
	"",
	"[tsc] Lecture de tsconfig.json (strict, jsx: react-jsx, moduleResolution: bundler)",
	"[tsc] Vérification de src/main.tsx",
	"[tsc] Vérification de src/App.tsx",
	"[tsc] Vérification de src/components.tsx",
	"[tsc] Vérification de src/data.ts",
	"[tsc] Vérification de src/sections.tsx",
	"[tsc] Vérification de src/PtyTerminal.tsx",
	"[tsc] Vérification de vite.config.ts",
	"[tsc] 0 erreur, 0 avertissement — 7 fichiers, 6,84 s",
	"",
	"vite v6.4.6 building for production...",
	"transforming...",
	"[transform] index.html",
	"[transform] src/main.tsx",
	"[transform] src/App.tsx",
	"[transform] src/components.tsx",
	"[transform] src/data.ts",
	"[transform] src/sections.tsx",
	"[transform] src/PtyTerminal.tsx",
	"[transform] src/styles.css",
	"[transform] node_modules/react/index.js",
	"[transform] node_modules/react/jsx-runtime.js",
	"[transform] node_modules/react-dom/client.js",
	"[transform] node_modules/react-dom/index.js",
	"[transform] node_modules/scheduler/index.js",
	"[transform] node_modules/lucide-react/dist/esm/lucide-react.js",
	"[transform] node_modules/lucide-react/dist/esm/icons/bot.js",
	"[transform] node_modules/lucide-react/dist/esm/icons/chevron-down.js",
	"[transform] node_modules/lucide-react/dist/esm/icons/copy.js",
	"[transform] node_modules/lucide-react/dist/esm/icons/play.js",
	"[transform] node_modules/lucide-react/dist/esm/icons/search.js",
	"[transform] node_modules/lucide-react/dist/esm/icons/square.js",
	"[transform] node_modules/lucide-react/dist/esm/icons/triangle-alert.js",
	"[transform] node_modules/lucide-react/dist/esm/icons/activity.js",
	"[transform] node_modules/lucide-react/dist/esm/icons/bell.js",
	"[transform] node_modules/lucide-react/dist/esm/icons/calendar.js",
	"[transform] node_modules/lucide-react/dist/esm/icons/check.js",
	"[transform] node_modules/lucide-react/dist/esm/icons/clock.js",
	"[transform] node_modules/lucide-react/dist/esm/icons/cpu.js",
	"[transform] node_modules/lucide-react/dist/esm/icons/database.js",
	"[transform] node_modules/lucide-react/dist/esm/icons/file-text.js",
	"[transform] node_modules/lucide-react/dist/esm/icons/folder.js",
	"[transform] node_modules/lucide-react/dist/esm/icons/gauge.js",
	"[transform] node_modules/lucide-react/dist/esm/icons/git-branch.js",
	"[transform] node_modules/lucide-react/dist/esm/icons/home.js",
	"[transform] node_modules/lucide-react/dist/esm/icons/layers.js",
	"[transform] node_modules/lucide-react/dist/esm/icons/layout-dashboard.js",
	"[transform] node_modules/lucide-react/dist/esm/icons/list.js",
	"[transform] node_modules/lucide-react/dist/esm/icons/monitor.js",
	"[transform] node_modules/lucide-react/dist/esm/icons/moon.js",
	"[transform] node_modules/lucide-react/dist/esm/icons/network.js",
	"[transform] node_modules/lucide-react/dist/esm/icons/panel-left.js",
	"[transform] node_modules/lucide-react/dist/esm/icons/settings.js",
	"[transform] node_modules/lucide-react/dist/esm/icons/sun.js",
	"[transform] node_modules/lucide-react/dist/esm/icons/terminal.js",
	"[transform] node_modules/lucide-react/dist/esm/icons/users.js",
	"[transform] node_modules/lucide-react/dist/esm/icons/x.js",
	"[transform] node_modules/@xterm/xterm/lib/xterm.js",
	"[transform] node_modules/@xterm/xterm/css/xterm.css",
	"[transform] node_modules/@xterm/addon-fit/lib/addon-fit.js",
	"[transform] ... 1 543 modules lucide-react au total (icônes ESM)",
	"[transform] ... 24 modules @xterm/xterm, 4 modules @xterm/addon-fit",
	"[transform] ... 9 modules react / react-dom / scheduler, 7 modules src",
	"✓ 1587 modules transformed. (7,96 s)",
	"",
	"rendering chunks...",
	"[render] chunk index : src/main.tsx + src/App.tsx + src/sections.tsx",
	"[render] chunk index : src/components.tsx + src/data.ts",
	"[render] chunk index : src/PtyTerminal.tsx + @xterm/xterm",
	"[render] tree-shaking : exports inutilisés retirés",
	"[render] minification JS (esbuild) : 1 chunk",
	"[render] minification CSS (esbuild) : src/styles.css + xterm.css",
	"[render] aucun sourcemap émis (build.sourcemap: false)",
	"computing gzip size...",
	"[gzip] dist/index.html",
	"[gzip] dist/assets/index-dANwUDk3.css",
	"[gzip] dist/assets/index-D17c1YGh.js",
	"",
	"dist/index.html                  1.32 kB | gzip:   0.68 kB",
	"dist/assets/index-dANwUDk3.css  29.07 kB | gzip:   6.94 kB",
	"dist/assets/index-D17c1YGh.js  659.79 kB | gzip: 182.33 kB",
	"",
	"(!) Some chunks are larger than 500 kB after minification. Consider:",
	"    - Using dynamic import() to code-split the application",
	"    - Use build.rollupOptions.output.manualChunks to improve chunking",
	"    - Adjust chunk size limit for this warning via build.chunkSizeWarningLimit.",
	"(!) Browserslist: caniuse-lite is outdated. Please run:",
	"    npx update-browserslist-db@latest",
	"    Why you should do it regularly: https://github.com/browserslist/update-db#readme",
	"",
	"[durées] tsc 6,84 s - transform 7,96 s - render/minify 2,41 s - gzip 0,73 s - écriture dist 0,48 s",
	"✓ built in 18.42s",
	"code de sortie : 0",
].join('\n');
export const commands: CommandRun[] = [
  { id: 'c1', command: 'npm run build', lane: 'Voie 1', worker: 'Audit interface', duration: '18,4 s', exitCode: 0, time: '10:17', output: buildOutput },
  { id: 'c2', command: 'npm run dev -- --host 127.0.0.1 --port 5173', lane: 'Voie 2', worker: 'Revue standards', duration: '1,2 s', exitCode: 0, time: '10:15', output: 'VITE prêt en 412 ms\nLocal : http://127.0.0.1:5173/' },
  { id: 'c3', command: 'npx tsc --noEmit', lane: 'Voie 1', worker: 'Tests accessibilité', duration: '6,8 s', exitCode: 1, time: '10:06', output: "src/App.tsx(42,18) : erreur TS2322\nType 'string' non assignable au type 'SectionId'.\nCorrigez le type puis relancez." },
  { id: 'c4', command: 'git status --short', lane: 'Voie 3', worker: 'Documentation tokens', duration: '0,4 s', exitCode: 0, time: '09:58', output: 'Aucune modification en attente.' },
  { id: 'c5', command: 'npm install', lane: 'Voie 1', worker: 'Prototype navigation', duration: '24,1 s', exitCode: 0, time: '09:30', output: '68 paquets ajoutés, 0 vulnérabilité.' },
];
/** Source unique des jauges : aperçu Overview et section Monitoring lisent cette liste. */
export const gauges: GaugeData[] = [
  { label: 'CPU', value: 37, detail: '4 cœurs (fictif)' },
  { label: 'RAM', value: 58, detail: '3,5 / 6 Gio (fictif)' },
  { label: 'Disque', value: 71, detail: '71 / 100 Gio (fictif)' },
  { label: 'Swap', value: 12, detail: '0,5 / 4 Gio (fictif)' },
];
export const metrics = { uptime: '6 j 04 h 12 min', load: '1,24 · 0,98 · 0,76', processes: 184, freshness: 'mis à jour il y a 3 s', cpuHistory: [22,28,25,34,31,42,38,45,40,37,41,37], ramHistory: [48,50,52,51,55,54,57,56,58,57,59,58] };
export const lanes = [
  { name: 'Voie 1', state: 'Occupée', detail: 'npm run build · Audit interface' },
  { name: 'Voie 2', state: 'Occupée', detail: 'npm run dev · Revue standards' },
  { name: 'Voie 3', state: 'Libre', detail: 'Dernière commande : git status --short' },
];
export const nextSteps = [
  { label: 'Valider le format de données des agents', detail: 'Débloque « Intégration données »' },
  { label: 'Rejouer le parcours clavier complet', detail: 'Après correction du focus chat' },
  { label: 'Variante Mix retenue', detail: 'Mix validée, variante par défaut' },
];
export const configEntries: [string, string][] = [['Variante par défaut','Mix (validée)'],['Port du serveur local','5173'],['Source des données','Template fictif (aucune connexion)']];
export const configFiles = ['AGENTS.md','SOUL.md','IDENTITY.md','USER.md','TOOLS.md','MEMORY.md'];
export const skills = [
  { name: 'frontend-design', status: 'Actif', detail: 'Direction visuelle' },
  { name: 'frontend-ui-engineering', status: 'Actif', detail: 'Accessibilité et responsive' },
  { name: 'ponytail', status: 'Actif', detail: 'Minimalité, niveau full' },
  { name: 'mp-code-review', status: 'Disponible', detail: 'Revue Standards, Spec, Ponytail' },
  { name: 'mp-tdd', status: 'Disponible', detail: 'Tests avant implémentation' },
];
export const tools = [{name:'Node.js',version:'v22.x (fictif)'},{name:'npm',version:'12.x (fictif)'},{name:'Vite',version:'6.x (fictif)'},{name:'TypeScript',version:'5.x (fictif)'},{name:'React',version:'19.x (fictif)'}];
export const initialMessages: ChatMessage[] = [
  { id: 'mock-1', author: 'Eve', text: 'Bonjour Mathieux, le template est prêt : variante Mix retenue et validée, mêmes données fictives.', time: '10:12' },
  { id: 'mock-2', author: 'Mathieux', text: 'Montre-moi les agents en cours et ce qui bloque.', time: '10:13' },
  { id: 'mock-3', author: 'Eve', text: 'Deux agents en cours, un bloqué en attente du format de données. Détail dans Sous-Agents, filtre « Bloqués ».', time: '10:13' },
];
export type PlanStatus = 'actif' | 'en_cours' | 'a_faire' | 'parque' | 'termine' | 'a_trancher' | 'en_attente_decision';
export interface PlanNode {
  id: string; title: string; status: PlanStatus;
  priority?: string; dependency?: string; progress?: string;
  source?: string; updated?: string; description?: string;
  children?: PlanNode[];
}
/** Instantané du 24 décembre 2026 : inventaire réel à cette date, aucune synchronisation live. */
export const plans: PlanNode[] = [
  {
    id: 'plan-audit', title: 'Plan d’audit', status: 'actif',
    priority: 'Priorité 1, avant les corrections',
    progress: '1 repo bouclé sur 7 suivis ; 5 audits restants dans l’ordre',
    source: '~/workspace/plans/plan-audit.md', updated: '24 déc. 2026, 01:50',
    description: 'Source unique du plan d’audit. Ré-audit incrémental après un push vers main ; la voie courte est exemptée d’audit préalable.',
    children: [
      { id: 'audit-eve-console', title: 'Audit Eve Console complet', status: 'a_faire', priority: 'Priorité 1', dependency: 'aucune', description: 'Jamais auditée en entier (v5, 0.5.0). Criticité haute.' },
      { id: 'audit-liste-courses', title: 'Audit Liste-Courses / what2eat complet', status: 'a_faire', priority: 'Priorité 2', dependency: 'bug validateur guest→owner en prod, à traiter en premier (fix non poussé)', description: 'Criticité moyenne, déployé sur Vercel. Dernier checkup le 12 décembre 2026.' },
      { id: 'audit-livepaper', title: 'Audit LivePaper complet (Rust)', status: 'a_faire', priority: 'Priorité 3', description: 'Aucun audit pour la v0.3.0.' },
      { id: 'audit-anime-sama', title: 'Audit anime-sama_api incrémental post-0.4.2.2', status: 'a_faire', priority: 'Priorité 4', description: 'Audit ciblé page_data / js_views. La boucle de 5 tours a été close le 23 décembre 2026.' },
      { id: 'audit-portfolio', title: 'Audit Portfolio léger', status: 'a_faire', priority: 'Priorité 5' },
      { id: 'audit-leonida', title: 'Audit Leonida — boucle fermée', status: 'termine', dependency: 'ré-audit après merge de la PR upstream #23, ouverte le 24 décembre 2026', progress: 'Must fermé ; revues sans Must ; verify 62 PASS' },
      { id: 'audit-ytap', title: 'Audit Ytap complet', status: 'termine', dependency: 'ré-audit au prochain push vers main', progress: '0 Must, 5 Should ; corrections non lancées, décision : observer' },
    ],
  },
  {
    id: 'plan-template-dashboard', title: 'Template dashboard Eve Console', status: 'en_cours',
    priority: 'Chantier courant', source: 'Mémoire du 24 décembre 2026', updated: '24 déc. 2026',
    description: 'Base destinée au vrai dashboard .exe. Dossier local sans Git, Vite + React + TypeScript.',
    children: [
      { id: 'tpl-spec', title: 'Spec validée', status: 'termine' },
      { id: 'tpl-variantes', title: 'Deux variantes livrées', status: 'termine' },
      { id: 'tpl-mix', title: 'Variante Mix validée par Mathieux', status: 'termine', updated: '24 déc. 2026, 11:12' },
      { id: 'tpl-fix-chat-mobile', title: 'Fix chat mobile et restants', status: 'termine' },
      { id: 'tpl-pty', title: 'Console VM simulée, puis Shell PTY réel', status: 'termine' },
      { id: 'tpl-latence-pty', title: 'Latence PTY optimisée', status: 'termine', progress: '180,7 → 161,4 ms, plancher DERP' },
      { id: 'tpl-fix-terminal', title: 'Fix bas de terminal coupé, validé', status: 'termine' },
      { id: 'tpl-section-plans', title: 'Section Plans du dashboard', status: 'en_cours', description: 'Sixième section : arbre dépliable des plans, recherche et filtres par statut, sur instantané du 24 décembre 2026.' },
      { id: 'tpl-restants-should', title: 'Restants Should mineurs', status: 'a_trancher', description: 'Input recherche de 22 px, placeholder tronqué à 390 px, statut à l’ancienne taille après resize.' },
      { id: 'tpl-transposition-egui', title: 'Transposition du look Mix dans le .exe egui', status: 'a_faire', dependency: 'base Mix validée', description: 'Pas de date fixée.' },
    ],
  },
  {
    id: 'plan-eve-swap-ram', title: 'Plan Eve — Swap dédié VM et affichage RAM sur 8 Go', status: 'parque',
    priority: 'Explicitement non lancé : refocus dashboard',
    source: '~/workspace/plans/plan-eve.md', updated: '24 déc. 2026',
    description: 'Contexte : RAM 7,8 Go, balloon 6,1–6,4 Go, enveloppe 1,7–1,9 Go, 87 % au repos, PSI 0, swap 1 Go à moitié utilisé, swappiness 1.',
    children: [
      {
        id: 'eve-swap', title: '1. Swap dédié mesuré (VM)', status: 'parque',
        description: 'Mesurer avant/après, de façon réversible, avant toute réactivation automatique.',
        children: [
          { id: 'eve-swap-releve', title: 'Relevé de base', status: 'parque' },
          { id: 'eve-swap-ajout', title: 'Swap +4 Go, priorité basse, réversible', status: 'parque' },
          { id: 'eve-swap-swappiness', title: 'Swappiness 1 → 10, puis 20 si utile', status: 'parque' },
          { id: 'eve-swap-verdict', title: 'Verdict avant / après', status: 'parque' },
          { id: 'eve-swap-reactivation', title: 'Réactivation auto seulement après verdict positif, script montré', status: 'parque', dependency: 'verdict avant / après positif' },
        ],
      },
      {
        id: 'eve-ram', title: '2. Affichage RAM segmenté 8 Go (Eve Console)', status: 'parque',
        dependency: 'merge vers main, go explicite de Mathieux',
        description: 'Jauge segmentée sur 8 Go dans Eve Console.',
        children: [
          { id: 'eve-ram-jauge', title: 'Jauge travail / disponible / balloon', status: 'parque' },
          { id: 'eve-ram-enveloppe', title: 'Enveloppe secondaire', status: 'parque' },
          { id: 'eve-ram-collecteur', title: 'Collecteur bridge', status: 'parque' },
          { id: 'eve-ram-tests', title: 'Tests, build, captures', status: 'parque' },
        ],
      },
    ],
  },
  {
    id: 'plan-repos-projets', title: 'Plans repos et projets', status: 'actif',
    updated: '24 déc. 2026',
    description: 'Sélection de plans repos et projets dont la source est claire, au 24 décembre 2026.',
    children: [
      { id: 'repos-services-windows', title: 'Eve Console — services Windows, plan v3', status: 'a_faire', dependency: 'après T15 livré', description: 'Acceptation : reboot quand Mathieux est éveillé.', source: 'Mémoire, topics Eve Console' },
      { id: 'repos-ssh-workers', title: 'Sessions SSH de points visibles comme workers', status: 'a_faire', source: 'Goal du 23 décembre 2026', description: 'Les sessions SSH ponctuelles doivent apparaître comme workers dans la rubrique Sous-Agents.' },
      { id: 'repos-iphone-tailscale', title: 'Eve Console iPhone — auth Tailscale permanente', status: 'parque', dependency: 'go de Mathieux', description: 'Le proxy temporaire meurt au logoff ou au reboot.' },
      { id: 'repos-render-listme', title: 'Migration Render ListMe / What2Eat', status: 'parque', dependency: 'aucun merge avant validation locale de Mathieux', description: 'Reprise selon la fiche du 19 décembre 2026.' },
      { id: 'repos-livepaper-suite', title: 'LivePaper — suite post-v0.3.0', status: 'parque', dependency: 'feu vert par chantier', progress: '3 chantiers garés' },
      { id: 'repos-anime-sama-suites', title: 'anime-sama_api — suites en pause', status: 'parque', dependency: 'feu vert de Mathieux', description: 'Incertitude : la description du goal date du 13 décembre 2026, avant la release 0.4.2.2 ; à revalider avant reprise.' },
      { id: 'repos-veilleur-skills', title: 'Veilleur de mises à jour des skills', status: 'actif', progress: 'Cron toutes les 12 h ; 48 skills suivis, 8 non suivis au 23 décembre 2026' },
      { id: 'repos-leonida-5', title: 'Leonida issue #5 — pacing / gate', status: 'en_cours', description: 'Diagnostic CSV. Fraîcheur de l’état incertaine au 24 décembre 2026.' },
      { id: 'repos-vodka-456', title: 'VODKA issue #456 — retest VRAM', status: 'en_attente_decision', dependency: 'choix : retest sur rc.4 ou attendre la stable', description: 'Retest VRAM en attente de la décision de Mathieux.' },
    ],
  },
];

/** Vue Pyramide (Sous-Agents) : cartes de plans actifs uniquement, données fictives du template. */
export type AgentRole = 'Coordinateur' | 'Superviseur' | 'Worker';
export interface AgentTreeNode {
  id: string; name: string; role: AgentRole; status: AgentStatus; started: string;
  /** Tâche/action en cours du nœud — point de branchement du backend de suivi futur. */
  task: string;
  /** Avancement de la tâche, 0-100 — fourni par le backend de suivi futur ; l'UI agrège les parents depuis leurs enfants. */
  progress: number;
  children?: AgentTreeNode[];
}
export interface AgentPlanCard { id: string; title: string; status: AgentStatus; root: AgentTreeNode; }
export const agentPlans: AgentPlanCard[] = [
  {
    id: 'pyr-template', title: 'Template dashboard Eve Console — cartes pyramide', status: 'running',
    root: { id: 'tpl-coord', name: 'Coordinateur template', role: 'Coordinateur', status: 'running', started: '17:41', task: 'Coordonne l’ajout des cartes pyramide et arbitre les retours de validation', progress: 81, children: [
      { id: 'tpl-sup-impl', name: 'Superviseur implémentation', role: 'Superviseur', status: 'running', started: '17:56', task: 'Pilote l’implémentation des cartes et de l’arborescence', progress: 72, children: [
        { id: 'tpl-w-data', name: 'Worker données pyramide', role: 'Worker', status: 'done', started: '17:57', task: 'Livré : données fictives des 3 plans actifs (29 nœuds)', progress: 100 },
        { id: 'tpl-w-cartes', name: 'Worker cartes et arborescence', role: 'Worker', status: 'running', started: '17:58', task: 'Branche les cartes, le basculeur Pyramide/Liste et les chevrons', progress: 70 },
        { id: 'tpl-w-responsive', name: 'Worker responsive 390 px', role: 'Worker', status: 'running', started: '18:02', task: 'Ajuste l’indentation et les badges en 390 px', progress: 45 },
      ]},
      { id: 'tpl-sup-valid', name: 'Superviseur validation', role: 'Superviseur', status: 'running', started: '17:56', task: 'Supervise build, captures et contrôles responsive', progress: 70, children: [
        { id: 'tpl-w-build', name: 'Worker build et syntaxe', role: 'Worker', status: 'done', started: '17:59', task: 'Livré : build TypeScript + Vite vert', progress: 100 },
        { id: 'tpl-w-captures', name: 'Worker captures sombre et clair', role: 'Worker', status: 'blocked', started: '18:04', task: 'Bloqué sur la capture mobile sombre à reprendre', progress: 40 },
      ]},
      { id: 'tpl-sup-revue', name: 'Superviseur revue', role: 'Superviseur', status: 'done', started: '17:44', task: 'Livré : revue Standards et Spec terminée', progress: 100, children: [
        { id: 'tpl-w-standards', name: 'Worker revue Standards', role: 'Worker', status: 'done', started: '17:45', task: 'Livré : revue Standards sans Must', progress: 100 },
        { id: 'tpl-w-spec', name: 'Worker revue Spec', role: 'Worker', status: 'done', started: '17:45', task: 'Livré : revue Spec conforme au périmètre', progress: 100 },
      ]},
    ]},
  },
  {
    id: 'pyr-audit-console', title: 'Audit Eve Console complet', status: 'blocked',
    root: { id: 'aud-coord', name: 'Coordinateur audit', role: 'Coordinateur', status: 'blocked', started: '16:20', task: 'Bloqué en attente d’arbitrage sur le périmètre d’audit', progress: 60, children: [
      { id: 'aud-sup-code', name: 'Superviseur code et architecture', role: 'Superviseur', status: 'running', started: '16:24', task: 'Relit les modules Rust et l’architecture du bridge', progress: 75, children: [
        { id: 'aud-w-rust', name: 'Worker lecture modules Rust', role: 'Worker', status: 'done', started: '16:26', task: 'Livré : cartographie des modules Rust', progress: 100 },
        { id: 'aud-w-bridge', name: 'Worker bridge et files d’écriture', role: 'Worker', status: 'running', started: '16:31', task: 'Vérifie les files d’écriture et les accusés du bridge', progress: 60 },
        { id: 'aud-w-secu', name: 'Worker sécurité des écritures', role: 'Worker', status: 'failed', started: '16:40', task: 'Échec : contrôle de sécurité des écritures à reprendre', progress: 65 },
      ]},
      { id: 'aud-sup-preuves', name: 'Superviseur preuves', role: 'Superviseur', status: 'blocked', started: '16:24', task: 'Bloqué sur les preuves de tests du PC', progress: 45, children: [
        { id: 'aud-w-tests', name: 'Worker tests sur le PC', role: 'Worker', status: 'blocked', started: '16:52', task: 'Bloqué sur l’exécution des tests sur le PC', progress: 35 },
        { id: 'aud-w-rapport', name: 'Worker rapport formaté', role: 'Worker', status: 'running', started: '17:05', task: 'Met en forme le rapport d’audit lisible', progress: 55 },
      ]},
    ]},
  },
  {
    id: 'pyr-leonida', title: 'Leonida-Map-Tracker — suivi issue #5', status: 'running',
    root: { id: 'leo-coord', name: 'Coordinateur Leonida', role: 'Coordinateur', status: 'running', started: '15:10', task: 'Coordonne le suivi de l’issue #5 avec le mainteneur', progress: 74, children: [
      { id: 'leo-sup-diag', name: 'Superviseur diagnostic', role: 'Superviseur', status: 'running', started: '15:14', task: 'Pilote le diagnostic pacing et gate', progress: 83, children: [
        { id: 'leo-w-csv', name: 'Worker analyse CSV pacing', role: 'Worker', status: 'done', started: '15:16', task: 'Livré : analyse CSV du pacing', progress: 100 },
        { id: 'leo-w-gate', name: 'Worker gate et cadence', role: 'Worker', status: 'running', started: '15:38', task: 'Mesure la gate et la cadence en jeu', progress: 65 },
      ]},
      { id: 'leo-sup-verif', name: 'Superviseur vérification', role: 'Superviseur', status: 'done', started: '15:14', task: 'Livré : vérifications locales terminées', progress: 100, children: [
        { id: 'leo-w-build', name: 'Worker build local unique .asi', role: 'Worker', status: 'done', started: '15:20', task: 'Livré : build local avec un seul .asi', progress: 100 },
        { id: 'leo-w-relecture', name: 'Worker relecture du fil', role: 'Worker', status: 'done', started: '15:47', task: 'Livré : relecture du fil de discussion', progress: 100 },
      ]},
      { id: 'leo-sup-suivi', name: 'Superviseur suivi mainteneur', role: 'Superviseur', status: 'running', started: '16:02', task: 'Suit les échanges avec le mainteneur', progress: 40, children: [
        { id: 'leo-w-fluxer', name: 'Worker coordination Fluxer', role: 'Worker', status: 'running', started: '16:03', task: 'Coordonne les retours sur Fluxer', progress: 50 },
        { id: 'leo-w-retour', name: 'Worker attente retour FPS', role: 'Worker', status: 'blocked', started: '16:18', task: 'Bloqué en attente du retour FPS', progress: 30 },
      ]},
    ]},
  },
];

/** Vue Pyramide (Eve Run) : mêmes 3 plans actifs que Sous-Agents, données fictives du template. */
export type RunCommandStatus = 'pending' | 'running' | 'done' | 'failed';
export interface RunCommand {
  id: string; command: string; worker: string; duration: string;
  /** Code de sortie, null tant que la commande n'est pas terminée. */
  exitCode: number | null; time: string; output: string;
  status: RunCommandStatus;
  /** Tâche/action en cours de la commande — point de branchement du backend de suivi futur. */
  task: string;
  /** Avancement de la tâche, 0-100 — fourni par le backend de suivi futur ; l'UI agrège voies et plans. */
  progress: number;
}
export interface RunLane {
  id: string; name: string;
  /** Tâche/action en cours de la voie — point de branchement du backend de suivi futur. */
  task: string;
  /** Avancement de la voie, 0-100 : instantané cohérent, recalculé par l'UI depuis ses commandes. */
  progress: number;
  commands: RunCommand[];
}
export interface RunPlanCard {
  id: string; title: string; status: AgentStatus;
  /** Tâche/action principale du plan, même libellé que le coordinateur Sous-Agents. */
  task: string;
  /** Avancement du plan, 0-100 : même valeur que Sous-Agents, recalculée par l'UI depuis ses voies. */
  progress: number;
  lanes: RunLane[];
}
export const runPlans: RunPlanCard[] = [
  {
    id: 'run-template', title: 'Template dashboard Eve Console — cartes pyramide', status: 'running',
    task: 'Coordonne l’ajout des cartes pyramide et arbitre les retours de validation', progress: 81,
    lanes: [
      { id: 'run-tpl-impl', name: 'Voie implémentation', task: 'Implémente les cartes pyramide Eve Run et le basculeur', progress: 90, commands: [
        { id: 'run-tpl-build', command: 'npm run build', worker: 'Worker build et syntaxe', duration: '18,4 s', exitCode: 0, time: '18:12', output: buildOutput, status: 'done', task: 'Livré : build TypeScript + Vite vert', progress: 100 },
        { id: 'run-tpl-tsc', command: 'npx tsc --noEmit', worker: 'Worker cartes et arborescence', duration: '6,8 s', exitCode: 0, time: '18:15', output: 'Aucune erreur de type.', status: 'done', task: 'Livré : types des cartes vérifiés', progress: 100 },
        { id: 'run-tpl-dev', command: 'npm run dev -- --host 127.0.0.1 --port 5173', worker: 'Worker cartes et arborescence', duration: 'en cours · 2 min 10 s', exitCode: null, time: '18:20', output: 'VITE prêt en 412 ms\nLocal : http://127.0.0.1:5173/', status: 'running', task: 'Sert le template pour le contrôle visuel', progress: 70 },
      ]},
      { id: 'run-tpl-valid', name: 'Voie validation', task: 'Supervise build, captures et contrôles responsive', progress: 83, commands: [
        { id: 'run-tpl-capture', command: 'npx playwright screenshot --viewport-size=390,844 http://127.0.0.1:5173/mix capture-mobile.png', worker: 'Worker captures sombre et clair', duration: '42,0 s', exitCode: 1, time: '18:04', output: 'Délai dépassé avant la capture mobile sombre.\nÀ reprendre avec le profil persistant.', status: 'failed', task: 'Échec : capture mobile sombre à reprendre', progress: 66 },
        { id: 'run-tpl-responsive', command: 'node scripts/check-responsive.mjs', worker: 'Worker responsive 390 px', duration: '9,6 s', exitCode: 0, time: '18:18', output: '1920 / 2560 / 768 / 390 : aucun défilement horizontal (fictif).', status: 'done', task: 'Livré : largeurs 1920, 2560, 768 et 390 contrôlées', progress: 100 },
      ]},
      { id: 'run-tpl-revue', name: 'Voie revue', task: 'Relit la spec et les standards du template', progress: 70, commands: [
        { id: 'run-tpl-preview', command: 'npm run preview -- --port 4173', worker: 'Worker revue Spec', duration: '1,4 s', exitCode: 0, time: '17:52', output: 'Aperçu local prêt sur le port 4173 (fictif).', status: 'done', task: 'Livré : aperçu du build pour la revue', progress: 100 },
        { id: 'run-tpl-watch', command: 'npx tsc --noEmit --watch', worker: 'Worker revue Standards', duration: 'en cours · 4 min 05 s', exitCode: null, time: '18:09', output: 'Surveillance des types en cours…\n0 erreur au dernier passage.', status: 'running', task: 'Surveille les types pendant la revue', progress: 40 },
      ]},
    ],
  },
  {
    id: 'run-audit-console', title: 'Audit Eve Console complet', status: 'blocked',
    task: 'Bloqué en attente d’arbitrage sur le périmètre d’audit', progress: 60,
    lanes: [
      { id: 'run-aud-code', name: 'Voie code', task: 'Relit les modules Rust et l’architecture du bridge', progress: 75, commands: [
        { id: 'run-aud-test', command: 'cargo test --workspace', worker: 'Worker lecture modules Rust', duration: '3 min 12 s', exitCode: 0, time: '16:41', output: '214 tests réussis, 0 échec (fictif).', status: 'done', task: 'Livré : tests des modules Rust verts', progress: 100 },
        { id: 'run-aud-clippy', command: 'cargo clippy --all-targets', worker: 'Worker bridge et files d’écriture', duration: 'en cours · 1 min 48 s', exitCode: null, time: '17:02', output: 'Analyse des cibles en cours…', status: 'running', task: 'Vérifie les files d’écriture et les accusés du bridge', progress: 60 },
        { id: 'run-aud-audit', command: 'cargo audit', worker: 'Worker sécurité des écritures', duration: '22,7 s', exitCode: 1, time: '16:58', output: 'Contrôle de sécurité interrompu avant verdict.\nÀ reprendre sur un périmètre arbitré.', status: 'failed', task: 'Échec : contrôle de sécurité des écritures à reprendre', progress: 65 },
      ]},
      { id: 'run-aud-preuves', name: 'Voie preuves', task: 'Rassemble les preuves de tests du PC', progress: 45, commands: [
        { id: 'run-aud-list', command: 'cargo test -- --list', worker: 'Worker tests sur le PC', duration: 'en cours · 58 s', exitCode: null, time: '17:06', output: 'Inventaire des tests en cours…', status: 'running', task: 'Bloqué sur l’exécution des tests sur le PC', progress: 35 },
        { id: 'run-aud-format', command: 'node scripts/format-report.mjs', worker: 'Worker rapport formaté', duration: 'en cours · 1 min 21 s', exitCode: null, time: '17:08', output: 'Mise en forme du rapport en cours…', status: 'running', task: 'Met en forme le rapport d’audit lisible', progress: 55 },
      ]},
      { id: 'run-aud-rapport', name: 'Voie rapport', task: 'Prépare le rapport lisible et son aperçu', progress: 60, commands: [
        { id: 'run-aud-build', command: 'npm run build', worker: 'Worker rapport formaté', duration: '17,9 s', exitCode: 0, time: '17:01', output: 'vite v6 — build terminé\n✓ rapport prêt à relire (fictif)', status: 'done', task: 'Livré : build du rapport lisible', progress: 100 },
        { id: 'run-aud-tsc', command: 'npx tsc --noEmit', worker: 'Worker rapport formaté', duration: 'en cours · 44 s', exitCode: null, time: '17:10', output: 'Vérification des types en cours…', status: 'running', task: 'Vérifie les types du rapport avant aperçu', progress: 80 },
        { id: 'run-aud-preview', command: 'npm run preview -- --port 4174', worker: 'Worker rapport formaté', duration: '—', exitCode: null, time: '—', output: 'En attente d’une voie libre.', status: 'pending', task: 'En attente : aperçu du rapport après arbitrage', progress: 0 },
      ]},
    ],
  },
  {
    id: 'run-leonida', title: 'Leonida-Map-Tracker — suivi issue #5', status: 'running',
    task: 'Coordonne le suivi de l’issue #5 avec le mainteneur', progress: 74,
    lanes: [
      { id: 'run-leo-diag', name: 'Voie diagnostic', task: 'Pilote le diagnostic pacing et gate', progress: 83, commands: [
        { id: 'run-leo-csv', command: 'python analyse_pacing.py captures.csv', worker: 'Worker analyse CSV pacing', duration: '12,3 s', exitCode: 0, time: '15:44', output: 'Analyse CSV terminée : pacing et gate mesurés (fictif).', status: 'done', task: 'Livré : analyse CSV du pacing', progress: 100 },
        { id: 'run-leo-gate', command: 'python mesure_gate.py --duree 60', worker: 'Worker gate et cadence', duration: 'en cours · 39 s', exitCode: null, time: '16:12', output: 'Mesure de la gate en cours…', status: 'running', task: 'Mesure la gate et la cadence en jeu', progress: 66 },
      ]},
      { id: 'run-leo-suivi', name: 'Voie suivi', task: 'Suit les échanges avec le mainteneur', progress: 65, commands: [
        { id: 'run-leo-status', command: 'git status --short', worker: 'Worker build local unique .asi', duration: '0,4 s', exitCode: 0, time: '15:51', output: 'Aucune modification en attente.', status: 'done', task: 'Livré : arbre de travail propre', progress: 100 },
        { id: 'run-leo-asi', command: 'python verifier_asi.py plugins', worker: 'Worker build local unique .asi', duration: '0,9 s', exitCode: 0, time: '15:53', output: 'Un seul fichier .asi dans plugins (fictif).', status: 'done', task: 'Livré : build local avec un seul .asi', progress: 100 },
        { id: 'run-leo-fps', command: 'python suivi_fps.py --rapport', worker: 'Worker coordination Fluxer', duration: 'en cours · 2 min 02 s', exitCode: null, time: '16:20', output: 'Compilation du retour FPS en cours…', status: 'running', task: 'Coordonne les retours sur Fluxer', progress: 60 },
        { id: 'run-leo-retour', command: 'python publier_retour.py --brouillon', worker: 'Worker attente retour FPS', duration: '—', exitCode: null, time: '—', output: 'En attente du retour FPS avant brouillon.', status: 'pending', task: 'En attente : brouillon de retour au mainteneur', progress: 0 },
      ]},
    ],
  },
];
