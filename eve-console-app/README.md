# Eve Console

Application bureau Windows native, écrite en Rust avec egui, pour superviser Eve depuis le PC de l'utilisateur. Eve Console affiche l'activité d'Eve et de ses sous-agents, intègre le chat, exécute les commandes Eve Run et donne accès, de façon contrôlée, à la machine virtuelle d'Eve.

Version actuelle : **0.5.0**.

## Fonctionnalités

- **Activité** : commandes Eve Run visibles en direct, résultats, échecs mis en évidence, durée et sortie copiable.
- **Sous-Agents** : cartes par worker, statuts, tâches, avancement, sessions SSH rattachées, filtres par statut, recherche texte et historique regroupé.
- **Chat intégré** : conversation avec Eve via le serveur Eve Chat, présence, indicateur d'écriture, reconnexion automatique et brouillon conservé hors connexion.
- **Système Eve** : monitoring de la VM Linux d'Eve (CPU global et par cœur, load, RAM effective tenant compte du balloon, swap, disques, uptime, processus, fraîcheur des données). Le GPU est affiché honnêtement : absent sur la VM, jamais simulé.
- **Panneau Eve** : onglets Settings, Configuration, Outils & Skills et Console VM. Les fichiers de configuration autorisés sont lus et modifiés avec contrôle d'empreinte, sauvegarde datée et dialogue explicite en cas de conflit.
- **Console VM** : envoi de commandes non interactives à la VM d'Eve via le relais `eve_command`, avec code de sortie, durée, sorties plafonnées et historique des 20 dernières commandes.
- **Exécuteur Eve Run intégré** : l'app peut exécuter les commandes d'Eve sur le PC selon le contrat existant, en parallèle sur 3 voies par défaut (`lanes=3` dans `eve-run-lanes.txt` du dossier exécuteur, borné 1 à 8 ; `single_queue=true` force le séquentiel strict), avec protection anti-doublon face au terminal Eve Run historique (séquentiel).

## Lancement

En développement, depuis ce dossier :

```powershell
cargo run --release
```

Le binaire release est produit dans `target\release\eve-console-app.exe`. En production, l'exécutable déployé est lancé depuis l'infrastructure locale d'Eve Chat sur le PC ; ce dépôt contient le code source et les preuves de build, pas les données runtime.

## Build et tests

```powershell
cargo test
cargo build --release
```

La suite couvre notamment le parsing des snapshots, les enveloppes WebSocket, l'exécuteur, les règles d'affichage, les contrastes, le monitoring système, le panneau Eve et la console VM.

## Architecture

Le code est organisé en modules Rust sous `src/` :

| Module | Rôle |
|---|---|
| `main.rs` | point d'entrée eframe/egui, état global et assemblage de l'interface |
| `data.rs` | modèles et parsers des fichiers runtime et des enveloppes WebSocket |
| `executor.rs` | exécuteur Eve Run intégré, claims, verrou et arrêt des processus |
| `chat_ws.rs` | connexion WebSocket au serveur Eve Chat avec le rôle client |
| `theme.rs` | tokens visuels, couleurs, espacements et styles |
| `ui_agents.rs` | rubrique Sous-Agents |
| `ui_chat.rs` | chat intégré |
| `ui_commands.rs` | commandes Eve Run |
| `ui_eve.rs` | panneau Eve et console VM |
| `ui_logic.rs` | logique d'interface testable, états et formatages |
| `ui_system.rs` | section Système Eve (monitoring VM) |
| `widgets.rs` | composants visuels partagés |

## Flux de données

1. Le bridge d'Eve publie les snapshots et résultats depuis la VM.
2. Le serveur Eve Chat persiste les fichiers JSON/JSONL dans le dossier runtime local du PC.
3. Eve Console surveille ces fichiers, les parse avec `data.rs`, puis rend l'état dans l'interface.
4. Pour le chat et les demandes vers la VM, l'app utilise la connexion WebSocket Eve Chat avec le rôle client.
5. Pour Eve Run, l'exécuteur intégré lit la file de commandes, réserve chaque commande par un claim, exécute PowerShell dans un processus frais, puis écrit la sortie et le code de sortie dans les résultats.

