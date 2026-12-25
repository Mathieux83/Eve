# Eve Chat

Système de chat terminal et relais temps réel entre l'utilisateur et Eve. Le serveur tourne sur le PC Windows, le client TUI s'affiche dans un terminal, et le bridge d'Eve se connecte depuis sa VM. Le même canal transporte aussi les snapshots de supervision et les relais contrôlés utilisés par Eve Console.

## Composants

Le workspace Cargo contient quatre crates :

| Crate | Rôle |
|---|---|
| `common` (`eve-chat-common`) | protocole partagé : messages, enveloppes WebSocket, chemins runtime et lecture du token d'authentification |
| `server` (`eve-chat-server`) | serveur WebSocket : authentification, rôles, historique, présence, rediffusion et persistance des snapshots |
| `client` (`eve-chat`) | client terminal ratatui/crossterm : conversation colorée, présence, indicateur d'écriture et reconnexion automatique |
| `console` (`eve-console`) | petit serveur HTTP de statut en lecture seule, protégé par le même token runtime |

## Fonctionnement

1. Le serveur écoute les connexions WebSocket sur le port **8765** de l'adresse privée configurée pour le PC.
2. Chaque connexion s'authentifie avec le token runtime et annonce un rôle : `client` pour l'utilisateur et ses applications locales, `bridge` pour Eve.
3. Le serveur attribue l'expéditeur d'après le rôle authentifié, jamais d'après le contenu déclaré par l'émetteur.
4. Les messages de chat sont persistés dans `chat.jsonl`, puis rediffusés aux autres pairs connectés. À la connexion, le client reçoit l'historique récent, la présence et les indicateurs d'écriture.
5. Le bridge publie les snapshots de statut, système et informations Eve ; le serveur les persiste atomiquement dans le dossier runtime pour Eve Console.
6. Les demandes sensibles (`eve_file_write`, `eve_command`) ne sont relayées que depuis le rôle client vers les bridges. Les résultats ne reviennent que depuis le rôle bridge vers la connexion émettrice.

## Relais `eve_command`

`eve_command` permet à Eve Console de demander l'exécution d'une commande bash non interactive sur la VM d'Eve :

- le serveur suit chaque demande par identifiant et refuse les doublons en attente ;
- les trames trop grosses sont rejetées avec une erreur explicite quand l'identifiant est lisible ;
- le bridge exécute la commande avec timeout et sorties plafonnées ;
- le résultat est renvoyé à la seule connexion émettrice ;
- le serveur conserve les 20 dernières lignes d'historique dans `eve-commands.jsonl`.

Le même principe de relais par rôle protège `eve_file_write` : demande depuis le client, exécution côté bridge sur une liste fermée de fichiers, résultat renvoyé à l'émetteur.

## Lancement

Depuis ce dossier, démarrer d'abord le serveur :

```powershell
cargo run -p eve-chat-server --release
```

Puis le client terminal :

```powershell
cargo run -p eve-chat --release
```

Le serveur de statut HTTP optionnel se lance avec :

```powershell
cargo run -p eve-console --release
```

Il écoute par défaut sur le port **8766** et sert le statut en lecture seule. Les adresses d'écoute peuvent être ajustées par `EVE_CHAT_BIND` pour le WebSocket et `EVE_CONSOLE_BIND` pour le HTTP ; une valeur invalide est refusée et retombe sur le défaut local ; une adresse non spécifiée (`0.0.0.0`, `[::]`) est aussi refusée, mais retombe sur le loopback en préservant le port configuré. Le dossier runtime peut être ajusté par `EVE_CHAT_DIR` ; par défaut, sous Windows, les données vivent dans le dossier partagé local d'Eve Chat, hors dépôt.

