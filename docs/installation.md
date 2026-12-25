# Eve — guide d'installation public

Ce guide permet à un tiers de reproduire, à partir de zéro, l'installation
complète d'Eve : les applications et services Windows sur un PC personnel,
le bridge et les scripts sur la machine virtuelle (VM) d'un agent Muse
([muse.ai](https://muse.ai)), et la connexion privée entre les
deux via [Tailscale](https://tailscale.com).

Eve est une infrastructure personnelle, pas un produit supporté : il n'y a
ni installeur signé, ni version publiée, ni garantie de compatibilité.
Tout se compile depuis les sources de ce dépôt. Lisez la section
[2. Modèle de confiance et sécurité](#2-modèle-de-confiance-et-sécurité)
avant d'installer quoi que ce soit : cette installation donne à l'agent un
accès shell complet à votre PC et à vous un accès shell complet à sa VM.
C'est voulu, mais cela doit être un choix éclairé.

**État de vérification.** Une installation fraîche bout-en-bout, sur
une machine vierge, n'a **pas** été testée : les composants et les
scripts sont testés séparément (tests unitaires et CI, dont les tests
Windows des scripts d'installation), mais la procédure complète de ce
guide reste à valider chez vous, étape par étape, avec la
vérification de la section 9. Ne la considérez pas comme éprouvée de
bout en bout.

**Conventions.** Les valeurs entre `<...>` sont des placeholders à
remplacer. L'adresse `100.64.0.10` utilisée dans les exemples est une IP
tailnet **fictive** (déclarée comme telle partout où elle apparaît) :
remplacez-la par l'IP Tailscale réelle de votre PC. `<utilisateur>` est
votre compte Windows, `<token>` le secret partagé décrit en section 2.
Aucun exemple de ce guide ne contient de donnée réelle. Les commandes
Windows sont en PowerShell ; les commandes VM sont en bash. Le modèle de
configuration complet est dans
[`docs/config.example.env`](config.example.env).

## Sommaire

1. [Présentation et architecture](#1-présentation-et-architecture)
2. [Modèle de confiance et sécurité](#2-modèle-de-confiance-et-sécurité)
3. [Prérequis](#3-prérequis)
4. [Installation manuelle sur le PC](#4-installation-manuelle-sur-le-pc)
5. [Services Windows](#5-services-windows)
6. [Côté Muse : connecter la VM](#6-côté-muse--connecter-la-vm)
7. [Prompt complet à donner à Muse](#7-prompt-complet-à-donner-à-muse)
8. [Protocole résumé](#8-protocole-résumé)
9. [Vérification bout-en-bout](#9-vérification-bout-en-bout)
10. [Dépannage](#10-dépannage)
11. [Désinstallation et révocation](#11-désinstallation-et-révocation)
12. [Annexe : limites connues et points non vérifiés](#12-annexe--limites-connues-et-points-non-vérifiés)

## 1. Présentation et architecture

Eve relie deux machines :

- **Votre PC Windows**, qui héberge le serveur de chat, la console web de
  statut, l'application bureau Eve Console, le client terminal et
  l'exécuteur de commandes Eve Run.
- **La VM Linux de votre agent Muse**, qui héberge le bridge
  (`eve-bridge`), les scripts d'accès au PC (`scripts/vm/`) et les
  fichiers de configuration de l'agent.

Les deux machines se joignent uniquement à travers votre **tailnet**
(réseau privé Tailscale). La VM Muse n'accepte aucune connexion
entrante : toutes les connexions partent de la VM vers le PC, via le
proxy tunnel que Muse fournit à l'agent (voir section 6). Le PC,
lui, n'écoute que sur son IP tailnet (ou sur `127.0.0.1` en usage local).

```text
+------------------------- VM Muse (Linux) --------------------------+
|  agent Muse                                                           |
|    |  lit inbox.jsonl, écrit status-source.json                       |
|  eve-bridge daemon ----+                                              |
|  eve-bridge watch      |  WebSocket ws://<ip-tailnet-pc>:8765         |
|  scripts/vm/           |  (via proxy tunnel local, port 3130)         |
|    eve-ssh.sh ---------+-- SSH port 22 (via le même proxy)            |
|    send-command.sh ----+-- dépose commands.jsonl par SSH              |
+--------------------------------|--------------------------------------+
                                 |  tailnet Tailscale (privé, chiffré)
+--------------------------------|--------------------------------------+
|  PC Windows                    v                                      |
|  EveChatServer (service)   8765  serveur WebSocket du chat            |
|  EveConsoleWeb (service)   8766  statut HTTP lecture seule            |
|  sshd                      22    accès SSH de l'agent                 |
|  Eve Console (app bureau)  client WebSocket + exécuteur Eve Run       |
|  eve (client TUI)          client WebSocket terminal                  |
|  C:\ProgramData\Eve\data   données (chat, snapshots, token)           |
|  canal exécuteur (défaut : C:\Users\Public\eve-chat)                   |
+-----------------------------------------------------------------------+
```

### Composants

| Composant | Où | Rôle |
|---|---|---|
| `eve-chat-server` | PC, service Windows | Serveur WebSocket du chat : authentification par token, rôles `client`/`bridge`, historique, présence, relais des snapshots et des demandes `eve_command` / `eve_file_write`, persistance des fichiers de données. |
| `eve-console` | PC, service Windows | Petit serveur HTTP de statut en lecture seule (page + `/api/status`), protégé par le même token. |
| Eve Console (`eve-console-app`) | PC, application bureau | Supervision des agents et sous-agents, chat intégré, exécuteur Eve Run, monitoring de la VM, panneau de configuration de l'agent, console VM. |
| `eve-chat` (commande `eve`) | PC, terminal | Client TUI du chat : conversation, présence, indicateur d'écriture, reconnexion automatique. |
| Eve Run | PC, intégré à l'app | Exécute les commandes PowerShell déposées par l'agent dans `commands.jsonl`, visiblement, en parallèle sur 3 voies par défaut (`lanes=3`, borné 1 à 8, configurable dans `eve-run-lanes.txt` du dossier exécuteur ; `single_queue=true` force le séquentiel) ; écrit les résultats dans `results\`. Un exécuteur legacy en terminal (`eve-run.ps1`, séquentiel) existe en repli manuel. |
| `eve-bridge` | VM Muse | Daemon qui se connecte au serveur de chat (rôle `bridge`) : relaie vos messages vers l'inbox de l'agent, pousse statut/système/infos, exécute les commandes de la console VM, dépose les demandes d'écriture de configuration. |
| `scripts/vm/` | VM Muse | `eve-ssh.sh` (SSH enregistré dans Eve Console), `send-command.sh` (envoi Eve Run), `status-agent.sh` (inscription des sous-agents), `connect-proxy.py` (shim `ProxyCommand` SSH). |
| `scripts/windows/` | PC | Installation des services, de l'app, déploiement et désinstallation (section 5). |

### Sens des connexions et ports

| Port | Écoute sur | Qui se connecte | Protocole |
|---|---|---|---|
| 8765 | PC (IP tailnet ou `127.0.0.1`) | bridge (VM), app bureau, client TUI | WebSocket `ws://<ip>:8765/?role=client\|bridge`, token en header `Authorization: Bearer` (jamais en query, refusé en 403) |
| 8766 | PC (IP tailnet ou `127.0.0.1`) | navigateur ou app (API statut) | HTTP GET, page ouverte en `#token=<token>` (fragment), API en header `Authorization: Bearer` |
| 22 | PC (toutes interfaces par défaut : voir ci-dessous) | scripts VM (`eve-ssh.sh`, `send-command.sh`) | SSH, clé publique de l'agent |
| 3130 (`EVE_PROXY_PORT`) | VM (proxy tunnel local de Muse) | bridge et `connect-proxy.py` | HTTP `CONNECT` vers le PC, puis WebSocket ou SSH dans le tunnel |

Points importants :

- **SSH : le bind n'est pas la protection, le pare-feu l'est.** Par
  défaut, `sshd` écoute sur toutes les interfaces du PC
  (`0.0.0.0:22`), pas seulement sur l'interface Tailscale. Ce qui
  restreint l'accès au tailnet, c'est la règle de pare-feu limitée à
  l'interface Tailscale (section 6.2) et les ACL du tailnet. Ne
  concluez pas d'un `Get-NetTCPConnection` montrant `0.0.0.0:22` que
  SSH est exposé à Internet — mais ne supprimez pas la règle de
  pare-feu non plus, et désactivez toute règle SSH plus large.
- **Aucune connexion entrante vers la VM.** On ne peut pas se connecter en
  SSH à la VM Muse ; c'est la VM qui appelle le PC. La console VM de
  l'app passe par le relais WebSocket du serveur de chat
  (`eve_command`), pas par une connexion directe.
- **Le port 3130 n'est pas un port du PC** : c'est le port du proxy
  tunnel local, côté VM, par lequel l'agent joint le tailnet. Son hôte
  est lu dans la variable `HTTPS_PROXY` de l'environnement de l'agent,
  son port dans `EVE_PROXY_PORT` (défaut 3130) — **une seule variable**
  pour le bridge et pour `connect-proxy.py` (scripts VM).
- **Console VM sans timeout.** Une commande lancée depuis la console VM
  de l'app n'a pas de délai maximal total : elle tourne jusqu'à sa fin
  ou jusqu'à ce que vous cliquiez sur **Arrêter** (annulation relayée au
  bridge, qui tue le groupe de processus). Les commandes sont
  sérialisées : une seule à la fois, les suivantes attendent en file.
  Les sorties sont plafonnées (16 Kio stdout, 4 Kio stderr, troncature
  signalée).
- **Eve Run (exécuteur intégré à l'app) a un timeout dur de 600 s**
  côté PC (code de sortie 124 si dépassé), et `send-command.sh` attend
  le résultat 600 s par défaut (`EVE_SEND_TIMEOUT`). L'exécuteur legacy
  en terminal (`eve-run.ps1`) n'a **pas** de timeout propre : seule
  l'attente de `send-command.sh` borne l'appelant.
- **Le watcher du bridge** (`eve-bridge watch`) attend au maximum
  25 minutes un nouveau message, puis sort avec le code 2 ; l'agent le
  relance. C'est le mécanisme qui réveille l'agent quand vous écrivez
  dans le chat. Seuls les messages reçus **en direct** par le daemon
  entrent dans l'inbox : à la reconnexion, le serveur envoie
  l'historique au bridge, mais le bridge ne le rejoue pas dans
  l'inbox. Un message envoyé pendant que le daemon était arrêté reste
  donc dans l'historique du serveur sans réveiller l'agent.

## 2. Modèle de confiance et sécurité

À lire avant toute installation. Eve est conçu pour **une personne, son
PC et son agent**, sur un réseau privé. Il n'y a pas de modèle
multi-utilisateur.

### Ce à quoi vous donnez accès

- **L'agent Muse obtient un shell complet sur votre PC**, par deux
  voies : SSH (compte Windows administrateur, voir ci-dessous) et Eve
  Run (commandes PowerShell exécutées dans votre session interactive,
  avec vos identifiants, visibles dans Eve Console). Il peut donc lire,
  écrire et exécuter tout ce que votre compte peut faire.
- **Vous obtenez un shell complet sur la VM de l'agent** via la console
  VM (`eve_command`, `bash -lc`, sans élévation, répertoire de travail =
  dossier de configuration de l'agent).
- **Quiconque possède le token et un accès au tailnet obtient les deux
  rôles.** Le serveur authentifie par le token, puis fait confiance au
  rôle annoncé (`client` ou `bridge`) : il n'y a pas de secret distinct
  par rôle. Un détenteur du token peut donc se faire passer pour l'app
  (et envoyer des `eve_command` à la VM) ou pour le bridge (et publier
  de faux snapshots, recevoir vos messages). Le token est le secret
  central de l'installation ; traitez-le comme un mot de passe maître.

### Réseau : tailnet privé uniquement

- N'exposez **jamais** les ports 8765, 8766 ou 22 sur Internet : pas de
  redirection de port sur la box, pas de Tailscale Funnel, pas de bind
  sur `0.0.0.0`. Les services écoutent sur l'IP tailnet du PC (choix
  explicite via `-TailnetIp`) ou sur `127.0.0.1` par défaut. Les
  adresses non spécifiées `0.0.0.0` et `[::]` sont **refusées** partout :
  au runtime, une valeur de bind invalide ou non spécifiée retombe sur
  le défaut local `127.0.0.1` (jamais d'exposition réseau
  accidentelle) ; côté scripts d'installation, `-TailnetIp` refuse
  `0.0.0.0` et toute IPv6, et l'IP IPv4 acceptée est normalisée (forme
  canonique) avant d'être posée dans les variables des services et les
  règles de pare-feu.
- Le WebSocket est en clair (`ws://`, pas de TLS applicatif) : le
  transport est chiffré par le tailnet (WireGuard). Le token voyage
  en header `Authorization: Bearer` du handshake, jamais dans l'URL
  (un `token=` en query est refusé en 403, même correct) : aucun
  historique de navigateur ni log de proxy ne le capture. Les
  journaux du serveur n'écrivent jamais sa valeur.
- **ACL Tailscale recommandées.** Restreignez ce que l'appareil de
  l'agent (nommé `muse` dans le tailnet) peut joindre. Règles à traduire
  dans la politique d'accès de votre tailnet (la syntaxe exacte dépend
  de votre console d'administration Tailscale ; vérifiez-la là-bas,
  elle n'est pas reproduite ici pour ne pas risquer une syntaxe
  périmée) :

  | Source | Destination | Ports | Pourquoi |
  |---|---|---|---|
  | appareil `muse` | PC | 8765 | bridge → serveur de chat (indispensable) |
  | appareil `muse` | PC | 22 | SSH de l'agent (indispensable pour Eve Run et l'administration) |
  | appareil `muse` | PC | 8766 | seulement si vous voulez que l'agent lise le statut web ; sinon fermé |
  | tout autre appareil | PC | 8765, 8766, 22 | fermé, sauf vos propres appareils si vous en avez l'usage |

  Testez les ACL après les avoir posées (section 9) : une ACL trop
  large annule une partie de la protection, une ACL trop stricte casse
  la présence du bridge.

### Le token partagé

- **Génération** : au premier démarrage, si aucun token n'existe, le
  serveur en crée un : 16 octets aléatoires encodés en 32 caractères
  hexadécimaux, écrits dans `token.txt` du dossier de données
  (`C:\ProgramData\Eve\data\token.txt` en installation service). La
  création est journalisée **sans la valeur**. Si un token existe déjà
  dans un des emplacements candidats (voir section 4), le serveur le
  relit et n'en crée pas de nouveau : une migration mal ordonnée ne
  rejette donc pas tous les clients.
- **Copie PC → VM** : la copie est **manuelle**. Vous lisez le token sur
  le PC et vous le transmettez à l'agent par votre canal privé Muse,
  en lui demandant de le déposer dans un fichier hors dépôt
  (permissions `600`) sans jamais le réafficher. Ne le mettez ni dans un
  dépôt git, ni dans un document partagé, ni dans une capture. Si le
  canal de transmission vous semble exposé, considérez le token comme
  compromis et faites une rotation après installation.
- **Protection sur le PC** : les installeurs reconstruisent l'ACL
  exacte des dossiers Eve, héritage coupé, grants inconnus retirés,
  enfants existants réalignés, puis relecture en allowlist —
  propriétaire (owner) attendu inclus — avant tout démarrage de
  service (un écart fait échouer l'installation). Un dossier cible
  ou un enfant qui est un point de reparse / une jonction est
  refusé avant toute pose ou suppression d'ACL : aucun lien n'est
  suivi vers un dossier hors périmètre. Pour
  `C:\ProgramData\Eve\data` et `...\logs` : SYSTEM et administrateurs
  en contrôle total, votre compte et les comptes virtuels des deux
  services en modification. Pour le canal exécuteur (défaut
  `C:\Users\Public\eve-chat`, personnalisable par `-ExecutorDir` /
  `-ChatDir`, section 5.1) : SYSTEM et administrateurs en contrôle
  total, votre compte en modification, comptes virtuels des services
  en lecture/exécution seulement. Même ACL exacte posée et relue pour
  le dossier d'installation des services et le parent par défaut
  `C:\ProgramData\Eve` (lecture/exécution pour votre compte et les
  services) : ses enfants non exclus (autres que `data`/`logs`) sont
  réalignés, grants inconnus retirés — ne stockez rien d'autre sous
  `C:\ProgramData\Eve` ni dans le canal. Vérifiez avec `icacls`.
  Sans installeur (lancement manuel de la section 4.2), aucun ACL
  n'est posé : un dossier historique créé à la main peut rester
  lisible plus largement, vérifiez-le vous-même.
- **Alternative par variable** : `EVE_CHAT_TOKEN` a priorité sur le
  fichier, côté serveur comme côté clients ; si elle est posée côté
  serveur, aucun fichier n'est lu ni créé. Évitez-la en usage normal :
  une variable d'environnement se lit dans les processus et se copie
  facilement par erreur. Elle sert surtout aux tests isolés.
- **Rotation** : arrêtez les services et l'app, supprimez (ou remplacez)
  `token.txt` dans le dossier de données **et** tout ancien exemplaire
  dans `C:\Users\Public\eve-chat` (sinon le serveur relira l'ancien),
  redémarrez le serveur (il en crée un nouveau), puis recopiez le
  nouveau token côté VM et redémarrez le bridge. Tous les clients
  relisent le fichier à la connexion ; aucun redémarrage de l'app n'est
  nécessaire au-delà d'une reconnexion.

### Clé SSH de l'agent

- L'agent se connecte en SSH avec sa propre paire de clés ; vous
  n'installez que sa **clé publique** sur le PC. Ne demandez jamais sa
  clé privée, ne lui donnez jamais la vôtre.
- Le compte Windows visé est un compte **administrateur** : pour ces
  comptes, OpenSSH Windows lit les clés dans
  `C:\ProgramData\ssh\administrators_authorized_keys` (et non dans le
  profil de l'utilisateur). Ce fichier doit rester protégé : seuls
  SYSTEM et les administrateurs doivent y avoir accès, sinon OpenSSH
  refuse les clés. L'ajout exact est décrit en section 6.
- Conséquence assumée : la clé de l'agent vaut un accès administrateur
  complet au PC. La révocation est simple (retirer la ligne de la clé,
  section 11) mais elle doit être faite dès que vous ne faites plus
  confiance à l'installation.

### Defender et tâches planifiées

- **Ne créez jamais de tâche planifiée (`schtasks`) pour lancer ou
  relancer les binaires Eve.** Windows Defender signale ce motif
  (lancement d'exécutables non signés par tâche planifiée) comme un
  comportement suspect. Les redémarrages passent par les services
  Windows (NSSM) pour les serveurs, et par un lancement manuel ou Eve
  Run pour l'app bureau.
- **N'ajoutez aucune exclusion Defender** pour les binaires Eve. Si
  Defender bloque un binaire que vous venez de compiler, vérifiez
  d'abord que c'est bien votre build (hash SHA256 affiché par les
  scripts d'installation), puis décidez en connaissance de cause.

### Révocation rapide

En cas de doute, dans cet ordre : retirez l'appareil `muse` de votre
tailnet (console d'administration Tailscale), retirez la clé publique
de `administrators_authorized_keys`, faites une rotation du token,
arrêtez les services. Le détail complet est en section 11.

## 3. Prérequis

### PC Windows

| Prérequis | Détail | Vérification (PowerShell) |
|---|---|---|
| Windows 11 | Système cible des applications et des scripts. Un compte administrateur est requis pour les services et OpenSSH. | `winver` |
| Rust stable via rustup | Compile les quatre binaires du PC. Aucune version n'est épinglée dans le dépôt (pas de `rust-toolchain.toml`) ; la CI utilise la stable du moment. | `rustc --version ; cargo --version` |
| MSVC Build Tools | La chaîne Rust par défaut sous Windows (MSVC) a besoin du linker Microsoft. **Non vérifié dans le dépôt** : aucun fichier du dépôt ne le documente ; si `cargo build` échoue sur `link.exe`, installez les « Build Tools for Visual Studio » avec la charge de travail C++. | erreur de build explicite |
| Git | Clone du dépôt, branches, mises à jour. | `git --version` |
| GitHub CLI `gh` (optionnel) | Seulement si vous gérez vos dépôts via GitHub depuis le PC. Note : son token vit dans le coffre de la session interactive ; via SSH il répond 401 (voir dépannage). | `gh --version` |
| Tailscale | Client installé sur le PC, connecté à votre tailnet, service `Tailscale` présent (l'installeur des services s'en sert comme dépendance). Notez l'IP tailnet du PC. | `tailscale ip -4 ; tailscale status` |
| OpenSSH Server | Service `sshd` de Windows, pour l'accès SSH de l'agent (section 6). | `Get-Service sshd` |
| PowerShell 5.1 ou 7 | Les scripts d'installation et Eve Run l'utilisent. L'app installe ses fonctions de profil dans les deux. | `$PSVersionTable.PSVersion` |
| NSSM 2.24 | Enveloppe les serveurs en services Windows. Téléchargez-le depuis le site officiel du projet (`nssm.cc`), décompressez et gardez `nssm.exe` (variante 64 bits) à portée. Le dépôt ne contient **aucun SHA256 de référence** pour NSSM : relevez le hash de votre téléchargement (`Get-FileHash .\nssm.exe`) et comparez-le à ce que le site officiel publie au moment du téléchargement ; ne faites pas confiance à un hash trouvé ailleurs. | `.\nssm.exe version` |
| VS Code (optionnel) | Confort d'édition seulement ; rien ne l'exige. | — |

Les scripts d'installation ne sont pas signés. Lisez-les avant de les
lancer (ils sont courts), puis lancez-les avec une politique
d'exécution ponctuelle, par exemple
`powershell -ExecutionPolicy Bypass -File .\scripts\windows\install-services.ps1 ...`,
plutôt que de relâcher la politique de la machine entière. Tous
acceptent `-WhatIf` pour afficher le plan sans rien toucher — mais
`-WhatIf` n'est pas sans prérequis : les validations tournent quand
même. Il faut donc déjà les binaires dans `-SourceDir` (et
`nssm.exe` pour les services, les binaires déjà installés pour
`deploy-services.ps1`) ; une IP valide n'est exigée que si
`-TailnetIp` est fourni (sans lui, le plan de l'app comme des
services reste en local `127.0.0.1`, sans IP à fournir) ; seuls les droits
administrateur ne sont pas exigés en `-WhatIf` pour
`install-services.ps1` / `uninstall-services.ps1`.

### Compte Muse et VM

- Un compte [muse.ai](https://muse.ai) et un agent capable
  d'exécuter des commandes sur sa VM Linux.
- Sur la VM : `bash`, `git`, Rust stable (pour compiler `eve-bridge`),
  Python 3 (scripts VM), un client SSH, `flock`, `timeout` (coreutils,
  requis par `send-command.sh`), `sha256sum`, `iconv` et `base64`.
- La VM doit pouvoir joindre votre tailnet via la connexion Tailscale
  de Muse (section 6). L'agent ne doit **pas** installer `tailscaled`
  lui-même dans la VM : la connexion passe par le proxy tunnel fourni
  par Muse (`HTTPS_PROXY` pour l'hôte, `EVE_PROXY_PORT` pour le
  port, 3130 par défaut).

### Noms à choisir avant de commencer

- `<nom-utilisateur>` et `<nom-agent>` : noms d'expéditeur dans le
  protocole (défauts `user` et `agent`). Contrat, identique côté PC et
  côté bridge : 1 à 32 caractères ASCII alphanumériques, `-`, `_` ou
  `.` ; les deux noms doivent être **distincts** et aucun ne peut
  valoir `system` (réservé au protocole). Au runtime, une valeur
  invalide ou égale à `system` retombe sur le défaut de son rôle, et
  si les deux noms finissent égaux, la paire par défaut (`user` /
  `agent`) est forcée — silencieusement. Les scripts d'installation,
  eux, **refusent** une paire effective invalide (format, `system` ou
  noms égaux, défauts compris) au lieu de la corriger. Choisissez-les
  une fois et posez **les mêmes** partout (services, app, bridge) : un
  nom différent d'un côté fait apparaître les messages sous un autre
  expéditeur, sans erreur explicite.
- Le compte Windows `<utilisateur>` visé par SSH (administrateur) et
  l'IP tailnet du PC.

## 4. Installation manuelle sur le PC

Cette section compile les binaires et les lance à la main, en local.
C'est l'étape de découverte et de test ; l'installation durable
(services qui démarrent au boot) est en section 5. Ordre du guide :
app bureau et client TUI d'abord (4.5), services ensuite (section 5).

### 4.1 Cloner et compiler

```powershell
git clone '<url-du-depot>' Eve
Set-Location Eve

# Serveur de chat, client TUI, console web (workspace eve-chat)
Set-Location eve-chat
cargo build --release -p eve-chat-server
cargo build --release -p eve-chat
cargo build --release -p eve-console
Set-Location ..

# Application bureau Eve Console
cargo build --release --manifest-path eve-console-app/Cargo.toml
```

Binaires produits :

| Binaire | Chemin de build |
|---|---|
| `eve-chat-server.exe` | `eve-chat\target\release\eve-chat-server.exe` |
| `eve-chat.exe` (client TUI) | `eve-chat\target\release\eve-chat.exe` |
| `eve-console.exe` (console web) | `eve-chat\target\release\eve-console.exe` |
| `eve-console-app.exe` (app bureau) | `eve-console-app\target\release\eve-console-app.exe` |

Rassemblez-les dans un dossier `release\` à la racine du clone : les
scripts d'installation prennent ce dossier en `-SourceDir`.

```powershell
New-Item -ItemType Directory -Force release | Out-Null
Copy-Item eve-chat\target\release\eve-chat-server.exe release\
Copy-Item eve-chat\target\release\eve-chat.exe release\
Copy-Item eve-chat\target\release\eve-console.exe release\
Copy-Item eve-console-app\target\release\eve-console-app.exe release\
```

Tests optionnels avant installation (ils n'ont pas besoin du runtime) :

```powershell
cargo test --manifest-path eve-chat/Cargo.toml
cargo test --manifest-path eve-console-app/Cargo.toml
```

`bench_frame_cost` est un bench de performance sensible à la charge
machine, `#[ignore]` par défaut (la CI le lance en release) ; lancez-le
localement, PC au calme, avec
`cargo test --manifest-path eve-chat/Cargo.toml -p eve-chat bench_frame_cost -- --ignored --nocapture`.

### 4.2 Premier lancement local (test isolé)

Pour un premier essai sans toucher aux emplacements définitifs, isolez
tout dans un dossier temporaire. Pour le serveur, la console web et le
client TUI ci-dessous, `EVE_CHAT_DIR` posé seul vaut instance isolée :
token et données y restent, sans repli vers la production.
**Exception app bureau** : `EVE_CHAT_DIR` seul n'isole pas Eve Console
— côté app, il ne déplace que le canal exécuteur, et les fichiers
migrants (token inclus) restent résolus avec repli vers
`C:\ProgramData\Eve\data` si le fichier y existe déjà. Ne lancez donc
pas l'app bureau pour ce test isolé, ou posez aussi `EVE_DATA_DIR` sur
un dossier de test pour ses données migrantes.

Terminal 1 — le serveur (il crée le token au premier démarrage) :

```powershell
$env:EVE_CHAT_DIR = "$env:TEMP\eve-test"
$env:EVE_CHAT_BIND = '127.0.0.1:8765'
$env:EVE_USER_NAME = '<nom-utilisateur>'
$env:EVE_AGENT_NAME = '<nom-agent>'
.\release\eve-chat-server.exe
```

Résultat attendu : une ligne indiquant l'écoute sur
`ws://127.0.0.1:8765` (token requis), et un fichier
`$env:TEMP\eve-test\token.txt` créé. Ne partagez pas son contenu.

Terminal 2 — le client TUI, avec le même dossier isolé pour qu'il lise
le même token :

```powershell
$env:EVE_CHAT_DIR = "$env:TEMP\eve-test"
$env:EVE_CHAT_WS = 'ws://127.0.0.1:8765/'
$env:EVE_USER_NAME = '<nom-utilisateur>'
$env:EVE_AGENT_NAME = '<nom-agent>'
.\release\eve-chat.exe
```

Le client se connecte, affiche l'historique (vide au premier lancement)
et la présence : vous êtes connecté, l'agent est absent tant que le
bridge n'est pas installé (section 6). Tapez un message : il est
persisté dans `chat.jsonl` du dossier isolé.

Terminal 3 (optionnel) — la console web de statut. Elle refuse de
démarrer si aucun token n'existe (code de sortie 2) : lancez donc le
serveur d'abord.

```powershell
$env:EVE_CHAT_DIR = "$env:TEMP\eve-test"
$env:EVE_CONSOLE_BIND = '127.0.0.1:8766'
.\release\eve-console.exe
```

Puis, dans un navigateur, ouvrez
`http://127.0.0.1:8766/#token=<token>` avec le token du dossier isolé
(le fragment n'est jamais envoyé au serveur ; la page l'échange contre
un header `Authorization: Bearer` pour l'API). Sans token valide,
`/api/status` répond `403 forbidden` ; c'est le
comportement attendu, pas une panne.

Arrêtez chaque processus avec `Ctrl+C`. Supprimez le dossier de test
quand vous avez fini : `Remove-Item -Recurse "$env:TEMP\eve-test"`.

### 4.3 Variables d'environnement côté PC

Toutes les variables sont optionnelles ; les défauts sont locaux
(`127.0.0.1`). Une valeur vide vaut absence. Une adresse de bind
invalide (nom d'hôte non-IP, port illisible) est refusée et retombe
sur le défaut local, avec le port par défaut du composant. Une
adresse non spécifiée (`0.0.0.0`, `[::]`) est aussi refusée, mais
retombe sur le loopback en **préservant le port configuré**. Le modèle commenté complet est dans
[`docs/config.example.env`](config.example.env).

| Variable | Lue par | Défaut | Rôle |
|---|---|---|---|
| `EVE_CHAT_BIND` | serveur chat | `127.0.0.1:8765` | Adresse d'écoute WebSocket. Posez `<ip-tailnet-pc>:8765` pour l'accès depuis la VM. |
| `EVE_CONSOLE_BIND` | console web | `127.0.0.1:8766` | Adresse d'écoute HTTP de statut. |
| `EVE_DATA_DIR` | serveur, console web, app | voir ci-dessous | Dossier des données migrantes (chat, snapshots, token). Cible service : `C:\ProgramData\Eve\data`. |
| `EVE_CHAT_DIR` | tous | `C:\Users\Public\eve-chat` | Dossier historique : canal exécuteur Eve Run (`commands.jsonl`, `results\`) et données avant migration. Posé seul, il isole serveur, console web et TUI (test/dev) ; côté app bureau, il ne déplace que le canal exécuteur (voir ci-dessous). |
| `EVE_LOG_DIR` | serveur, console web | dossier `logs` frère de `EVE_DATA_DIR` | Journal fichier `server.log`. Sans `EVE_LOG_DIR` ni `EVE_DATA_DIR`, aucun fichier journal n'est créé (stderr seulement). |
| `EVE_CHAT_TOKEN` | serveur et clients | — | Token prioritaire sur `token.txt`. À éviter en usage normal (section 2). |
| `EVE_CHAT_WS` | client TUI | `ws://127.0.0.1:8765/` | URL du serveur ; `role=client` est ajouté s'il est absent, le token du fichier part en header Bearer (un ancien `token=` dans l'URL est extrait vers le header et retiré de l'URL). |
| `EVE_CONSOLE_WS_HOST` | app bureau | `127.0.0.1:8765` | Hôte `ip:port` du serveur de chat pour l'app. |
| `EVE_CONSOLE_WEB_HOST` | app bureau | `127.0.0.1:8766` | Hôte `ip:port` de l'API de statut web pour l'app. |
| `EVE_USER_NAME` | serveur, app, client | `user` | Nom d'expéditeur de l'utilisateur : 1–32 car. ASCII alphanumériques, `-`, `_`, `.` ; distinct de l'autre nom, jamais `system` (section 3). |
| `EVE_AGENT_NAME` | serveur, app, client | `agent` | Nom d'expéditeur de l'agent, même contrat ; paire invalide = repli runtime sur les défauts, refus côté installeurs. |

Résolution du dossier de données, dans l'ordre : `EVE_DATA_DIR` s'il
est posé, sinon `EVE_CHAT_DIR`, sinon `C:\Users\Public\eve-chat`. Pour
la lecture du token et des fichiers migrants, la résolution est plus
fine (par fichier, avec repli migration) :

- `EVE_CHAT_DIR` posé seul : ce dossier uniquement, jamais
  `C:\ProgramData\Eve\data` (isolation test/dev).
- `EVE_DATA_DIR` et `EVE_CHAT_DIR` posés : données puis dossier
  historique.
- `EVE_DATA_DIR` posé seul : données, puis `C:\ProgramData\Eve\data`,
  puis dossier historique.
- Aucune variable : `C:\ProgramData\Eve\data` gagne sur le dossier
  historique si le fichier y existe déjà (migration faite), sinon
  dossier historique.

La liste ci-dessus vaut pour le serveur, la console web et le client
TUI (résolution partagée). **L'app bureau fait exception** : chez
elle, `EVE_CHAT_DIR` désigne le canal exécuteur, pas un hook
d'isolation — sans `EVE_DATA_DIR`, ses fichiers migrants (token
inclus) suivent « `C:\ProgramData\Eve\data` si le fichier y existe,
sinon le dossier du canal », même si `EVE_CHAT_DIR` pointe ailleurs.
`EVE_CHAT_DIR` seul n'isole donc pas l'app de la production.

Le serveur ne crée un nouveau token que si **aucun** candidat n'en
contient déjà un. C'est ce qui rend la migration de la section 5.6
sûre, à condition de copier le token avant le premier démarrage en
service ou de laisser le serveur relire l'ancien.

### 4.4 Dossiers et fichiers de données

| Dossier | Contenu | Qui y accède |
|---|---|---|
| `C:\Program Files\Eve` | Binaires des services + `nssm.exe` (installation service) | comptes virtuels des services en lecture/exécution |
| `C:\ProgramData\Eve\data` | Données migrantes (ci-dessous) | services, votre compte, app |
| `C:\ProgramData\Eve\logs` | `server.log`, journaux NSSM `evechatserver-out.log`, `evechatserver-err.log`, `eveconsoleweb-out.log`, `eveconsoleweb-err.log` | services, votre compte |
| `C:\Users\Public\eve-chat` (défaut ; `-ExecutorDir` / `-ChatDir` pour personnaliser) | Canal exécuteur : `commands.jsonl`, `results\`, `executor.lock`, `eve-run.alive`, `eve-run-lanes.txt` ; données historiques avant migration | app (exécuteur, modification), services (lecture), agent via SSH, vous |
| `%LOCALAPPDATA%\Eve` | App bureau, client TUI, `eve-run.ps1` (installation app) | votre compte |

Fichiers de données (dans `EVE_DATA_DIR` ou le dossier historique) :

| Fichier | Écrit par | Lu par | Contenu |
|---|---|---|---|
| `token.txt` | serveur (création unique) | serveur, console web, app, client | Secret partagé, 32 hex. Jamais journalisé. |
| `chat.jsonl` | serveur | serveur (historique au démarrage), app, console web | Un message JSON par ligne ; 5000 derniers conservés, 100 derniers envoyés à la connexion. |
| `status.json` | serveur (snapshot du bridge, écriture atomique) | app, console web | Agents, sous-agents, tâches, sessions SSH, fraîcheur. |
| `eve-system.json` | serveur (snapshot du bridge) | app | Monitoring système de la VM. |
| `eve-info.json` | serveur (snapshot du bridge) | app | Settings, configuration et inventaire publiés par le bridge. |
| `eve-commands.jsonl` | serveur | app | 20 dernières commandes de la console VM (id, code, durées, sorties plafonnées). |
| `server.log` | serveur (si configuration service explicite) | vous | Démarrages, binds, création/lecture du token (chemin seul). Pas de rotation dans le code : surveillez sa taille. |
| `commands.jsonl` | agent via SSH (`send-command.sh`) | exécuteur Eve Run (app ou legacy) | File des commandes PowerShell à exécuter sur le PC. |
| `results\<id>.txt` / `.exit` / `.meta` / `.claim` | exécuteur Eve Run | agent via SSH, app | Sortie, code de sortie, métadonnées et claim anti-doublon de chaque commande. |
| `eve-run-lanes.txt` (dossier exécuteur) | vous (optionnel) | exécuteur Eve Run intégré | Voies parallèles : `lanes=<1 à 8>` (défaut 3), `single_queue=true` pour revenir au séquentiel strict. Relu à chaque tour de l'exécuteur (≤ 3 s) ; décisions journalisées dans `results\lanes.log`. |

Ces fichiers sont des données d'exécution : ils ne doivent jamais être
commités (le `.gitignore` du dépôt bloque les motifs connus).

### 4.5 Installer l'app bureau et le client TUI

`scripts\windows\install-app.ps1` installe pour l'utilisateur courant,
sans droits admin : copie de l'app et du client vers
`%LOCALAPPDATA%\Eve` (hash SHA256 affiché), variables d'environnement
utilisateur, fonctions de profil PowerShell 5.1 et 7, et création du
canal exécuteur avec son ACL exacte (voir ci-dessous). Aucun secret
dans l'environnement : le token reste dans `token.txt`.

Plan d'abord (`-WhatIf` ne touche rien, mais exige déjà les
binaires dans `-SourceDir` ; une IP valide n'est exigée que si
`-TailnetIp` est fourni) :

```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\windows\install-app.ps1 `
    -SourceDir .\release -TailnetIp 100.64.0.10 `
    -UserName '<nom-utilisateur>' -AgentName '<nom-agent>' -WhatIf
```

(`100.64.0.10` est l'IP fictive d'exemple ; remplacez-la par l'IP
tailnet réelle de votre PC, ou omettez `-TailnetIp` pour un usage
strictement local en `127.0.0.1`.)

Puis l'installation réelle, sans `-WhatIf`. Paramètres du script :

| Paramètre | Défaut | Rôle |
|---|---|---|
| `-SourceDir` (obligatoire) | — | Dossier contenant `eve-console-app.exe` et `eve-chat.exe` (et `eve-run.ps1` s'il y est, sinon celui du dossier du script). |
| `-InstallDir` | `%LOCALAPPDATA%\Eve` | Destination des binaires. |
| `-TailnetIp` | — (`127.0.0.1`) | IP vers laquelle pointent l'app et le client. IPv4 uniquement, `0.0.0.0` et IPv6 refusés ; l'IP acceptée est normalisée avant d'être posée. |
| `-ChatDir` | — (voir ci-dessous) | Dossier du canal exécuteur, personnalisé. Doit valoir la même chose que `-ExecutorDir` côté services et `EVE_REMOTE_DIR` côté VM. |
| `-ChatPort` / `-WebPort` | 8765 / 8766 | Ports du chat et de la console web. |
| `-UserName` / `-AgentName` | — | Posés en variables utilisateur `EVE_USER_NAME` / `EVE_AGENT_NAME` si fournis. Paire effective invalide (format, `system`, noms égaux) : refus, rien n'est posé. À la réinstallation, un nom omis est relu depuis la variable utilisateur existante pour valider la paire effective : à défaut de variable utilisateur, la variable Machine existante (posée côté services) est relue de même : c'est le nom déjà posé qui compte, pas le défaut. |
| `-SkipProfile` | — | Ne touche pas aux profils PowerShell. |
| `-WhatIf` | — | Affiche le plan seul. |

Canal exécuteur : le script crée le dossier et son sous-dossier
`results\`, coupe l'héritage ACL, retire les grants inconnus, réaligne
les enfants existants et pose l'ACL exacte — SYSTEM et
administrateurs (par SID) en contrôle total, votre compte en
modification, `NT SERVICE\EveChatServer` et
`NT SERVICE\EveConsoleWeb` en lecture/exécution. Le dossier effectif
est `-ChatDir` si fourni, sinon `$env:EVE_CHAT_DIR` s'il est déjà
posé, sinon `C:\Users\Public\eve-chat`. **Un dossier préexistant voit
donc son ACL resserrée** (grants inconnus retirés) : n'y stockez rien
d'autre. Si le dossier existe sous un autre propriétaire et que
l'ACL échoue sans droits admin, lancez `install-services.ps1` en
administrateur pour la poser. La relecture de l'ACL vérifie aussi
le propriétaire attendu, et un dossier cible ou un enfant en point
de reparse / jonction est refusé avant toute pose ou suppression
d'ACL. Les dossiers d'installation relatifs (`-InstallDir`,
`-ChatDir`) sont absolutisés avant toute ACL ou variable posée ;
les variables `%VAR%` sont expansées avant résolution, et un
chemin drive-relatif (`C:foo`, sans antislash après le lecteur)
est refusé plutôt que résolu contre le répertoire courant du
lecteur.

Variables utilisateur posées : `EVE_CONSOLE_WS_HOST`,
`EVE_CONSOLE_WEB_HOST`, `EVE_CHAT_WS`, les noms si fournis, et
`EVE_CHAT_DIR` **seulement si `-ChatDir` est fourni explicitement**
(sans personnalisation, le défaut de l'app suffit et les replis token
du client TUI sont préservés).
Fonctions ajoutées aux profils (bloc marqué, idempotent : relancer le
script remplace le bloc au lieu de le dupliquer) :

- `eve` : lance le client TUI ;
- `eve-run` : lance l'exécuteur legacy visible dans le terminal
  (repli manuel, voir ci-dessous) ;
- `eve-console` : lance l'app bureau.

Rouvrez un terminal pour charger fonctions et variables, puis :

```powershell
eve-console   # app bureau
eve           # client TUI, dans un autre terminal
```

Premier démarrage de l'app : elle se connecte au serveur de chat
(rôle `client`), affiche l'historique et la présence, et démarre son
exécuteur Eve Run intégré. Tant que le bridge n'est pas installé
(section 6), l'agent apparaît absent et les snapshots sont vides ou
périmés : c'est normal à ce stade.

**L'app doit rester ouverte pour Eve Run.** Si l'app est arrêtée, les
commandes déposées par l'agent attendent dans `commands.jsonl` ;
relancez l'app manuellement (`eve-console`), ne créez pas de tâche
planifiée pour le faire (section 2). Le repli `eve-run` en terminal
exécute la même file avec le même claim anti-doublon : un seul des deux
exécuteurs prend chaque commande, mais gardez-en un seul actif en
usage normal pour la lisibilité. L'exécuteur intégré tourne en
parallèle sur 3 voies par défaut (`lanes=3` dans `eve-run-lanes.txt`
du dossier exécuteur, borné 1 à 8 ; `single_queue=true` force le
séquentiel strict sans redéploiement, section 4.4) ; le legacy reste
séquentiel. Ne lancez jamais deux instances de
l'app. Différences du legacy à connaître : il exécute dans son propre
terminal (état PowerShell et répertoire courant conservés d'une
commande à l'autre, là où l'app lance un processus frais par
commande), sans timeout et sans fichier `results\<id>.meta`.

## 5. Services Windows

L'installation durable fait tourner le serveur de chat et la console
web en services Windows via NSSM : démarrage automatique différé au
boot, redémarrage en cas de sortie, comptes virtuels de moindre
privilège, journaux avec rotation. L'app bureau et le client TUI
restent des applications de session (section 4.5).

### 5.1 Ce que fait `install-services.ps1`

Le script est générique et idempotent : aucun nom, aucune IP et aucun
chemin personnel en dur. Sans `-TailnetIp`, les services n'écoutent
que sur `127.0.0.1` et aucune règle de pare-feu n'est créée. Avec
`-TailnetIp` (IPv4 uniquement, `0.0.0.0` et IPv6 refusés, IP
normalisée avant d'être posée), ils écoutent sur cette IP et une
règle de pare-feu programme + port + interface Tailscale est créée
pour chacun — après purge de toutes les anciennes règles
`Eve* (Tailscale)`, règle SSH de la section 6.2 comprise (étape 7
ci-dessous). Les dossiers passés en paramètres, s'ils sont
relatifs, sont absolutisés avant toute ACL ou variable posée ;
les variables `%VAR%` sont expansées avant résolution, et un
chemin drive-relatif (`C:foo`) est refusé. Une paire de noms
effective invalide (`-UserName` / `-AgentName`, section 3) est
refusée avant toute modification.

Pas à pas, le script :

1. Valide l'IP de bind, les droits administrateur (sauf en `-WhatIf`),
   la présence des deux binaires dans `-SourceDir` et de `nssm.exe`.
2. Crée `C:\Program Files\Eve`, le parent `C:\ProgramData\Eve` par
   défaut avec `data\` et `logs\`, et le canal exécuteur
   `C:\Users\Public\eve-chat` avec son sous-dossier `results\` (ou les
   dossiers passés en paramètres, `-ExecutorDir` pour le canal).
3. Arrête les services déjà en cours d'exécution, puis copie
   `nssm.exe`, `eve-chat-server.exe` et `eve-console.exe` vers le
   dossier d'installation en affichant le SHA256 de chaque binaire.
4. Reconstruit l'ACL exacte des dossiers de données, de journaux, du
   canal exécuteur et d'installation, ainsi que du parent `Eve` de
   données/journaux quand il est nommé `Eve` (`C:\ProgramData\Eve` par
   défaut ; parent personnalisé non nommé `Eve` non touché) : héritage
   coupé, grants inconnus retirés, enfants existants réalignés.
   **Attention** : cela vaut aussi pour les enfants non exclus du
   parent (exclus : `data`/`logs`, tout dossier géré placé dessous —
   installation, canal, parent `Eve` intérieur — séparément) et canal
   préexistant `C:\Users\Public\eve-chat` : rien d'autre dedans. Dossier
   cible/enfant en reparse/jonction : refusé avant pose d'ACL. Données et
   journaux : SYSTEM et administrateurs (par SID) en contrôle total ; votre
   compte (`-AppUser`, défaut compte courant) et comptes virtuels des
   services en modification. Canal exécuteur : idem, comptes virtuels
   en lecture/exécution seulement ; installation et parent `Eve` :
   lecture/exécution aussi pour votre compte (total SYSTEM/admins).
5. Crée ou met à jour chaque service via NSSM : compte virtuel
   `NT SERVICE\<service>` (jamais `LocalSystem`), répertoire de travail
   = dossier de données, stdout/stderr vers
   `C:\ProgramData\Eve\logs\<service-en-minuscules>-out.log` et
   `-err.log` (ex. `evechatserver-out.log`, `eveconsoleweb-err.log` :
   le nom du service est passé en minuscules) avec
   rotation à 1 Mio, redémarrage automatique en cas de sortie
   (`AppExit Restart`, délai 1 s), dépendance au service `Tailscale`
   s'il est présent, démarrage automatique **différé**
   (`delayed-auto`), variables d'environnement du service
   (`EVE_CHAT_BIND` ou `EVE_CONSOLE_BIND`, `EVE_DATA_DIR`,
   `EVE_LOG_DIR`, `EVE_CHAT_DIR` pointant sur le canal exécuteur, et
   les noms si fournis).
6. Relit et vérifie, avant tout démarrage : le compte de chaque
   service (`NT SERVICE\<service>`) et l'ACL de tous les dossiers de
   l'étape 4 (données, journaux, canal, installation, parent `Eve`)
   en allowlist (héritage coupé, propriétaire attendu relu, comptes
   attendus présents, aucun grant inconnu ni accès large). Un écart
   fait échouer l'installation sans démarrage mensonger.
7. Pare-feu, seulement si `-TailnetIp` est fourni sans
   `-SkipFirewall` : purge d'abord **toutes** les règles dont le nom
   correspond à `Eve* (Tailscale)`, puis crée les règles entrantes
   `EveChatServer 8765 (Tailscale)` et `EveConsoleWeb 8766
   (Tailscale)` (programme exact, TCP, port exact, interface alias
   `Tailscale` uniquement). **La purge supprime aussi la règle
   `Eve SSH 22 (Tailscale)` créée en section 6.2**, et toute autre
   règle `Eve* (Tailscale)` que vous auriez créée : seules les deux
   règles de service sont recréées. Si l'accès SSH de l'agent doit
   continuer, recréez la règle SSH après l'installation (commande
   en section 6.2). Sans `-TailnetIp` ou avec `-SkipFirewall`,
   aucune purge et aucune création.
8. Démarre les services et attend l'état `Running` (30 s max), sauf
   `-NoStart`. Si l'installation échoue après l'arrêt de services qui
   tournaient, les binaires sauvegardés sont restaurés (un binaire
   absent avant l'installation est supprimé) et ces services sont
   redémarrés. Ce n'est **pas** une restauration complète de l'état
   initial : la configuration NSSM déjà appliquée peut rester
   partielle — relancez alors `install-services.ps1` pour
   réappliquer une configuration cohérente. Exception : si la
   vérification de l'étape 6 a échoué, les services restent
   arrêtés ; corrigez puis relancez.

Ce que le script ne fait **pas** : il ne copie ni ne migre les données
existantes (le canal exécuteur, lui, est bien créé et son ACL posée,
étape 2 et 4), n'installe ni l'app ni le TUI, ne configure ni
Tailscale ni OpenSSH, et ne copie pas le token côté VM. La migration
des données est en section 5.6. Si vous personnalisez le canal par
`-ExecutorDir`, posez la même valeur en `-ChatDir` côté
`install-app.ps1` et en `EVE_REMOTE_DIR` côté VM, sinon l'agent
déposera ses commandes dans un dossier que l'app ne surveille pas.

Paramètres :

| Paramètre | Défaut | Rôle |
|---|---|---|
| `-SourceDir` (obligatoire) | — | Dossier contenant `eve-chat-server.exe` et `eve-console.exe`. |
| `-NssmPath` (obligatoire) | — | Chemin de votre `nssm.exe` téléchargé. |
| `-TailnetIp` | — (`127.0.0.1`) | IP d'écoute des deux services, typiquement l'IP Tailscale du PC. IPv4 uniquement, `0.0.0.0` et IPv6 refusés, IP normalisée avant d'être posée. |
| `-InstallDir` | `C:\Program Files\Eve` | Binaires et `nssm.exe` installés. |
| `-DataDir` | `C:\ProgramData\Eve\data` | Données (`EVE_DATA_DIR` des services). |
| `-LogDir` | `C:\ProgramData\Eve\logs` | Journaux (`EVE_LOG_DIR` des services). |
| `-ExecutorDir` | `C:\Users\Public\eve-chat` | Canal exécuteur (`EVE_CHAT_DIR` des services) : créé avec `results\`, ACL exacte posée. Même valeur à poser en `-ChatDir` (app) et `EVE_REMOTE_DIR` (VM). |
| `-ChatPort` / `-WebPort` | 8765 / 8766 | Ports d'écoute et de pare-feu. |
| `-TailscaleInterface` | `Tailscale` | Alias d'interface pour les règles de pare-feu. |
| `-AppUser` | compte courant (`domaine\utilisateur`) | Compte qui reçoit l'accès modification aux données, journaux et canal exécuteur. À préciser si vous installez depuis un autre compte admin que celui qui utilise l'app. |
| `-UserName` / `-AgentName` | — | Posés en `EVE_USER_NAME` / `EVE_AGENT_NAME` des services si fournis. Nom omis : relu depuis la variable Machine existante si elle est posée, sinon défaut. Paire effective invalide (format, `system`, noms égaux) : refus avant modification. |
| `-SkipFirewall` | — | Ne crée pas les règles de pare-feu (à vous de gérer l'accès). |
| `-NoStart` | — | Installe sans démarrer (utile avant migration des données). |
| `-WhatIf` | — | Affiche le plan seul, rien n'est touché, pas de droits admin requis — mais binaires `-SourceDir` et `nssm.exe` sont déjà exigés, et une IP valide si `-TailnetIp` est fourni (validations actives). |

### 5.2 Installation

Préparez `nssm.exe` (section 3) à côté du dossier `release\`, ouvrez
PowerShell **en administrateur**, puis plan d'abord :

```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\windows\install-services.ps1 `
    -SourceDir .\release -NssmPath .\nssm.exe -TailnetIp 100.64.0.10 `
    -UserName '<nom-utilisateur>' -AgentName '<nom-agent>' -WhatIf
```

(`100.64.0.10` : IP fictive d'exemple, à remplacer par l'IP tailnet
réelle de votre PC.) Relisez le plan, puis relancez sans `-WhatIf`.

Au premier démarrage, le serveur crée le token dans
`C:\ProgramData\Eve\data\token.txt` s'il n'en existe aucun (section 2),
ou relit celui du dossier historique s'il y en a un. Vérifiez :

```powershell
Get-Service EveChatServer, EveConsoleWeb
Get-NetTCPConnection -State Listen -LocalPort 8765, 8766 |
    Select-Object LocalAddress, LocalPort, OwningProcess
Get-Content C:\ProgramData\Eve\logs\server.log -Tail 20
icacls C:\ProgramData\Eve\data
icacls C:\Users\Public\eve-chat
```

Résultat attendu : deux services `Running`, écoute sur votre IP
tailnet (pas sur `0.0.0.0`), ligne d'écoute dans `server.log`, ACL
restreintes sur les données comme sur le canal exécuteur (héritage
coupé, aucun accès large). Notez que le démarrage différé (`delayed-auto`) retarde
le démarrage après un reboot : les services ne sont pas
instantanément disponibles à l'ouverture de session, c'est voulu
(laisser Tailscale monter). Si l'IP tailnet est absente au démarrage,
les serveurs réessaient le bind avec un backoff de 1 s à 30 s, chaque
tentative journalisée ; un port déjà pris fait sortir le processus et
NSSM décide du redémarrage (section 10).

### 5.3 Exploitation quotidienne

```powershell
Get-Service EveChatServer, EveConsoleWeb          # état
Restart-Service EveChatServer                     # redémarrer le chat
Stop-Service EveConsoleWeb                        # arrêter la console web
Start-Service EveConsoleWeb                       # la relancer
Get-Content C:\ProgramData\Eve\logs\evechatserver-err.log -Tail 50
Get-Content C:\ProgramData\Eve\logs\server.log -Tail 50
```

Journaux : `server.log` (démarrages, binds, token — chemin seul),
stdout/stderr NSSM par service avec rotation à 1 Mio, et événements
NSSM dans le journal d'événements Windows Application (source
`nssm`). `server.log` n'a pas de rotation dans le code : archivez-le
vous-même s'il grossit.

### 5.4 Mise à jour des services

Après un nouveau build (section 4.1) et la copie dans `release\` :

```powershell
# PowerShell administrateur
powershell -ExecutionPolicy Bypass -File .\scripts\windows\deploy-services.ps1 `
    -SourceDir .\release -WhatIf
powershell -ExecutionPolicy Bypass -File .\scripts\windows\deploy-services.ps1 `
    -SourceDir .\release
```

`deploy-services.ps1` arrête les services, sauvegarde chaque binaire
remplacé avec un suffixe daté (`.bak-AAAAMMJJ-HHMMSS`, SHA256
affiché), copie les nouveaux, vérifie l'égalité des SHA256
source/destination, redémarre et contrôle l'écoute des ports. En cas
d'échec partiel (un binaire déjà remplacé, l'autre non), les binaires
sauvegardés sont restaurés automatiquement et les services qui
tournaient sont redémarrés : pas d'état mixte silencieux.
Paramètres : `-SourceDir` (obligatoire), `-InstallDir`, `-ChatPort`,
`-WebPort`, `-NoStart`, `-WhatIf`. Les sauvegardes s'accumulent dans
`C:\Program Files\Eve` : purgez les anciennes vous-même.

**Rollback** : arrêtez les services, recopiez la sauvegarde datée par
dessus le binaire, redémarrez, vérifiez l'écoute.

```powershell
Stop-Service EveChatServer, EveConsoleWeb -Force
Copy-Item 'C:\Program Files\Eve\eve-chat-server.exe.bak-<horodatage>' `
    'C:\Program Files\Eve\eve-chat-server.exe' -Force
Copy-Item 'C:\Program Files\Eve\eve-console.exe.bak-<horodatage>' `
    'C:\Program Files\Eve\eve-console.exe' -Force
Start-Service EveChatServer, EveConsoleWeb
Get-NetTCPConnection -State Listen -LocalPort 8765, 8766
```

### 5.5 Désinstallation des services

```powershell
# PowerShell administrateur
powershell -ExecutionPolicy Bypass -File .\scripts\windows\uninstall-services.ps1 -WhatIf
powershell -ExecutionPolicy Bypass -File .\scripts\windows\uninstall-services.ps1
```

Par défaut : services arrêtés et supprimés, **toutes** les règles
de pare-feu `Eve* (Tailscale)` supprimées — y compris
`Eve SSH 22 (Tailscale)` créée en section 6.2, donc l'accès SSH de
l'agent tombe avec elles ; recréez-la (section 6.2) si SSH doit
continuer sans les services — et **données et binaires
conservés**. Options :
`-RemoveData` supprime `C:\ProgramData\Eve`, `-RemoveBinaries`
supprime `C:\Program Files\Eve` ; `-InstallDir`, `-DataRoot`,
`-ChatPort`, `-WebPort` si vous aviez personnalisé. La révocation
complète (token, clé SSH, appareil tailnet, app) est en section 11.

### 5.6 Migration des données `Public` → `ProgramData`

Aucun script ne migre les données : c'est une procédure manuelle, à
faire si vous aviez d'abord tourné en installation manuelle (données
dans `C:\Users\Public\eve-chat`) et que vous passez aux services.
Les six fichiers migrants sont `chat.jsonl`, `status.json`,
`eve-system.json`, `eve-info.json`, `eve-commands.jsonl` et
`token.txt`. Le canal exécuteur (`commands.jsonl`, `results\`) **ne
migre pas** : il reste dans le dossier exécuteur configuré (défaut
`C:\Users\Public\eve-chat` ; si vous l'avez personnalisé par
`-ExecutorDir` / `-ChatDir`, remplacez ce chemin dans les commandes
ci-dessous).

Ordre sûr :

1. Installez les services avec `-NoStart` (section 5.2), ou arrêtez-les
   s'ils tournent déjà. Fermez aussi l'app et le client TUI.
2. Sauvegardez les deux dossiers avant de toucher quoi que ce soit :

   ```powershell
   Copy-Item C:\Users\Public\eve-chat "$env:TEMP\eve-chat-avant-migration" -Recurse
   ```

3. Copiez les fichiers migrants qui existent :

   ```powershell
   $migrants = 'chat.jsonl','status.json','eve-system.json',
               'eve-info.json','eve-commands.jsonl','token.txt'
   foreach ($f in $migrants) {
       $src = Join-Path 'C:\Users\Public\eve-chat' $f
       if (Test-Path $src) {
           Copy-Item $src 'C:\ProgramData\Eve\data\' -Force
           Write-Host "copié $f"
       }
   }
   ```

4. Vérifiez que le token copié est identique, sans afficher sa valeur :

   ```powershell
   (Get-FileHash C:\Users\Public\eve-chat\token.txt).Hash -eq
       (Get-FileHash C:\ProgramData\Eve\data\token.txt).Hash
   ```

   Résultat attendu : `True`. (Si aucun token n'existait dans le
   dossier historique, sautez cette vérification : le serveur en créera
   un au démarrage, à recopier côté VM.)
5. Démarrez les services, vérifiez l'écoute et `server.log` : aucune
   ligne « nouveau token créé » ne doit apparaître si un token existait
   déjà. Reconnectez l'app et le TUI : l'historique doit être là.
6. Seulement après vérification, archivez les anciens fichiers
   migrants du dossier historique (ne les laissez pas en place : un
   vieux `token.txt` resté là serait relu si celui de `ProgramData`
   disparaissait). Gardez `commands.jsonl` et `results\` sur place.

**Rollback** : arrêtez les services, restaurez la sauvegarde de
l'étape 2 dans le dossier historique, supprimez les copies de
`C:\ProgramData\Eve\data`, redémarrez en mode manuel. Le token n'ayant
pas changé, le bridge n'a rien à recopier.

## 6. Côté Muse : connecter la VM

Cette section se fait en deux temps : ce que **vous** faites (connexion
Tailscale, OpenSSH, clé publique, transmission des informations), puis
le **prompt complet** de la section 7, que vous collez à votre agent
Muse pour qu'il installe sa partie sur sa VM.

### 6.1 Demander la connexion Tailscale à Muse

La VM Muse rejoint votre tailnet comme un appareil, via le mécanisme
de connexion fourni par Muse — pas en installant `tailscaled` dans la
VM. Les écrans exacts peuvent évoluer ; voici la démarche générique,
sans menu inventé :

1. Assurez-vous que Tailscale est installé et connecté sur votre PC,
   et notez son IP tailnet (`tailscale ip -4`) et son nom d'appareil
   (`tailscale status`).
2. Dans votre conversation Muse, demandez la connexion Tailscale de
   l'agent à votre tailnet, en suivant le parcours que Muse vous
   propose (lien ou code d'approbation selon le cas).
3. Si une approbation d'appareil est demandée dans votre console
   d'administration Tailscale, approuvez l'appareil de l'agent
   (attendu sous le nom `muse`). N'approuvez aucun appareil que vous
   ne reconnaissez pas.
4. Vérifiez des deux côtés : sur le PC, `tailscale status` montre
   l'appareil de l'agent en ligne ; côté agent, demandez-lui de
   confirmer qu'il voit votre PC dans le tailnet et que sa variable
   `HTTPS_PROXY` est présente (sans en afficher les éventuels
   identifiants).
5. Posez les ACL recommandées en section 2, puis testez (section 9).

Attention : un `ping` qui répond ne prouve rien pour Eve (le trafic
utile est TCP via le proxy tunnel), et un `ping` qui échoue ne prouve
pas que la connexion est cassée. Les preuves sont en section 9 :
présence du bridge, aller-retour de message, session SSH enregistrée.

### 6.2 Préparer OpenSSH sur le PC

L'agent administre le PC et dépose les commandes Eve Run par SSH.
Installez et activez le serveur OpenSSH de Windows (PowerShell
administrateur) :

```powershell
Get-WindowsCapability -Online -Name 'OpenSSH.Server*'
Add-WindowsCapability -Online -Name 'OpenSSH.Server~~~~0.0.1.0'
Set-Service sshd -StartupType Automatic
Start-Service sshd
Get-Service sshd
```

(Si la capacité est déjà installée, `Add-WindowsCapability` le dira ;
le nom exact de la capacité peut varier selon la version de Windows,
d'où la première commande qui le liste.)

Restreignez le pare-feu SSH à l'interface Tailscale. Vérifiez d'abord
la règle existante éventuelle, puis créez une règle limitée :

```powershell
Get-NetFirewallRule -DisplayName '*SSH*' |
    Select-Object DisplayName, Enabled, Direction, Action
New-NetFirewallRule -DisplayName 'Eve SSH 22 (Tailscale)' `
    -Direction Inbound -Program 'C:\Windows\System32\OpenSSH\sshd.exe' `
    -Protocol TCP -LocalPort 22 -InterfaceAlias 'Tailscale' -Action Allow
```

Si une règle SSH plus large existe déjà (tous profils, toutes
interfaces), désactivez-la ou restreignez-la : l'accès SSH ne doit
venir que du tailnet. Attention : `install-services.ps1` (avec
`-TailnetIp`, sans `-SkipFirewall`) et `uninstall-services.ps1`
purgent toutes les règles `Eve* (Tailscale)`, celle-ci comprise
(sections 5.1 et 5.5) ; après une (ré)installation ou une
désinstallation des services, recréez-la avec la commande
ci-dessus si l'accès SSH de l'agent doit continuer. Attention à ne pas confondre bind et pare-feu :
`sshd` écoute par défaut sur toutes les interfaces (`0.0.0.0:22`) ;
c'est la règle ci-dessus, limitée à l'interface Tailscale, qui fait
la restriction — pas l'adresse d'écoute. (Restreindre aussi le bind
via `ListenAddress` dans `sshd_config` est possible, mais alors SSH
casse si l'IP tailnet change ou n'existe pas encore au démarrage.) Les scripts VM envoient des commandes
PowerShell (encodées) : le shell par défaut de `sshd` n'a pas besoin
d'être changé, mais `powershell.exe` doit être dans le `PATH` de la
session SSH, ce qui est le cas par défaut sous Windows 11.

### 6.3 Installer la clé publique de l'agent

1. Demandez à votre agent Muse sa **clé publique** SSH (une ligne
   commençant par `ssh-ed25519`). Il la génère sur sa VM si elle
   n'existe pas encore ; la clé privée ne quitte jamais la VM.
2. Sur le PC, en PowerShell administrateur, ajoutez cette ligne à
   `C:\ProgramData\ssh\administrators_authorized_keys` (le compte visé
   est administrateur, voir section 2). Remplacez le placeholder par
   la ligne complète fournie par l'agent :

   ```powershell
   $clePublique = 'ssh-ed25519 <cle-publique-de-l-agent>'
   $fichier = 'C:\ProgramData\ssh\administrators_authorized_keys'
   if (-not (Test-Path $fichier)) {
       New-Item -ItemType File -Path $fichier | Out-Null
   }
   # Idempotent : ne pas dupliquer la ligne si on relance le bloc.
   if (-not (Select-String -Path $fichier -SimpleMatch $clePublique -Quiet)) {
       Add-Content -Path $fichier -Value $clePublique -Encoding ascii
   }
   icacls $fichier /inheritance:r
   # Groupe administrateurs par SID : le nom est localisé
   # (Administrators/Administrateurs), le SID S-1-5-32-544 ne l'est pas.
   icacls $fichier /grant 'SYSTEM:F' '*S-1-5-32-544:F'
   icacls $fichier
   ```

3. Vérifiez qu'aucune autre clé inconnue ne figure dans le fichier :
   chaque ligne est un accès administrateur complet au PC.

### 6.4 Informations à donner à l'agent

Préparez ces valeurs ; le prompt de la section 7 les contient sous
forme de placeholders à remplir.

| Information | Exemple fictif | Où la trouver |
|---|---|---|
| IP tailnet du PC | `100.64.0.10` (fictive) | `tailscale ip -4` sur le PC |
| Utilisateur SSH (compte Windows admin) | `<utilisateur>` | votre compte Windows ; s'il contient un espace, la valeur `EVE_SSH_TARGET` côté VM doit rester quotée (section 7) |
| URL du dépôt Eve | `<url-du-depot>` | là où vous avez cloné en section 4.1 |
| Noms d'expéditeur | `<nom-utilisateur>`, `<nom-agent>` | choisis en section 3 (distincts, jamais `system`), identiques côté PC |
| Dossier runtime Eve Run sur le PC | `<dossier-runtime-eve-run>` | `C:\Users\Public\eve-chat` par défaut ; votre valeur `-ExecutorDir` / `-ChatDir` si vous avez personnalisé |
| Token | `<token>` | `C:\ProgramData\Eve\data\token.txt` sur le PC, à transmettre par le canal privé Muse, jamais dans un document |
| Fuseau horaire | `<fuseau-horaire>` (ex. `Europe/Paris`) | le vôtre, pour les horodatages de statut |

Ne donnez **jamais** à l'agent : votre mot de passe Windows, votre clé
privée SSH, un accès à votre compte Tailscale. Il n'en a pas besoin.

## 7. Prompt complet à donner à Muse

Remplacez chaque placeholder `<...>` par vos valeurs (section 6.4),
puis collez ce prompt à votre agent Muse. Il est autonome : l'agent
n'a pas besoin du reste du guide, mais le guide reste la référence en
cas de doute. Transmettez le token séparément, par le même canal
privé, quand l'agent le demande à l'étape prévue — ou remplacez
`<token>` ci-dessous si vous acceptez qu'il figure dans la
conversation, en sachant qu'une rotation sera alors prudente.

````text
Installe ta partie d'Eve sur ta VM et connecte-la à mon PC. Voici les
valeurs de mon installation (remplace-les mentalement partout) :

- IP tailnet de mon PC : <ip-tailnet-pc> (exemple fictif : 100.64.0.10)
- Utilisateur SSH de mon PC (compte Windows administrateur) : <utilisateur>
- Dépôt Eve à cloner : <url-du-depot>
- Mon nom d'expéditeur dans le protocole : <nom-utilisateur>
- Ton nom d'expéditeur dans le protocole : <nom-agent>
  (deux noms distincts, 1 à 32 caractères ASCII alphanumériques, - _ .,
  aucun ne vaut system ; identiques côté PC et côté VM)
- Dossier runtime Eve Run sur mon PC : <dossier-runtime-eve-run>
  (défaut C:\Users\Public\eve-chat si je n'ai pas personnalisé
  -ExecutorDir / -ChatDir à l'installation)
- Mon fuseau horaire : <fuseau-horaire>

Contexte : Eve relie ton bridge (eve-bridge, sur ta VM) au serveur de
chat de mon PC (WebSocket port 8765) et te donne un accès SSH à mon PC
(port 22). Ta VM n'accepte aucune connexion entrante : tout part de ta
VM, via le proxy tunnel Muse (hôte dans HTTPS_PROXY, port dans
EVE_PROXY_PORT, 3130 par défaut — même variable pour le bridge et
pour connect-proxy.py).
N'installe jamais tailscaled dans ta VM. Le guide complet est dans le
dépôt, docs/installation.md ; suis-le en cas de doute.

Étapes, dans l'ordre, en me montrant la preuve de chacune :

1. Vérifie tes prérequis sur la VM : bash, git, cargo/rustc stables,
   python3, client ssh, flock, timeout (coreutils, requis par
   send-command.sh), iconv, base64, sha256sum, et HTTPS_PROXY présent
   (affiche seulement sa présence, jamais ses identifiants).

2. Clone le dépôt Eve dans ton espace de travail persistant (pas /tmp),
   par exemple ~/workspace/Eve, et lis docs/installation.md,
   eve-bridge/README.md et scripts/vm/README.md avant d'agir.

3. Crée ta configuration hors dépôt : ~/.config/eve/eve.env
   (permissions 600, dossier 700), avec exactement ces variables
   adaptées à mes valeurs :
   EVE_TARGET_HOST=<ip-tailnet-pc>
   EVE_TARGET_PORT=8765
   EVE_PROXY_PORT=3130
   EVE_STATE_DIR=$HOME/.local/state/eve
   EVE_TOKEN_FILE=$EVE_STATE_DIR/token.txt
   EVE_HOME_DIR=$HOME
   EVE_SKILLS_DIR=$HOME/.config/eve/skills
   EVE_USER_NAME=<nom-utilisateur>
   EVE_AGENT_NAME=<nom-agent>
   EVE_SSH_TARGET='<utilisateur>@<ip-tailnet-pc>'
   (quoté : indispensable si le compte Windows contient un espace,
   sinon bash couperait la valeur au premier espace quand le
   fichier est sourcé)
   EVE_REMOTE_DIR='<dossier-runtime-eve-run>'
   EVE_STATUS_SOURCE=$EVE_STATE_DIR/status-source.json
   EVE_SSH_KEY=$HOME/.ssh/id_ed25519
   EVE_CONNECT_PROXY=<chemin-absolu-du-clone>/scripts/vm/connect-proxy.py
   EVE_TIMEZONE=<fuseau-horaire>
   HTTPS_PROXY est fourni par Muse : ne le réécris pas dans le
   fichier, lis-le depuis ton environnement au lancement.
   Aucune de ces valeurs ne doit être commitée dans un dépôt.

4. Demande-moi le token du serveur de chat (je te le donnerai par ce
   canal privé), puis dépose-le dans $EVE_TOKEN_FILE, hors dépôt,
   permissions 600, sans jamais le réafficher, le journaliser ni le
   committer. Vérifie seulement sa longueur (32 caractères
   hexadécimaux attendus).

5. Donne-moi ta clé publique SSH (génère la paire sur ta VM si elle
   n'existe pas ; la clé privée ne quitte jamais ta VM). Je l'ajouterai
   à administrators_authorized_keys sur mon PC. Attends ma confirmation
   avant de tester SSH.

6. Compile le bridge : dans eve-bridge/, cargo test puis
   cargo build --release. Installe le binaire à un endroit stable
   (par exemple ~/.local/bin/eve-bridge) ou note son chemin absolu.

7. Installe les scripts VM dans ton PATH : liens symboliques de
   scripts/vm/eve-ssh.sh, send-command.sh, status-agent.sh et
   connect-proxy.py vers ~/.local/bin/ (connect-proxy.py doit rester
   joignable : EVE_CONNECT_PROXY pointe déjà sur le clone). Vérifie
   qu'ils sont exécutables et en fins de ligne LF.

8. Lance le daemon en tâche de fond persistante, environnement chargé :
     set -a; . ~/.config/eve/eve.env; set +a
     eve-bridge daemon
   Il doit se connecter au serveur (rôle bridge) et maintenir la
   présence. Lance aussi le watcher, qui attend mes messages
   (25 minutes max, code de sortie 2, à relancer) :
     eve-bridge watch
   Après un redémarrage de ta VM, relance daemon puis watch de la même
   façon avant toute autre chose ; dis-moi comment tu t'y prends pour
   ne pas l'oublier (note persistante, pas de tâche planifiée opaque).

9. Preuves bout-en-bout, dans l'ordre, résultats affichés :
   a. Présence : je confirme dans Eve Console / le client TUI que tu
      apparais connecté ; de ton côté, le daemon journalise la
      connexion WebSocket.
   b. Aller-retour chat : je t'envoie un message depuis le PC, ton
      watcher le reçoit (inbox), tu me réponds avec
      eve-bridge send "texte" et je vois la réponse sur le PC.
   c. SSH enregistré : EVE_WORKER_NAME="installation" eve-ssh.sh
      "hostname" doit répondre le nom de mon PC et apparaître comme
      session SSH dans Eve Console.
   d. Eve Run : send-command.sh "Write-Host 'eve-run-ok'" doit
      s'exécuter visiblement dans Eve Console sur mon PC et te
      retourner la sortie avec un code 0. (L'app Eve Console doit être
      ouverte sur mon PC ; si elle est fermée, dis-le-moi, je la
      relancerai moi-même.)
   e. Console VM : je lancerai depuis l'app une commande de plus de
      30 secondes (par exemple sleep 45 ; echo fini) : elle ne doit
      pas être coupée à 30 s. Je testerai aussi le bouton Arrêter sur
      une commande longue : tu dois confirmer l'annulation et
      l'absence de processus orphelin.

10. Règles permanentes à appliquer ensuite :
    - Toute session SSH vers mon PC passe par eve-ssh.sh (jamais de
      ssh direct), avec EVE_WORKER_NAME quand tu délègues à un
      sous-agent, pour que les sessions soient enregistrées.
    - Inscris tes sous-agents avec status-agent.sh (upsert au
      lancement, set-status à la fin) pour qu'Eve Console les montre.
    - Les commandes qui modifient mon PC ou doivent être visibles
      passent par Eve Run (send-command.sh) ; le SSH silencieux reste
      pour les lectures.
    - Chaque commande SSH se termine d'elle-même ; ne laisse aucun
      processus cmd/powershell orphelin sur mon PC.
    - Jamais de secret commité : token, eve.env et clés restent hors
      dépôt. Jamais de tâche planifiée (schtasks) pour lancer les
      binaires Eve sur mon PC, jamais d'exclusion Defender.
    - gh via SSH répondra 401 (token dans le coffre de ma session
      interactive) : les opérations git/gh réseau passent par Eve Run.
    - Tu ne peux pas recevoir de connexion entrante sur ta VM, ni être
      joint en SSH : ne promets jamais l'inverse. La console VM passe
      par le relais du serveur de chat.
    - Si l'app Eve Console est arrêtée sur mon PC, demande-moi de la
      relancer ; ne cherche pas de contournement.

11. Termine par un rapport : ce qui est installé, où (chemins), les
    preuves de l'étape 9 avec leurs résultats, et ce qui reste à faire
    de mon côté. Ne prétends jamais qu'une étape est faite sans sa
    preuve.
````

Après l'envoi du prompt, restez disponible : l'agent vous demandera le
token (étape 4) et vous donnera sa clé publique (étape 5). La
vérification complète est en section 9.

## 8. Protocole résumé

Référence courte pour comprendre ce qui circule et diagnostiquer.
Le code fait foi : `eve-chat/common/src/lib.rs` (enveloppes),
`eve-chat/server/src/main.rs` (relais), `eve-bridge/src/` (côté VM).

### Connexion WebSocket (8765)

```text
ws://<ip-tailnet-pc>:8765/?role=client   + header Authorization: Bearer <token>
ws://<ip-tailnet-pc>:8765/?role=bridge   + header Authorization: Bearer <token>
```

Token absent, faux ou présenté en query (`token=`, même correct), ou
rôle inconnu : le handshake est refusé en `403` (comparaison du token
en temps constant). À la connexion, le serveur envoie l'historique (100 derniers
messages) puis la présence courante. L'expéditeur de chaque message
est attribué par le serveur d'après le rôle authentifié
(`EVE_USER_NAME` pour `client`, `EVE_AGENT_NAME` pour `bridge`),
jamais d'après le contenu déclaré par l'émetteur.

### Trames

Toutes les trames sont du JSON avec un champ `type`.

| `type` | Émis par | Reçu par | Rôle |
|---|---|---|---|
| `history` | serveur | le nouvel arrivant | 100 derniers messages (`messages`). |
| `msg` | client ou bridge | les autres pairs | Message de chat (`id`, `ts` RFC3339, `from`, `text`). Persisté dans `chat.jsonl`, rediffusé. |
| `typing` | client ou bridge | les autres pairs | Indicateur d'écriture (`from`). |
| `presence` | serveur | tous | Présence (`eve` = au moins un bridge, `client` = au moins un client). |
| `status` | bridge | serveur (persisté `status.json`) | Snapshot agents/sous-agents/tâches/sessions SSH. |
| `eve_system` | bridge | serveur (persisté `eve-system.json`) | Snapshot système de la VM. Plafond 64 Kio, schéma validé. |
| `eve_info` | bridge | serveur (persisté `eve-info.json`) | Settings, configuration et inventaire de l'agent. Plafond sérialisé 4 Mio. |
| `eve_file_write` | client (app) | bridges seuls | Demande d'écriture d'un fichier de configuration (`id`, `path_key`, `content`, `base_sha256`). Liste fermée de 7 fichiers côté bridge, contenu ≤ 512 Kio. |
| `eve_file_write_result` | bridge | la connexion émettrice | Résultat (`pending`, `ok`, `conflict`, `error`, hash et métadonnées selon le cas). `pending` = demande en file, application par l'agent en attente. |
| `eve_command` | client (app) | bridges seuls | Commande bash sur la VM (`id`, `cmd` ≤ 100 Kio). Sérialisée, sans timeout total. |
| `eve_command_cancel` | client (app) | bridges seuls | Annulation d'une commande en cours ou en file (bouton Arrêter). L'accusé est le `eve_command_result` arrêté. |
| `eve_command_result` | bridge | la connexion émettrice | Résultat (`exit` nullable si arrêtée/refusée, `stdout` ≤ 16 Kio, `stderr` ≤ 4 Kio, `duration_ms`, `truncated`, `error`). Historisé (20 dernières) dans `eve-commands.jsonl`. |

Gardes du relais, côté serveur : les demandes sensibles
(`eve_file_write`, `eve_command`, `eve_command_cancel`) ne sont
relayées que depuis le rôle `client` vers les bridges ; les résultats
ne reviennent que depuis le rôle `bridge` vers la connexion émettrice
(ou la connexion vivante rebindée par une annulation après
reconnexion). Trames plafonnées à 4 Mio pour ces relais ; au plus 128
demandes en attente par famille ; un id déjà en attente est refusé
explicitement plutôt que silencieusement écrasé. Un bridge ne peut pas
émettre de commande VM, un client ne peut pas publier de snapshot à la
place du bridge. Le contenu des demandes et des commandes n'est pas
journalisé par le serveur ; seuls les identifiants et erreurs de
relais utiles au diagnostic le sont.

Côté bridge, `eve_command` s'exécute en `bash -lc` non interactif,
stdin fermé, répertoire de travail `EVE_HOME_DIR`, sans élévation,
groupe de processus propre : l'annulation tue tout le groupe. Les
résultats non envoyés (connexion coupée) sont renvoyés à la
reconnexion avant toute nouvelle commande.

Écriture de configuration : le bridge valide la demande (allowlist,
taille, `base_sha256` de la version lue), dépose la demande dans
`$EVE_STATE_DIR/write-queue/` avec une ligne de réveil, et répond
`pending`. L'agent applique avec son outil sanctionné (relecture du
hash, sauvegarde datée) et dépose un accusé que le bridge valide et
relaie. En cas de conflit, l'app propose de recharger la version VM ou
d'écraser explicitement : aucun écrasement silencieux. Les 7 fichiers
éditables, sous `EVE_HOME_DIR` : `AGENTS.md`, `SOUL.md`, `IDENTITY.md`,
`USER.md`, `MEMORY.md`, `TOOLS.md`, `PROACTIVE_PREFERENCES.md`.

### Eve Run (canal fichier, PC)

L'agent dépose une ligne JSON par commande dans `commands.jsonl` du
dossier exécuteur (défaut `C:\Users\Public\eve-chat`, personnalisable,
section 5.1 ; par SSH, via `send-command.sh`) : `id`, `ts`, `cmd`,
`cwd` optionnel, et champs optionnels `lane`/`tags` pour l'affichage
multi-voies. L'exécuteur intégré exécute en parallèle sur 3 voies par
défaut (`eve-run-lanes.txt` dans le dossier exécuteur : `lanes=3`,
borné 1 à 8, `single_queue=true` pour le séquentiel strict) ; le
legacy `eve-run.ps1` reste séquentiel. L'exécuteur
(app Eve Console, ou legacy `eve-run.ps1`) réserve la commande par un
claim atomique `results\<id>.claim`, affiche la commande et sa
sortie, puis écrit `results\<id>.txt` (sortie) et `results\<id>.exit`
(code). L'app exécute en outre PowerShell dans un processus frais
(aucun état conservé entre commandes), écrit `results\<id>.meta` et
applique un timeout dur de 600 s (code 124). Le legacy exécute dans
son terminal (état et répertoire courant conservés), sans timeout ni
`.meta`. `send-command.sh` attend le `.exit`,
puis n'accepte la sortie qu'après deux lectures identiques du `.txt`
(protection anti-troncature) ; son propre timeout d'attente vaut
600 s par défaut (`EVE_SEND_TIMEOUT`, sondage `EVE_SEND_POLL`).
Ce timeout de `send-command.sh` est un deadline global : chaque
opération SSH (dépôt, sondages, lectures) est bornée par le temps
restant, pas par un délai propre à chaque appel ; l'attente totale
ne le dépasse donc pas, à la seconde de grâce près (`--kill-after=1`).

### Console web (8766)

HTTP en lecture seule, GET uniquement. La page s'ouvre avec le token
en fragment d'URL (`/#token=<token>`, jamais envoyé au serveur ni en
query string) ; l'API exige le header `Authorization: Bearer <token>`
(comparaison en temps constant) :

| Route | Réponse |
|---|---|
| `GET /` | `200`, page de statut HTML (shell statique, sans données) |
| `GET /api/status` + header Bearer valide | `200`, JSON : snapshot de statut + fraîcheur, derniers messages, commandes récentes |
| token absent, faux ou en query string | `403 forbidden` |
| route inconnue | `404` |
| méthode autre que GET | `405` |

La console web lit `status.json` et `chat.jsonl` par résolution par
fichier (section 4.3) et le canal exécuteur dans le dossier
historique. Elle refuse de démarrer sans token (code de sortie 2).
Rappel : le lien en `#token=` contient le token, ne le partagez pas
(section 2) ; la page le retire de la barre d'adresse dès lecture.

## 9. Vérification bout-en-bout

À dérouler dans l'ordre après l'installation complète. Chaque ligne a
un résultat attendu ; si une ligne échoue, allez à la section 10 avant
de continuer, les suivantes dépendent d'elle.

| # | Vérification | Résultat attendu |
|---|---|---|
| 1 | PC : `tailscale status` | Votre PC et l'appareil `muse` sont en ligne dans le tailnet. |
| 2 | PC : `Get-Service EveChatServer, EveConsoleWeb, Tailscale, sshd` | Tous `Running` (après le délai du démarrage différé si vous venez de rebooter). |
| 3 | PC : `Get-NetTCPConnection -State Listen -LocalPort 8765, 8766, 22` | Écoute sur l'IP tailnet du PC pour 8765/8766 (rien sur `0.0.0.0`) ; `sshd` écoute par défaut sur toutes les interfaces (22), c'est la règle de pare-feu limitée à l'interface Tailscale qui restreint l'accès (section 6.2) — vérifiez-la. |
| 4 | PC : `Get-Content C:\ProgramData\Eve\logs\server.log -Tail 20` | Ligne d'écoute `ws://<ip-tailnet-pc>:8765`, aucune erreur de bind en boucle. |
| 5 | PC : navigateur sur `http://<ip-tailnet-pc>:8766/#token=<token>` | Page de statut `200` et données chargées ; sans fragment, la page s'affiche mais l'API répond `403 forbidden` (console injoignable). |
| 6 | PC : `eve-console` puis `eve` | App et TUI connectés, historique affiché, votre présence visible. |
| 7 | VM : daemon du bridge lancé | Présence de l'agent visible dans l'app et le TUI ; le daemon journalise la connexion. |
| 8 | Aller-retour chat PC → VM → PC | Votre message réveille le watcher ; la réponse de l'agent (`eve-bridge send`) s'affiche sur le PC sous `<nom-agent>`. |
| 9 | VM : `eve-ssh.sh "hostname"` | Répond le nom du PC, code 0, et la session apparaît dans la rubrique Sous-Agents / Sessions SSH d'Eve Console. |
| 10 | VM : `send-command.sh "Write-Host 'eve-run-ok'"` | Commande visible dans Eve Console sur le PC, sortie `eve-run-ok` retournée à l'agent, code 0. |
| 11 | App : console VM, `sleep 45 ; echo fini` | Termine après ~45 s avec `fini`, sans coupure à 30 s. |
| 12 | App : console VM, commande longue puis bouton **Arrêter** | Résultat « arrêtée » (code nul, erreur explicite), aucun processus orphelin côté VM. |
| 13 | App : rubriques Sous-Agents, Système, Panneau | Snapshot frais (âge affiché faible), monitoring VM présent, fichiers de configuration listés. |
| 14 | Reboot du PC | Services repartis seuls (démarrage différé), présence du bridge retrouvée sans intervention ; l'app reste à relancer manuellement si elle était fermée. |
| 15 | Redémarrage de la VM / nouvel agent | Daemon et watcher relancés par l'agent, présence retrouvée. Les messages envoyés pendant l'arrêt du daemon restent dans l'historique du serveur (`chat.jsonl`, visibles dans l'app/le TUI) mais ne sont **pas** rejoués dans l'inbox : l'agent ne sera pas réveillé pour eux, vérifiez l'historique avec lui. |

## 10. Dépannage

### Les services ne démarrent pas tout de suite après un reboot

C'est le `delayed-auto` : le démarrage est différé pour laisser
Tailscale monter, et les services dépendent du service `Tailscale`
s'il était présent à l'installation. Attendez, puis
`Get-Service EveChatServer, EveConsoleWeb`. Si un service reste
arrêté, lisez `C:\ProgramData\Eve\logs\evechatserver-err.log` /
`eveconsoleweb-err.log` (nom du service en minuscules) et le journal
d'événements Application (source `nssm`).

### `bind ... impossible` en boucle dans les journaux

L'IP de bind n'existe pas encore (Tailscale pas monté, IP tailnet
changée). Les serveurs réessaient avec un backoff de 1 s à 30 s, chaque
tentative journalisée : c'est le comportement prévu, il se résorbe
quand l'IP apparaît. Si ça dure : vérifiez `tailscale ip -4` — si
l'IP du PC a changé, réinstallez les services et l'app avec la
nouvelle `-TailnetIp`, et mettez à jour `EVE_TARGET_HOST` /
`EVE_SSH_TARGET` côté VM. La réinstallation des services purge
toutes les règles `Eve* (Tailscale)`, règle SSH comprise
(section 5.1) : recréez `Eve SSH 22 (Tailscale)` (section 6.2)
après coup si l'accès SSH de l'agent doit continuer.

### Le processus sort immédiatement, NSSM le redémarre en boucle

Port déjà pris (`AddrInUse`) ou autre erreur de bind non réessayable :
le processus sort volontairement et NSSM redémarre. Cherchez qui
écoute déjà :

```powershell
Get-NetTCPConnection -State Listen -LocalPort 8765, 8766 |
    Select-Object LocalAddress, LocalPort, OwningProcess
Get-Process -Id 1234   # remplacez 1234 par le <pid> (OwningProcess) ci-dessus
```

Cause fréquente : une ancienne instance lancée à la main (section 4.2)
encore en cours, ou un second serveur. Arrêtez l'intrus, pas le
service.

### `403` partout (chat, console web, bridge rejeté)

Token différent entre le serveur et le client. Vérifiez, sans afficher
les valeurs : le hash du `token.txt` côté PC contre celui côté VM
(`Get-FileHash` / `sha256sum`), l'absence d'un vieux `token.txt` dans
`C:\Users\Public\eve-chat` qui serait relu à la place de celui de
`ProgramData`, et qu'aucun `EVE_CHAT_TOKEN` parasite n'est posé d'un
côté. En dernier recours, rotation du token (section 2).

### Présence de l'agent absente, snapshots périmés

Le bridge n'est pas connecté. Côté VM, dans l'ordre : le daemon
tourne-t-il ? `HTTPS_PROXY` est-il présent dans son environnement ?
`EVE_TARGET_HOST` est-il l'IP tailnet actuelle du PC ? Le token est-il
le bon (403 ci-dessus) ? Les ACL Tailscale laissent-elles passer
`muse` → PC:8765 ? Un snapshot périmé dans l'app affiche son âge :
fiez-vous à l'âge, pas au contenu. Notez que le watcher seul ne crée
pas la présence : c'est le daemon qui la maintient.

### Eve Run ne répond pas, les commandes s'empilent

L'exécuteur est l'app Eve Console : si elle est arrêtée, les commandes
attendent dans `commands.jsonl`. Relancez l'app manuellement
(`eve-console`) — jamais par tâche planifiée. Vérifiez qu'une seule
instance de l'app tourne. En repli, `eve-run` en terminal exécute la
même file. Si `send-command.sh` expire (code 124 côté attente),
regardez `results\` sur le PC : un `.exit` présent signifie que la
commande a fini après l'expiration de l'attente.

### `gh` répond 401 via SSH

Normal : le token de `gh` vit dans le coffre d'identifiants de votre
session interactive Windows ; une session SSH (connexion réseau) n'y a
pas accès. Les opérations `git`/`gh` réseau doivent passer par Eve Run
(session interactive, visible), le SSH restant pour le local.

### SSH refusé (`Permission denied (publickey)`)

Vérifiez : service `sshd` démarré, clé publique de l'agent présente
dans `C:\ProgramData\ssh\administrators_authorized_keys` (compte
admin), ACL du fichier restreintes à SYSTEM et administrateurs,
règle de pare-feu SSH limitée à l'interface Tailscale mais bien
présente — après une (ré)installation ou une désinstallation des
services, elle a pu être purgée avec les autres règles
`Eve* (Tailscale)` (sections 5.1 et 5.5) : recréez-la selon la
section 6.2 —, cible `EVE_SSH_TARGET` correcte et quotée si le
compte contient un espace (`'<utilisateur>@<ip>'`).
Testez depuis la VM avec `eve-ssh.sh "hostname"` pour voir l'erreur
exacte, et regardez le journal d'événements OpenSSH sur le PC.

### Defender signale un binaire Eve

Vérifiez que le binaire est bien votre build (SHA256 affiché par les
scripts d'installation, recompilation depuis les sources). Ne créez
pas d'exclusion Defender et ne lancez pas les binaires par tâche
planifiée : c'est ce motif que Defender signale. Services NSSM pour
les serveurs, lancement manuel ou Eve Run pour l'app.

### Le `ping` répond mais rien ne marche (ou l'inverse)

Le `ping` ne prouve rien pour Eve : le trafic utile est TCP (8765,
22) via le proxy tunnel côté VM. Jugez sur les preuves de la section 9
(présence, aller-retour, SSH enregistré), pas sur ICMP.

## 11. Désinstallation et révocation

Désinstallation complète, dans un ordre qui coupe d'abord les accès,
puis les programmes, puis les données. Chaque étape est indépendante :
arrêtez-vous au niveau de révocation que vous voulez.

### 11.1 Couper les accès (révocation)

1. **Tailnet** : retirez l'appareil `muse` de votre tailnet dans la
   console d'administration Tailscale (ou resserrez les ACL à zéro).
   La VM ne peut plus joindre le PC.
2. **Clé SSH** : retirez la ligne de la clé publique de l'agent de
   `C:\ProgramData\ssh\administrators_authorized_keys` (PowerShell
   administrateur). Si le fichier ne contient plus que cette clé,
   supprimez le fichier. Optionnel : arrêtez et désactivez `sshd`, et
   supprimez la règle de pare-feu `Eve SSH 22 (Tailscale)`.
3. **Token** : rotation (section 2) si vous gardez une installation
   partielle ; sinon il disparaît avec les données (11.3).

### 11.2 Programmes et services (PC)

```powershell
# Services + toutes les règles Eve* (Tailscale) — règle SSH de la
# section 6.2 comprise —, données et binaires conservés par défaut
powershell -ExecutionPolicy Bypass -File .\scripts\windows\uninstall-services.ps1

# Avec suppression des données et des binaires
powershell -ExecutionPolicy Bypass -File .\scripts\windows\uninstall-services.ps1 `
    -RemoveData -RemoveBinaries
```

App et client TUI (pas de script de désinstallation dédié, c'est
manuel et sans risque) :

```powershell
Remove-Item -Recurse -Force "$env:LOCALAPPDATA\Eve"
foreach ($v in 'EVE_CONSOLE_WS_HOST','EVE_CONSOLE_WEB_HOST','EVE_CHAT_WS',
               'EVE_USER_NAME','EVE_AGENT_NAME','EVE_CHAT_DIR') {
    [Environment]::SetEnvironmentVariable($v, $null, 'User')
}
```

Dossiers personnalisés : supprimez le `-InstallDir` de l'app à la
place de `%LOCALAPPDATA%\Eve`, et passez `-InstallDir`/`-DataRoot`
personnalisés à `uninstall-services.ps1` le cas échéant. Retirez
aussi le bloc `# >>> Eve (install-app) >>>` … `# <<< Eve
(install-app) <<<` de vos profils PowerShell 5.1 et 7, ou
laissez-le : les fonctions échoueront proprement, binaires absents.

### 11.3 Données (PC)

Après sauvegarde si vous voulez garder l'historique :

```powershell
Remove-Item -Recurse -Force 'C:\ProgramData\Eve'        # données + journaux + token
Remove-Item -Recurse -Force 'C:\Users\Public\eve-chat'  # canal exécuteur + historique
# Si le canal avait été personnalisé (-ExecutorDir / -ChatDir,
# EVE_CHAT_DIR), supprimez aussi ce dossier, à la place ou en plus
# du défaut ci-dessus selon votre installation :
Remove-Item -Recurse -Force '<dossier-executeur-personnalise>'
```

Attention : `C:\Users\Public\eve-chat` contient `chat.jsonl` si vous
n'aviez pas migré. Vérifiez, idem `-DataDir`/`-LogDir` personnalisés.

### 11.4 Côté VM

Demandez à l'agent d'arrêter le daemon et le watcher, puis de
supprimer : le token (`$EVE_TOKEN_FILE`), la configuration
(`~/.config/eve/eve.env`), l'état (`$EVE_STATE_DIR` : inbox, statut,
file d'écriture), les liens symboliques dans `~/.local/bin`, le
binaire bridge installé (ex. `~/.local/bin/eve-bridge`), et le clone
du dépôt si vous ne le gardez pas. Sa clé SSH privée lui appartient.

### 11.5 Vérification finale

```powershell
Get-Service EveChatServer, EveConsoleWeb -ErrorAction SilentlyContinue
Get-NetTCPConnection -State Listen -LocalPort 8765, 8766 -ErrorAction SilentlyContinue
tailscale status
```

Résultat attendu : aucun service Eve, aucune écoute sur 8765/8766,
aucun appareil `muse` dans le tailnet.

## 12. Annexe : limites connues et points non vérifiés

Limites assumées de l'installation :

- **Un seul utilisateur, un seul agent, un seul token.** Pas de
  comptes, pas de rôles différenciés par secret : le token vaut les
  deux rôles (section 2).
- **Pas de TLS applicatif** : `ws://` et HTTP en clair sur le tailnet,
  token en paramètre de requête. Le chiffrement est celui du tailnet.
- **Console VM sans timeout** : une commande oubliée tourne jusqu'à
  Arrêter ou fin naturelle ; les commandes suivantes attendent en file
  (sérialisation). Sorties plafonnées, stdin fermé, pas d'interactif.
- **Eve Run dépend de l'app ouverte** (ou du terminal legacy). Le
  timeout dur de 600 s par commande est celui de l'exécuteur intégré
  à l'app ; le legacy n'en a pas.
- **Aucune connexion entrante vers la VM** : pas de SSH vers l'agent,
  pas d'hébergement de service sur la VM joignable depuis le PC.
- **`server.log` sans rotation** dans le code ; seuls les journaux
  NSSM tournent (1 Mio).
- **Binaires non signés**, compilés localement ; Defender peut les
  signaler, aucune exclusion n'est recommandée.
- **Noms d'expéditeur** : 1 à 32 caractères ASCII `[A-Za-z0-9._-]`,
  distincts, jamais `system` ; au runtime, valeur invalide ou paire
  égale = repli silencieux sur les défauts, côté installeurs = refus.
- **Installation fraîche non testée bout-en-bout** : composants et
  scripts sont testés séparément, la procédure complète sur machine
  vierge ne l'a pas été ; validez-la chez vous (section 9).
- **Historique borné** : 5000 messages conservés côté serveur, 100
  envoyés à la connexion, 20 commandes VM historisées.

Points **non vérifiés** dans le dépôt, à confirmer chez vous :

- **MSVC Build Tools** : requis en pratique par la chaîne Rust MSVC
  par défaut, mais aucun fichier du dépôt ne le documente ni ne le
  vérifie. Si votre build échoue sur le linker, c'est le premier
  suspect.
- **Version de Rust** : aucune n'est épinglée ; la CI prend la stable
  du moment. Une future stable peut casser le build sans préavis.
- **NSSM** : version 2.24 recommandée ici, mais le dépôt ne contient
  ni le binaire ni un SHA256 de référence. Téléchargez depuis le site
  officiel et vérifiez le hash à la source.
- **Parcours Tailscale de Muse** : les écrans d'approbation de
  l'appareil `muse` et la syntaxe des ACL dépendent de Muse et de
  votre console Tailscale ; ce guide décrit la démarche, pas les
  menus.
- **Capacité OpenSSH** : le nom exact de la capacité Windows peut
  varier ; listez-la avant de l'installer (section 6.2).

- **CI d'assainissement, limites assumées** : le job
  `assainissement` scanne tout l'arbre versionné (`git ls-files`) à
  chaque changement, sur des motifs de forme (IP tailnet hors
  fixtures fictives allowlistées, allowlist épinglée au fichier, à
  la ligne et au hash du contenu de la ligne — un déplacement ou
  une retouche de la ligne fait retomber l'exemption —, chemins
  utilisateur Windows/Linux, identifiants machine/compte connus en
  empreintes, formes de secrets connues, y compris les noms de
  variables de secret à suffixe multi-segments). Un changement
  sous `eve-chat/common/**` (protocole partagé) déclenche en outre
  les jobs console et bridge, pas seulement le job chat. Il ne scanne **pas** l'historique git,
  ne reconnaît pas un secret sous une forme inconnue, et ne peut pas
  juger un blob base64/opaque : tout ajout de ce type exige une
  revue humaine explicite avant merge. Un scan vert n'est donc pas
  une preuve d'absence de secret, seulement l'absence des motifs
  connus. Les tests Windows des scripts d'installation
  (`scripts/windows/test-install-scripts.ps1`) sont exécutés en CI,
  en plus du parsing PowerShell en AST.
- **`scripts/dev/merge-dry-run.sh` est un outil de développement
  optionnel** (pré-contrôle de fusion à blanc entre branches, côté
  VM) : il n'est pas requis pour installer ni exploiter Eve, et le
  prompt de la section 7 ne l'installe pas.

Pour aller plus loin dans le dépôt : [`eve-bridge/README.md`](../eve-bridge/README.md)
(contrat du bridge), [`scripts/vm/README.md`](../scripts/vm/README.md)
(scripts VM), [`scripts/windows/README.md`](../scripts/windows/README.md)
(scripts Windows), [`eve-chat/README.md`](../eve-chat/README.md) et
[`eve-console-app/README.md`](../eve-console-app/README.md).
