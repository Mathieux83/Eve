# T07 — Chat : bulles au contenu, glyphes, défilement

Branche : `ticket/t07-chat` (worktree dédié).

## Objectif

Bulles utilisateur à la largeur du contenu, ancienneté visible, fondu haut et
scrollbars visibles, glyphes ☐/→/✓ rendus, tokens longs protégés, bulle
bulle utilisateur désaturée et avatar décollé du bord.

## Diagnostic / Fonction

S8 (bulles pleine largeur), S9 (haut tranché, scrollbars 8 px invisibles),
S10 (tofu), S2 partiel (ancienneté au survol seul), S14 (bulles), N7
(désaturation/avatar).

## Fichiers

- `src/ui_chat.rs` (largeur mesurée, méta visible, fondu, tint, avatar)
- `src/ui_logic.rs` (`bubble_width`, `bubble_meta` ;
  coupure des tokens longs par le layout, copie brute)
- `src/theme.rs` (`SCROLL_BAR_W 11`, `BUBBLE_TINT 0.15`, enregistrement de
  la police de secours dans `apply_style`)
- `assets/fonts/DejaVuSans.ttf` + `assets/fonts/LICENSE-DejaVu` (nouveaux)

## Bloqué par / Bloque

- Bloqué par : T01 (parallèle à T02 possible : fichiers disjoints).
- Bloque : T09 (paires de contraste bulle/tint).

## Tests d'abord (rouges à écrire)

- `bulle_largeur_contenu` : `bubble_width(texte_mesuré, max)` = texte +
  padding borné à 75 % du panneau ; un message court donne une bulle
  courte.
- `bulle_meta_visible` : `bubble_meta(ts, now)` = « 02:45 · il y a 3 min »
  (heure locale T02 + relatif, plus de survol indispensable).
- `police_secours_enregistree` : les définitions de polices contiennent le
  fallback DejaVu en Proportional et Monospace ; octets non vides.
- `contraste_bulle_utilisateur_desaturee` : TEXT et SECONDARY sur
  `blend(SURFACE, ACCENT, BUBBLE_TINT)` ≥ 4,5:1 (13,17 / 7,18 attendus).
- `bulle_tokens_longs` : fixture base64 dans une bulle, coupure propre (frontières de mots pour la prose ; caractère en dernier recours pour le token plus large que la ligne, copie brute).

Largeur mesurée : galley du texte via `ui.fonts` (plus longue ligne),
`ui.set_width` borné ; le Frame ne doit plus hériter de la pleine largeur
du layout droite-à-gauche.

## Critères d'acceptation

- « ok » de l'utilisateur = petite bulle à droite ; long message = 75 % max,
  retour à la ligne propre.
- Méta visible « HH:MM · il y a X » sur chaque bulle (plus d'infobulle
  indispensable).
- Fondu haut du chat visible ; scrollbars 11 px toujours visibles (chat et
  agents) ; défilement clavier vérifié par tab-through consigné.
- Fixture « ☐ → ✓ » rendue sans carré vide (capture).
- Tint 0,15 ; avatar décalé de `SP_4` du bord.
- Envoi, écho local, Renvoyer, « Eve écrit… » inchangés.

## Preuves attendues

- `cargo test` vert.
- Captures avant/après : bulles courtes/longues, fixture glyphes, fondu +
  scrollbar, token long.
- Revue deux axes PASS/PASS, merge, diagnostic UI du merge.
