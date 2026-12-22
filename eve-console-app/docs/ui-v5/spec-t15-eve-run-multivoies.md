# Spec T15 — Eve Run multi-voies (lanes)

Préparée le 21/12/2026 en parallèle de la vague v5 (T09→T14), sur demande de
L'utilisateur (10:34) : « sur eve run tu devrais être capable de lancer plusieurs
commandes en même temps, ou si tu ne peux pas fait trouver une alternative,
chaque worker a son propre eve run par exemple ».

**Statut : décision verrouillée le 21/12/2026 à 11:00 par l'utilisateur —
option A amendée retenue** (voies intégrées dans l'exécuteur Eve Console,
avec les 5 amendements ci-dessous comme critères d'acceptation). Il n'y a
plus de choix A/B/C en attente. L'implémentation ne commence qu'après la
livraison 0.5.0 (T14) ; **la base de départ de T15 est `main` après le
merge de `integration/ui-v5`** (branche `ticket/t15-eve-run-multivoies`
créée depuis ce `main`). **Préalable bloquant : la prise en charge
événementielle (fin du polling ~5 s) est livrée et prouvée avant tout
ticket voies** (ticket 15a0, arête bloquante explicite). Ce fichier est
séparé de `docs/ui-v5/spec.md` ; le coordinateur l'intégrera après T14.
Aucun code n'est modifié par ce ticket de préparation.

Source de conception : note « Eve Run multi-voies » du 21/12/2026
(`eve-run-multilane-design-2026-12-21.md`, dossier de chantier Eve). Les
faits d'architecture ci-dessous sont vérifiés sur le code au HEAD
`6b1f3aa` de `integration/ui-v5`.

## Problem Statement

Eve Run exécute les commandes **une par une**. Tout ce qui doit passer par la
session interactive Windows — `gh` (jeton dans le coffre de session, 401 en
SSH), `git` réseau, merges, builds de release, déploiements — fait la queue
derrière n'importe quelle commande longue (tests, build) lancée par un autre
worker. Avec plusieurs workers en parallèle (pyramide de délégation), le
goulot n'est plus le calcul mais la file unique : un merge de 5 s peut
attendre 3 minutes derrière une suite de tests d'un autre repo.

Le travail local parallèle est déjà couvert par SSH (sessions parallèles +
worktrees, validé le 21/12 : 5 sessions en 28 s, 0 résidu). Le multi-voies
ne concerne donc que le périmètre Eve Run : la session interactive.

## État actuel prouvé (code, HEAD 6b1f3aa)

### Exécuteur Eve Console — `src/executor.rs`

- **File unique** : `C:\Users\Public\eve-chat\commands.jsonl`, relue par
  `executor_loop` toutes les 300 ms (`POLL_INTERVAL`, ligne 19) quand
  mtime/taille changent ; seules les lignes complètes (terminées par `\n`)
  sont parsées (`read_complete_lines`).
- **Une commande par tour de boucle** : après `RunOutcome::Completed`, le
  scan fait `break` (« une commande par tour de boucle ») puis dort
  300 ms. Le scan est strictement séquentiel : `next_index` avance ligne
  par ligne, une commande en attente bloque toutes les suivantes, même
  indépendantes (head-of-line blocking).
- **État unique** : `ExecStatus::Running { id, cmd }` (ligne 31) — un seul
  « en cours » représentable. `ExecControl::StopCurrent` arrête « la »
  commande courante (booléen `stop` unique).
- **Un PowerShell frais par commande** (ADR 0004 amendé) :
  `spawn_powershell` lance `powershell.exe -NoProfile -NonInteractive
  -Command -`, script transmis en base64 (aucun quoting), sortie écrite en
  UTF-8 explicite dans `results\<id>.txt`, code dans `results\<id>.exit`
  (tmp + rename, `write_exit`). Arrêt = `taskkill /T /F` de l'arbre
  (`kill_tree`), code 130.
- **Claim atomique** : `claim_command` crée `results\<id>.claim` en
  `create_new` (pid dedans) ; refus si le claim ou le `.exit` existe déjà.
  C'est le garde-fou anti-doublon entre instances.
- **Verrou d'exécuteur unique** : `executor.lock` (pid, heartbeat 5 s,
  péremption 15 s, reprise atomique par rename du verrou périmé). Une
  seule instance Eve Console exécute ; les autres affichent
  `HeldByOther`.
- **Anti-doublon eve-run** : détection du terminal `eve-run.ps1` (heartbeat
  `eve-run.alive` frais < 3 s, sinon détection CIM, fail-closed : échec de
  détection = présent = pause `PausedEveRun`). Revérifiée juste avant
  chaque exécution.
