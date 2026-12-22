# T17 - Push instantané du statut (bridge VM)

Branche : `docs/t17-push-statut` pour le présent ticket (documentation
seulement) ; l'implémentation vit dans le bridge VM
(`~/workspace/eve-chat-v2/bridge`, source de production), pas dans ce
repo. **Demandé par l'utilisateur le 21/12/2026 à 12:35 : « Push instantané
mais garde le cron en filet de sécurité ».**

## Objectif

Remplacer le tick statut de 5 s du bridge VM par une surveillance
événementielle du fichier `status-source.json` : à chaque changement,
le frame `{"type":"status"}` part immédiatement vers le serveur
(délai cible < 1 s), au lieu d'attendre le prochain tick. Le tick de
5 s devient le repli automatique si la surveillance échoue.

Contexte mesuré : le fichier est écrit atomiquement (tmp + rename,
flock) par `eve-ssh.sh` et `status-agent.sh`. Le serveur PC et l'app
ne changent pas : le frame poussé est exactement celui du tick actuel
(même sérialisation, aucun changement de protocole).

## Périmètre

- **Bridge VM uniquement** : `src/main.rs` (boucle statut) + module de
  surveillance dédié + tests. `system.rs` (tick 3 s, T10) et `info.rs`
  (tick 30 s, T12) ne changent pas.
- **Cron `resync-sous-agents` (5 min) conservé** comme filet de
  sécurité, à la demande explicite de l'utilisateur : il rattrape tout
  écart éventuel entre le registre et le fichier, indépendamment du
  push.
- Le daemon de production n'est redémarré que par Eve, une fois le
  binaire annoncé prêt (tests verts, release construite). La preuve
  live (agent test inscrit, délai d'apparition mesuré côté PC) se fait
  après ce redémarrage.

## Critères d'acceptation

1. Modification de `status-source.json` → frame status poussé en
   moins de 1 s.
2. Coalescence : des écritures rapprochées (< 200 ms) produisent un
   seul push (pas de boucle d'envoi).
3. Repli journalisé : si la surveillance échoue (fichier ou répertoire
   absent, erreur du mécanisme de surveillance), retour au tick 5 s,
   avec un message explicite dans le journal du daemon. Si le fichier
   réapparaît, la surveillance reprend (choix documenté dans le code).
4. Reconnexion WebSocket : un push status immédiat part à la
   (re)connexion (comportement actuel préservé).
5. Non-régression : la suite de tests existante du bridge reste verte,
   clippy à 0, `cargo build --release` OK.
6. Preuve live après redémarrage du daemon : script dédié qui inscrit
   un agent test, mesure le délai d'apparition dans `status.json`
   côté PC, retire l'agent test et affiche les horodatages ; aucun
   agent test ne reste inscrit en cas d'échec (nettoyage garanti).

## Hors périmètre

- Serveur PC, app Eve Console, protocole des frames.
- Ticks système (3 s) et info (30 s).
- Suppression ou modification du cron `resync-sous-agents`.
- T15 (Eve Run multi-voies) et T16 (services Windows), chantiers
  post-0.5.0 distincts.
