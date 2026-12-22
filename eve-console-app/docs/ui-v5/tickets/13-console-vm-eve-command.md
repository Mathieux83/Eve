# T13 — F3b : console VM (`eve_command`)

Branche : `ticket/t13-console-vm` (worktree dédié app ; serveur/bridge
coordonnés comme T10).

## Objectif

Exécuter des commandes bash non interactives sur la VM d'Eve depuis la
Console, avec timeout 30 s, sorties plafonnées, historique persistant de 20
commandes — de bout en bout app → serveur → bridge → app.

## Diagnostic / Fonction

F3b (brief 03:03). Spec : « F3b » et « Protocoles additifs » (frontière de
confiance incluse).

## Fichiers

- Bridge (VM) : `bridge/src/exec.rs` (nouveau), `src/main.rs` (réception
  `eve_command`, sérialisation, réponse)
- Serveur : `common/src/lib.rs` (`EveCommand`, `EveCommandResult`),
  `server/src/main.rs` (relais ciblé, table d'attente, historique
  `eve-commands.jsonl` rotation 20)
- App : `src/data.rs` (`parse_eve_commands`, `SourceKind::EveCommands`,
  enveloppes, `WsEvent::EveCommandResult`), `src/chat_ws.rs`
  (`ChatCmd::EveCommand`), `src/ui_eve.rs` (onglet Console VM),
  `src/ui_logic.rs` (état console pur), `src/main.rs` (watcher historique,
  câblage)

## Bloqué par / Bloque

- Bloqué par : T12 (ciblage `Fanout`, bridge/common).
- Bloque : T14.

## Tests d'abord (rouges à écrire)

Bridge :
- `eve_command_echo` : `echo ok` → exit 0, stdout « ok », durée > 0.
- `eve_command_code_echec` : `exit 3` → exit 3, stderr conservé.
- `eve_command_timeout` : commande longue avec timeout de test court →
  `error` timeout, processus tué (pas de zombie).
- `eve_command_sortie_plafonnee` : sortie > plafonds → tronquée sur
  frontière de caractère, `truncated: true`.
- `eve_command_serialise` : deux commandes concurrentes s'exécutent en
  série, résultats corrélés par id.

Serveur/common :
- `enveloppes_eve_command_roundtrip`.
- `historique_commandes_rotation_20` : 25 résultats → 20 lignes, les plus
  récentes, `cmd` retrouvé par id.
- `relais_resultat_vers_clients` : un `eve_command` émis par un rôle bridge
  est ignoré (frontière de confiance).

App :
- `parse_eve_commands_historique` : dernières 20, lignes invalides ignorées.
- `etat_console_execution` : transitions idle → running → done/failed/
  timeout (35 s sans réponse = erreur explicite).

## Critères d'acceptation

- `echo` de bout en bout depuis l'app : badge « Succès · code 0 », stdout
  affiché, durée en ms/s.
- Échec (`false`, `exit 3`) : badge « Échec · code N », stderr distinct.
- Timeout : `sleep 60` → arrêt à 30 s, badge Timeout, aucun processus
  résiduel sur la VM.
- Sortie massive : plafonds 16 Kio/4 Kio respectés, mention de troncature,
  boutons Copier fonctionnels.
- Historique : 20 dernières persistées dans `eve-commands.jsonl`,
  retrouvées après redémarrage de l'app, dépliables.
- Bouton Exécuter désactivé si commande vide ou exécution en cours ;
  Entrée = exécuter.
- Rétrocompatibilité : ancienne app/serveur = aucun crash (types ignorés).

## Preuves attendues

- `cargo test` verts : app, common, serveur, bridge.
- Captures : echo, échec, timeout, historique déplié.
- Vérification VM post-timeout (aucun processus résiduel) jointe au rapport.
- Revue deux axes PASS/PASS, merge, diagnostic UI du merge.
