# Bascules 5.2/5.3, 6.3, 7.3, 8.1/8.2 - manifeste pret (Dave ID 4, 25/12/2026)

Statut honnete : **aucune bascule prod appliquee dans ce chantier**.
Prod = v5 intacte (executor Eve Run, chat, write-queue, relay PTY).
Core = shadow. Go Mathieux 25/12 15:57 recu, mais chaque bascule
irreversible exige rollback prouve avant, et les blocages ci-dessous
sont reels : les forcer casserait la prod ou le canal PC unique.
Porte codee et testee : `src/bascule.rs` (`eve-core bascule check`,
`apply` refuse exit 2). Exercice rollback shadow :
`scripts/bascules-manifest.ps1 -RehearseRollback`.
Disjoint : service etape 9 = Otto, agents = Kevin, non touches ici.

## 5.2 Chat double ecriture + pieces jointes API

- Existant prouve : import v5 idempotent, reconciliation double
  ecriture (v5 source prod, dashboard shadow Core), pieces jointes
  API (upload/meta/binaire, 5 max, 5 Mio, types allowlist, 422 id
  inconnu), inbox durable agent VM + hook reveil anti-doublon.
- Porte : prete avec go + rollback rejoue + prod saine.
- Non applique : basculer la source chat prod exige fenetre
  d observation double ecriture mesuree (comptages/hash avant-apres,
  zero perte/doublon reconnexion) coordonnee avec le service etape 9.
- Rollback : arret double ecriture, v5 source unique, export Core
  deduplique par id avant reimport eventuel.

## 5.3 Clients Dashboard / terminal / iPhone

- Existant : Dashboard CoreChat meme protocole WSS, terminal v5
  lisible, iPhone lecture seule codee (scopes reduits, 403 meme si
  scope fuit, token jamais en chat/URL cote code).
- Bloque : appairage iPhone = geste de Mathieux sur son appareil,
  non faisable sans lui, jamais simule. Partiel prouve donc.
- Rollback : clients rebascule v5/relay, acces iPhone Core revoque
  sans toucher v5.

## 6.3 Retrait write-queue

- Existant : panel API Core/agent VM (allowlist, CAS sha256, .bak,
  journal, conflit provoque), write-queue v5 fallback intacte.
- Non applique : retrait effectif seulement apres preuve panel en
  conditions reelles repetees + rollback fichier teste de bout en
  bout (copie datee, restauration, bridge relance). Manifeste pret.
- Rollback : restaurer write-queue depuis copie datee, relancer le
  bridge, panel Core reste en lecture.

## 7.3 Bascule exclusive Eve Run v5 vers Core - PRUDENCE MAX

- Existant : executor Core shadow complet (voies, mutex repo/gh,
  porte CPU, timeouts, redaction, idempotence), pont session,
  `run-bascule-prep.ps1` rollback shadow rejoue.
- STOP volontaire : Eve Run est le canal PC unique de Mathieux
  (send-command). send-command client Core + retour v5 prouve en
  conditions reelles ne sont pas encore demontres de bout en bout ;
  forcer risquerait de perdre le canal. Escalade Adam avec ce
  manifeste, aucun forcage.
- Rollback prevu : verrou retire, send-command repointe file v5
  commands.jsonl, executor v5 reprend seul, aucun double executor.

## 8.1 PTY VM agent unique, suppression relay

- Existant : PTY VM dans agent unique Core (canal pty, scrollback,
  rattachement meme pid, slow_consumer), Dashboard CorePty.
- Non applique : relay 8767/8768 reste fallback prod affiche dans
  le Dashboard ; le supprimer avant PTY Core prod observe retire le
  filet. Relance relay a prouver avant suppression.
- Rollback : relancer eve-pty-relay, onglet relay Dashboard,
  sessions Core fermees proprement, zero orphelin.

## 8.2 PTY PC ConPTY

- Existant : reponse typee not_implemented, bornes resize/scrollback
  du canal pty deja codees cote VM.
