# Eve — où s'installe quoi

Ce fichier explique où l'installation d'Eve pose chaque élément, à quoi il
sert, et ce que tu peux toucher ou non. Aucun chemin ne contient de donnée
personnelle : remplace `<ton-compte>` par ton nom de compte Windows. Les
chemins ci-dessous sont les défauts ; les scripts d'installation acceptent
des dossiers personnalisés (voir le [guide d'installation](docs/installation.md)).

## Sur ton PC Windows

### Ta session uniquement — l'app et le client

`C:\Users\<ton-compte>\AppData\Local\Eve\` (c'est `%LOCALAPPDATA%\Eve`)

| Fichier | Rôle |
| --- | --- |
| `eve-console-app.exe` | l'app bureau Eve Console : suivi des agents et sous-agents, chat intégré, exécuteur Eve Run intégré |
| `eve-chat.exe` | le client de discussion dans le terminal (commande `eve`) |
| `eve-run.ps1` | exécuteur de commandes legacy, en repli manuel dans un terminal visible ; en usage normal, c'est l'app qui exécute |

Installé par `scripts\windows\install-app.ps1`, sans droits administrateur,
pour ton compte uniquement. L'app doit rester ouverte pour qu'Eve Run
exécute les commandes déposées par l'agent.

### Les services — même session fermée

`C:\Program Files\Eve\`

| Fichier | Rôle |
| --- | --- |
| `eve-chat-server.exe` | service `EveChatServer` (port 8765) : serveur WebSocket du chat entre ton PC et ton agent |
| `eve-console.exe` | service `EveConsoleWeb` (port 8766) : page et API de statut en lecture seule, sur ton réseau privé |
| `nssm.exe` | gestionnaire qui fait tourner les deux services Windows |

Installés par `scripts\windows\install-services.ps1` (administrateur) ;
chacun tourne sous son compte virtuel de moindre privilège
(`NT SERVICE\EveChatServer`, `NT SERVICE\EveConsoleWeb`, jamais
`LocalSystem`). Modifier ce dossier demande les droits administrateur :
les mises à jour passent par les scripts (sauvegarde `.bak-<horodatage>`
de l'ancien binaire à côté, à purger toi-même).

### Partagé — les données et les journaux

`C:\ProgramData\Eve\data\` — les données d'échange :

| Fichier | Rôle |
| --- | --- |
| `token.txt` | jeton d'accès partagé : **secret, ne le partage jamais** |
| `chat.jsonl` | historique de la discussion |
| `status.json` | état affiché par l'app (agents, sous-agents, tâches, sessions SSH) |
| `eve-system.json` | monitoring système de la machine de l'agent |
| `eve-info.json` | réglages et inventaire publiés par l'agent |
| `eve-commands.jsonl` | dernières commandes de la console distante |

`C:\ProgramData\Eve\logs\` — les journaux : `server.log` et les journaux
NSSM par service (`evechatserver-out.log`, `evechatserver-err.log`,
`eveconsoleweb-out.log`, `eveconsoleweb-err.log`).

### Partagé — le canal exécuteur Eve Run

`C:\Users\Public\eve-chat\` (défaut, personnalisable)

| Fichier | Rôle |
| --- | --- |
| `commands.jsonl` | file des commandes PowerShell déposées par l'agent |
| `results\` | sortie, code de sortie et métadonnées de chaque commande |
| `executor.lock` | verrou interne anti-doublon |
| `eve-run.alive` | battement de cœur de l'exécuteur legacy |
| `eve-run-lanes.txt` | optionnel, créé par toi : réglage des voies parallèles d'Eve Run |

Ne stocke rien d'autre dedans. Attention au vieux `token.txt` : s'il en
reste un dans ce dossier après une migration, archive-le — il serait relu
si celui de `ProgramData` disparaissait.

## Côté agent — sa machine Linux

| Élément | Chemin |
| --- | --- |
| Configuration locale | `~/.config/eve/eve.env` (hors dépôt, jamais commitée) |
| État du bridge | `$EVE_STATE_DIR`, par défaut `~/.local/state/eve/` : `token.txt`, `inbox.jsonl`, `watch.state`, `status-source.json`, `eve-settings.json`, `eve-file-writes.jsonl`, `write-queue/` |
| Le pont (bridge) | binaire `eve-bridge` compilé depuis `eve-bridge/`, par exemple installé dans `~/.local/bin/eve-bridge` |
| Les scripts | `scripts/vm/` du clone du dépôt (`eve-ssh.sh`, `send-command.sh`, `status-agent.sh`, `connect-proxy.py`) |

Ta configuration et le token vivent uniquement dans ces fichiers locaux,
des deux côtés : le code installé ne contient aucune donnée personnelle
ni aucun secret.

## Ce que tu peux toucher, ce qu'il vaut mieux laisser

- **Tu peux** : ouvrir l'app, discuter avec `eve` dans le terminal, lire les
  journaux dans `C:\ProgramData\Eve\logs\` en cas de souci, créer ou modifier
  `eve-run-lanes.txt` dans le canal exécuteur, purger les anciennes
  sauvegardes `.bak-<horodatage>` dans `C:\Program Files\Eve\`.
- **Ne touche pas** : `token.txt` (secret d'accès), `commands.jsonl` pendant
  qu'une commande tourne, `executor.lock`, les binaires installés
  (`Program Files` comme `AppData\Local`), ni les ACL des dossiers gérés.
- **Le dossier `target\release\` du code source** contient le dernier build
  de développement local, pas le programme installé qui tourne. Ce qui
  tourne : l'app depuis `AppData\Local\Eve`, les services depuis
  `Program Files\Eve`.

## Désinstaller

Détail complet et ordre sûr : section 11 du
[guide d'installation](docs/installation.md#11-désinstallation-et-révocation).
Par défaut, tes données sont conservées ; leur suppression est explicite.
