# T06 — Sous-agents : corrections d'affichage

Branche : `ticket/t06-agents` (worktree dédié).

## Objectif

Corriger l'affichage des sous-agents : compteurs libellés, nom du worker en
titre, sessions SSH repliées par défaut, cartes terminées compactes,
libellés « Détails » désambiguïsés, tokens longs protégés.

## Diagnostic / Fonction

S4 partiel (compteur agents), S5 (nom déclassé), S7 (SSH dépliées), S6
partiel (cartes terminées creuses), S11 partiel (« Détails » ×2), S14
(détails SSH). Prépare F2 (T11) sans l'implémenter.

## Fichiers

- `src/ui_agents.rs` (cartes worker/SSH, replis, libellés)
- `src/widgets.rs` (`section_header` prend un texte libellé)
- `src/ui_logic.rs` (`agents_counter_label`, `worker_title`,
  `ssh_default_open` ; job de layout S14 `break_anywhere = false`
  pour les détails SSH)
- `src/main.rs` (sites d'appel `section_header` : texte agents libellé ;
  les autres sections gardent un texte simple, améliorés en T08)

## Bloqué par / Bloque

- Bloqué par : T01, T03, T05.
- Bloque : T11 (F2 construit sur ces cartes).

## Tests d'abord (rouges à écrire)

- `compteur_agents_libelle` : « 1 en cours · 20 au total », « 0 en cours ·
  3 au total », « 2 en cours · 2 au total » (SSH exclues du compte agents,
  comme v4).
- `titre_worker_nom_d_abord` : titre = nom tronqué borné (28 car.),
  sous-titre méta contient « Sous-Agent N ».
- `ssh_replie_par_defaut` : corps SSH fermé sans interaction ; résumé une
  ligne toujours visible.
- `details_agent_libelle` / `details_ssh_libelle` : « Détails de l'agent »
  / « Détails SSH » (et « Masquer … » symétriques).
- `carte_terminee_compacte` : fonction pure de densité — un agent terminé
  sans détails n'affiche ni barre ni bloc vide.
- `details_ssh_token_long` : job S14 — prose aux frontières de mots,
  token plus large que la ligne cassé sans débordement, texte exact
  sans U+200B (copie brute).

## Critères d'acceptation

- En-tête de carte : nom en gras tronqué, badge statut toujours visible à
  droite (nom long de fixture à l'appui) ; méta « Sous-Agent N · démarré
  HH:MM · depuis/il y a … ».
- 3 sessions SSH : une ligne chacune par défaut ; les agents suivants
  restent visibles sans défilement excessif ; dépliage = puces + détails.
- Boutons Détails avec `focus_ring` ; expansion aussi au clic sur le résumé
  tronqué quand il y a troncature.
- Détails SSH : commande longue sans espaces coupée proprement par le
  layout (`break_anywhere = false`, aucun caractère inséré, copie brute),
  aucun débordement.
- Regroupement v4 (parent/orphelines) et clés stables inchangés.

## Preuves attendues

- `cargo test` vert.
- Captures avant/après : noms longs, 3 SSH repliées, carte terminée.
- Revue deux axes PASS/PASS, merge, diagnostic UI du merge.