- **Reprise au démarrage** : `startup_index` avance sur les commandes
  terminées (`.exit` présent) ou expirées (> 600 s, `COMMAND_EXPIRY` =
  timeout de `send-command.sh`), libère les claims orphelins (propriétaire
  mort, vérifié par `pid_alive`/tasklist), s'arrête sur la première en
  attente. Jamais de rejeu d'une commande terminée, jamais de perte d'une
  commande en attente.
- **Seams testés** : `exec_state`, `claim_command`, `write_exit`,
  `pid_alive_in`, `eve_run_detected_in`, `lock_is_stale` sont des
  fonctions pures testées (`#[cfg(test)]`, ~15 tests exécuteur).

### Protocole commande — `src/data.rs`

- `CommandLine { id, ts, cmd, cwd }` (ligne 596), parsée par
  `parse_command_line` (ligne 621) : id validé (`valid_command_id` :
  alphanumérique/`-`/`_`, ≤ 64 car. — sûr comme nom de fichier), `cmd` non
  vide. `RawCommandLine` est un `#[derive(Deserialize)]` **sans**
  `deny_unknown_fields` : tout champ JSON inconnu est ignoré par serde.
  **Conséquence : ajouter `lane`/`tags` à l'enveloppe est rétrocompatible
  dans les deux sens** (un vieil exécuteur ignore les champs ; un nouvel
  exécuteur lit les vieilles lignes sans eux).
