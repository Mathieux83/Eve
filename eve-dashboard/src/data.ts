/**
 * Données restantes du template (point 3.6) : seuls les exports encore
 * consommés vivent ici — messages mock du chat hors exe (étiquetés
 * fictifs dans l'UI) et plans de repli instantané étiqueté quand le
 * snapshot Core n'est pas reçu. lanes/nextSteps/runPlans/commands/
 * agents/agentPlans/gauges/metrics/skills/tools/config* supprimés :
 * morts prouvés par grep, sources réelles Core à la place.
 */
export type SectionId = 'overview' | 'agents' | 'run' | 'monitoring' | 'plans' | 'chat' | 'panel';
export interface ChatMessage { id: string; author: 'Eve' | 'Mathieux'; text: string; time: string; pending?: boolean; failed?: boolean; }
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