- Bloque : pont session actuel = dispatch fichiers, pas flux
  interactif ; ConPTY exige chantier dedie (spawn ConPTY, resize,
  scrollback, kill arbre, zero orphelin) dans le pont session.
- Rollback prevu : fermer sessions ConPTY Core, PTY VM/relay inchanges.

## Ordre de bascule recommande (jour du geste supervise)

1. Service etape 9 (Otto) stable + observation coexistence.
2. 5.2 double ecriture mesuree puis source Core, rollback pret.
3. 5.3 Dashboard/terminal Core, iPhone apres appairage Mathieux.
4. 6.3 retrait write-queue apres rollback fichier teste.
5. 8.1 suppression relay apres PTY Core prod observe.
6. 7.3 en dernier, verrou exclusif, send-command client Core avec
   retour v5 prouve avant, fenetre supervisee.
7. 8.2 chantier ConPTY dedie, independant.

## Avance Adam ID 11 - 25/12/2026 (sous Bob ID 1)

Aucune bascule prod appliquee. Ordre dependances respecte :
5.2 -> 6.3 -> 8.1 -> 7.3 (dernier, canal PC unique) -> 8.2
(independant, bloque). 5.3 iPhone hors perimetre (Jorge ID 9).
Etape 9 service (Otto ID 10) encore en cours : dependance amont
non stable, donc aucun geste irreversible.

Preuves PC via Eve Run lane Adam, fenetre minimisée, 25/12 :
- Tests : bascule 7/7, chat_integration 2/2, panel 1/1,
  pty 4/4, run 1/1 (15/15, exit 0).
- Rollback shadow rejoue : bascules-manifest -RehearseRollback
  et run-bascule-prep -RehearseRollback, exit 0/0, v5 pid 8684
  inchange, Core pid 21172, relay pid 28848, ports
  2027/8765/8766/8767/8768 en ecoute, bridge_online True.
- 5.2 lecture seule : chat source ProgramData 697 lignes
  sha256[0:12]=549CF0440E5E, ancien Public 310 lignes
  sha256[0:12]=729FF03862E1. Double ecriture mesuree en prod
  et bascule source : NON faites, restent a observer.
- 6.3 restauration fichier rejouee en temp : copie datee,
  suppression, restauration, hash egal True, temp nettoye.
  Retrait write-queue prod et relance bridge : NON faits.
- 8.1 relay vivant pid 28848, 8767/8768 True, Core 2027 True.
  Relance relay apres arret et suppression : NON prouvees,
  relay conserve comme filet.
- 7.3 STOP maintenu : send-command client Core + retour v5
  bout-en-bout NON prouves. v5 reste executor prod unique.
- 8.2 bloque : ConPTY non branche, target pc = not_implemented
  (test negatifs pty vert), chantier dedie requis.

Restants par point : 5.2 fenetre observation double ecriture
mesuree puis bascule source ; 6.3 preuve panel reelle repetee
+ retrait write-queue + rollback bridge ; 8.1 PTY Core prod
observe + relance relay prouvee avant suppression ; 7.3 client
Core send-command + retour v5 prouve en fenetre supervisee ;
8.2 implementation ConPTY pont session.
## Reprise Adam ID 11 - 25/12/2026 17:09 (sous Bob ID 1)

Contexte : service EveCore installe arrete (Stopped, Manual),
9.2 coexistence Otto ID 10 en cours en parallele, NON prouvee.
Donc AUCUNE bascule prod, ordre manifeste seulement :
service stable -> 5.2 -> 5.3 -> 6.3 -> 8.1 -> 7.3 dernier
-> 8.2 dedie. Preuves shadow uniquement, Eve Run lane Adam.

- Tests rerun worktree bascules-core (39de924 + fix doc clippy) :
  bascule 7/7, chat_integration 2/2, pty_integration 4/4,
  run_integration 1/1 exit 0. panel_integration : 1er rerun
  groupe FAILED (13.21s, charge parallele Otto), rerun isole
  1/1 en 0.36s exit 0. Total isole 15/15, flake panel note.
