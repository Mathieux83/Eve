# T02 — Horodatages en heure locale

Branche : `ticket/t02-horodatages` (worktree dédié).

## Objectif

Corriger M1 : tous les HH:MM affichés (chat, agents, SSH, commandes) sont
convertis dans le fuseau local du PC, quel que soit l'offset de l'émetteur.

## Diagnostic / Fonction

M1 — cause prouvée : `hhmm()` (`ui_logic.rs:200-202`) formate dans l'offset
de l'émetteur ; Eve émet en +00:00, l'utilisateur en +01:00. Le test v4
`heure_hhmm` encode le comportement fautif et est remplacé.

## Fichiers

- `src/ui_logic.rs` (`hhmm_tz` générique + `hhmm` en `Local`, tests)

Aucun autre fichier : tous les appelants passent déjà par `hhmm`.

## Bloqué par / Bloque

- Bloqué par : T01.
- Bloque : T03 (partage `ui_logic.rs`).

## Tests d'abord (rouges à écrire)

- `heure_hhmm_convertit_en_local` : un instant émis en +00:00 s'affiche à
  l'heure du fuseau cible injecté.
- `heure_hhmm_meme_instant_offsets_differents` : le même instant en +00:00
  et +01:00 donne le même HH:MM dans un fuseau cible donné.
- `heure_hhmm_changement_de_jour` : 23:30 +00:00 → 00:30 le lendemain en
  +01:00 (pas de date fausse dans les métadonnées relatives).
- `metadonnees_agent_heure_locale` : `agent_meta_label` affiche l'heure
  locale de démarrage (remplace les attentes de `metadonnees_agent_honnetes`
  si elles supposaient l'offset émetteur).

Implémentation attendue : `fn hhmm_tz<Tz: TimeZone>(ts, tz: &Tz) -> String`
testée avec des `FixedOffset` différents de la machine ; `hhmm` appelle
`hhmm_tz(ts, &Local)`. Le test ne doit pas dépendre du fuseau de la machine
de test.

## Critères d'acceptation

- Deux messages à 17 s d'écart réel (Eve +00:00, l'utilisateur +01:00)
  s'affichent à 1 minute d'écart au plus.
- Aucun appelant ne formate plus un `DateTime<FixedOffset>` sans conversion
  (grep `format!("%H:%M")` hors `hhmm_tz` : zéro).
- Suite complète verte ; l'ancien test `heure_hhmm` est remplacé, pas
  contourné.

## Preuves attendues

- `cargo test` vert.
- Capture chat : messages Eve et l'utilisateur dans l'ordre chronologique réel.
- Revue deux axes PASS/PASS, merge, diagnostic UI du merge.