- Le serveur eve-chat-v2 (`server/src/main.rs`, `common/src/lib.rs`)
  **n'intervient pas** dans les commandes Eve Run : ses rôles sont
  `Client`/`Bridge`, son `Fanout` relaie chat/présence/status. Les
  commandes transitent uniquement par le fichier `commands.jsonl` +
  `results\`. L'assignation de voie se fera donc **dans l'exécuteur**
  (planificateur), pas côté serveur — contrairement à la formulation
  initiale de la note de conception, corrigée ici après lecture du code.

### Émetteur — `send-command.sh` (VM)

- Id unique par processus (`date +%s%N`-PID-`$RANDOM`), payload JSON encodé
  base64, append dans `commands.jsonl` via PowerShell
  (`[IO.File]::AppendAllText`) réessayé 5 fois (violation de partage
  Windows).
- Attente : polling du `.exit` toutes les 3 s, réponse normalisée (CR/
  espaces retirés), seule une valeur purement numérique compte comme
  « terminé » ; sortie acceptée après **deux lectures successives
  identiques** du `.txt` (garde anti-troncature) ; timeout 600 s (exit
  124). Ces garanties durcies (21/12, tests 7 et 10) sont à **conserver** :
  l'extension `--lane` ne touche ni l'id, ni l'append, ni le polling.

### UI — `src/main.rs`

- Rubrique « Commandes Eve Run » (ligne 1128) : en-tête + compteur
  (`commands_counter_label`), bandeaux d'état selon `ExecStatus`
  (`PausedEveRun`, `HeldByOther`, `Disabled`, lignes 1156-1173), liste des
  commandes (10 dernières), bouton d'arrêt de la commande courante
  (ligne 1243, `StopCurrent`). Événements reçus par canal mpsc
  (`ExecEvent::Status/Note/InvalidLine/Output`, lignes 228-242).

### Latence mesurée

Prise en charge ~5 s dans le pire cas observé (test 7 du 21/12 : B démarre
seulement après la fin de A — c'est la sérialisation, pas le polling de
300 ms). En régime libre, le polling 300 ms + le spawn PowerShell dominent.

Mesures du brief de décision (21/12) : latence de prise en charge 4,88 s
(test 7, 01:05) ; attente de B derrière A : 14,35 s ; sur tout le
chantier v5 (03:16–10:30), 3 à 15 minutes d'attente cumulée estimées
(< 3 % du temps mural, le parallèle SSH absorbant l'essentiel) ; le gain
réel du multi-voies est inter-repo (merges/`gh` qui ne font plus la queue
derrière un build long d'un autre repo). Le début d'exécution n'étant pas
journalisé par l'exécuteur actuel, l'attente exacte par commande est
aujourd'hui incalculable — l'instrumentation `.meta` (amendement 2) y
remédie et rend le gain de T15 mesurable.

## Contraintes dures

1. **`gh`/`git` réseau : session interactive uniquement** (Eve Run), jamais
   SSH (jeton `gh` dans le coffre de session ; 401 en SSH, prouvé 21/12).
2. **Git : un seul index par worktree.** Deux commandes git concurrentes
   sur le même repo/worktree = `index.lock` ou état incohérent.
   Parallélisme sûr uniquement entre repos/worktrees distincts → mutex par
   repo obligatoire. Aligné avec la règle de parallélisme v2 de l'utilisateur
   (21/12 10:42) : merges un par un (mutex par repo), superviseur
   propriétaire du merge et de la résolution de conflit, tests relancés
   avant remontée.
3. **CPU : seuil de lancement 85 %** (validé 21/12, test 10 : lancement
   différé ≥ 85 %, reprise quand ça retombe, jobs en cours jamais
   interrompus). Le multi-voies ne doit pas contourner ce seuil.
4. **Visibilité utilisateur** : il voit ce qui tourne (cartes par voie dans
   Eve Console ; VS Code minimisé selon sa règle du 21/12). Aucune voie
   invisible.
5. **Hygiène processus** : chaque voie se termine proprement, aucun
   processus orphelin ; `results\<id>.txt/.exit` restent la source fiable
   (contrat inchangé) ; 0 CloseWait ancien après rafale.
6. **`send-command.sh` durci** : conserver id unique, append réessayé,
   lecture stable double ; l'étendre (`--lane`, `--tag`), ne pas le
   remplacer.
7. **Contrats existants intouchés** : claim atomique, verrou d'exécuteur
   unique (ADR 0003 amendé), PowerShell frais par commande (ADR 0004
   amendé), expiration 600 s, détection eve-run fail-closed. Le
   multi-voies s'ajoute **dans** ces contrats, il ne les remplace pas.

## Options comparées

| Critère | A. Voies dans l'exécuteur (recommandée) | B. Un Eve Run par worker | C. Statu quo renforcé |
|---|---|---|---|
| Principe | L'exécuteur gère N voies (défaut 3) ; chaque voie = un slot d'exécution séquentiel ; planificateur central (mutex git, CPU) | N files `commands-<worker>.jsonl`, N runners PowerShell visibles | SSH parallèle (déjà là) + Eve Run réservé « voie réseau » unique |
| Effort | Moyen : `executor.rs` (planificateur), `data.rs` (champs additifs), `send-command.sh` (`--lane`/`--tag`), UI cartes | Moyen-élevé : N processus à superviser, coordination inter-processus à inventer | Nul à faible |
| Mutex git par repo | Central, trivial (état en mémoire du planificateur) | Fragile : verrous fichier entre processus, courses possibles | Sans objet (séquentiel) |
| Seuil CPU 85 % | Central : le planificateur diffère les lancements lourds | À coordonner entre N runners (aucun ne voit l'ensemble) | Inchangé (manuel) |
| Visibilité | Unifiée : cartes de voies dans la rubrique Commandes existante | Éclatée : N fenêtres PowerShell sur le bureau | Inchangée |
| Hygiène | Un seul point de contrôle : kill d'arbre par voie, reprise centralisée | N points de fuite possibles (runner orphelin par worker) | Inchangée |
| Rétrocompatibilité | Totale (champs additifs ignorés par l'ancien code) | Rupture : nouveau nommage de files, `send-command.sh` à réécrire | Totale |
| Répond à la demande | Oui : plusieurs commandes Eve Run simultanées | Oui, littéralement l'exemple de l'utilisateur | À moitié : deux merges de repos distincts restent séquentiels |
| Risque principal | Planificateur mal borné (famine, ordre) — mitigé par tests d'abord | Coordination git/CPU inter-processus = la partie dure, dupliquée N fois | Le goulot réseau demeure |

**Décision (l'utilisateur, 21/12/2026 11:00, verrouillée) : option A amendée.**
Elle donne le parallélisme demandé avec un seul point de contrôle pour les
trois contraintes qui comptent (mutex git, CPU, hygiène), réutilise tous
les contrats durcis existants (claim, verrou, résultats par id), et reste
rétrocompatible par construction (champs JSON additifs).
- **Option B écartée** : la coordination git/CPU entre processus séparés
  est fragile et la visibilité se disperse.
- **Option C écartée** : les merges inter-repo restent séquentiels et la
  latence de prise en charge demeure — elle ne répond pas à la demande.

### Les 5 amendements verrouillés (critères d'acceptation)

Décidés avec l'option A, écrits comme critères dans les tickets 15a0/15a/
15b/15c (pas seulement dans le brief de décision) :

1. **Prise en charge événementielle — préalable bloquant.** La prise en
   charge d'une commande se fait par notification sur écriture de
   `commands.jsonl` (watcher `notify`, déjà une dépendance de l'app), pas
   par polling : fin de la latence ~5 s. Aucun ticket voies (15a/15b/15c)
   ne démarre avant que ce préalable soit livré et prouvé (ticket 15a0,
   arête bloquante explicite).
2. **Instrumentation `.meta` par commande** : `enqueue_ts`, `start_ts`,
   `end_ts`, voie, tag repo/worktree, profondeur de file à l'enqueue,
   écrits dans `results\<id>.meta` à côté de `.txt`/`.exit`. Sans ça, le
   gain de T15 n'est pas mesurable.
3. **Git non tagué = sérialisé par repo déduit du cwd** : une commande
   git sans tag `git:<repo>` est traitée comme git du repo déduit de son
   dossier de travail, jamais lancée en parallèle d'une autre commande
   git du même repo (`index.lock`). Le tag explicite reste possible mais
   n'est plus requis pour la sécurité.
4. **`gh` sous mutex** : le jeton vit dans la session interactive unique ;
   deux `gh` simultanés dans deux voies n'ont jamais été prouvés sûrs.
   Une seule commande `gh` à la fois, jusqu'à preuve du contraire par
   test.
5. **Rollback file unique par configuration** : retour au comportement
   séquentiel actuel (une voie, ordre d'arrivée) par simple réglage,
   sans redéploiement, si une voie casse l'exécuteur. Les garanties de
   `send-command.sh` durci sont conservées dans les deux modes.

## Recommandation A — conception détaillée

### 1. Modèle de voies

- **N voies** (défaut **3**, configurable — voir Questions restantes ; borne
  dure 1..=8). Une voie est un **slot d'exécution séquentiel**, pas un
  processus permanent : chaque commande continue de lancer un PowerShell
  frais (ADR 0004 inchangé). La voie est l'unité d'ordonnancement et
  d'affichage.
- Chaque voie exécute **au plus une commande à la fois**. Au plus N
  commandes tournent simultanément dans tout l'exécuteur.
- **Voie 0 = voie réseau prioritaire** (proposition) : les commandes
  taguées `net` (`gh`, `git` réseau, merges, releases) y sont préférées,
  pour qu'un build long sur les voies 1..N ne retarde jamais un merge.
  À confirmer (Questions restantes).

### 2. Planificateur (dans `executor_loop`, remplace le scan séquentiel)

Le scan actuel (« une commande par tour », `next_index` monotone) devient
un planificateur réveillé par événement (amendement 1, ticket 15a0 :
watcher `notify` sur `commands.jsonl` ; un repli de polling lent n'est
toléré qu'en secours documenté si le watcher échoue, jamais comme chemin
nominal de prise en charge) :

1. Relire les lignes nouvelles (même mécanisme mtime/taille + lignes
   complètes). Les lignes invalides sont signalées comme aujourd'hui
   (`InvalidLine`) et marquées traitées.
2. Construire la **file d'attente** : toutes les lignes valides sans
   `.exit`, non expirées, non déjà en cours. L'ordre d'arrivée (index
   dans le fichier) est l'ordre de priorité de base (FIFO).
3. Pour chaque voie libre, choisir la première commande éligible :
   - **affinité de voie** : si la commande porte `lane: "<worker>"`, elle
     ne peut partir que sur la voie assignée à ce worker (assignation
     stable par nom de worker, créée à la première demande ; si toutes
     les voies sont assignées à d'autres workers, la commande attend —
     ou, variante à confirmer, elle prend la première voie libre et
     l'affinité n'est qu'une préférence) ;
   - **mutex git** : si la commande porte un tag `git:<repo>`, elle est
     inéligible tant qu'une autre commande `git:<repo>` (même `<repo>`)
     est en cours, sur quelque voie que ce soit. **Amendement 3** : une
     commande git sans tag est sérialisée par repo déduit de son `cwd`
     (clé repo normalisée depuis le dossier de travail, fonction pure
     testée) — jamais deux git du même repo en parallèle, tagué ou non.
     **Amendement 4** : une commande `gh` (détectée dans `cmd`) prend le
     mutex `gh` : une seule à la fois sur toutes les voies ;
   - **seuil CPU** : si la commande est « lourde » (tag `heavy` ou
     heuristique — Questions restantes) et que le CPU total mesuré est
     ≥ 85 %, elle est différée (réévaluée au tour suivant) ; les
     commandes légères partent quand même. Les commandes en cours ne
     sont jamais interrompues par le seuil.
4. Lancer la commande sur la voie : claim atomique (inchangé), thread
   d'exécution dédié à la voie exécutant `run_command` (inchangé dans son
   contrat), `ExecEvent` enrichis de la voie.
5. À la fin : `.exit` écrit (inchangé), voie libérée, mutex relâchés,
   événement de fin avec voie + code.

Propriétés à garantir par tests (seams purs) :

- **Aucune famine** : une commande inéligible (mutex/CPU/affinité) ne
  bloque pas les commandes éligibles derrière elle (c'est le but), mais
  une commande éligible ne peut pas être dépassée indéfiniment par des
  commandes arrivées après elle sur la même voie libre : à voie libre
  égale, FIFO strict parmi les éligibles.
- **Ordre intra-worker** : deux commandes du même worker avec affinité de
  voie s'exécutent dans l'ordre d'arrivée (la voie est séquentielle).
  Sans affinité, aucun ordre n'est garanti entre deux commandes — les
  workers qui dépendent d'un ordre doivent utiliser `--lane` (documenté
  dans le ticket 15b).
- **Bornes** : jamais plus de N exécutions simultanées ; jamais deux
  git du même repo simultanés (tagués ou déduits du `cwd`) ; jamais deux
  `gh` simultanés ; jamais de lancement lourd ≥ 85 % CPU.
- **Rollback (amendement 5)** : un réglage `lanes = 1` (ou équivalent
  `single_queue`) ramène le planificateur au comportement séquentiel
  actuel (une voie, FIFO strict, aucun parallélisme) sans redéploiement ;
  le basculement est journalisé dans `lanes.log` et visible dans l'UI.

Le planificateur est une **fonction pure** testable :
`plan(pending: &[CommandLine], lanes: &[LaneState], cpu_pct: f32, now) ->
Vec<Assignment>` — même patron que `exec_state` (seam testé du ticket 03).
La mesure CPU est injectée (fonction `cpu_total_pct()` séparée, échantillon
`Get-Counter`/`Win32_Processor` côté Windows, fausse valeur en test).

### 3. Protocole additif (fichier, pas WebSocket)

Champs optionnels ajoutés à la ligne `commands.jsonl` :

```json
{"id":"…","ts":"…","cmd":"…","cwd":"…","lane":"Worker X","tags":["git:ytap","heavy"]}
```

- `lane` (string, optionnel) : nom du worker demandeur (affinité de
  voie). Absent = première voie libre.
- `tags` (tableau de strings, optionnel) : `git:<repo>` (mutex par repo),
  `heavy` (soumis au seuil CPU), `net` (préférence voie réseau). Tags
  inconnus ignorés (extensibilité).
- Validation : `lane` ≤ 64 caractères, sans caractère de contrôle ;
  `tags` ≤ 8 entrées, chacune ≤ 64 caractères ; au-delà → ligne invalide
  (`InvalidLine`, comme aujourd'hui pour un id refusé). Un tag mal formé
  ne doit jamais faire exécuter une commande sans son mutex : `git:` sans
  repo (ou repo vide) = ligne invalide, pas « pas de mutex ».
- **Rétrocompatibilité** : `RawCommandLine` ignore les champs inconnus →
  un exécuteur 0.5.0 lit les nouvelles lignes sans crash (il les exécute
  séquentiellement, sans mutex — acceptable en période de transition
  courte, déploiement atomique). Une ligne ancienne (sans `lane`/`tags`)
  est lue par le nouvel exécuteur avec les valeurs par défaut. Aucun
  changement serveur/WebSocket requis.

### 4. `send-command.sh` étendu (15b)

- Nouvelles options : `--lane <worker>`, `--tag <tag>` (répétable),
  `--git <repo>` (raccourci de `--tag git:<repo>`), `--heavy`,
  `--net`. Sans option : comportement actuel **strictement inchangé**
  (même payload, même polling, même lecture stable double).
- `EVE_WORKER_NAME` déjà présent dans l'environnement des workers :
  `--lane` par défaut = `$EVE_WORKER_NAME` si défini ? À confirmer
  (Questions restantes) — l'affinité automatique donne l'ordre
  intra-worker gratuitement, mais peut créer de l'attente si un worker
  enchaîne des commandes longues pendant que d'autres voies dorment.
- Les garanties durcies (id unique, append 5 essais, double lecture
  stable, timeout 600 s) sont conservées telles quelles ; seuls le
  parsing d'arguments et la construction du payload changent.

### 5. UI — cartes de voies (15c)

- La rubrique « Commandes Eve Run » affiche **une carte par voie** :
  numéro/nom de voie, worker assigné, commande en cours (tronquée,
  dépliable), durée écoulée, tags (puces `git:<repo>`, `heavy`, `net`),
  bouton **Arrêter cette voie** (remplace le `StopCurrent` global par un
  arrêt par voie ; l'arrêt global reste possible via « Tout arrêter »).
- Voie libre : carte atténuée « libre ». Voie différée CPU : mention
  « différé (CPU 92 %) » sur la commande en attente concernée.
- L'historique (10 dernières commandes) reste par id, inchangé, avec la
  voie en méta (« voie 2 · code 0 · 14:03 »).
- `ExecStatus::Running` devient un état multi-voies : soit
  `Running { lanes: Vec<LaneStatus> }`, soit un nouvel événement
  `Lanes(Vec<LaneStatus>)` à côté de `Status` (préféré : `Status` garde
  ses variantes globales Ready/PausedEveRun/HeldByOther/Disabled ;
  `Running` disparaît au profit de l'état de voies — migration interne à
  l'app, aucun protocole externe). Le badge d'activité de la barre
  supérieure reflète « N voies actives ».
- Accessibilité : mêmes tokens v5 (contrastes ≥ 3:1 non-textuel, focus
  2 px), reduced-motion respecté (durées mises à jour à 1 s, pas
  d'animation nouvelle). Diagnostic UI relancé au merge (règle vagues).

### 6. Hygiène, terminaison, reprise

- **Terminaison d'une voie** : identique à aujourd'hui par commande —
  `kill_tree` (`taskkill /T /F`, repli kill direct), code 130 si arrêt
  demandé. L'arrêt est **par voie** : tuer la voie 1 ne touche pas les
  voies 0 et 2 (arbres de processus disjoints, un PowerShell par
  commande).
- **Fermeture de l'app / désactivation** : les commandes en cours sont
  tuées par arbre (comportement à expliciter : aujourd'hui la fermeture
  tue le thread exécuteur ; en multi-voies, chaque voie doit recevoir
  l'ordre d'arrêt et écrire son `.exit` 130 avant la sortie du processus,
  ou laisser un claim orphelin proprement libérable au redémarrage —
  choix à trancher en 15a, testé).
- **Crash d'une voie** (thread paniqué, PowerShell mort sans `.exit`) :
  le planificateur détecte une voie « en cours » dont le thread est
  terminé sans `.exit` → écrit `.exit` 1 avec note « voie interrompue »,
  libère la voie et ses mutex. Une voie ne peut pas rester occupée
  fantôme.
- **Reprise au démarrage** : `startup_index` devient « reconstruction de
  la file » : toutes les lignes sans `.exit` et non expirées redeviennent
  en attente (plus seulement à partir de la première) ; claims orphelins
  libérés comme aujourd'hui (propriétaire mort) ; une commande dont le
  claim appartient à un pid vivant n'est pas reprise (autre instance).
  Aucune commande terminée n'est rejouée (`.exit` présent = traitée).
- **Verrou d'exécuteur** : inchangé — un seul processus planifie. Le
  multi-voies est intra-processus ; deux instances Eve Console ne
  planifient jamais en même temps (`HeldByOther` inchangé).
- **Détection eve-run** : inchangée, fail-closed, revérifiée avant
  chaque lancement (pas seulement à chaque tour) — si le terminal
  eve-run réapparaît, les lancements cessent ; les commandes en cours se
  terminent (pas de kill sauvage), puis pause.

### 7. Journalisation

Chaque décision du planificateur est journalisée dans les notes
d'exécuteur (visibles UI) et, pour les preuves, dans un fichier
`results\lanes.log` (append, horodaté) : assignations (id → voie, raison),
différés CPU (id, CPU mesuré), attentes mutex (id, repo, id bloquant),
fins (id, voie, code, durée). C'est la pièce de preuve des critères 2 et 3.

**Amendement 2 — `.meta` par commande** : à côté de `results\<id>.txt` et
`results\<id>.exit`, l'exécuteur écrit `results\<id>.meta` (JSON) :
`enqueue_ts` (ligne vue dans la file), `start_ts` (début d'exécution),
`end_ts`, `lane` (voie assignée), `repo` (tag ou repo déduit du `cwd`),
`queue_depth` (profondeur de file à l'enqueue). Le `.meta` de base
(enqueue/start/end/profondeur) arrive avec le préalable 15a0 ; le champ
voie est rempli par 15a. Les latences des critères 0 et 7 se mesurent sur
`.meta`, pas au chronomètre manuel.

## Critères d'acceptation mesurables

0. **Préalable bloquant — prise en charge événementielle + `.meta`**
   (amendements 1 et 2, ticket 15a0) : append d'une commande →
   `start_ts − enqueue_ts` ≤ 1 s mesuré dans `results\<id>.meta`, sans
   boucle de polling de prise en charge (watcher `notify` ; repli polling
   seulement en secours documenté). Le `.meta` contient enqueue/start/
   end/profondeur pour chaque commande. **Aucun ticket voies ne démarre
   avant ce critère vert.**
1. **Parallélisme réel** : 3 commandes `Start-Sleep -Seconds 20` lancées
   quasi simultanément (3 voies) : durée totale murale ≤ 30 s (20 s +
   latences de prise en charge), contre ≈ 60 s en séquentiel. Sorties et
   codes vérifiés id par id dans `results\` (3 `.exit` = 0, 3 `.txt`
   distincts et corrects). Chronométrage joint au rapport.
2. **Mutex git par repo** : deux commandes taguées `git:repoA` lancées
   ensemble (sleep 10 s chacune) : la seconde démarre après la fin de la
   première (horodatages `lanes.log`/`.meta` : début B ≥ fin A). Une
   commande `git:repoA` + une `git:repoB` : chevauchement prouvé
   (début B < fin A). **Git non tagué (amendement 3)** : deux commandes
   git sans tag, même `cwd` repo → sérialisées de la même façon ; deux
   `cwd` de repos distincts → parallèles. **`gh` (amendement 4)** : deux
   commandes `gh` simultanées ne se chevauchent jamais (début B ≥ fin A
   dans `.meta`).
3. **Seuil CPU** : sous charge ≥ 85 % (charge synthétique contrôlée), une
   commande `heavy` est différée puis lancée quand le CPU retombe ;
   `lanes.log` montre le différé (CPU mesuré) et la reprise. Une commande
   légère lancée pendant le différé part sans attendre. Aucune commande
   en cours n'est interrompue par le seuil.
4. **Hygiène** : après la rafale du critère 1, 0 processus orphelin
   (cmd/powershell sans parent vivant), 0 CloseWait ancien sur le port
   22, `results\` cohérent id par id (chaque id envoyé a exactement un
   `.txt` + un `.exit`, aucun `.claim` résiduel d'une commande terminée).
5. **UI** : capture montrant les cartes de voies pendant une rafale
   (3 voies occupées, commandes et workers identifiables), puis après
   (voies libres) ; arrêt d'une voie depuis l'UI prouvé (code 130 sur
   cette voie, les autres intactes).
6. **Rétrocompatibilité** : (a) `send-command.sh` sans `--lane` : payload
   et comportement inchangés, commande exécutée sur première voie libre ;
   (b) une ligne `commands.jsonl` ancienne (sans `lane`/`tags`) est
   exécutée normalement ; (c) une ligne nouvelle (avec `lane`/`tags`)
   relue par l'exécuteur 0.5.0 ne crashe pas (test de parsing : champs
   ignorés) ; (d) les suites de tests existantes (app, common, serveur,
   bridge) restent vertes, tests exécuteur existants inchangés ou adaptés
   sans perte de couverture.
7. **Latence** : en régime libre (voie disponible, CPU < 85 %), la prise
   en charge d'une commande (`start_ts − enqueue_ts` dans `.meta`) est
   ≤ 1 s par le chemin événementiel (amendement 1) — contre 4,88 s
   mesurées en polling ; le gain du critère 1 vient du parallélisme, pas
   d'un polling plus agressif.
8. **Reprise** : app tuée pendant une commande longue (voie occupée),
   relancée : la commande interrompue n'est pas rejouée si son `.exit`
   existe, sinon elle est reprise ou marquée interrompue proprement
   (comportement du §6), les autres voies repartent ; aucun doublon
   d'exécution (un seul `.exit` par id).
9. **Rollback file unique (amendement 5)** : bascule du réglage
   `lanes = 1`/`single_queue` sans redéploiement → comportement
   séquentiel identique à l'actuel (FIFO strict, une commande à la
   fois, prouvé par la rafale du critère 1 revenant à ≈ 60 s) ;
   retour à N voies par le même réglage ; bascules journalisées dans
   `lanes.log`.
10. **`.meta` complet (amendement 2)** : chaque commande terminée a un
    `results\<id>.meta` avec enqueue/start/end/voie/repo/profondeur
    cohérents avec `.txt`/`.exit` (même id, end ≥ start ≥ enqueue,
    voie dans 0..N-1) ; échantillon joint au rapport de livraison.

## Risques

- **Ordre d'exécution** : le parallélisme casse l'ordre global implicite
  actuel. Mitigation : affinité de voie par worker (ordre intra-worker
  garanti), documentation 15b (« dépendance d'ordre = même `--lane` ou
  enchaînement par l'appelant »). Risque résiduel : un script qui suppose
  « ma commande précédente Eve Run est terminée » sans attendre son
  `.exit` — `send-command.sh` attend toujours son propre résultat, donc
  le risque est limité aux émetteurs qui n'attendent pas (aucun connu).
- **Mutex git contourné** : une commande git sans tag `git:<repo>` peut
  entrer en collision avec une commande taguée du même repo. Mitigation
  **tranchée par l'amendement 3** : sérialisation par repo déduit du
  `cwd` dans le planificateur (détection automatique, fonction pure
  testée) ; le tag explicite reste un raccourci, pas une condition de
  sécurité. Risque résiduel : une commande git lancée depuis un `cwd`
  hors repo avec `git -C <autre>` — couvert par le tag explicite
  `--git` dans les briefs workers pour ce cas.
- **CPU** : 3 voies × builds lourds peuvent saturer malgré le seuil de
  lancement (le seuil ne borne que les démarrages). Mitigation : seuil
  85 % au lancement + défaut 3 voies ; le seuil est un seuil de
  lancement, pas un plafond (règle validée) — assumé.
- **Famine / équité** : un worker bavard pourrait occuper les voies.
  Mitigation : FIFO parmi les éligibles + affinité ; pas de priorité
  inter-workers en v1 (à réévaluer si observé).
- **Complexité du planificateur** : c'est le cœur du risque. Mitigation :
  fonction pure `plan()` testée exhaustivement avant intégration
  (tests d'abord 15a), bornes explicites, journal `lanes.log`.
- **Fenêtres PowerShell** : les voies restent `CREATE_NO_WINDOW`
  (invisibles), la visibilité passe par les cartes UI — conforme à
  l'actuel. Si l'utilisateur veut voir les fenêtres, c'est un choix
  explicite (Questions restantes), pas un défaut.
- **Transition** : pendant le déploiement, un ancien `send-command.sh`
  (sans `--lane`) et le nouvel exécuteur cohabitent sans risque
  (rétrocompatibilité par champs additifs). L'inverse (nouveau
  `send-command.sh`, ancien exécuteur) fonctionne aussi (champs ignorés)
  mais sans mutex — déployer l'exécuteur d'abord.

## Questions restantes (défauts proposés appliqués sauf contre-ordre)

La question de l'option est **tranchée** : A amendée, verrouillée le
21/12/2026 à 11:00 (voir § Options comparées). Les questions ci-dessous
ne bloquent plus la spec : le défaut proposé s'applique, l'utilisateur peut le
corriger avant le démarrage de 15a.

1. ~~**Option** : A, B ou C ?~~ **Tranchée : A amendée** (11:00).
2. **Nombre de voies par défaut** : 3 proposé (borne 1..=8). Plus ? Moins ?
3. **Voie réseau prioritaire** : réserver la voie 0 aux commandes `net`
   (gh/merges/releases) pour qu'elles ne fassent jamais la queue derrière
   un build ? Ou voies toutes équivalentes ?
4. **Affinité par défaut** : `--lane` automatique depuis
   `EVE_WORKER_NAME` (ordre intra-worker gratuit, risque d'attente si un
   worker enchaîne du long) ou affinité seulement explicite ?
5. **Heuristique « heavy »** : tag explicite seul, ou détection
   automatique (mots-clés `cargo build/test`, `uv run pytest`, `npm`,
   `Start-Sleep`…) ? (Mutex git : **tranché par l'amendement 3** —
   détection automatique depuis `cmd`+`cwd`, sérialisation par repo
   déduit ; `gh` sous mutex, amendement 4.)
6. **Visibilité des fenêtres** : voies invisibles + cartes UI (proposé,
   comme aujourd'hui) ou fenêtres PowerShell visibles par voie ?
7. **Fermeture de l'app avec voies occupées** : tuer les arbres et
   écrire `.exit` 130, ou laisser finir en arrière-plan (l'app fermée ne
   peut plus écrire les `.exit` — donc kill + 130 proposé) ?

## Hors périmètre

- Aucun changement au serveur eve-chat-v2 / protocole WebSocket.
- Aucun changement au contrat `results\<id>.txt/.exit`, au claim, au
  verrou d'exécuteur, à l'expiration 600 s, à la détection eve-run.
- SSH parallèle inchangé (le local reste en SSH ; les voies ne concernent
  que la session interactive).
- Pas de priorités inter-workers, pas de préemption, pas de file
  persistante nouvelle (la file reste `commands.jsonl`).
- Pas d'implémentation avant la livraison 0.5.0 (T14) ; base de départ
  = `main` après le merge de `integration/ui-v5` ; choix acté le
  21/12/2026 à 11:00 (A amendée) ; préalable événementiel (15a0) avant
  tout ticket voies.
