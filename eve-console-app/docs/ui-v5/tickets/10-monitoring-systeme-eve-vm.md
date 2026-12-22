# T10 — F1 : monitoring système Eve (VM)

Branche : `ticket/t10-systeme-eve` (worktree dédié app ; branches sœurs
`ticket/t10-systeme-eve` dans `eve-chat-v2` si le coordinateur le demande,
sinon commits directs coordonnés — le bridge vit hors repo git PC).

## Objectif

Afficher la charge de la VM d'Eve dans la Console : CPU global et par cœur,
load, RAM/swap, disques, uptime, processus, GPU honnêtement absent —
collectés par le bridge depuis `/proc`, transportés par `eve-system.json`.
Crée la vue Eve et le contrôle segmenté Activité/Eve.

## Diagnostic / Fonction

F1 (correction de l'utilisateur 03:06 : la VM d'Eve, pas son PC). Spec : « F1 » et
« Architecture d'écran ».

## Fichiers

- Bridge (VM) : `~/workspace/eve-chat-v2/bridge/src/system.rs` (nouveau),
  `src/main.rs` (tick 3 s, envoi `eve_system`), `Cargo.toml` (+ `libc`),
  `Cargo.lock`
- Serveur (PC, repo `eve-chat-v2`) : `common/src/lib.rs` (variante
  `EveSystem`), `server/src/main.rs` (`persist_json` généralisé)
- App : `src/data.rs` (`parse_eve_system`, `SourceKind::EveSystem`),
  `src/ui_system.rs` (nouveau), `src/widgets.rs` (`gauge_bar`,
  `sparkline`), `src/ui_logic.rs` (fraîcheur, seuils, formats),
  `src/main.rs` (vues Activité/Eve, watcher dossier, badge d'alerte),
  `src/theme.rs` (tokens jauges)

## Bloqué par / Bloque

- Bloqué par : T08, T09 + diagnostic post-corrections vert.
- Bloque : T12 (vue Eve), T14.

## Tests d'abord (rouges à écrire)

Bridge (fixtures `/proc`) :
- `parse_proc_stat_delta_cpu` : deux fixtures → % global et par cœur exacts.
- `parse_proc_stat_premier_echantillon_null` : premier tick → `null`/vide.
- `parse_meminfo` : total/disponible/swap ; `used = total − available`.
- `parse_loadavg_uptime_processus`.
- `statvfs_disques_dedup` : `/` et `~` même device → une seule entrée.
- `gpu_absent_null` / `gpu_parse_nvidia_smi_fixture`.

Serveur/common :
- `enveloppe_eve_system_roundtrip`.
- `persist_json_atomique` : écriture tmp + rename, contenu relu identique.

App :
- `parse_eve_system_complet` / `parse_eve_system_champs_absents`
  (tolérance : champs manquants → défauts, jamais de panic).
- `fraicheur_systeme_perimee` : frais ≤ 15 s, ancien ≤ 60 s, silencieux
  au-delà.
- `sparkline_historique_borne` : anneau 40, ordre chronologique.
- `jauge_seuils_couleur` : < 85 accent, 85–94 ambre, ≥ 95 rouge.
- `compteur_alerte_activite` : échecs commandes + agents → badge vue.

## Critères d'acceptation

- Schéma `eve-system.json` conforme à la spec (champs, types, `gpu: null`
  sur cette VM, ligne « GPU : aucun sur cette machine (VM) »).
- Cadence 3 s ; jauges et sparklines se mettent à jour sans repeinture
  coûteuse (repaint sur watcher + tick 1 s existant).
- Démarrage app sans `eve-system.json` : état d'attente propre, puis
  apparition des données sans redémarrage (watcher dossier prouvé).
- Péremption simulée (bridge arrêté) : badge ambre à 15 s, mention bridge
  à 60 s, valeurs conservées.
- Vue Eve : Système en tête ; chat toujours visible en bas ; badge
  d'alerte sur « Activité » si un échec existe.
- Rétrocompatibilité : ancien serveur + nouvelle app = pas de crash, état
  d'attente ; nouvelle app sans bridge = idem.

## Preuves attendues

- `cargo test` verts : app, common, serveur, bridge.
- Captures : vue Eve Système (jauges vivantes, sparkline après 2 min),
  péremption, fenêtre 820×520, vue Activité inchangée.
- Charge provoquée sur la VM (boucle CPU courte) visible dans la jauge.
- Revue deux axes PASS/PASS, merge, diagnostic UI du merge.


---

## Amendement 2026-12-21 03:19 — RAM balloon-aware (obligatoire)

Baseline mesurée VM (21/12 ~03:16) : MemTotal 8 189 768 kB, **Balloon 6 304 952 kB**, MemAvailable 234 644 kB, PSI memory `some avg300 = 0,18 %`. Le calcul naïf afficherait 97,1 % en permanence : interdit.

- Formule bridge : `total_effectif = MemTotal − Balloon` ; jauge = `(total_effectif − MemAvailable) / total_effectif` (87,6 % à la mesure). Balloon affiché séparément (« Réservée par l'hôte »), jamais comme utilisé.
- `eve-system.json` : ajouter `mem_total_kb`, `balloon_kb` (nullable), `mem_available_kb`, `mem_used_effective_pct`, `swap_used_pct`, `zswapped_kb`, `psi_memory_some_avg60`, `psi_cpu_some_avg60` (lecture `/proc/pressure/memory` et `/proc/pressure/cpu`).
- Seuils RAM : attention si `MemAvailable / total_effectif < 10 %` **et** PSI memory `some avg60 > 5 %`. Le test `jauge_seuils_couleur` existant reste pour le CPU ; pour la RAM, la couleur suit ces seuils (jamais le pourcentage naïf).
- Tests rouges supplémentaires : `parse_meminfo_balloon_baseline` (fixture baseline → 87,6 % ±0,5, balloon 6 304 952, pas d'état saturée), `parse_meminfo_sans_balloon` (repli MemTotal), `seuils_ram_pression_reelle` (available < 10 % + PSI > 5 % → attention ; PSI faible → pas d'alerte malgré 87,6 %), `parse_pressure_memory`.
- UI : ligne balloon secondaire, MemAvailable absolu, swap + zswap, PSI affiché ; disques `/` et `/home/<utilisateur-vm>` via statvfs ; uptime court présenté neutre.
