# T15 — Eve Run multi-voies (lanes)

Branche : `ticket/t15-eve-run-multivoies`, créée depuis **`main` après le
merge de `integration/ui-v5`** (worktree dédié app ; `send-command.sh`
côté VM coordonné comme T10/T13). **Décision verrouillée le 21/12/2026 à
11:00 par l'utilisateur : option A amendée** (voies intégrées dans
l'exécuteur Eve Console). **Ne démarre qu'après la livraison 0.5.0
(T14)**, et le préalable 15a0 (prise en charge événementielle) bloque
tous les tickets voies.

Spec : `docs/ui-v5/spec-t15-eve-run-multivoies.md` (problème prouvé,
contraintes, décision A amendée, conception détaillée, critères 0-10,
risques, questions restantes). **Option B écartée** (coordination
git/CPU inter-processus fragile, visibilité dispersée). **Option C
écartée** (merges inter-repo toujours séquentiels, latence de prise en
charge inchangée).

## Objectif

Eve Run exécute jusqu'à N commandes en parallèle (défaut 3 voies) dans la
session interactive, avec mutex par repo git, seuil CPU de lancement
85 %, cartes de voies dans la Console — sans changer le contrat
`commands.jsonl` → `results\<id>.txt/.exit`, le claim atomique, le verrou
d'exécuteur unique, ni les garanties durcies de `send-command.sh`.

## Découpage en sous-tickets

### 15a0 — Préalable bloquant : prise en charge événementielle + `.meta`

**Arête bloquante explicite : aucun ticket voies (15a/15b/15c) ne
démarre avant 15a0 livré et prouvé.** Amendements 1 et 2 de la décision
du 21/12 11:00.

Remplace le polling de prise en charge (~5 s mesurées) par une
notification sur écriture de `commands.jsonl`, et instrumente chaque
commande pour rendre les latences mesurables.

**Fichiers**

