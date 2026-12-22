# eve-bridge

Côté agent du chat Eve : un daemon Linux qui se connecte en WebSocket au
serveur de chat (composant `eve-chat` du monorepo), relaie les messages de
l'utilisateur vers une inbox fichier, pousse le statut des agents/tâches,
la collecte système et l'inventaire de configuration, exécute les commandes
demandées depuis l'app (`eve_command`, annulables) et dépose les demandes
d'écriture protégée des fichiers de configuration de l'agent.

Aucune valeur personnelle n'est codée en dur : hôte cible, chemins et noms
viennent de l'environnement du processus, avec des défauts neutres.

## Configuration

Le bridge lit uniquement l'environnement du processus (il ne charge aucun
fichier `.env` lui-même). Fournissez les variables via votre gestionnaire
de service (`EnvironmentFile=` systemd) ou un fichier chargé par le shell,
par exemple `~/.config/eve/eve.env` **hors du dépôt** :

```sh
set -a; . ~/.config/eve/eve.env; set +a
eve-bridge daemon
```

Modèle complet et commenté (source unique, VM + PC) :
[`docs/config.example.env`](../docs/config.example.env) ;
[`.env.example`](.env.example) n'est qu'un renvoi vers lui, pour
éviter les copies divergentes. Contrat :

| Variable | Défaut | Rôle |
|---|---|---|
| `EVE_TARGET_HOST` | `127.0.0.1` | Hôte du serveur de chat |
| `EVE_TARGET_PORT` | `8765` | Port du serveur de chat |
| `EVE_PROXY_PORT` | `3130` | Port du proxy tunnel local (voir ci-dessous) |
| `HTTPS_PROXY` | — (requis pour se connecter) | URL du proxy tunnel ; seul son hôte est lu, le port vient de `EVE_PROXY_PORT` |
| `EVE_STATE_DIR` | `$HOME/.local/state/eve` | État du bridge : `token.txt` (par défaut), `inbox.jsonl`, `watch.state`, `status-source.json`, `eve-settings.json`, `eve-file-writes.jsonl`, `write-queue/` |
| `EVE_TOKEN_FILE` | `$EVE_STATE_DIR/token.txt` | Fichier du token partagé avec le serveur |
| `EVE_STATUS_SOURCE` | `$EVE_STATE_DIR/status-source.json` | Snapshot de statut des agents (même variable que les scripts VM qui l'écrivent) |
| `EVE_HOME_DIR` | `$HOME` | Répertoire des 7 fichiers de configuration de l'agent ; cwd des commandes |
| `EVE_SKILLS_DIR` | `$HOME/.config/eve/skills` | Skills inventoriés (un sous-répertoire par skill, `SKILL.md`) |
| `EVE_USER_NAME` | `user` | Nom d'expéditeur de l'utilisateur dans le protocole |
| `EVE_AGENT_NAME` | `agent` | Nom d'expéditeur de l'agent et nom affiché par défaut |

Une valeur vide vaut absence ; un port illisible retombe sur son défaut.
Les noms d'expéditeur suivent la même validation que côté PC : 1 à 32
caractères ASCII alphanumériques, `-`, `_` ou `.`, sinon le défaut du
rôle ; les deux noms doivent être distincts, `system` est réservé au
protocole (repli sur le défaut du rôle) et des noms utilisateur/agent
égaux forcent la paire par défaut. Même validation partagée côté PC,
où les installeurs refusent en outre une paire effective invalide. Les chemins relatifs (`EVE_STATE_DIR`,
`EVE_TOKEN_FILE`, `EVE_HOME_DIR`, `EVE_SKILLS_DIR`,
`EVE_STATUS_SOURCE`) sont
absolutisés sur le répertoire courant au démarrage. Le daemon crée le
dossier d'état en `700` et l'inbox en `600` (et les resserre).

Pour reproduire un déploiement existant, renseignez dans le fichier d'env
hors dépôt les valeurs réelles de l'installation (hôte du serveur, chemins
d'état et de skills, noms d'utilisateur et d'agent du protocole) : le code
du dépôt reste neutre, la production ne change pas.

### Connexion

La connexion passe par un proxy tunnel local : TCP vers l'hôte de
`HTTPS_PROXY` sur `EVE_PROXY_PORT`, requête HTTP `CONNECT` vers
`EVE_TARGET_HOST:EVE_TARGET_PORT`, puis handshake WebSocket sur ce flux,
avec le token en paramètre de requête. C'est le schéma d'un agent hébergé
sur une VM qui ne joint le serveur que via un tunnel (par exemple
Tailscale) ; adaptez `HTTPS_PROXY`/`EVE_PROXY_PORT` à votre proxy.

### Fichiers de configuration éditables

L'app peut demander l'édition de 7 fichiers, et eux seuls (allowlist par
`path_key`, aucun chemin libre ne traverse le protocole), sous
`EVE_HOME_DIR` : `AGENTS.md`, `SOUL.md`, `IDENTITY.md`, `USER.md`,
`MEMORY.md`, `TOOLS.md`, `PROACTIVE_PREFERENCES.md`. Le bridge valide
(sha256 de base, taille, journal) puis dépose la demande dans
`$EVE_STATE_DIR/write-queue/` ; l'agent applique avec son outil sanctionné
et dépose un accusé que le bridge valide et relaie.

## Sous-commandes

- `daemon` — connexion persistante (présence, inbox, statut, système,
  info, commandes, écritures) ; reconnexion avec backoff.
- `watch` — attend de nouvelles lignes complètes dans l'inbox ou la file
  d'écriture (offsets persistants dans `$EVE_STATE_DIR/watch.state`),
  les imprime et sort 0 ; délai maximal 25 min (sortie 2).
- `send "texte"` / `typing` — envoie un message / un indicateur de frappe
  au nom de `EVE_AGENT_NAME`.
- Diagnostics locaux sans connexion : `system-sample [chemin]`, `info`,
  `info-write <path_key> <base_sha256>` (contenu sur stdin),
  `command "<commande>"`.

## Sécurité

- Le token (`EVE_TOKEN_FILE`) est un secret partagé avec le serveur : il
  vit hors du dépôt, jamais commité, permissions restreintes.
- `eve_command` exécute en `bash -lc` avec les droits du daemon, cwd
  `EVE_HOME_DIR`, sans élévation, sorties plafonnées, aucun contenu
  journalisé (id, exit, durée seulement). Ne connectez le bridge qu'à un
  serveur de confiance : c'est lui qui relaie les commandes authentifiées.

## Build et tests

Linux uniquement (collecte `/proc`, groupes de processus POSIX).

```sh
cargo test
cargo build --release
```

Installation complète (PC, services, VM, Tailscale) : [guide d'installation public](../docs/installation.md). Modèle de configuration : [docs/config.example.env](../docs/config.example.env).
