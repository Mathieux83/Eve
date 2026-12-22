# T04 — Bornes de layout : chat garanti, réserves anti-décalage

Branche : `ticket/t04-layout` (worktree dédié).

## Objectif

Garantir un chat utilisable en fenêtre réduite et supprimer les décalages
de layout aux changements d'état, par des hauteurs calculées et des
largeurs réservées, en tokens nommés.

## Diagnostic / Fonction

M3 (chat écrasé : `SidePanel` sans bornes `main.rs:598-600`, planchers
80/140 px), S3 partiel (badge présence de longueur variable qui pousse la
barre supérieure), S6 partiel (hauteur rendue au chat), N6 partiel (tokens
de layout).

## Fichiers

- `src/main.rs` (panneaux, hauteurs, réserves barre supérieure)
- `src/theme.rs` (tokens : `PANEL_MIN_W 320`, `PANEL_MAX_W 560`,
  `CHAT_MIN_H 160`, `CHAT_RESERVE_H`, `TASKS_MIN_H 120`, largeurs de slots
  badges)
- `src/ui_logic.rs` (`layout_heights` pure + tests)

## Bloqué par / Bloque

- Bloqué par : T01, T03.
- Bloque : T05, T08, T10 (`main.rs` partagé).

## Tests d'abord (rouges à écrire)

- `hauteur_chat_garantie` : `layout_heights(avail)` donne chat ≥ 160 pour
  avail ∈ {300, 430, 800} et commandes bornées en conséquence
  (`cmds_max = max(120, avail − CHAT_RESERVE_H)`).
- `hauteurs_agents_taches` : la zone agents laisse ≥ `TASKS_MIN_H` aux
  tâches aux mêmes hauteurs.
- `bornes_panneau_lateral` : tokens 320/560 cohérents (min < défaut 450 <
  max).

## Critères d'acceptation

- `SidePanel::left` : `.width_range(320..=560)`, défaut 450 conservé.
- À 820×520 (taille minimale) : dernière sortie de commande lisible
  (défilement indépendant), au moins 2 bulles de chat visibles, rangée de
  saisie entièrement visible et utilisable.
- Fractions 0,58 / 0,48 supprimées au profit de `layout_heights`.
- Barre supérieure : slots présence/chat/exécuteur à largeur minimale
  réservée — un changement de texte de badge ne déplace ni les badges
  voisins ni l'horloge (captures avant/après changement d'état).
- Ancrage bas du chat (`stick_to_bottom`) conservé.

## Preuves attendues

- `cargo test` vert.
- Captures 1240×760 et 820×520 avant/après ; capture changement d'état
  (présence en ligne → hors ligne) sans décalage.
- Revue deux axes PASS/PASS, merge, diagnostic UI du merge.
