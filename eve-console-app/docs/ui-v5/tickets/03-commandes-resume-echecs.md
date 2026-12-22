# T03 — Commandes : échecs visibles, résumé structuré, copie toujours active

Branche : `ticket/t03-commandes` (worktree dédié).

## Objectif

Rendre un échec de commande immédiatement visible là où l'œil passe en
premier (lignes de résumé), libeller honnêtement (« Échec · code N »),
rendre la copie toujours possible, et protéger les sorties contre les
tokens sans espaces.

## Diagnostic / Fonction

M2 (échec invisible en résumé), S2 (Copier désactivé sans raison visible),
S6 partiel (sortie pleine largeur, longues sorties repliées), S11 partiel
(« échec (1) » ambigu, expansion au clic), S14 (tokens longs coupés par le layout, mécanisme livré par T07,
réutilisé par T06).

## Fichiers

- `src/ui_commands.rs` (cartes, bloc sortie, copie, expansion commande)
- `src/ui_logic.rs` (`exec_note_badge`, `output_default_open`,
  `needs_cmd_expand` ; jobs de layout S14 `break_anywhere = false`
  pour la commande et la sortie)
- `src/theme.rs` (`cmd_badge` : texte « Échec · code N »)
- `src/data.rs` (`CmdState::label` Failed → « Échec · code N »)
- `src/main.rs` (notes d'exécution structurées : type + heure, rendu badge)

## Bloqué par / Bloque

- Bloqué par : T01, T02, T07 (mécanisme S14 par layout).
- Bloque : T04 (`main.rs`), T06 (mécanisme S14 par layout).

## Tests d'abord (rouges à écrire)

- `libelle_echec_code` : `CmdState::Failed(1).label() == "Échec · code 1"` ;
  badge rouge plein, icône Cross (met à jour `badges_commandes_mapping_et_expiration`).
- `note_echec_badge_rouge_plein` / `note_succes_badge_vert` /
  `note_heure_hhmm` : mapping pur note d'exécution → badge + heure locale.
- `copier_toujours_actif` : la copie est possible sortie repliée ou non
  (fonction pure d'état, plus aucun `add_enabled(false)` sur Copier).
- `sortie_repliee_si_longue` : `output_default_open` vrai ≤ 4 lignes, faux
  au-delà.
- `coupure_tokens_sans_espaces` : jobs de layout `break_anywhere = false`
  (frontière de mot → ponctuation → caractère en dernier recours) : prose
  jamais coupée en milieu de mot, token plus large que la ligne cassé sans
  débordement, aucun caractère inséré — la copie (bouton et sélection)
  garde le texte brut, aucun U+200B dans un texte copiable/sélectionnable.
- `expansion_commande_tronquee` : `needs_cmd_expand` vrai si la commande
  dépasse la troncature une ligne.

## Critères d'acceptation

- Ligne de résumé d'une commande code 1 : badge rouge plein « Échec ·
  code 1 » + heure HH:MM locale ; l'id n'apparaît qu'en détail.
- Bouton Copier actif en permanence ; retour « Copié » ~1,5 s conservé.
- Extrait élargi : `excerpt_of(sortie, 8, 1200)` ; bloc sortie pleine
  largeur de la carte ; replié par défaut si > 4 lignes.
- Clic sur le texte de commande tronqué = expansion/repli du texte complet
  (bouton clavier-équivalent avec `focus_ring`).
- Fixture token long (base64 200 car.) : aucun débordement horizontal ;
  copie de la sélection = texte brut exact.
- Comportement exécuteur inchangé (Arrêter, expiration 600 s, durées
  honnêtes).

## Preuves attendues

- `cargo test` vert (dont tests theme/data mis à jour, justifiés).
- Captures avant/après : résumé avec échec, sortie longue repliée/dépliée,
  fixture token long.
- Revue deux axes PASS/PASS, merge, diagnostic UI du merge.
