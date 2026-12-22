# T01 — Thème : tokens v5, BORDER_STRONG, focus 2 px

Branche : `ticket/t01-theme-tokens` (worktree dédié). Séquentiel premier :
tous les autres tickets dépendent de ces tokens.

## Objectif

Poser les fondations visuelles v5 dans `theme.rs` : `ACCENT #5563C8`,
`BORDER_STRONG #6B7078`, bordures de badges ≥ 3:1, échelle typographique
entière (méta 12 px), anneau de focus 2 px distinct du survol, carte
surlignée au focus d'un enfant.

## Diagnostic / Fonction

M4 (frontières non textuelles 1,11–1,33:1), N5 (ACCENT), N4 (méta 12 px),
S1 (focus confondu avec le survol). Spec : « Direction visuelle et tokens ».

## Fichiers

- `src/theme.rs` (tokens, `tinted`, badges neutres, `apply_style`, tests)
- `src/widgets.rs` (`focus_ring`, surlignage focus-within de `card`, strokes
  des puces/pill frames)

Aucun autre fichier. Les appels `focus_ring` sur les boutons existants des
autres modules sont adoptés par T03/T06/T07/T08 quand ils touchent ces
fichiers ; T01 livre le helper et l'applique aux widgets génériques.

## Bloqué par / Bloque

- Bloqué par : rien (premier ticket).
- Bloque : T02–T14 (tous consomment les tokens).

## Tests d'abord (rouges à écrire)

- `contraste_bordure_forte_non_textuelle_aa` : `contrast_ratio(BORDER_STRONG, fond) ≥ 3.0` pour BG, PANEL, SURFACE, RAISED.
- `contraste_bordures_badges_aa` : stroke de chaque badge (accent, vert, rouge teinté, ambre, violet, neutre, SSH) ≥ 3:1 vs SURFACE et vs RAISED.
- `blanc_sur_accent_5563c8` : `contrast_ratio(ON_ACCENT, ACCENT) ≥ 5.2`.
- `echelle_typographique_entiere_meta_12` : SIZE_META = 12, SIZE_SECONDARY = 13, SIZE_MONO = 12, toutes entières.
- `focus_anneau_2px_accent` : `focus_stroke()` = (2.0, ACCENT_TEXT) et ratio ACCENT_TEXT vs SURFACE/PANEL ≥ 3.
- `badge_neutral_bordure_forte` : badge neutre et SSH ont stroke = BORDER_STRONG.

## Critères d'acceptation

- Ratios calculés : BORDER_STRONG ≥ 3,15:1 sur les 4 fonds ; strokes badges
  3,27–3,97:1 vs RAISED ; blanc/ACCENT 5,24:1.
- Toutes les paires texte existantes restent ≥ 4,5:1 (suite v4 verte,
  paires recalculées avec le nouvel ACCENT).
- `apply_style` : `bg_stroke` inactif = BORDER_STRONG ; champ de saisie au
  repos = BORDER_STRONG (via widgets) ; focus = anneau 2 px ACCENT_TEXT
  peint hors rect, distinct du survol 1 px.
- Carte surlignée quand un enfant a le focus (mécanisme rect focalisé en
  données temporaires du contexte).
- Aucune couleur en dur hors `theme.rs` (inchangé).

## Preuves attendues

- `cargo test` vert (67 + nouveaux tests theme).
- Captures avant/après 1240×760 : boutons et badges visiblement délimités.
- Tab-through consigné (focus 2 px visible à chaque étape) — preuve finale
  au diagnostic post-corrections, premier passage ici.
- Revue deux axes PASS/PASS, merge dans `integration/ui-v5`, diagnostic UI
  du merge (capture + re-mesure contrastes/focus).