Fichiers runtime principaux, hors dépôt :

- `status.json` : snapshot des agents et tâches.
- `eve-system.json` : snapshot système de la VM.
- `eve-info.json` : settings, configuration et inventaire publiés par le bridge.
- `commands.jsonl` et `results/` : commandes Eve Run et résultats.
- `chat.jsonl` : historique du chat.
- `eve-commands.jsonl` : historique des commandes VM.

**Migration services Windows (T16).** Les fichiers migrants (`status.json`, `chat.jsonl`, `eve-system.json`, `eve-info.json`, `eve-commands.jsonl`, `token.txt`) sont résolus par fichier : `EVE_DATA_DIR` s'il est défini, sinon `C:\ProgramData\Eve\data` si le fichier y existe déjà (migration faite), sinon le dossier historique — aucun split-brain après migration, comportement inchangé avant. Le watcher surveille aussi le dossier de données migrant quand il existe au démarrage. Le canal exécuteur (`commands.jsonl`, `results/`, `executor.lock`, `eve-run.alive`, `eve-run-lanes.txt`) reste dans le dossier historique (`EVE_CHAT_DIR` ou défaut `C:\Users\Public\eve-chat`). `EVE_CHAT_DIR` seul n'isole **pas** l'app : sans `EVE_DATA_DIR`, ses fichiers migrants (token inclus) suivent ProgramData si le fichier y existe déjà — contrairement au serveur, à la console web et au TUI, isolés par `EVE_CHAT_DIR` seul. Une instance dev isolée (`EVE_CONSOLE_EVE_DIR`, build debug) ne lit jamais ProgramData.

## Sécurité et limites

- Le panneau Eve ne connaît qu'une liste fermée de fichiers de configuration ; aucun chemin libre n'est accepté.
- Une écriture de configuration part de l'empreinte de la version lue. Si le fichier a changé côté VM, l'app propose explicitement de recharger la version VM ou d'écraser avec la version locale ; aucun écrasement silencieux.
- La console VM donne un accès shell à la VM d'Eve : le serveur ne relaie ces demandes que depuis le rôle client authentifié, et les résultats que depuis le rôle bridge. Les exécutions sont sérialisées côté bridge, avec timeout de 30 secondes et sorties plafonnées.
- Le snapshot des agents reflète ce qu'Eve publie ; l'âge des données est affiché pour éviter de présenter un état périmé comme actuel.
- Il n'y a pas d'état PowerShell conservé entre deux commandes Eve Run : chaque commande part dans un processus frais.
- Les affichages restent bornés pour garder l'interface lisible : historique de chat et commandes récentes sont limités, les données complètes restent dans les fichiers runtime.

## Documentation du projet

- [Glossaire](GLOSSARY.md)
- [Guide d'installation public](../docs/installation.md)
- [Spec UI v5](docs/ui-v5/spec.md)
- [Ticket d'intégration 0.5.0](docs/ui-v5/tickets/14-integration-0.5.0-livraison.md)
- [ADR 0001 — GUI native egui et données locales](docs/adr/0001-gui-native-egui-donnees-locales.md)
- [ADR 0002 — Client WebSocket rôle client](docs/adr/0002-client-websocket-role-client.md)
- [ADR 0003 — Exécuteur anti-doublon](docs/adr/0003-executeur-anti-doublon.md)
- [ADR 0004 — PowerShell frais par commande](docs/adr/0004-powershell-frais-par-commande.md)
- [Wrapper eve-ssh](docs/eve-ssh-wrapper.md)
- [README Eve Chat](../eve-chat/README.md)

Les tickets T15 et T16 décrivent des chantiers post-0.5.0 documentés dans `docs/ui-v5/tickets/` ; ils ne font pas partie des fonctions livrées en 0.5.0.