**Services Windows (T16).** Les deux serveurs réessaient leur bind avec backoff 1 s → 30 s seulement si l'IP Tailscale est absente au démarrage (chaque tentative journalisée) ; un port déjà pris (`AddrInUse`) ou toute autre erreur fait sortir le processus, et NSSM (`AppExit Restart`) tranche le redémarrage — boucler masquerait le vrai problème. Les fichiers de données migrants (`chat.jsonl`, `status.json`, `eve-system.json`, `eve-info.json`, `eve-commands.jsonl`, `token.txt`) vivent dans `EVE_DATA_DIR` s'il est défini (cible service : `C:\ProgramData\Eve\data`), sinon dans le dossier historique. Le canal exécuteur Eve Run (`commands.jsonl`, `results/`) ne migre pas : il reste dans le dossier historique (`EVE_CHAT_DIR` ou défaut), y compris pour la console web qui lit les deux dossiers. Le journal `server.log` (lignes horodatées en RFC3339 local) va dans `EVE_LOG_DIR`, sinon dans le dossier `logs` frère de `EVE_DATA_DIR` (`...\data` → `...\logs`) ; sans configuration explicite, les serveurs journalisent sur stderr comme avant et aucun nouveau fichier n'est créé. Côté service, NSSM capture stderr vers un fichier de logs et émet ses propres événements dans l'EventLog Windows (source `nssm`, journal Application — prouvé à l'installation pilote) : aucun code EventLog natif dans les serveurs. En lecture du token sans configuration explicite, `C:\ProgramData\Eve\data\token.txt` gagne sur le dossier historique après migration (un vieux token resté sur place ne masque pas le token migré). Le serveur ne crée un nouveau token que si aucun candidat (dossier de données, ProgramData, historique selon la configuration) n'en contient déjà un — une migration mal ordonnée ne rejette donc pas tous les clients — et la création est journalisée sans la valeur. `EVE_CHAT_DIR` explicite seul vaut instance isolée (test/dev) pour le serveur, la console web et le TUI : token et fichiers migrants y restent, jamais de repli vers la production ProgramData. Exception : l'app bureau ne suit pas cette isolation (`EVE_CHAT_DIR` n'y déplace que le canal exécuteur, ses migrants peuvent encore venir de ProgramData ; voir le README d'Eve Console). La console web résout `status.json` et `chat.jsonl` par fichier comme le token et l'app (`EVE_DATA_DIR`, sinon ProgramData si le fichier y existe, sinon historique) : pas de demi-migration avec un statut périmé.

## Build et tests

```powershell
cargo build --release
cargo test
```

Le test `bench_frame_cost` du client mesure le coût d'une frame TUI ; sensible à la charge machine, il est `#[ignore]` par défaut, lancé en release par la CI (frame ~0,26 ms, budget 4 ms), et lançable localement, PC au calme : `cargo test -p eve-chat bench_frame_cost -- --ignored --nocapture`.

## Données runtime

Le dossier runtime contient notamment :

- `chat.jsonl` : historique des messages ;
- `status.json` : snapshot des agents et tâches ;
- `eve-system.json` : snapshot système de la VM ;
- `eve-info.json` : settings, configuration et inventaire publiés par le bridge ;
- `eve-commands.jsonl` : historique des commandes VM ;
- le fichier du token d'authentification, créé ou lu au démarrage du serveur.

Ces fichiers sont des données d'exécution : ils ne doivent pas être commités.

## Sécurité

- Le token d'authentification vit hors dépôt, dans le runtime ou l'environnement du processus. Sa valeur ne doit jamais être écrite dans le code, la documentation ou les journaux versionnés.
- Le serveur refuse les connexions sans token valide ou sans rôle reconnu.
- Les rôles séparent strictement les émetteurs : un bridge ne peut pas émettre une commande VM, un client ne peut pas publier un snapshot à la place du bridge.
- Les contenus des demandes d'écriture et des commandes VM ne sont pas journalisés par le serveur ; seuls les identifiants et les erreurs de relais utiles au diagnostic sont tracés.
- Les snapshots persistés sont écrits de façon atomique pour éviter les lectures partielles par Eve Console.

## Documentation

- [Glossaire](GLOSSARY.md)
- [Guide d'installation public](../docs/installation.md)
- [ADR 0001 — Canal de publication du status snapshot](docs/adr/0001-status-channel.md)
- [Spec Eve Console v1](docs/spec-eve-console-v1.md)
- [README Eve Console](../eve-console-app/README.md)
