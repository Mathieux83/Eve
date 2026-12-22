# T05 — Activité honnête et reduced-motion

Branche : `ticket/t05-activite` (worktree dédié).

## Objectif

Remplacer l'impression de progression par un indicateur d'activité
indéterminé assumé, à emplacement réservé, et respecter le réglage
d'animation de Windows (pulsation figée, segment statique, repeinture 1 s).

## Diagnostic / Fonction

M5 (segment ~20 % sans libellé, pulsation permanente, repeinture 50 ms,
aucun reduced-motion — SC 2.2.2), S3 partiel (la barre conditionnelle fait
grandir la carte).

## Fichiers

- `src/widgets.rs` (`activity_bar` paramétrée, segment pur)
- `src/ui_logic.rs` (`pulse_at`, `repaint_interval`, `FrameInfo.reduced_motion`)
- `src/main.rs` (lecture du réglage Windows, repeinture, `FrameInfo`)
- `src/theme.rs` (tokens `ACTIVITY_BAR_H`, `ACTIVITY_SEG_FRAC`,
  `PULSE_STATIC`)
- `src/ui_agents.rs` + `src/ui_commands.rs` (emplacement réservé : la zone
  barre occupe toujours sa hauteur, visible ou non)

## Bloqué par / Bloque

- Bloqué par : T01, T04.
- Bloque : T06, T08 (`widgets.rs`/`main.rs` partagés).

## Tests d'abord (rouges à écrire)

- `pulse_figee_si_reduced_motion` : `pulse_at(t, true) == PULSE_STATIC`
  pour tout t ; `pulse_at(t, false)` oscille dans [0.1, 1.0].
- `segment_activite_statique_si_reduced` : position du segment constante
  (centrée) en reduced-motion ; traverse toute la largeur sinon (jamais un
  % de progression).
- `repaint_1s_si_reduced` : `repaint_interval(running=true, reduced=true)
  == 1 s` ; `(true, false) == 50 ms` ; `(false, _) == 1 s`.
- `reserve_barre_activite` : la hauteur réservée est constante que l'agent
  soit en cours ou non.

Lecture du réglage : FFI `SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION
= 0x1042)` sous `#[cfg(windows)]`, `false` ailleurs ; lu au démarrage puis
toutes les 10 s dans `pump`. Aucun crate ajouté.

## Critères d'acceptation

- Reduced-motion Windows activé : aucune pulsation, segment statique,
  transitions instantanées (`animation_time = 0`), repeinture 1 s même
  quand un agent tourne (les durées continuent de s'actualiser).
- Reduced-motion désactivé : comportement v4 (pulsation, segment
  traversant) conservé.
- La carte agent ne change pas de hauteur quand l'activité démarre/s'arrête.
- Commentaire de code explicite : barre indéterminée, ne représente aucune
  progression.

## Preuves attendues

- `cargo test` vert.
- Captures : reduced-motion on/off (réglage Windows basculé pour la preuve,
  restauré ensuite) ; carte avant/après démarrage d'agent, hauteur stable.
- Revue deux axes PASS/PASS, merge, diagnostic UI du merge.
