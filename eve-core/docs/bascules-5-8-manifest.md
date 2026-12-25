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