- Clippy --all-targets -D warnings : d abord exit 101, 1 lint
  doc_lazy_continuation bascule.rs:61 ; fix doc minimal
  (reformulation, aucun comportement), clippy exit 0,
  bascule 7/7 re-vert.
- Porte bascule : check exit 0, 6 points ready=false
  fail-closed ; apply refuse exit 2, prod v5 inchangee.
- 5.2 partiel : chat ProgramData 697 lignes sha12=549CF0440E5E,
  Public 310 lignes sha12=729FF03862E1, inchanges vs avance
  precedente. Observation double ecriture mesuree et bascule
  source : NON faites, bloquees par 9.2 non prouvee.
- 5.3 bloque/partiel : appairage iPhone geste Mathieux,
  hors perimetre Adam (Jorge ID 9), jamais simule.
- 6.3 partiel shadow : write-queue simulee temp (3 fichiers),
  copie datee .bak, retrait, restauration, hash egal True,
  temp nettoye. Panel 1/1 isole. Retrait write-queue prod et
  relance bridge prod : NON faits.
- 8.1 partiel shadow : relance relay prouvee en shadow ports
  alternatifs 18767/18768 (token factice temp, jamais le
  secret prod), listen True/True, arret propre, aucun
  orphelin, relay prod pid 28848 inchange, 8767/8768 True.
  Suppression relay prod : NON faite, filet conserve.
- 7.3 STOP maintenu, dernier : rollback verrou shadow rejoue
  2/2 exit 0 (bascules-manifest + run-bascule-prep), v5 pid
  8684 inchange, bridge_online True, ports 2027/8765/8766/
  8767/8768 True. Client Core send-command absent du code
  (grep : doc seulement) : retour v5 reel apres executor
  Core NON prouvable sans toucher prod. Aucun forcage.
- 8.2 bloque : ConPTY non branche, not_implemented, chantier
  dedie requis, independant.
- Service : EveCore Stopped/Manual verifie, non demarre ici.
  Core shadow pid observe 28184 puis 26672 (coexistence 9.2
  Otto en parallele, pas un geste Adam) ; v5 8684 et relay
  28848 inchanges sur toute la reprise.

Restants inchanges : 9.2 prouvee d abord, puis 5.2 observation
mesuree, 5.3 appairage, 6.3 panel reel repete + retrait,
8.1 PTY Core prod observe avant suppression relay, 7.3 client
Core + retour v5 en fenetre supervisee, 8.2 ConPTY dedie.
## Reprise Adam ID 11 - 25/12/2026 18:24 (sous Bob ID 1)

Contexte recu : 9.2 UAC coexistence code 0, service arrete restaure,
shadow 2027/v5 intacts, HEAD mix 98fad4f. Puis priorite absolue
iPhone unauthorized (fix Sara/Jade) : bascules prod/shadow touchant
Core 2027 SUSPENDUES, aucun redeploiement Core, aucun changement
token/scope. Preparation isolee seulement, ordre manifeste respecte,
7.3 dernier, aucune prod, 9.3 non touche.

- 5.2 partiel inchange : aucun nouveau geste (suspension 2027).
  Reste : fenetre observation double ecriture mesuree puis bascule
  source, rollback pret, apres fix iPhone + service stable.
- 6.3 partiel inchange : aucun nouveau geste. Reste : panel reel
  repete + retrait write-queue + rollback bridge, apres 5.2/5.3.
- 8.1 partiel inchange : relay prod conserve, aucun nouveau geste.
  Reste : PTY Core prod observe avant suppression relay, apres 6.3.
