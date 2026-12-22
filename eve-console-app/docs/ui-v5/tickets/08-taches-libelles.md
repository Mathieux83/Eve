# T08 — Tâches, libellés et compteurs restants

Branche : `ticket/t08-taches-libelles` (worktree dédié).

## Objectif

Tâches à faire d'abord et terminées repliées avec libellé lecteur d'écran ;
compteurs tâches/commandes/chat libellés ; « Désactiver l'exécuteur » ;
horloge HH:MM ; espacement des boutons à 8 px.

## Diagnostic / Fonction

S13 (tâches terminées barrées mélangées, invisibles au lecteur d'écran),
S4 reste (compteurs tâches/commandes/chat), S11 reste (« Désactiver » sans
objet), S12 (boutons serrés), N2 (horloge avec secondes).

## Fichiers

- `src/main.rs` (rendu tâches, compteurs, bouton exécuteur, horloge,
  espacements boutons)
- `src/ui_logic.rs` (`sort_tasks`, `tasks_counter_label`,
  `commands_counter_label`, `chat_counter_label`, `task_a11y_label`,
  `exec_toggle_label`, `format_clock`)
- `src/theme.rs` (token `BTN_GAP 8`)

## Bloqué par / Bloque

- Bloqué par : T01, T04, T05, T06 (`section_header` libellé).
- Bloque : T10 (`main.rs` intégration vue Eve).

## Tests d'abord (rouges à écrire)

- `taches_a_faire_d_abord` : tri stable — ouvertes dans l'ordre du
  snapshot, puis terminées.
- `compteur_taches_libelle` : « 3 à faire · 5 au total », « 0 à faire ·
  5 au total », « Aucune tâche » si vide.
- `compteur_commandes_echecs` : « 10 commandes · 1 échec », sans échec :
  « 10 commandes ».
- `compteur_chat_messages` : « 100 messages », « 1 message ».
- `libelle_accessibilite_tache` : « Tâche terminée : X » / « Tâche à
  faire : X ».
- `bouton_desactiver_executeur` : `exec_toggle_label(true) ==
  "Désactiver l'exécuteur"`.
- `horloge_hhmm` : `format_clock` ne contient pas de secondes.

## Critères d'acceptation

- Section Tâches : ouvertes d'abord ; terminées sous un dépliable
  « Terminées (N) » fermé par défaut (état dans `ConsoleApp`) ; le barré
  reste, doublé du regroupement et du libellé AccessKit
  (`widget_info` rôle Label).
- Compteurs libellés sur les 4 sections (agents fait en T06).
- Bouton « Désactiver l'exécuteur » / « Activer l'exécuteur ».
- Horloge barre supérieure : HH:MM.
- Rangées de boutons : espacement ≥ 8 px (`BTN_GAP`) ; cibles ≥ 24 px
  vérifiées (padding existant) ; `focus_ring` sur les boutons touchés.
- États vide/indisponible des tâches inchangés.

## Preuves attendues

- `cargo test` vert.
- Captures avant/après : tâches mixées, terminées dépliées, barre
  supérieure (horloge, bouton).
- Revue deux axes PASS/PASS, merge, diagnostic UI du merge.