- `src/executor.rs` : watcher `notify` sur `commands.jsonl` (déjà une
  dépendance de l'app) réveillant la boucle exécuteur à l'écriture ;
  repli polling lent uniquement en secours documenté si le watcher
  échoue (jamais le chemin nominal). Écriture de `results\<id>.meta`
  (JSON : `enqueue_ts`, `start_ts`, `end_ts`, `queue_depth` à
  l'enqueue ; `lane`/`repo` complétés par 15a) en tmp + rename, comme
  `.exit`.
- `src/data.rs` : struct `CommandMeta` sérialisable + fonction pure de
  calcul de profondeur de file à l'enqueue.

**Arêtes** : bloqué par T14 (0.5.0 livrée, base `main` post-merge).
**Bloque 15a, 15b et 15c.**

**Tests d'abord (rouges à écrire)**

- `prise_en_charge_evenementielle` : append d'une ligne → début
  d'exécution ≤ 1 s (mesuré sur `.meta` : `start_ts − enqueue_ts`),
  sans attendre un cycle de polling.
- `meta_ecrit_complet` : commande terminée → `.meta` présent avec
  enqueue/start/end/profondeur, `end ≥ start ≥ enqueue`, cohérent avec
  `.exit` (même id).
- `meta_profondeur_file` : 3 commandes en attente → profondeurs 0, 1, 2
  à l'enqueue selon l'ordre d'arrivée.
- `watcher_en_echec_repli_documente` : watcher indisponible simulé →
  repli polling lent actif + note d'exécuteur explicite (jamais de
  silence).
- `regression_file_unique` : comportement séquentiel actuel inchangé
  (mêmes `.txt`/`.exit`, claim, expiration) — 15a0 ne change que la
  prise en charge et ajoute `.meta`.

**Critères d'acceptation (15a0)** : critère spec 0 (préalable) et base
du critère 10 (`.meta`). `cargo test` app vert, tests exécuteur
existants verts.

### 15a — Exécuteur : planificateur de voies + mutex + CPU

Le cœur. Remplace le scan séquentiel de `executor_loop` (« une commande
par tour ») par un planificateur multi-voies.

**Fichiers**

- `src/executor.rs` : `LaneState`, fonction pure `plan(pending, lanes,
  cpu_pct, now) -> Vec<Assignment>`, threads de voie (un par voie,
  exécutant `run_command` inchangé dans son contrat), arrêt par voie
  (`ExecControl::StopLane(usize)` + `StopAll`), reconstruction de file au
  démarrage (remplace `startup_index`), détection de voie morte sans
  `.exit`, journal `results\lanes.log`, mesure CPU `cpu_total_pct()`
  (injectable en test), **mutex `gh`** (amendement 4), **rollback file
  unique par configuration** (amendement 5 : réglage `lanes = 1`/
  `single_queue` → FIFO strict séquentiel, sans redéploiement),
  remplissage des champs `lane`/`repo` du `.meta` (amendement 2).
- `src/data.rs` : `CommandLine` gagne `lane: Option<String>` et
  `tags: Vec<String>` (additifs, défauts vides) ; validation bornée
  (lane ≤ 64 car. sans contrôle ; tags ≤ 8 × ≤ 64 car. ; `git:` sans
  repo = ligne invalide) ; helpers `git_repo_tag(&CommandLine) ->
  Option<&str>`, `is_heavy`, `is_net`, **`repo_key_from_cwd`**
  (amendement 3 : repo déduit du `cwd` pour sérialiser le git non
  tagué), **`is_gh`** (amendement 4).
- `src/main.rs` : câblage minimal des nouveaux événements (état de voies
  reçu, boutons d'arrêt par voie) — l'UI complète est en 15c ; ici,
  seulement de quoi compiler et prouver l'arrêt par voie.

**Arêtes** : bloqué par **15a0** (préalable événementiel + `.meta`
livré et prouvé) et par T14 (0.5.0 livrée, base `main` post-merge).
Bloque 15b (le protocole fichier est figé par 15a) et 15c (les
événements de voies sont figés par 15a).

**Tests d'abord (rouges à écrire)**

Planificateur (fonction pure `plan`) :

- `plan_trois_voies_trois_commandes` : 3 en attente, 3 voies libres →
  3 assignations, une par voie.
- `plan_plafond_voies` : 5 en attente, 3 voies → 3 assignations ; les 2
  restantes au tour suivant après libération.
- `plan_fifo_parmi_eligibles` : à voie libre égale, la plus ancienne
  éligible part d'abord.
- `plan_mutex_git_meme_repo` : `git:A` en cours → `git:A` en attente
  inéligible, `git:B` éligible sur une autre voie.
- `plan_mutex_git_libere_a_la_fin` : après fin de `git:A`, le `git:A`
  en attente devient éligible.
- `plan_git_non_tague_serialise_cwd` (amendement 3) : deux commandes
  git sans tag, même `cwd` repo → la seconde inéligible tant que la
  première tourne ; `cwd` de repos distincts → éligibles en parallèle.
- `plan_gh_mutex` (amendement 4) : une commande `gh` en cours → toute
  autre commande `gh` inéligible sur toutes les voies ; une commande
  non-`gh` reste éligible.
- `plan_rollback_file_unique` (amendement 5) : configuration
  `single_queue` → plan strictement séquentiel FIFO (une assignation à
  la fois, ordre d'arrivée), identique au comportement actuel.
- `plan_cpu_differe_heavy` : CPU 90 % → `heavy` différée, légère
  assignée ; CPU 50 % → `heavy` assignée.
- `plan_cpu_ne_tue_jamais` : une commande en cours n'est jamais retirée
  par le seuil (le plan ne contient que des lancements).
- `plan_affinite_lane` : commande `lane:"W1"` → seulement la voie de W1 ;
  ordre intra-worker préservé (deux commandes W1 partent dans l'ordre).
- `plan_sans_lane_premiere_libre` : sans `lane`, première voie libre.
- `plan_pas_de_famine` : une inéligible (mutex) en tête ne bloque pas
  les éligibles derrière elle.
- `plan_voies_bornees` : N hors 1..=8 ramené dans les bornes.

Parsing (data.rs) :

- `parse_lane_tags_additifs` : ligne avec `lane`/`tags` → champs lus ;
  ligne sans → défauts (`None`, vide) ; ligne ancienne inchangée.
- `parse_tags_invalides_refuses` : `git:` sans repo, tag > 64 car.,
  > 8 tags, lane avec caractère de contrôle → erreur (ligne invalide,
  jamais exécutée sans mutex).
- `parse_champs_inconnus_ignores` : champ JSON inconnu supplémentaire →
  ligne valide (rétrocompatibilité ascendante).

Exécuteur (intégration, `#[cfg(windows)]` comme l'existant) :

- `voies_paralleles_reelles` : 3 commandes sleep 2 s sur 3 voies →
  durée totale < 4 s (pas 6 s), 3 `.exit` = 0.
- `arret_par_voie` : arrêter la voie 1 (sleep 30 s) → `.exit` 130 sur
  cette voie, la voie 0 (sleep 2 s) termine à 0.
- `voie_morte_sans_exit` : thread de voie terminé sans `.exit` simulé →
  `.exit` 1 + note, voie libérée, mutex relâché.
- `reprise_reconstruit_la_file` : fichier avec 1 terminée (`.exit`), 1
  expirée, 2 en attente → seules les 2 en attente sont planifiées,
  aucun rejeu.
- `claim_inchange` : les tests claim existants passent sans modification
  de sémantique (régression).

**Critères d'acceptation (15a)** : critères spec 1 (parallélisme), 2
(mutex, **y compris git non tagué sérialisé par `cwd` — amendement 3 —
et `gh` sous mutex — amendement 4**), 3 (CPU), 4 (hygiène), 7 (latence
≤ 1 s mesurée sur `.meta`), 8 (reprise), **9 (rollback file unique par
configuration — amendement 5)**, **10 (`.meta` complet avec voie —
amendement 2)** prouvés au niveau exécuteur (journal `lanes.log` +
`.meta` + chronométrages). `cargo test` app vert, tests exécuteur
existants verts. Règle de parallélisme v2 respectée : merges un par un
(mutex par repo), superviseur propriétaire du merge.

### 15b — Protocole émetteur : `send-command.sh --lane/--tag`

**Fichiers**

- VM `~/workspace/eve-chat/send-command.sh` : parsing d'options
  `--lane <worker>`, `--tag <tag>` (répétable), `--git <repo>`,
  `--heavy`, `--net` ; payload enrichi (`lane`, `tags`) seulement si
  options présentes ; **sans option, payload et comportement strictement
  inchangés** (id unique, append 5 essais, double lecture stable,
  timeout 600 s conservés).
- `docs/ui-v5/spec-t15-eve-run-multivoies.md` : section émetteur mise à
  jour si un défaut des questions restantes (affinité par défaut,
  heuristiques) est corrigé par l'utilisateur avant 15a.
- Briefs workers (AGENTS.md, section exécution) : convention `--git
  <repo>` pour les cas `git -C <autre>` (le git courant est sérialisé
  par `cwd` sans tag, amendement 3), `--lane` pour les enchaînements
  ordonnés — ajout proposé à l'utilisateur, pas imposé.

**Arêtes** : bloqué par 15a (format figé), donc aussi par 15a0. Ne
bloque pas 15c (parallèle possible : fichiers disjoints — VM vs app).

**Tests d'abord**

- `payload_sans_option_identique` : sortie de construction du payload
  sans option = payload actuel (mêmes clés `id/ts/cmd/cwd`, aucune clé
  `lane`/`tags`) — test par extraction de la fonction de construction.
- `payload_avec_lane_tags` : `--lane W1 --git ytap --heavy` → JSON avec
  `"lane":"W1","tags":["git:ytap","heavy"]`.
- `options_invalides_refusees` : `--git` sans valeur, tag vide →
  exit ≠ 0 avant tout envoi.
- `garanties_durcies_conservees` : relecture du script — id unique,
  append réessayé, double lecture stable présents (grep + test
  d'intégration contre l'exécuteur 15a : commande `--lane` exécutée,
  résultat relu par id).

**Critères d'acceptation (15b)** : critère spec 6 (rétrocompatibilité
a/b/c) ; une commande `--git repoA` envoyée par le script est bien
mutexée par l'exécuteur (preuve croisée 15a+15b, `lanes.log`/`.meta`) ;
**une commande git envoyée sans `--git` est sérialisée par repo déduit
du `cwd`** (amendement 3, preuve croisée) ; une commande `gh` envoyée
par le script respecte le mutex `gh` (amendement 4).

### 15c — UI : cartes de voies

**Fichiers**

- `src/main.rs` : rubrique Commandes — cartes de voies (état, worker,
  commande, durée, puces tags, arrêt par voie, « Tout arrêter »),
  historique enrichi de la voie, badge « N voies actives ».
- `src/ui_logic.rs` : fonctions pures d'état de cartes (libellés,
  durées, états libre/occupée/différée) testées comme l'existant.
- `src/theme.rs` : seulement si un token manque (réutiliser les tokens
  v5 ; aucun littéral nouveau hors tokens, règle T09).

**Arêtes** : bloqué par 15a (événements de voies figés), donc aussi
par 15a0. Parallèle à 15b (fichiers disjoints). Bloque la livraison T15
(diagnostic UI au merge de vague).

**Tests d'abord**

- `carte_voie_libre_occupee` : libellés et états des cartes selon
  `LaneStatus` (libre, en cours, différée CPU avec % affiché).
- `duree_voie_format` : durées < 60 s en secondes, ≥ 60 s en m:s.
- `historique_avec_voie` : ligne d'historique « voie 2 · code 0 ·
  14:03 » ; anciennes entrées sans voie affichées sans casse.
- `arret_voie_cible` : le bouton d'une carte émet `StopLane(n)` pour
  cette voie seulement.

**Critères d'acceptation (15c)** : critère spec 5 (capture cartes pendant
rafale + arrêt par voie prouvé) ; profondeur de file et latence de
prise en charge affichées depuis `.meta` (amendements 1-2, cohérentes
avec les fichiers) ; bascule rollback visible dans l'UI (amendement 5 :
mode file unique indiqué) ; diagnostic UI du merge de vague sans Must
résiduel ; contrastes/focus des nouveaux éléments ≥ seuils v5
(re-mesure).

## Bloqué par / Bloque

- Bloqué par : **T14** (0.5.0 livrée et déployée ; base = `main` après
  le merge de `integration/ui-v5`), puis **15a0** (préalable
  événementiel + `.meta`, bloquant pour 15a/15b/15c). Décision actée le
  21/12/2026 à 11:00 : option A amendée. Questions restantes de la spec
  (voies, voie réseau, affinité par défaut, heuristique heavy,
  visibilité, fermeture) : défauts proposés appliqués sauf contre-ordre
  de l'utilisateur avant 15a.
- Bloque : rien dans la vague v5 ; ouvre la vague suivante (0.6.0 ? —
  version à décider à l'intégration).

## Preuves attendues (livraison T15)

- `cargo test` verts : app (dont nouveaux tests planificateur/parsing/
  cartes), common, serveur, bridge (inchangés mais verts).
- **Préalable 15a0 prouvé** : `start_ts − enqueue_ts` ≤ 1 s sur `.meta`
  (chemin événementiel, pas de polling nominal), échantillon `.meta`
  joint (enqueue/start/end/voie/repo/profondeur).
- Rafale chronométrée : 3× `Start-Sleep 20` parallèles, durée totale
  mesurée ≤ 30 s, sorties/codes id par id joints.
- Mutex prouvé : `lanes.log`/`.meta` montrant attente `git:A`/`git:A`,
  chevauchement `git:A`/`git:B`, **sérialisation du git non tagué par
  `cwd`** et **mutex `gh`** (aucun chevauchement de deux `gh`).
- **Rollback prouvé** : bascule `single_queue` sans redéploiement →
  rafale revenue séquentielle (≈ 60 s), retour à N voies, bascules
  journalisées.
- Seuil CPU prouvé : différé + reprise journalisés sous charge ≥ 85 %.
- Capture UI : cartes de voies en rafale, arrêt d'une voie (130), voies
  libérées.
- Hygiène : 0 orphelin, 0 CloseWait ancien, `results\` cohérent,
  aucun `.claim` résiduel.
- Rétrocompatibilité : `send-command.sh` sans option inchangé (diff du
  payload), ancienne ligne exécutée, ligne nouvelle parsée par l'ancien
  exécuteur sans crash.
- Revue deux axes PASS/PASS par sous-ticket, merges dans
  l'intégration, diagnostic UI au merge de vague.