- 7.3 STOP prod maintenu, dernier, mais client isole PROUVE :
  `src/run_client.rs` + CLI `eve-core run-client --isolated`.
  Defaut route v5, Core loopback HTTP port explicite hors 2027
  seulement (2027/non-loopback/https refuses), rollback_to_v5
  idempotent, champs v5 null omis, delai borne timeout_s+60.
  Preuves PC Eve Run lane Adam : rouge E0432 d abord, puis
  run_client_integration 1/1 (Core ephemere port 0 jamais 2027,
  echo finished exit 0, aucune commande v5 pendant phase Core,
  rollback x2, retour v5 file temp 1 commande exit 0), unit
  run_client 2/2, bascule 7/7, clippy --all-targets -D warnings
  exit 0, fmt --check exit 0, CLI sans --isolated exit 2 et base
  127.0.0.1:2027 exit 2 sans connexion.
  Revues Adam 3 lentilles (profondeur 2, pas de workers) :
  Standards PASS apres fix champs null/delai, Spec PASS isole
  (prod volontairement non cablee), Ponytail PASS (reutilise
  cli::request_with_token, aucun nouveau transport).
  Reste 7.3 prod : cablage send-command reel + retour v5 en
  fenetre supervisee apres 8.1, fallback prod NON prouve,
  porte bascule reste fermee, aucun forcage du canal PC unique.

## Reprise Adam ID 11 - 25/12/2026 19:20 (sous Bob ID 1)

Contexte recu : Mathieux autorise bascule prod + retrait v5 SI tout
prouve, suppression directe en cas de doute = garee. Feu Bob
migration verte requis avant toute suppression v5. Fenetre prod
NON sure a 19:20 : Otto ID10 bascule service EveCore prod en cours
(arret shadow annonce), Tim ID6 integration ConPTY 8.2 dans
feat/mix-tauri-console b84c4d2 tests en cours. Donc AUCUN geste
prod Adam, aucun toucher Core 2027/v5/relay, preuves isolees
worktree ticket/bascules-core seulement, ordre 5.2 -> 6.3 -> 8.1
-> 7.3 dernier respecte.

- Tests isoles rerun 19dd31e : bascule+run_client unit 8/8,
  chat_integration 2/2, panel_integration 1/1, pty_integration
  4/4, run_integration 1/1, run_client_integration 1/1, exit 0.
  cargo fmt --check exit 0.
- Porte : bascule check --go --rollback-rehearsed --prod-safe
  exit 0 : 5.2 ready=true ; 6.3/7.3/8.1 ready=false blocker
  fallback_non_prouve_en_conditions_reelles ; 5.3 appairage
  iPhone (hors perimetre) ; 8.2 conpty_non_branche dans CETTE
  branche (ConPTY Jorge integre par Tim dans feat, pas ici).
  bascule apply refuse exit 2, prod inchangee.
- Rollback shadow rejoue x2 exit 0 : bascules-manifest
  -RehearseRollback (temp) + run-bascule-prep -RehearseRollback
  -DataDir temp isole (pas le shadow Otto), temp nettoye.
  v5 pid 8684, Core pid 20136, relay pid 28848 inchanges,
  ports 2027/8765/8766/8767/8768 en ecoute.
- 5.2 partiel : chat ProgramData 697 lignes sha12=549CF0440E5E,
  Public 310 lignes sha12=729FF03862E1, inchanges. Observation
  double ecriture mesuree prod + bascule source : NON faites,
  attendent service Otto stable + fenetre sure + feu Bob.
- 6.3 partiel : panel 1/1 isole, rollback fichier shadow deja
  prouve (17:09). Panel reel repete + retrait write-queue prod
  + rollback bridge : NON faits, fallback reel non prouve.
- 8.1 partiel : pty 4/4, relay prod 28848 conserve, relance
  shadow deja prouvee (17:09). PTY Core prod observe +
  suppression relay : NON faits, doute = gare.
- 7.3 STOP prod dernier : run_client isole 1/1 + retour v5 temp
  prouves (18:24, rerun vert), cablage send-command reel +
  retour v5 fenetre supervisee : NON faits, canal PC unique.
- Integration feat : ticket = 8 fichiers (bascule.rs, lib.rs,
  main.rs, run_client.rs, run_client_integration.rs, manifeste,
  bascules-manifest.ps1, plan). merge-tree vs feat b84c4d2 :
  conflit plan seul, lib.rs/main.rs auto-merge OK. Merge a faire
  par/avec Tim ID6 (coordination fichiers, plan lignes Tim/Jorge/
  Adam conservees), pas pendant ses tests feat. Aucun merge/
  push main/tag/secret, v5 non supprimee.

