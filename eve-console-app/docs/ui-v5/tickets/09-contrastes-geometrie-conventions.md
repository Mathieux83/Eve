# T09 — Contrastes complets, tokens de géométrie, conventions

Branche : `ticket/t09-contrastes` (worktree dédié). Clôt les corrections :
son merge déclenche le diagnostic complet post-corrections.

## Objectif

Étendre les tests de contraste aux paires non textuelles et à l'état
désactivé, passer la géométrie restante en tokens nommés, appliquer la
table de conventions de badges et unifier les formats de temps.

## Diagnostic / Fonction

S15 (tests de contraste incomplets, commentaire surévalué), N6 (géométrie
en dur), N1 (conventions badges), N3 (formats de temps). Contribue à M4/S9
(scrollbar).

## Fichiers

- `src/theme.rs` (tests de contraste étendus, tokens géométrie,
  `SCROLL_THUMB`, commentaire corrigé)
- `src/widgets.rs`, `src/ui_chat.rs`, `src/ui_commands.rs`,
  `src/ui_agents.rs`, `src/main.rs` (remplacement des littéraux par les
  tokens — aucun changement de comportement)
- `src/ui_logic.rs` (helpers de temps unifiés)

## Bloqué par / Bloque

- Bloqué par : T01–T08.
- Bloque : T10–T13 (diagnostic post-corrections exigé avant les fonctions).

## Tests d'abord (rouges à écrire)

- `contraste_non_textuel_complet` : BORDER_STRONG, strokes de badges,
  focus (ACCENT_TEXT), `SCROLL_THUMB` ≥ 3:1 contre leurs fonds réels.
- `contraste_etat_desactive` : texte désactivé (SECONDARY sur RAISED)
  ≥ 4,5:1 tenu en interne (au-delà de l'exemption SC 1.4.3, documentée).
- `contraste_scrollbar` : la paire pouce/piste réelle d'egui 0.32
  (identifiée dans les sources du crate sur le PC, citée en commentaire)
  ≥ 3:1.
- `conventions_badges_table` : textes exacts de la table N1 (agents,
  commandes, présence, chat, exécuteur).
- `formats_temps_unifies` : début = HH:MM local, écoulé = relatif, durée =
  s/min — un seul helper par format, utilisé partout.

## Critères d'acceptation

- Tokens : `AVATAR_SIZE 28`, `BUBBLE_CHROME_W`, `INPUT_BUTTON_W`,
  `ACTIVITY_SEG_FRAC`, `ICON_SIZE 11`, `CHECK_SIZE`, `SCROLL_THUMB`
  (facteur de blend réglé pour ≥ 3:1, prouvé par test).
- Grep : aucun littéral géométrique hors `theme.rs` (allowlist documentée :
  0.0/1.0/2.0 structurels) ; aucune fraction 0,58/0,48 résiduelle.
- Commentaire « Contrastes AA prouvés » remplacé par l'énumération exacte
  des paires testées.
- Rendu visuellement inchangé hors scrollbar (captures de non-régression).

## Preuves attendues

- `cargo test` vert, suite de contraste étendue incluse.
- Sortie du grep géométrie jointe au rapport du ticket.
- **Diagnostic UI complet post-corrections** : capture fraîche 1240×760 +
  820×520, grille ui-review M/S/N point par point, re-mesure
  contrastes/focus, tab-through. Zéro Must résiduel exigé pour ouvrir
  T10–T13 ; tout Should résiduel est listé et arbitré.
- Revue deux axes PASS/PASS, merge dans `integration/ui-v5`.