Restants prod dans l ordre, apres Otto service stable + Tim feat
vert + feu Bob migration verte : 5.2 observation mesuree puis
source Core ; 6.3 panel reel repete puis retrait write-queue ;
8.1 PTY Core prod observe puis suppression relay ; 7.3 dernier
send-command client Core + retour v5 prouve en fenetre
supervisee ; retrait v5 seulement ensuite, doute = gare.

## Reprise Adam ID 11 - 25/12/2026 19:30 (sous Bob ID 1, shadow sans UAC)

Contexte : Otto ID 10 bloque UAC (bascule service prod preparee
0388cc1, NON basculee), Tim ID 6 integration en cours. Aucune
bascule prod, aucune suppression v5, aucun merge/push main/tag,
aucun secret lu. Service EveCore Stopped/Manual, Core shadow
pid 27904 port 2027, v5 pid 8684, relay pid 28848, bridge
session pid 29788 observes pendant la reprise. Preuves isolees
Core ephemere port 0 (jamais 2027) + observation lecture seule
du shadow reel.

Nouveau code ticket (fichiers disjoints, pret integration Tim) :
- `eve-core/tests/shadow_migration_integration.rs` (5 tests) :
  panel CAS repete x3 sans write-queue creee (journal + backups
  verifies, health fallback_conserve), chat bridge inbox
  durable + wake + replay dedup + reponse outbox agent-vm sans
  v5 (fichier v5 inchange), 5.2 double ecriture observation
  reconciliation x3 (4 messages, ids uniques, zero perte),
  8.1 PTY Core observe open/input/scrollback/health sans relay
  (relay_fallback conserve), 7.3 client Core shadow echo puis
  retour v5 temp (aucune commande v5 pendant phase Core, 1
  commande apres retour). Fixture compteur atomique : collision
  dossier temp entre tests paralleles prouvee puis corrigee.
- `eve-core/scripts/send-command-core-shadow.sh` : cablage
  send-command shadow, defaut v5 fail-closed, route
  core-shadow explicite loopback hors 2027 seulement, route
  prod refusee exit 2, retour v5 = relance sans la variable.
- `eve-core/scripts/tests-send-command-core-shadow.sh` :
  self-test faux binaires, aucun reseau/secret.

Preuves PC Eve Run lane Adam 25/12 19:39-19:42 :
- shadow_migration 5/5, repete x3 (5/5 a chaque run) apres fix
  fixture ; voisins panel 1/1, chat 2/2, pty 4/4, run_client
  1/1 ; unit bascule+run_client 9/9.
- clippy --all-targets -D warnings exit 0 (apres fix doc
  header), cargo fmt --check exit 0.
- script self-test Git Bash PC : 7/7 ok (defaut v5, retour v5,
  core-shadow isole, 2027 refuse, non-loopback refuse, prod
  refusee, sans config refuse).
- porte bascule check --go --rollback-rehearsed --prod-safe :
  5.2 ready=true, 6.3/7.3/8.1 fallback reel non prouve,
  5.3 appairage, 8.2 conpty absent de cette branche ;
  apply refuse exit 2, prod v5 inchangee.

Observation 5.2 shadow reel (lecture seule, hash/comptages) :
chat ProgramData data 697 lignes sha12=549CF0440E5E, ancien
Public 310 lignes sha12=729FF03862E1, inchanges vs 17:09/19:20.
Aucune ecriture prod, bascule source NON faite.

Restants prod inchanges, ordre manifeste : Otto service stable
(UAC Mathieux) + feu Bob, puis 5.2 source Core, 6.3 retrait
write-queue, 8.1 suppression relay, 7.3 dernier cablage
send-command prod + retour v5 supervise, retrait v5 ensuite.
Doute = gare. Integration Tim : nouveaux fichiers disjoints,
conflit attendu plan/manifeste seulement.
