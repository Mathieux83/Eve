# Plan complet — Eve Core, backend unique WSS + API

> **Statut au 26 decembre 2026 12:17 (Bob ID 1, point 5.3 valide Mathieux, base feat 326c081)** : etapes 0, 1, 2, 3, 3bis et 4 terminees prouvees ; etape 5 : 5.1 termine, 5.2 double ecriture/bascule source NON faite (garee), 5.3 TERMINE valide par Mathieux 26/12 12:17 (ok c est bon, retest chat iPhone clavier) ; etape 6 : 6.1/6.2 termines, 6.3 retrait write-queue gare (fallback conserve) ; etape 7 : 7.1/7.2 termines shadow, 7.3 bascule exclusive garee (send-command toujours v5, pont session non reconnecte au Core prod) ; etape 8 : 8.2/8.3 termines shadow, 8.1 suppression relay garee (relay 8767/8768 conserve) ; etape 9 : service EveCore Running delayed-auto session 0 depuis 10:12:37 le 26/12 (UAC Mathieux, wrapper exit 0), 9.1 delayed-auto FAIT et rotation secrets garee, 9.2 observation demarree 10:12:37 duree a decider, 9.3 retrait v5 gare sur go explicite, v5 intacte. Sante authentifiee 200 mais status degraded (shadow overview status.json Access denied pour NT SERVICE\EveCore) : migration production PARTIELLE, verte service/canaux/compteurs, rouge overview + pont session + bascules 5.2/6.3/7.3/8.1. Regle Mathieux 25/12 : ce plan vit a la racine du repo, herite par les worktrees, chaque point termine cite sa preuve, aucun 100 pour cent sans preuve.


**Date :** 24 décembre 2026, 21 h 09–21 h 14 Europe/Paris
**Statut historique au 24 decembre 2026 (supersede le 26/12 par le statut en tete) :** plan seulement, aucun code lance a cette date. Decision de Mathieux alors : plan complet en premier, aucun code.
**Périmètre :** un backend Rust **Eve Core** sur le PC, un agent sur la VM d'Eve, une connexion frontend WSS multiplexée, une API HTTPS du même processus et du même port pour les fichiers et les écritures. Sections : Vue d'ensemble, Chat, Agents, Eve Run, Monitoring, PTY, Panneau Eve, Plans.

Skills appliqués pour ce plan : `mp-grill-with-docs` (grilling + domain-modeling : termes tranchés, décisions restantes listées), `mp-to-spec` (synthèse sans réinterroger), `mp-codebase-design` (modules profonds, seams réels), `frontend-ui-engineering` (contrat UI/accessibilité). Ponytail non appliqué : étape plan, pas implémentation.

---

## 1. Problème et solution

### Problème, du point de vue de Mathieux

Aujourd'hui l'app repose sur plusieurs fichiers et processus lancés en simultané : serveur chat 8765, console web 8766, relay PTY 8767/8768, executor Eve Run dans Eve Console v5, bridge sur la VM, fichiers JSON relus en polling (Sous-Agents toutes les 2 secondes dans l'exe). Ça fonctionne, mais ce n'est pas pro : plusieurs sources de vérité, aperçus en retard, workers parfois invisibles, risque de double executor, aucun registre permanent des workers avec noms et ID fixes.

### Solution

**Eve Core** : un seul processus Rust sur le PC, un seul port TCP, deux surfaces sur le même listener TLS :

- `wss://<hôte>:<port>/ws` — connexion unique multiplexée pour Eve Dashboard et pour l'agent VM. Push immédiat, commandes et événements typés.
- `https://<hôte>:<port>/api/v1/…` — API du même processus, réservée à ce qui est mal adapté au WebSocket : fichiers (lecture/écriture Panneau, pièces jointes), snapshots volumineux paginés, santé/version.

Tout le reste passe par le WSS : chat, agents, Eve Run, monitoring, PTY, plans, vue d'ensemble. **Plus aucun polling côté Dashboard** : si la connexion tombe, bannière « déconnecté / reconnexion », resync par snapshot + delta, jamais de boucle de requêtes de secours silencieuse.

Port propose le 24/12 : **8770** (supersede : D3 tranche port **2027** configurable, spec gelee etape 0 ADR D3, defaut dans eve-core/src/config.rs, shadow live sur 2027 ; jamais code en dur dans les clients).

L'agent VM reste un processus distinct par nécessité physique : la VM est outbound-only, aucun port entrant, tunnel Tailscale hors conteneur via proxy CONNECT. L'agent initie donc **une seule connexion sortante authentifiée** vers Eve Core et y multiplexe statut workers, monitoring VM, PTY bash, panneau et plans côté VM. Deux machines, deux processus, mais un seul protocole et un seul point d'entrée.

---

## 2. Inventaire réel au 24 décembre 2026, 21 h 10 Europe/Paris

Lecture seule : rien modifié, rien fermé, aucun contenu de token lu, `PoC.md` non lu.

### 2.1 [Ton PC] Repos et dossiers

Base `C:\Users\<utilisateur>\Documents\DEV\eve\` : `Eve`, `Eve Dashboard`, `Leonida-Map-Tracker`, `repos`, `work`, `worktrees`, `README-structure.txt`.

| Élément | État prouvé |
|---|---|
| Template `DEV\eve\Eve` | Sans Git confirmé. Vite/React/TypeScript, `dist\` reconstruit 20 h 29, serveur dev actif. Référence design Mix validée. |
| Worktree `DEV\eve\worktrees\mix-tauri-console` | Branche locale `feat/mix-tauri-console`, arbre propre, HEAD `bedaea8` (navigation ciblée), puis `1779068`, `634e12b`, `7229b86`, `d7f1ec8`, base eve-pty `80789e6`. Modules : `eve-bridge`, `eve-chat`, `eve-console-app`, `eve-dashboard`, `eve-pty`, `docs`, `scripts`. |
| Monorepo `DEV\eve\repos\Eve` | Branche locale `feat/pty-shell-dashboard`, arbre propre, HEAD `80789e6`. Modules : `eve-console-app`, `eve-chat`, `eve-pty`. Pas de `eve-dashboard` ni `eve-bridge` dans ce checkout. |
| Branches | Locales `main`, `feat/mix-tauri-console`, `feat/pty-shell-dashboard`, archives, tickets pilote. Remotes `origin/main`, `archive/main`, `archive2/main`. Deux worktrees seulement. Aucun merge/push/tag dans ce plan. |
| Portable `DEV\eve\Eve Dashboard\Eve Dashboard.exe` | 9 523 200 octets, 20 h 30, deux `.bak`, README. Non lancé au relevé. |

### 2.2 [Ton PC] Processus, services, ports

| PID | Session | Processus | Chemin / depuis |
|---|---|---|---|
| 19940 | 0 | `eve-chat-server.exe` | `C:\Program Files\Eve\`, depuis le 22 Dec, parent NSSM 26228 |
| 7096 | 0 | `eve-console.exe` | `C:\Program Files\Eve\`, depuis le 22 Dec, parent NSSM 19068 |
| 26228 / 19068 | 0 | `nssm.exe` ×2 | `C:\Program Files\Eve\` |
| 8684 | 1 | `eve-console-app.exe` v5 | `AppData\Local\Eve\`, depuis le 23 Dec, parent absent au recheck |
| 28848 | 1 | `eve-pty-relay.exe` | `repos\Eve\eve-pty\target\release\`, depuis 13 h 55, parent absent au recheck |
| 13932 | 1 | `node.exe` Vite + esbuild | Template, depuis 17 h 56, lancé par Mathieux, jamais fermé par Eve |

- Services Windows : `EveChatServer` Running/Auto, `EveConsoleWeb` Running/Auto, binaire service NSSM.
- Tâches planifiées Eve : `EveChat`, `EveOpenApp`, `EveOpenConsole`, `EveOpenV2*` Ready ; `EveChatServer`, `EveConsole` Disabled.
- Ports en écoute : `127.0.0.1:5173` Vite ; `<ip-tailnet>:8765` chat ; `<ip-tailnet>:8766` console web ; `127.0.0.1:8767` relay PTY ; `<ip-tailnet>:8768` relay PTY. Aucun autre port Eve détecté.
- Pare-feu, 3 règles Eve strictes Inbound/Allow/TCP : `EveChatServer 8765 (Tailscale)`, `EveConsoleWeb 8766 (Tailscale)`, `Eve Console iPhone proxy 8767 (Tailscale)` vers `pythonw.exe` — **désalignée** : 8767 est aujourd'hui tenu par le relay PTY en loopback. Aucune règle Eve trouvée pour 8768 ni 5173. Règle 8767 conservée pendant le chantier sur décision de Mathieux, retrait seulement sur son go.

### 2.3 [Ton PC] Données et executor actuels

- `C:\ProgramData\Eve\data\` : `chat.jsonl` 350 680 o, `eve-commands.jsonl` 25 790 o, `eve-info.json` 110 929 o frais 21 h 09, `status.json` 56 864 o frais 21 h 10, `eve-system.json`, token présent contenu non lu. Logs sous `C:\ProgramData\Eve\logs\`.
- `C:\Users\Public\eve-chat\` : `commands.jsonl` 1 513 266 o, `results\` 2 621 fichiers triplets `.txt/.exit/.meta`, ancien `chat.jsonl`, tokens présents contenus non lus, scripts Eve Run, anciens exe `v2\` avec sauvegardes.
- Executor : `C:\Users\Public\eve-chat\executor.lock` présent et frais 21 h 10:16 pendant l'inventaire. `eve-run.alive` périmé depuis le 22 Dec. Propriétaire du lock et commandes en attente non lus, par consigne lecture métadonnées seulement.

### 2.4 [Ma VM] Machine, processus, réseau

- Linux x86_64, 4 vCPU, RAM 7,8 Gio total, **514 Mio disponibles** au relevé, swap 1,0 Gio dont 478 Mio utilisés, `swappiness=1`, PSI mémoire faible. Balloon hôte environ 6,1–6,4 Go selon le plan Eve parqué, non remesuré directement ici.
- Disque 150 Go, 141 Go libres. `~/workspace` 9,0 Go.
- Processus : `eve-bridge daemon` PID 1795 depuis environ 2 h 08 ; `eve-bridge watch` cycle court PID renouvelé ; socle runtime systemd/<utilisateur>. **Aucun `eve-pty-agent`, aucun relay, aucun sshd, aucun tailscaled visible dans la VM.** `~/workspace/eve-pty/agent.pid` est un pidfile périmé.
- Réseau : **aucun port en écoute** TCP/UDP. Une connexion TCP établie vers le proxy runtime port 3130, attribution processus non prouvable par `ss`. Interfaces `lo` + `host0`. Tailscale connecté mais tunnel hors conteneur, aucune connexion entrante, TCP via proxy HTTP CONNECT seulement. Conséquence d'architecture : l'agent VM est client sortant, jamais serveur.

### 2.5 [Ma VM] Fichiers et code existants

- `~/workspace/eve-chat-v2/` 1,7 Go dont environ 1,67 Go de `target/` Rust. `status-source.json` régénéré en continu, structure `{generated_at, agents[], tasks[]}`, 121 agents au relevé, compteurs mouvants pendant l'inventaire, 22 entrées `kind=ssh`, 5 tâches. Tokens présents permissions 600, valeurs non lues. `inbox.jsonl`, journal écritures panneau, write-queue, logs présents.
- `~/workspace/plans/` : seulement `plan-eve.md` parqué et `plan-audit.md`. Aucun plan Eve Core avant ce fichier.
- Mémoire : notes quotidiennes et topics. **Aucun registre permanent de workers** : noms et statuts vivent dans `status-source.json`, sans ID fixes ni historique par projet/repo.
- `~/workspace/eve-pty/` : crate Rust autonome 1 995 lignes de sources, tests PTY/relay/famine, spec protocole JSON frames ≤ 65 536 octets, binaires construits, **rien ne tourne actuellement côté VM**.

### 2.6 Ce qui est réel, fictif ou instantané dans l'exe actuel

- Réel : Sous-Agents Liste par polling `status.json` 2 s ; Eve Run enqueue réel, exécution par v5 ; chat 8765 token côté Rust ; PTY via relay quand relay et agent tournent.
- Fictif étiqueté : pyramides agents/Eve Run, mini-cartes, tâches et progressions, monitoring hors PTY, panneau.
- Instantané : Plans du 24 décembre, non synchronisé live.
- Manquant : registre ID/noms/rôles, historique par projet/repo, push immédiat, backend unique, monitoring réel, panneau écriture dans le nouvel exe, plans live.

### 2.7 Incertitudes d'inventaire

Divergence exacte `main` contre branches/remote non collectée ; propriétaire du lock executor inconnu ; parents des PID 8684 et 28848 absents, origine détachée non prouvée ; règle pare-feu générique éventuelle pour 8768 non exclue ; balloon VM non mesuré directement ; attribution de l'unique connexion VM non prouvable. Aucune de ces incertitudes ne bloque le plan, chacune devient un point de vérification à l'étape concernée.

---

## 3. Glossaire du domaine

À écrire dans `GLOSSARY.md` du repo Eve au premier ticket d'implémentation, sans détail d'implémentation.

| Terme | Définition tranchée |
|---|---|
| **Agent** | Identité permanente du registre : ID entier monotone jamais réutilisé, nom, rôle. Exemple Bob = ID 1. Renommer ne change pas l'ID ; agent retiré = archivé, ID jamais recyclé. |
| **Affectation** | Fait qu'un agent travaille à un instant donné sur une tâche, pour un parent, dans un projet/repo. Au plus une affectation active par agent ; historique conservé. |
| **Tâche** | Travail demandé, `task_id`, rattaché à un projet/repo. Distincte de l'agent qui l'exécute. |
| **Job** | Libellé court du travail en cours affiché sur la carte. Mis à jour à chaque changement de job. |
| **Parent** | Agent, coordinateur ou Eve ayant lancé l'affectation. Relation entre affectations, pas entre identités. |
| **Sous-worker** | Affectation dont le parent est l'agent considéré. Carte : nombre + noms/ID. |
| **Projet / Repo** | Périmètre d'historique. Chaque affectation, commande et plan porte `project_id` et `repo_id` si applicable. Historique filtré, jamais mélangé. Bob peut changer de projet/repo, ses historiques restent séparés. |
| **Commande Eve Run** | Exécution demandée sur le PC, planifiée par l'executor unique en voies parallèles. |
| **Session PTY** | Terminal interactif attaché à un processus, flux d'octets bidirectionnel, resize et signaux. |
| **Plan / Étape / Point** | Arborescence pyramidale, statut et dépendances déclarées par nœud. |
| **Événement** | Fait passé, immuable, séquencé globalement par Eve Core. |
| **Commande protocole** | Intention d'un client, validée ou refusée par Eve Core, produisant 0 à n événements. Préfixe `run.*` réservé à l'exécution PC pour éviter la confusion. |

Scénarios de stress : Bob ID 1 termine Eve Dashboard puis part sur Ytap, même identité, historiques séparés ; sous-worker survivant à la fin du parent = affectation orpheline signalée, jamais supprimée en silence ; deux agents de même nom refusés parmi les non archivés, l'ID reste la clé ; agent occupé réaffecté sans clôture = refus explicite.

---

## 4. Architecture cible

```text
Eve Dashboard Tauri (React, WebView2)
        │  1 connexion WSS multiplexée + API HTTPS même port
        ▼
Eve Core (Rust, service Windows, PC)
  protocol · registry · hub · store · executor · pty
  monitor · files · chat · plans · auth · transport
        │  1 connexion sortante authentifiée de l'agent VM
        ▼
Agent Eve (Rust, VM outbound-only)
  statut workers · monitoring VM · PTY bash · panneau · plans VM
```

### 4.1 Modules profonds et seams

Un workspace Cargo, un binaire `eve-core.exe`, un binaire agent VM. Interface petite, implémentation profonde, tests à travers la même interface que les appelants.

| Module | Interface | Profondeur cachée |
|---|---|---|
| `protocol` | Enveloppe + catalogue versionné | Compatibilité, validation, limites de taille, aucune logique métier |
| `registry` | `apply(command)`, `snapshot(filter)` | ID permanents, affectations, arbre parent/sous-workers, historique projet/repo, invariants |
| `hub` | `publish(event)`, `subscribe(channels, since_seq)` | Séquençage global, journal, replay, backpressure, priorités, coalescence |
| `store` | `append`, `load_snapshot`, `query_history` | SQLite WAL, migrations, projections, rétention, sauvegarde |
| `executor` | `submit`, `cancel` | Voies parallèles, mutex repo et `gh`, porte CPU 85 %, timeouts, kill d'arbre, streaming, rédaction secrets, idempotence |
| `pty` | `open`, `write`, `resize`, `close` | ConPTY PC / PTY VM, scrollback, encodage, fin de processus |
| `monitor` | `sample`, flux seuils | CPU/RAM/GPU/disque/réseau/processus Eve, échantillonnage adaptatif |
| `files` | `read -> bytes+sha256`, `write(bytes, base_sha256)` | Allowlist, CAS par hash, `.bak` datée, journal, UTF-8 vérifié |
| `chat` | `post`, `history` | Canaux, présence, typing, pièces jointes via API, accusés |
| `plans` | `apply`, `snapshot(project)` | Pyramide, dépendances, statuts, lien point/tâche/agent |
| `auth` | `authenticate -> principal+scopes` | Certificats, jetons scopés, rotation, révocation, rate-limit |
| `transport` | Listener HTTPS/WSS unique | Routage `/ws` et `/api/v1`, limites, compression |
| `win_service` | Installation et boucle service | SCM, récupération, journal, arrêt propre |
| `session_bridge` | Lancer un processus validé dans la session utilisateur | Named pipe ACL stricte, aucun réseau, aucune logique métier |

Seams réels seulement, deux adapters dès le départ : `Store` SQLite/mémoire tests ; `ProcessSpawner` Windows réel/faux scripté ; `MetricsSource` réel/scripté ; `Clock` réel/manuel ; `V5Adapter` lecture des fichiers actuels pendant coexistence, supprimé en fin de migration. Pas d'abstraction multi-base, pas de bus externe, pas de GraphQL. JSON partout, binaire seulement pour octets PTY et gros fichiers.

### 4.2 Frontend Eve Dashboard

- Un seul client WSS, store normalisé par ID, reducer snapshot + delta partagé par toutes les sections.
- Abonnement par section visible : PTY et monitoring détaillé seulement si ouverts.
- Aucune logique métier dans le frontend : il rend l'état Core et envoie des commandes. En cas de divergence Dashboard/agent VM, Core tranche.
- Carte agent : ID, Name, Role, Parent, Job, Progress, Started heure Europe/Paris + durée, Status badge fixe couleur + texte, Task, Project/Repo, sous-workers nombre + noms dépliables. Mise à jour en place sans reflow.
- Accessibilité : WCAG 2.2 AA visé, clavier complet, focus visible, cibles au moins 24×24, `prefers-reduced-motion`, transitions 150–200 ms liées à un vrai changement, contrastes sur tokens Mix sombre/clair.
- États explicites : squelette, vide, erreur, déconnecté/reconnexion avec dernier `seq`, conflit panneau. Jamais écran blanc ni spinner infini.

---

## 5. Protocole WSS + API

### 5.1 Enveloppe versionnée

```json
{
  "v": 1,
  "kind": "command | event | response | error | control",
  "type": "agents.progress_changed",
  "id": "ULID",
  "seq": 123456,
  "ts": "2026-12-24T21:09:48.123+01:00",
  "channel": "agents",
  "correlation_id": "…",
  "causation_id": "…",
  "actor": { "client_id": "dashboard-pc", "agent_id": 1 },
  "payload": {}
}
```

- Négociation de version au `hello`. Ajout de champ compatible ; renommage/suppression = version suivante avec double support pendant migration.
- `seq` monotone global sur les événements seulement : replay, détection de trou, mesure du push.
- `id` ULID : idempotence des commandes après reconnexion.
- Erreurs typées `{code, message, retryable, details}`, codes stables, jamais texte libre seul.

### 5.2 Canaux, priorités, backpressure, resync

Canaux : `sys`, `overview`, `chat:<canal>`, `agents`, `run`, `monitor`, `pty:<session_id>`, `panel`, `plans:<project_id>`.

- Priorités d'envoi : contrôle/auth, puis agents/chat/run états, puis sortie Eve Run, puis PTY, puis monitoring. Un PTY bavard ne retarde jamais une carte agent.
- Files bornées par client et canal. Monitoring et PTY coalescés, dernier état gagne, compteur `dropped` signalé. Agents/chat/run sans perte : débordement = déconnexion `slow_consumer` puis resync.
- Heartbeat applicatif 15 s, présence dérivée.
- Reconnexion : `hello {auth, protocol, last_seq}` ; replay si le journal couvre, sinon snapshot par canal + delta live. Trou de `seq` = resync ciblé, jamais état deviné.
- Cible push immédiat mesurable : p95 inférieur à 250 ms en local/Tailscale entre événement Core et affichage, journalisée.

### 5.3 Catalogue par section

Routes API de référence à figer au Point 0.2, avec scope par endpoint : `GET /api/v1/overview`, `GET /api/v1/health`, `GET /api/v1/chat/{channel}/messages`, `POST /api/v1/files`, `GET /api/v1/agents`, `GET /api/v1/agents/{id}/history`, `GET /api/v1/projects/{id}/agents`, `GET /api/v1/run/{id}`, `GET /api/v1/run/{id}/output`, `GET /api/v1/monitor/history`, `GET /api/v1/pty/{id}/scrollback`, `GET /api/v1/files?path=`, `PUT /api/v1/files`, `GET /api/v1/projects/{id}/plan`. Codes d'erreur HTTP alignés sur les codes typés WSS.

**Vue d'ensemble** — WSS `overview.summary_changed`, `sys.presence_changed`. API `GET /api/v1/overview`, `GET /api/v1/health` authentifié minimal.

**Chat** — WSS commandes `chat.post`, `chat.typing`, `chat.read` ; événements `chat.message_posted`, `chat.typing_changed`, `chat.presence_changed`. API historique paginé et upload pièce jointe vers `file_id`.

**Agents** — WSS commandes `agents.create`, `rename`, `set_role`, `archive`, `assign`, `progress`, `set_status`, `unassign` ; événements `created`, `updated`, `assigned`, `progress_changed`, `status_changed`, `archived`, chacun portant la carte complète. API snapshot filtré et historique par agent/projet/repo paginé.

Carte complète de référence :

```json
{
  "agent_id": 1,
  "name": "Bob",
  "role": "Worker",
  "parent": { "agent_id": null, "name": "Coordinateur", "kind": "coordinator" },
  "job": "Implémentation frontend template + exe Tauri",
  "progress": "Implémenté et validé, commit local bedaea8",
  "started_at": "2026-12-24T20:16:53+01:00",
  "status": "blocked",
  "task_id": "…",
  "project_id": "eve-dashboard",
  "repo_id": "Eve",
  "sub_workers": [],
  "sub_worker_count": 0
}
```

**Eve Run** — WSS commandes `run.submit` avec clé d'idempotence, `run.cancel` ; événements `queued`, `started`, `output` rédigé, `finished`, `cancelled`, `deferred` avec raison CPU/mutex. API détail et sortie complète paginée après coup.

**Monitoring** — WSS `monitor.sample` coalescé, `threshold_crossed`, `service_changed`. API historique court. Affichage RAM segmenté sur le total physique 8 Go, enveloppe effective et PSI en secondaire, selon le plan Eve parqué intégré ici comme exigence d'affichage.

**PTY** — WSS commandes `pty.open`, `input` binaire, `resize`, `close` ; événements `opened`, `output` binaire séquencé, `exited`, `closed`. API scrollback pour reprise. Bornes frames, flood, Ctrl+C, resize et zéro orphelin repris des preuves eve-pty actuelles.

**Panneau Eve** — API prioritaire pour fichiers : lecture avec sha256, écriture `If-Match: base_sha256`, conflit explicite, `.bak` datée, journal, allowlist des 7 fichiers de configuration, UTF-8 vérifié octet par octet. WSS `panel.file_changed` et `panel.write_conflict` pour prévenir tous les écrans. Petits fichiers lisibles aussi par commande WSS, même module `files` derrière les deux surfaces.

**Plans** — WSS commandes `plans.upsert_node`, `set_status`, `link` ; événements `node_changed`, snapshot à l'abonnement. API plan par projet et export markdown lisible. Source unique à terme, double lecture pendant coexistence.

---

## 6. Modèle de données

SQLite unique dans le répertoire de données du service, WAL, migrations versionnées, sauvegarde avant migration.

- Journal `events(seq, ts, type, channel, actor, correlation_id, payload)` append-only : replay et audit. Fenêtre de replay proposée 7 jours, projections permanentes.
- Projections reconstruisibles : `agents`, `assignments`, `tasks`, `projects`, `repos`, `chat_messages`, `runs`, `run_output`, `plan_nodes`, `panel_writes`, `clients`.
- Registre agents chaud en mémoire, reconstruit depuis SQLite au démarrage. Le disque fait foi, la mémoire sert le push.
- Historique par projet/repo par index `(project_id, repo_id, started_at)` sur affectations et runs. Aucune réaffectation n'écrase l'historique.
- Sorties volumineuses Eve Run/PTY en fichiers append-only référencés, rotation taille/âge. Pas de blobs géants dans SQLite.
- Journal + projections pour agents/plans/run où l'audit compte ; tables directes pour chat/monitoring. Pas d'event-sourcing dogmatique intégral.
- Registre permanent aussi reflété en mémoire Eve : ID, nom, rôle, projet/repo courants et historique consultable. La base Core fait foi en runtime, la mémoire d'Eve garde la connaissance durable et les décisions.

---

## 7. Sécurité, TLS, Tailscale, service Windows, executor unique

### Réseau et auth

- Écoute uniquement IP Tailscale du PC + loopback, jamais `0.0.0.0`. Pare-feu limité interface Tailscale et port Core.
- ACL Tailscale : seuls appareils tagués de Mathieux, PC, VM, iPhone éventuel.
- TLS partout, loopback compris. Certificat `tailscale cert` recommandé ou CA interne épinglée, décision D2. Jamais d'acceptation de certificat invalide.
- mTLS par appareil + jeton scopé par rôle pour les scopes sensibles. Scopes `chat:write`, `agents:write`, `run:execute`, `pty:write`, `panel:write`, `monitor:read`, `admin`.
- Secrets DPAPI/Credential Manager côté PC, Secure Vault côté VM, jamais clair en config/log/argv. Rotation et révocation par `client_id`, journalisées.
- Origine vérifiée, frames bornées, rate-limit, anti-replay, rédaction secrets avant journal et diffusion.

### Service Windows et tension session 0

Eve Core en service sous compte virtuel `NT SERVICE\EveCore`, aucun droit admin, ACL limitées données et chemins panneau allowlistés, démarrage différé, récupération automatique, Job Object, logs événement + fichier rotatif. Aucun schtasks, aucune exclusion Defender.

Tension réelle : un service session 0 ne peut ni afficher dans la session de Mathieux, ni lire le coffre `gh` interactif, ni ouvrir un PTY visible. Options :

1. **Recommandée** : Core service pour toute la logique et la planification, plus `session_bridge` minuscule en session utilisateur, aucun réseau, aucune logique, named pipe ACL stricte, reçoit des demandes déjà validées et renvoie flux/exit. Executor unique au sens planification, bridge simple adapter d'exécution.
2. Core en session utilisateur : simple et visible, privilèges de Mathieux, mort à la déconnexion. Contredit moindre privilège.
3. Service sous compte Mathieux : session 0 quand même, privilèges larges. Écartée.

### Executor unique

Verrou exclusif mutex nommé Windows + ligne en base. Pendant coexistence, v5 et Core n'exécutent jamais simultanément. Bascule Eve Run atomique à l'étape dédiée, exercice rollback avant bascule. Voies parallèles, mutex git par repo, mutex `gh`, porte CPU lancement 85 %, timeouts, kill d'arbre, idempotence.

---

## 8. Plan pyramidal de migration, branchement par branchement

Racine : coordinateur Eve. Branche de travail seule poussée si push décidé, branches de points locales, worktrees dédiés, merge main uniquement sur go explicite de Mathieux, nettoyage dans « terminé ». Chaque étape : superviseur distinct, validateur délégué par l'étage supérieur, dépendances, fichiers, worktree, branche et timeout déclarés au lancement. Étapes séquentielles par défaut ; parallélisme seulement si disjonction prouvée et visa du validateur de merge. Points parallèles dans une étape si fichiers disjoints.

### Étape 0 — Gel spec et inventaire vivant

Superviseur Spec. Bloque toutes les autres.

- [x] Point 0.1 : valider décisions D1 à D8 section 10, écrire glossaire et ADR D1, protocole, SQLite.
  - Preuve rattachee 26/12 (Phil ID 7, Should Spec Cleo ID 45) : spec gelee etape 0 eve/work/spec-eve-core-etape0-2026-12-24.md SHA256 8E9332080E79E5E8503D3F78A8D16E549F074591FF51358788B5DC920C2A0BE5 (cite eve-core/README.md:3-4), glossaire section 2, ADR D1-D8 section 3, modele SQLite section 9.
- [x] Point 0.2 : figer enveloppe v1, catalogue événements/API, codes d'erreur, seuils latence et rétention.
  - Preuve rattachee 26/12 (Phil ID 7, Should Spec Cleo ID 45) : meme spec gelee etape 0 : enveloppe v1 section 5, catalogue evenements/API section 6, erreurs typees section 7, progression section 10, retention section 11.
- [x] Point 0.3 : inventaire vivant rejoué, ports libres, propriétaire lock, divergence branches, règle 8768.
  - Preuve rattachee 26/12 (Phil ID 7, Should Spec Cleo ID 45) : meme spec gelee etape 0, section 13 inventaire vivant releve 24/12/2026 : port 2027 libre verifie, production 8765/8766/8767/8768 intacte, regle pare-feu 8768 corrigee (le plan source disait aucune regle).
- Validateur étape : spec complète, aucun branchement sans critère de sortie et rollback.

### Étape 1 — Fondation Eve Core en shadow lecture seule

Superviseur Fondation. Bloquée par étape 0.

- [x] Point 1.1 : workspace Rust, `protocol`, `hub`, `store`, `transport`, auth de base, health.
  - Preuve rattachee 26/12 (Phil ID 7, Should Spec Cleo ID 45) : commit 34810ee etape 1 shadow lecture seule points 1.1-1.3 ; eve-core/README.md sections Surface, Auth, TLS (D2 actif 24/12/2026).
- [x] Point 1.2 : `V5Adapter` lecture `status.json`, `chat.jsonl`, `commands.jsonl`, aucune écriture production.
  - Preuve rattachee 26/12 (Phil ID 7, Should Spec Cleo ID 45) : commit 34810ee ; eve-core/README.md section V5Adapter lecture seule (status.json, chat.jsonl, commands.jsonl, aucune ecriture production).
- [x] Point 1.3 : Dashboard client WSS unique en mode shadow, comparaison v5/Core.
  - Preuve rattachee 26/12 (Phil ID 7, Should Spec Cleo ID 45) : commit 34810ee ; commit 8cac97a Sous-Agents source unique Core ; eve-dashboard/JOURNAL.md points 1.3+1.4.
- Critère sortie : cartes et compteurs identiques sur journée réelle, latence mesurée, rollback = arrêter Core shadow, v5 intacte.

### Étape 2 — Registre agents permanent et push

Superviseur Agents. Bloquée par étape 1. Premier branchement visible.

- [x] Point 2.1 : `registry`, ID/noms/rôles, Bob ID 1 seulement si Mathieux valide le registre initial, affectations, historique projet/repo.
  - Preuve rattachee 26/12 (Phil ID 7, Should Spec Cleo ID 45) : commit f9c574a etape 2 registre permanent et push points 2.1-2.3 ; eve-core/README.md section Etape 2, seed 61 identites.
- [x] Point 2.2 : adapter CLI mince pour inscription workers, remplacement progressif de `status-agent.sh`, export compatibilité v5 généré par Core.
  - Preuve 25/12 (Carl ID 8, commit `0ab6bc5`) : CLI `upsert` par nom/`--identity-id`/sélection libre, `set-status`, `finish`, `spawn-brief`, `export-v5`/`memory` ; export v5 généré par Core enrichi (identité/famille/tags/skills/spawn). Remplacement de `status-agent.sh` progressif : compat conservée, bascule des appelants et production non faites (prod intacte, shadow).
- [x] Point 2.3 : cartes Dashboard Name Parent Job Progress Started Status Task ID sous-workers, pyramide et liste sur même source.
  - Preuve rattachee 26/12 (Phil ID 7, Should Spec Cleo ID 45) : commit f9c574a ; commit 91e2157 pyramide registre Core 61 et recherche globale ; commit 53de72d badges famille/sous-categorie et filtres des memes cartes.
- Critère sortie : aucun worker invisible, push p95 mesuré, historique Bob séparé par projet/repo prouvé, rollback export JSONL vers v5 sans réattribuer d'ID.

### Étape 3 — Monitoring réel et Vue d'ensemble

Superviseur Temps Réel. Bloquée par étape 1, parallélisable avec étape 2 seulement si fichiers disjoints prouvés.

- [x] Point 3.1 : monitoring PC, processus Eve, services, seuils.
  - Preuve rattachee 26/12 (Phil ID 7, Should Spec Cleo ID 45) : commit 0816dc2 monitoring PC reel point 3.1, merge 820c704 ; commit 9ea99d4 Monitoring sans simulation, PTY Core par defaut.
- [x] Point 3.2 : agent VM monitoring, RAM segmentée 8 Go, balloon, PSI, swap, disques, GPU absent honnête.
  - Preuve rattachee 26/12 (Phil ID 7, Should Spec Cleo ID 45) : commit 50099b7 agent VM monitoring RAM segmentee point 3.2, merge 11dba36 ; eve-core/README.md section Etape 3 point 3.2 ; commit 17a6d24 mesure outils agent VM.
- [x] Point 3.3 : Vue d'ensemble sur événements Core, mini-cartes agents/run, navigation ciblée conservée.
  - Preuve rattachee 26/12 (Phil ID 7, Should Spec Cleo ID 45) : commit d039210 vue ensemble et monitoring reels point 3.3, merge 463153b.
- Rollback : Dashboard rebascule sur sources v5/mock étiqueté, Core monitoring arrêté en lecture, aucune donnée production touchée.
- Critère sortie : valeurs concordantes sources système, coalescence prouvée, aucun polling.

### Étape 3bis - Rebranchement correct du registre final 61

Superviseur Registre. Bloquée par étapes 2 et 3, avant étape 4 Plans live. Ajout demandé par Mathieux le 24 décembre 2026 à 23:50 : le registre final compte **61 identités** (ID 0 Eve direction, 1-5 coordinateurs, 6-15 superviseurs (hiérarchie corrigée Mathieux 25/12), 16-40 workers frontend/backend/transversal, 41-50 reviewers standards/spec/ponytail, 51-60 testeurs) ; l'étape 2 avait branché le seed initial de 51, ce point rebranche le registre final complet sans perturber le monitoring de l'étape 3.

- [x] Point 3bis.1 : schéma `registry.json` versionné et contrat Eve Core alignés — chaque identité porte `id`, `name`, `role`, `family`, `subcategory`, `specialty`, `tags`, `path` et `skills` (`core_socle`, `model_invoked`, `manual_named`, `user_invoked_on_mathieux_demand` et conditions d'accès) ; validation stricte à l'import (ID/nom uniques jamais réutilisés, famille/sous-catégorie connues, skills existants, chemin du dossier identité présent), rejet explicite sans import partiel.
  - Preuve rattachee 26/12 (Phil ID 7, Should Spec Cleo ID 45) : commit 8419eb6 registre 61 famille/sous-categorie/specialite/tags/skills testeurs ; preuves finales 3bis.10 ci-dessous : import 61/61, alignement registre/seed 0 ecart, 93 skills 0 orphelin.
- [x] Point 3bis.2 : seed Eve Core resynchronisé 51 → 61 (ajout testeurs ID 51-60 et métadonnées famille/sous-catégorie/spécialité/tags/skills des 51 existantes), migration idempotente prouvée par double import sans doublon, historique et affectations existants préservés.
  - Preuve rattachee 26/12 (Phil ID 7, Should Spec Cleo ID 45) : commit 8419eb6 ; commits 5f75cb0 et 9bc73c2 seed resynchronise hierarchie corrigee 1-5 coordinateurs 6-15 superviseurs ; preuves finales 3bis.10 : import seed 61/61 idempotent.
- [x] Point 3bis.3 : chargement de l'identité au spawn — avant toute affectation, l'agent lit `AGENTS.md`, `PROFILE.md` et `HISTORY.md` de son dossier registre (historique du projet/repo concerné inclus) ; le brief de spawn porte l'ID, le nom, le rôle, la famille, la sous-catégorie et les skills injectés, et l'inscription `status-source`/Core le prouve.
  - Preuve 25/12 (Carl ID 8, `0ab6bc5`) : `load_spawn_brief` lit `registry.json` + les 3 fichiers du dossier, empreintes sha256, chemin hors registre refusé ; Core vérifie le brief (`proof_missing` si incomplet/incohérent), carte `identity_loaded`/`spawn` ; binaire PC `agent spawn-brief --identity-id 8` rejoué sur fixture. Sans `--registry-dir`, inscription compat possible avec `identity_loaded=false` explicite.
- [x] Point 3bis.4 : sélection d'un agent libre par famille, sous-catégorie, spécialité et tags selon le point à traiter, anti-double-affectation garantie côté Core (une seule affectation active par identité, refus typé si déjà affecté, libération explicite en fin de run) ; à défaut d'identité libre dans la sous-catégorie visée, escalade au coordinateur, jamais d'usurpation d'identité.
  - Preuve 25/12 (Carl ID 8, `0ab6bc5`) : `select_free` famille/sous-catégorie/spécialité/tags/rôle, plus petit ID libre, `no_free_agent` typé ; affectation `select` atomique sous le verrou Core, `already_assigned` typé en double affectation (tests), CLI candidat suivant sur refus.
- [x] Point 3bis.5 : injection des skills utiles selon l'étape, le statut et le type de point (socle + `model_invoked` de la spécialité, `manual_named` seulement si le brief le nomme, `user_invoked` seulement sur demande explicite de Mathieux relayée) ; utilisation automatique proportionnée au point, skill nommé en une ligne quand il est appliqué, hiérarchie Mathieux > pipeline mp-* > Ponytail inchangée.
  - Preuve 25/12 (Carl ID 8, `0ab6bc5`) : injection Core socle + `model_invoked` (ou `--skills`), `manual_named` seulement nommé, `user_invoked` seulement `--mathieux-demand true`, Ponytail seulement implementation/review/audit (jamais grill, testé) ; refus `skill_not_authorized`/`user_invoked_requires_mathieux` sans mutation.
- [x] Point 3bis.6 : surfaces synchronisées — `status-source.json`, API et WSS Eve Core exposent famille/sous-catégorie/spécialité/tags/skills de chaque carte agent ; Dashboard Liste et Pyramide affichent badges famille/sous-catégorie et filtres par famille, sous-catégorie, statut et tag, même source push, zéro polling.
  - Preuve 25/12 (Carl ID 8, `53de72d`) : cartes API/WSS et export v5 avec famille/sous-catégorie/spécialité/tags/skills/`free`/`identity_loaded`/`injected_skills` ; Dashboard Liste et Pyramide, badges famille/sous-catégorie et filtres famille/sous-catégorie/statut/tag sur la même source push, zéro polling ; tests dashboard 92/92, build tsc+vite OK sur le PC.
- [x] Point 3bis.7 : fin de run — mise à jour de `PROFILE.md` et `HISTORY.md` de l'identité (runs, tâches faites, tâches déléguées, résultats, leçons), historique séparé par projet/repo, affectation active libérée ; aucun run inventé, échec noté comme échec.
  - Preuve 25/12 (Carl ID 8, `0ab6bc5`) : `agent finish`/`agents.unassign` libère l'affectation, journalise issue/résumé/leçon/délégations ; `memory_export` relit `PROFILE.md`/`HISTORY.md` générés, historique séparé par projet/repo, échec noté échec, réaffectation testée. Les dossiers VM restent la source durable (D5), aucun écrasement automatique.
- [x] Point 3bis.8 : distribution et redistribution des skills à chaque ajout, mise à jour, renommage ou retrait d'un skill — `registry.json` et les dossiers identités concernés sont régénérés/contrôlés dans le même geste, diff montré à Mathieux avant écriture pour toute retouche de skill/règle/configuration, aucun skill orphelin ni référence cassée après l'opération.
  - Preuve rattachee 26/12 (Phil ID 7, Should Spec Cleo ID 45) : commit ec9d501 seed registre resynchronise 93 skills complets ; preuves finales 3bis.10 : redistribution ajout et retrait rejouee en tests, 93 skills references 0 orphelin.
- [x] Point 3bis.9 : règle d'affichage des numéros — le numéro affiché est uniquement l'ID permanent du registre (ex. Adam = ID 11, jamais « Sous-Agent 6 » ni un rang recalculé) ; si une position dans la liste est utile, elle est étiquetée séparément (« position 6 dans la liste ») et ne remplace jamais l'ID. Règle appliquée partout : cartes, mini-cartes, recherche, navigation, filtres, pyramide, détail agent et API/WSS (champ `id` = ID permanent, champ de position distinct si exposé).
  - Preuve rattachee 26/12 (Phil ID 7, Should Spec Cleo ID 45) : commit 53de72d cartes et badges registre ; affichage ID permanent : eve-dashboard/src/CoreAgents.tsx:86, App.tsx:524, sections/Overview.tsx:75 (ID suivi de agent_id) ; export identity_id egal agent_id eve-core/src/registry/export.rs:138.
- [x] Point 3bis.10 : preuves et resynchronisation — chaque redistribution de skill (ajout, mise à jour, renommage, retrait) resynchronise dans le même geste `README.md`, `registry.json`, les dossiers identités concernés et le seed Eve Core, avec preuve par liste vérifiée des identités modifiées et grep sans référence orpheline ; preuves de sortie 3bis : import 61/61, spawn chargé (AGENTS/PROFILE/HISTORY), double affectation refusée en test, fin de run relue dans PROFILE/HISTORY, redistribution testée sur un ajout et un retrait, rollback rejoué.
  - Preuves finales 25/12 (Carl ID 8, branche locale `ticket/agents-processus`, commits `0ab6bc5` + `53de72d`, aucun merge/push main/tag) : import seed 61/61 idempotent, alignement registre VM/seed Core 61/61 0 écart, 183 fichiers d'identité présents, 93 skills référencés 0 orphelin ; spawn chargé, double affectation refusée, fin de run relue, redistribution ajout+retrait et rollback export v5 rejoués en tests ; PC : `cargo fmt --check`, `clippy -D warnings`, `cargo test` eve-core 136 tests verts, dashboard 92/92, build OK.
  - Avancement Phil ID 7 (`5f75cb0`) : seed resynchronisé hiérarchie corrigée et `role_range` corrigé, base des preuves finales Carl ID 8 ci-dessus.
  - Integration 25/12 (Tim ID 6, superviseur sous Bob ID 1) : `ticket/agents-processus` `7070db6` merge local vers `feat/mix-tauri-console` `a9c2c6a` = `966c5db` (dry-run `merge-tree` d'abord, conflit unique ce plan, version Carl validee conservee + historique Tim ci-dessous) ; tests rejoues sur HEAD integre `966c5db` sur le PC via Eve Run : `cargo fmt --check` OK, `cargo clippy --all-targets -- -D warnings` OK, `cargo test -- --test-threads=1` eve-core 136/136 verts (115 unit + 21 integration ; 2 runs paralleles ont montre 1 echec tournant hors perimetre, plans_integration puis chat_integration, verts en isole/serialise : flaky parallelisme a traiter hors ce point), dashboard 92/92, build tsc+vite OK ; prod intacte (eve-console-app 8684, eve-chat-server 19940 inchanges), aucun merge/push main, aucun tag.
  - Historique integration Tim ID 6 (avant validation Carl) :
  - Avancement partiel 25/12 (Phil ID 7, branche locale `ticket/agents-processus`) : seed Eve Core régénéré depuis `registry.json` corrigé (hiérarchie 1-5 coordinateurs, 6-15 superviseurs), `role_range` corrigé dans `registry.rs` (coordinateur 1-5, superviseur 6-15), fixtures alignées ; preuve alignement registre↔seed 61/61 (id/nom/rôle/famille/sous-catégorie/spécialité/tags/path/skills, 0 écart) et test `role_range_hierarchie_corrigee_et_seed_61` (import seed 61/61 + double import idempotent). Non prouvé à ce stade : spawn chargé, double affectation, redistribution ajout/retrait, rollback rejoué (tests WIP 2.2/3bis du commit 717ba39 encore rouges, implémentation processus agents à faire) — point 3bis.10 non validé.
  - Avancement 25/12 16:37 (Tim ID 6, superviseur sous Bob ID 1) : commit Phil 5f75cb0 intégré par cherry-pick local sur `feat/mix-tauri-console` = 9bc73c2 (dry-run d'abord, conflit unique test dashboard Otto ID 10 résolu sans embarquer le WIP 717ba39, non ancêtre vérifié, aucun cli.rs) ; tests sur arbre intégré : cargo eve-core 106 unit + intégration verts, dashboard agents 10/10. Migration DB Core shadow explicite (`import_seed` n'écrase pas) : arrêt propre shadow (supervisor.stop), backup daté `registry.json.bak-20261225-163509-tim-roles1-15` (sha256 90D434F4…), alignement identités 1-15 sur seed corrigé (50 champs, script `work/scripts/migrate-roles-1-15-tim.py`), rebuild release eve-core, relance shadow minimisée via superviseur (pid 28184, port 2027), prod v5 intacte (eve-console-app 8684, eve-chat-server 19940). Preuve API `agent list` : 61 agents, 1-5 coordinateurs, 6-15 superviseurs/superviseuses, familles direction=1 coordinateurs=5 superviseurs=10 workers=25 reviewers=10 testeurs=10, bad_1_15=0. Point 3bis.10 toujours non validé en entier (spawn chargé, double affectation, redistribution, rollback restants).
- Rollback : retour au seed 51 et aux cartes étape 2, export `status-source` v5 régénéré, Dashboard rebascule sur la vue registre précédente ou mock étiqueté ; aucune affectation ni historique perdu, les ID 51-60 restent réservés et ne sont jamais réattribués.
- Critère de sortie : 61 identités importées et affichées avec famille/sous-catégorie/tags, spawn prouvé avec identité chargée et skills injectés, double affectation refusée en test, fin de run relue dans `PROFILE.md`/`HISTORY.md`, redistribution de skills prouvée sur un ajout et un retrait, rollback rejoué.
### Étape 4 — Plans live

Superviseur Plans. Bloquée par étapes 1 et 2.

- [x] Point 4.1 : modèle plan/étape/point, dépendances, liens agent/tâche.
  - Preuve rattachee 26/12 (Phil ID 7, Should Spec Cleo ID 45) : commit eb46762 etape 4 Plans live backend (modele, import double lecture, API/WSS) ; commit a73dfce termine importe sans preuve egal non prouve (4.1) ; eve-core/README.md section Etape 4, progression officielle depuis points prouves.
- [x] Point 4.2 : import instantané actuel et plans fichiers, double lecture, export markdown.
  - Preuve rattachee 26/12 (Phil ID 7, Should Spec Cleo ID 45) : commit eb46762 import double lecture idempotent par source et hash ; commit c16911a fichier source declare visible et editable, CAS, .bak, diff et confirmation, reimport (4.2) ; commit fd9164a Plans live UI.
- [x] Point 4.3 : section Plans push, recherche, filtres, détail source/date.
  - Preuve rattachee 26/12 (Phil ID 7, Should Spec Cleo ID 45) : commit fd9164a etape 4 Plans live UI (push WSS, recherche globale, detail) ; eve-dashboard/JOURNAL.md section Etape 4 Plans live UI.
- Rollback : section Plans relit l’instantané et les fichiers plans, export Core conservé, aucune perte d’état.
- Critère sortie : nœuds de l’instantané Plans retrouvés ou écarts expliqués, changement d'état poussé sans refresh.

### Étape 5 — Chat Core

Superviseur Chat. Bloquée par étape 1.

- [x] Point 5.1 : import historique chat depuis `C:\ProgramData\Eve\data\chat.jsonl` source actuelle, ancien `C:\Users\Public\eve-chat\chat.jsonl` seulement en contrôle de déduplication par ID/hash, comptage et hash avant/après, canaux et présence.
  - Preuve rattachee 26/12 (Phil ID 7, Should Spec Cleo ID 45) : commit 3aa7136 etape 5 Chat Core shadow backend (import v5, WSS/API, pieces jointes, scopes) ; commit 20e4d84 auteurs capitalises normalises ; eve-core/README.md section Etape 5, import historique dedup par id et hash SHA256, compteurs health.chat.
- Point 5.2 : double écriture transitoire contrôlée puis bascule, pièces jointes API. [partiel Adam 25/12 18:24 : suspendu priorite iPhone unauthorized Sara/Jade, aucun geste Core 2027, observation double ecriture + bascule source restantes] [reprise Adam 25/12 19:20 : gate ready=true go+rollback+prod-safe, chat 2/2, 697/310 hash inchanges, prod garee Otto service+Tim feat, observation+bascule source apres feu Bob] [shadow Adam 25/12 19:30 : double ecriture observation x3 isolee 5/5 suite shadow_migration, chat reel 697/310 hash inchanges, bascule source NON faite] [post-UAC Otto 26/12 10:12 : Core prod sert le chat copie du shadow (717 messages = 697 importes + 20 core_shadow, hash chat.json identique shadow/prod), mais double ecriture transitoire et bascule source NON faites, source v5 toujours importee : point 5.2 GARE, non valide]
- [x] Point 5.3 : clients Dashboard, terminal et iPhone éventuel sur même protocole.
  - Avancement partiel 25/12 (Jade ID 19, branche locale `ticket/iphone-appairage` depuis `feat/mix-tauri-console`, non déployée en shadow sans feu vert Bob, coordination Otto/Adam) : page minimale `GET /iphone` dans Eve Core — token collé ou fragment QR `#…` jamais envoyé au serveur ni journalisé, `localStorage`, WSS canal `chat` lecture seule, scopes iPhone existants, origine même-site autorisée (l'origine tailnet promise par le README n'était pas dans le code), origine tierce refusée. Preuve PC : `iphone_integration` 4/4 + `chat_integration` 2/2. Non prouvé : déploiement shadow, ouverture et snapshot sur l'iPhone réel de Mathieux — point 5.3 non validé.
  - Deploiement shadow partiel 25/12 (Jorge ID 9, sous Bob ID 1) : merge local ticket/iphone-appairage dcef0f8 vers feat/mix-tauri-console f27be60, tests eve-core 140 verts (115 unitaires + 25 integration, iphone 4/4, chat 2/2), build release, backup shadow eve-core-shadow-backup-20261225-171328-jorge-iphone53, rollback rejoue prouve (ancien exe health ok, /iphone 401) puis redeploiement final health ok TLS shadow, GET /iphone 200, liaison VM reconnectee (monitor age ~1,5 s, stale false), v5 prod inchangee, QR appairage genere et affiche sur le PC uniquement (jamais en chat/rapport/URL). EN ATTENTE geste Mathieux : scanner le QR avec l iPhone connecte a Tailscale et confirmer ouverture + snapshot chat lecture seule - point 5.3 NON valide tant que ce geste reel n est pas prouve.
  - Correction Mathieux 25/12 (Jade ID19, branche locale ticket/dashboard-mobile-iphone depuis 6a70b8c, non mergee, non deployee) : chat lecture seule du QR REFUSE, vrai Eve Dashboard mobile responsive iPhone servi par Eve Core sur GET /iphone (build Vite embarque par build.rs, 503 honnete si dist absent, assets exact-match, CSP stricte, token fragment QR ou colle en localStorage, WSS meme origine kind iphone, canaux sys/agents/monitor/plans/chat/panel/run demandes, jamais pty, lecture seule client et serveur, navigation onglets bas 390px, sections Vue ensemble/Sous-Agents/Eve Run lecture/Monitoring sans PTY/Plans/Chat lecture/Panneau selon scopes Sara). Preuves PC : frontend 99/99 tests, build Vite ok, eve-core 142 tests ok dont iphone_integration 5/5, captures 390x844 profil Playwright persistant sur instance Core locale loopback donnees reelles registre/monitoring (work/scratch/jade-dashboard-mobile/captures, 8 PNG, debordement horizontal 0, panneau refuse honnete sans scope). Limites : iPhone reel non prouve, deploiement shadow non fait, scopes panel/run iPhone a trancher par Sara, bundle JS ~763 kB a alleger plus tard. Point 5.3 NON termine.
  - Integration + deploiement shadow 25/12 (Jorge ID9, sous Bob ID1) : merges locaux ticket/dashboard-mobile-iphone 2684153 (13687ea) + ticket/iphone-scopes-dashboard 894f429 (fdbe03a, conflit transport.rs resolu : Dashboard Jade + cache-control no-store Sara + reason HTTP) + alignement frontend c4b342b (canaux iphone sys/agents/monitor/plans/chat/run, run lecture accorde, panel/pty jamais demandes, refus Panneau explicite sans fetch, plans/source-files non demande en iPhone). Preuves PC : frontend 99/99, eve-core 150 tests, fmt/clippy verts, build npm puis cargo release (dist embarque, exe sha256 6AAF3CA2...), backup eve-core-shadow-backup-20261225-181836-jorge-dashboard-iphone (data+exe+scripts+seed, ACL restreinte), rollback rejoue prouve (ancien exe + anciens clients, ancienne page chat, health 200) puis redeploiement final, v5 pid inchange, GET /iphone 200 vrai Dashboard (root, titre, no-store, pas ancienne page), asset JS 200 immutable, panel/files et plans/source-files iPhone 403, run liste 200, WSS welcome canaux sys/agents/monitor/plans/chat/run scopes agents/plans/monitor/chat/run:read, erreurs panel/pty refusees, VM reconnectee stale=false age 0,42 s. Provisioning : run:read manquait, init-client a regenere le token, nouveau QR affiche sur le PC uniquement (eve-core-shadow-data/iphone-qr-dashboard.png, ACL utilisateur+SYSTEM, ancien QR supprime, jamais transmis). EN ATTENTE geste Mathieux : iPhone connecte a Tailscale, scanner le nouveau QR affiche sur le PC, confirmer ouverture du Dashboard complet et sections lecture seule - point 5.3 PARTIEL, NON valide tant que ce geste reel n est pas prouve.
  - Diagnostic + correction backend 25/12 18:23-18:41 (Sara ID33, branche locale ticket/sara-iphone-auth depuis 98fad4f, sous Bob ID1) : capture iPhone unauthorized prouvee par logs (refus WS hello client iphone depuis <ip-tailnet> des 18:21, boucle ~1,25 s) ; cause racine : init-client du deploiement 18:18 a REGENERE le token iphone pour ajouter run:read, l'ancien token reste en localStorage iPhone et le frontend le considere appaire (paired si non vide) sans re-appairage (correctif frontend Jade ID19, fichiers disjoints). Token courant prouve OK HTTP+WSS (welcome, scopes agents/plans/monitor/chat/run:read, panel/pty 403). Correction backend appairage durable : init-client preserve le token existant par defaut (scopes/kind seuls mis a jour, --rotate explicite pour regenerer), scopes iphone vides = 5 lectures canoniques et clampes, registre clients recharge a chaud sans restart (fichier corrompu = dernier valide conserve + log), raison de refus loggee serveur seul (token_absent/token_inconnu/client_revoque/client_mismatch, erreur client toujours unauthorized). Preuves PC : eve-core 155 tests (125 unitaires dont 5 nouveaux auth + 30 integration), clippy -D warnings, build release F3B315AD, shadow deploye backup eve-core-shadow-backup-20261225-184029-sara-iphone-auth, rollback rejoue prouve (ancien exe 6AAF3CA2 welcome OK) puis redeploiement final, init-client sans --rotate a chaud : hash preserve egal, token file intact, reload logge, WSS welcome sans restart, negatif token perime simule unauthorized (token_inconnu) logge, v5 pid inchange 19940. QR regenere depuis le token preserve et affiche sur le PC uniquement. EN ATTENTE geste Mathieux : rescanner le QR affiche (remplace l'ancien token localStorage) ou correctif Jade purge/re-appairage, confirmer Dashboard relie compteurs non nuls - point 5.3 PARTIEL, NON valide tant que l'iPhone reel n'est pas prouve relie.
  - Integration + deploiement shadow 25/12 soir (Tim ID6, superviseur sous Bob ID1) : HEAD feat verifie 3021c9d (Otto plan inclus, arbre propre), merges locaux ticket/sara-iphone-auth ddc7dee (d2558fb) + ticket/jade-iphone-token 95c11a2 (065f997), dry-run merge-tree propre des deux cotes, aucun conflit. Preuves PC : frontend 103/103, eve-core cargo test 155 verts au rerun complet (1 flaky iphone_scopes au 1er run, suite isolee 4/4 puis full vert), npm build ok (asset index-BbHPXukL.js hashchange+unauthorized), cargo release ok exe sha256 17A6D717..., backup shadow complet eve-core-shadow-backup-20261225-185153-tim-sara-jade (data+exe avant F3B315AD...+scripts+seed, ACL utilisateur+SYSTEM), rollback rejoue prouve (ancien exe Sara seul, asset CSX1A5xg, /iphone 200, WSS welcome) puis redeploiement final shadow 2027 pid 28284, token iPhone preserve sans --rotate (hash egal, fichier intact), QR regenere depuis token preserve et affiche sur le PC uniquement (jamais chat/rapport), GET /iphone 200 vrai Dashboard no-store, asset 200 immutable, WSS welcome canaux sys/agents/monitor/plans/chat/run scopes agents/plans/monitor/chat/run:read, erreurs panel/pty forbidden_scope, HTTP panel/files+pty+files iPhone 403, compteurs inchanges (agents 61, identites 61 actives 8, plans 7/149 noeuds, chat 715), monitor VM stale=false, v5 intacte (8765 pid 19940, console pid 8684). Mathieux absent : test iPhone reel reporte au 26/12, point 5.3 PARTIEL termine en attente test, NON valide tant que le scan reel n est pas prouve. Aucun merge/push main/tag.
- Chat iPhone actionnable frontend 25/12 (Jade ID19, branche locale ticket/jade-iphone-token depuis 95c11a2, non mergee, non deployee, en attente integration Tim + backend Sara chat:write) : composer iPhone envoi + edition + suppression douce de ses messages (transport chat seul deverrouille par chatWrite, Panneau/PTY/Run restent lecture seule sans bouton dangereux, piece jointe reservee PC), erreurs unauthorized/scope en francais actionnable, cibles 44px et texte 16px anti-zoom 390px. Preuves PC : frontend 105/105 tests, build Vite ok, captures instance Core locale loopback 390x844 profil Playwright persistant (work/scratch/jade-iphone-chat-write/captures, 8 PNG : unauthorized appairage, composer, envoi avec erreur scope chat:write affichee backend local pre-Sara, edition, confirmation suppression, Agents, Run lecture, Panneau refuse, debordement horizontal 0). Limites : envoi reussi depend du scope chat:write Sara + integration/deploiement Tim/Bob, iPhone reel a tester par Mathieux le 26/12 - point 5.3 NON valide par lui.
  - Integration chat iPhone ecriture + deploiement shadow 25/12 soir (Tim ID6, superviseur sous Bob ID1) : HEAD feat verifie 8d9c6aa propre, merges locaux ticket/sara-iphone-chat-write c33c6b7 (88b3adf) + ticket/jade-iphone-token 7803b48 base 95c11a2 (5b27142, conflit plan seul resolu lignes Sara/Tim/Jade conservees). Preuves PC : frontend 105/105, eve-core cargo test 158 verts (127 unitaires + 31 integration), fmt ok, npm build asset index-B1kqAetv.js, cargo release exe sha256 0C98E3A0..., backup shadow complet eve-core-shadow-backup-20261225-191304-tim-iphone-chat-write (data+exe avant 17A6D717...+scripts+seed, ACL utilisateur+SYSTEM), phase1 nouveau exe clients lecture seule welcome 5 scopes chat.post 403, rollback rejoue prouve (ancien exe asset index-BbHPXukL.js, welcome lecture seule) puis redeploiement final shadow 2027 pid 20136, init-client iphone iphone SANS --rotate a chaud (pid inchange, log registre clients recharge a chaud, hash token preserve egal, fichier token intact, scopes agents/plans/monitor/chat:read/chat:write/run:read), QR inchange (hash+mtime egaux, aucun nouveau QR requis). Client iPhone simule token fichier (jamais affiche) : welcome canaux sys/agents/monitor/plans/chat/run scopes incl chat:write, erreurs panel/pty forbidden_scope, GET /iphone 200 no-store asset 200 immutable, envoi chat.post 200 auteur mathieux author_client_id iphone + edition 200 + suppression douce 200 texte masque (message test Tim supprime), panel.write/pty.open/run.submit 403, panel/files+pty 403, run lecture 200, monitor VM stale=false, v5 intacte (8765 pid 19940, console pid 8684). Point 5.3 TERMINE cote integration/deploiement, EN ATTENTE test iPhone reel Mathieux 26/12 (envoi/edition/suppression depuis le Dashboard iPhone) - NON valide par lui tant que ce geste reel n est pas prouve. Aucun merge/push main/tag.
- Defauts test iPhone reel 26/12 10:25 + ajouts 10:39 (Jade ID19, branche locale ticket/jade-iphone-chat-scroll depuis 122e987, merge feat local, NON deploye prod : assets dashboard embarques dans eve-core.exe, redeploiement = restart service EveCore avec UAC Mathieux, procedure dans le rapport Jade) : chat iPhone scroll interne borne (liste overflow auto, input sticky bas, auto-scroll bas seulement si colle au bas, 100dvh + safe-area + clavier resizes-content), Panneau sans wording template/shadow et refus accentue, Eve Run commandes agents en direct par pont lecture seule file v5 commands.jsonl vers canal run push Core (statuts claim/exit, sortie redigee bornee), Agents actifs seuls par defaut + filtre inactifs explicite + compteur, journal et commandes Eve Run en bas de carte bornes scrollables (lien voie = nom agent ou tag agent:id, aucun lien invente). Preuves PC : frontend 115/115 (baseline 109), build Vite ok, eve-core cargo test lib 143 + integrations verts, fmt/clippy -D warnings verts, captures 390px + desktop profil Playwright persistant sur instance Core locale loopback 2037 (work/captures/2026-12-26/jade-*.png : chat derniers messages + input visibles sans scroll page, liste 4638/442 scrollTop bas, Panneau refus sans template, commande live voie Jade en cours puis terminee code 0 sans reload, Agents 2 cartes actives, journal bas borne). Limites : commandes sans --lane non attribuees a un agent ; lisibilite commands.jsonl + results par NT SERVICE EveCore a prouver au redeploiement (meme famille ACL que overview degraded) ; point 5.3 NON coche, retest iPhone reel Mathieux apres redeploiement.
- Should revue Vera PASS 0 Must sur a998345 corriges avant deploiement 26/12 (Jade ID19, ticket local ticket/jade-v5-should ebc1bfa, merge feat 94055f1, aucun restart/UAC/main) : lecture .txt v5 seek queue 64 Kio max reelle (meta/exit plafonnes), cmd/cwd v5 bornes comme submit Core (32 Kio/1024 octets, troncature miroir), delta commands.jsonl plafonne 512 Kio/tick (ligne geante ignoree par morceaux, fragment d'amorce ignore), cwd/lane/tags exposes rediges+tronques coherents miroir v5 et vue Core (stockage execution intact), compteur Agents affiches/masques comptes sur recherche/filtre. Tests TDD rouge puis vert : refus annulation v5 lecture seule, redaction secret sortie et champs, non-ecriture v5 contenu/mtime/listing inchanges ; frontend 116/116 + build, eve-core lib 146 + integrations 39, fmt/clippy 0 sur HEAD feat. Rebuild release scratch work/scratch/jade-v5-should/target/release/eve-core.exe 7069184 octets sha256 F2A9E02B355CDE2634E8230BF9716099D759BB4969A41B0000EA3D6ED0FA0EF7 (dist frais embarque prouve), pret pour fenetre UAC/restart Mathieux, NON deploye. Point 5.3 NON coche, retest iPhone reel apres redeploiement.
- Clavier iOS retest reel 26/12 11:44 (Jade ID19, branche locale ticket/jade-ios-keyboard depuis b2b8285, NON mergee, NON deployee) : cause prouvee, layout viewport 100dvh inchange clavier ouvert pendant que le visual viewport Safari retrecit/decale, aucun visualViewport dans le code, nav fixe au milieu et vide noir. Fix : lib visual-viewport (vars --vv-height/--vv-offset-top + data-keyboard, seuil 120px, pinch-zoom exclu), app iPhone fixe bornee/translatee sur la zone visible, nav masquee et reserve liberee clavier ouvert, liste recollee en bas au resize si deja en bas, statut mobile compact une ligne, pied verbeux masque iPhone, desktop jamais installe. Preuves PC : boucle rouge puis 5 tests visual-viewport verts, frontend 121/121, build Vite+tsc ok, captures work/captures/2026-12-26/jade-ios-keyboard-390-normal.png + -390-clavier-simule.png + -desktop.png (390 normal app 844 form bas 760 nav 779-844 ; clavier simule 460/offset 384 app 384-844 nav none form bas 832, tranche 390x460 dernier message visible form bas 448 ; desktop 1440x900 sans data-keyboard). Redeploiement : merge ticket vers feat par Bob, npm run build, cargo build --release eve-core (dist embarque), restart EveCore UAC Mathieux, retest iPhone reel clavier. Point 5.3 NON coche, retest reel en attente.
- Revue Vera FAIL 1 Must + 2 Should sur b83069e corriges 26/12 (Jade ID19, meme branche locale ticket/jade-ios-keyboard, NON mergee, NON deployee) : Must recherche topbar masquee clavier ouvert seulement si non focalisee (.search-wrap:not(:focus-within), sinon display:none sur input focalise = perte focus/clavier referme) ; Should1 pinch-zoom scale > 1.01 geometrie non publiee, vars --vv-* et data-keyboard precedents gardes (zoom des l'installation : repli CSS 100dvh/0px), champ zoomed expose par computeVisualViewportLayout ; Should2 test generique interdisant tout masquage clavier ouvert d'un conteneur d'input focalisable (search-wrap, core-chat-form verifies dans le JSX) sans garde :not(:focus-within). TDD rouge prouve 5 pass/2 fail puis vert 7/7 visual-viewport, frontend 123/123, build tsc+Vite ok (dist index-Dr4k-WmD.js). Point 5.3 NON coche, re-revue Vera + retest iPhone reel en attente.
  - Validation reelle Mathieux 26/12 12:17 (Bob ID 1) : merge ticket/jade-ios-keyboard vers feat 326c081 pousse, redeploiement EveCore prod UAC Mathieux 12:16 wrapper exit 0 log REDEPLOY_OK, service Running AUTO_START DELAYED NT SERVICE\EveCore pid 25788 session 0, binaire prod sha256 3CF5E819...CDB4 identique exe prepare, backup eve-core.exe.bak-20261226-121601, health sans token 401, GET /iphone 200, v5 intacte 8765/8766/8767/8768. Retest iPhone reel Mathieux chat clavier ouvert/ferme : verdict 12:17 ok c est bon. Surfaces deployees verifiees meme binaire : chat iPhone scroll interne + composer visualViewport au-dessus clavier, Panneau refus accentue sans template/shadow, Eve Run commandes agents en direct pont lecture seule commands.jsonl (commande test live agent:1 prouvee 11:39), Agents actifs seuls par defaut + journal/commandes bas de carte scrollables bornes. Point 5.3 TERMINE coche sur verdict Mathieux. Garés : 5.2, 6.3, 8.1, 7.3, rotation secrets, duree observation 9.2, retrait v5 9.3, merge main go separe.
- Rollback : arrêt double écriture, retour chat v5 source unique, messages Core exportés et dédupliqués par ID avant réimport éventuel.
- Critère sortie : round-trip VM, Dashboard, terminal prouvé, aucune perte ni doublon après reconnexion.

### Étape 6 — Panneau Eve fichiers API + WSS

Superviseur Panneau. Bloquée par étapes 1 et 5 si write-queue chat encore utilisée.

- [x] Point 6.1 : module `files`, allowlist, CAS sha256, `.bak`, journal, UTF-8. Lieu d’exécution tranché : Core orchestre et autorise, agent VM exécute lecture/écriture des 7 fichiers vivant sur la VM et renvoie hash et journal ; aucun fichier VM écrit directement depuis le PC.
  - Preuve rattachee 26/12 (Phil ID 7, Should Spec Cleo ID 45) : commit e678bc5 etape 6 Panneau Eve fichiers API+WSS shadow (allowlist 7, CAS, agent VM executant) ; eve-core/README.md section Etape 6.
- [x] Point 6.2 : API lecture/écriture, événement `panel.file_changed`, conflit provoqué.
  - Preuve rattachee 26/12 (Phil ID 7, Should Spec Cleo ID 45) : commit e85a4d4 etape 6 Panneau Eve UI Core shadow (7 fichiers, diff et confirmation, CAS 409) ; correctifs 6.2 commits e847b76 et e5bdb00 ; eve-core/README.md API et canal WSS panel.
- Point 6.3 : retrait write-queue bridge après preuve, rollback fichier. [partiel Adam 25/12 18:24 : suspendu priorite iPhone, rollback fichier shadow deja prouve, panel reel repete + retrait prod restants] [reprise Adam 25/12 19:20 : panel 1/1 isole, gate fallback reel non prouve, retrait write-queue gare, panel reel repete+rollback bridge restants] [shadow Adam 25/12 19:30 : panel CAS repete x3 via Core sans write-queue creee, retrait prod NON fait] [post-UAC Otto 26/12 : health panel agent_online=true (agent-vm reconnecte), write_queue_v5=fallback_conserve, retrait write-queue NON fait : point 6.3 GARE]
- Critère sortie : écriture réelle, conflit, sauvegarde, journal et retour arrière prouvés. Diff avant écriture pour toute retouche skill/règle/config d'Eve, règle inchangée.

### Étape 7 — Eve Run executor unique

Superviseur Executor. Bloquée par D1 tranchée, étapes 1, 2, exercice rollback.

- [x] Point 7.1 : `executor`, voies, mutex repo/`gh`, porte CPU, timeouts, rédaction, idempotence.
  - Preuve rattachee 26/12 (Phil ID 7, Should Spec Cleo ID 45) : commit 717f0db etape 7 Eve Run executor unique backend shadow (voies, mutex, pont session, bascule preparee) ; eve-core/README.md section Etape 7 : voies paralleles, mutex git et gh, porte CPU 85 pour cent, timeouts, idempotence, redaction.
- [x] Point 7.2 : `session_bridge` si option recommandée, visibilité terminal, `gh` session interactive.
  - Preuve rattachee 26/12 (Phil ID 7, Should Spec Cleo ID 45) : commit 717f0db pont session ; eve-core/README.md section Pont : eve-session-bridge en session interactive, lanceur minimise sans schtasks, sortie miroir redactee visible Eve Run shadow ; commit a6b8592 ConPTY via le meme pont (point 8.2).
- Point 7.3 : bascule exclusive v5 vers Core sous verrou, `send-command` devient client Core. [STOP prod Adam 25/12 18:24, dernier : client Core isole run_client prouve port 0 + retour v5 temp 1/1, refus 2027 exit 2, cablage send-command prod + retour v5 reel restants en fenetre supervisee] [reprise Adam 25/12 19:20 STOP prod dernier : run_client 1/1 rerun, rollback shadow x2 exit 0 temp isole, gate fallback reel non prouve, cablage send-command+retour v5 supervise restants] [shadow Adam 25/12 19:30 : cablage send-command-core-shadow.sh defaut v5/core-shadow hors 2027 self-test 7/7 + client Core puis retour v5 temp, cablage prod NON fait, dernier] [post-UAC Otto 26/12 : health run executor=core-shadow bascule=preparee_non_appliquee v5_executor=prod-intacte, bridge_online=false (eve-session-bridge pid 27008 vivant session 1 sans TCP vers Core prod) : bascule exclusive NON faite, point 7.3 GARE]
- Critère sortie : succès, échec, parallélisme, sérialisation git/`gh`, pickup et sorties longues prouvés ; rollback v5 rejoué avant bascule définitive.

### Étape 8 — PTY unifié

Superviseur PTY. Bloquée par étapes 1 et 7 si session bridge partagée.

- Point 8.1 : PTY VM dans agent unique, suppression relay séparé après preuve. [partiel Adam 25/12 18:24 : suspendu priorite iPhone, relance relay shadow deja prouvee, relay prod conserve, suppression restante apres PTY Core prod observe] [reprise Adam 25/12 19:20 : pty 4/4, relay 28848 conserve, gate fallback reel non prouve, suppression relay garee doute, PTY Core prod observe restant] [shadow Adam 25/12 19:30 : PTY Core observe open/input/scrollback/health sans relay, relay 28848 conserve, suppression NON faite] [post-UAC Otto 26/12 : health pty agent_online=true, pc_bridge_online=false, relay_fallback=8767/8768_conserve, relay pid 28848 intact : suppression relay NON faite, point 8.1 GARE]
- [x] Point 8.2 : PTY PC via session bridge, ConPTY, resize, scrollback.
- Avancement 25/12 (Jorge ID 9, superviseur sous Bob ID 1) : point 8.2 réalisé en shadow/isolé sur branche ticket locale `ticket/pty-pc-conpty-8-2`, commit local `a6b8592` depuis mix `98fad4f` (aucun merge/push main/tag). ConPTY PowerShell possédé par le pont session (`pty_pc.rs` FFI kernel32, job kill-on-close, handles std invalides), flux fichiers borné `run-shadow/pty-pc/`, même broker/scrollback/contrôleur unique que la VM, refus typé `pty_pc_bridge_offline` sans heartbeat, Dashboard sélecteur Terminal VM/PC + sessions visibles cible/pid. Terminaux Core/bridge/superviseur en arrière-plan sans fenêtre visible (lanceurs `Hidden`/`/b`, backups datés des scripts work, processus courants non touchés). Preuves PC : `cargo test` eve-core 122 unit + intégrations verts, clippy `-D warnings` propre, dashboard tests 100/100 + build Vite vert ; live isolé port 2037/data scratch (jamais 2027) : open 310,8 ms, echo 127,9 ms, resize PowerShell 132x43, Ctrl+C ok, rattachement même pid + scrollback rejoué, shell mort après close, handles Core/bridge/shell/superviseur = 0, ports prod v5 (8765-8768) et shadow 2027 inchangés avant/après, service EveCore toujours arrêté. Limites/garés : intégration vers mix et bascule prod/retrait v5 hors périmètre 8.2 (Bob/Otto/Adam), QR mobile/iPhone non touchés en attente Mathieux, un test reconnexion VM flaky sous charge parallèle (vert isolé 0,53 s et en suite complète finale).
  - Integration + deploiement shadow 25/12 soir (Tim ID6, superviseur sous Bob ID1) : HEAD feat verifie 6bbad0b propre, merge local ticket/pty-pc-conpty-8-2 3e9564e (a6b8592+3e9564e) = b84c4d2, dry-run merge-tree propre, aucun conflit. Preuves PC : frontend 106/106, eve-core cargo test 161 verts (129 unitaires + 32 integration), fmt + clippy -D warnings verts, npm build asset index-fTECvomX.js, cargo release core sha256 4D11C997... bridge 3168D959... probe 4AE84411..., backup shadow complet eve-core-shadow-backup-20261225-192807-tim-pty-pc-8-2 (data+core/bridge avant 0C98E3A0/BC924FD7+scripts+seed, ACL utilisateur+SYSTEM), rollback rejoue prouve (ancien core+bridge, asset index-B1kqAetv.js, PTY VM OK, health sans pont PC) puis redeploiement final shadow 2027 pid 27904 bridge pid 29788 session 1. PTY PC ConPTY shadow reel (probe WSS dashboard-pc) : open 242,7 ms, echo 128,0 ms, resize PowerShell 132x43, Ctrl+C ok, rattachement meme pid 13188 + scrollback rejoue, shell mort apres close, aucun orphelin. PTY VM shadow reel : open target vm pid 96364 303 ms, echo, resize stty 40 120, Ctrl+C, close. Terminaux hidden : avant bridge Minimized handle visible, apres core/bridge/superviseur/shell ConPTY session 1 handle 0 titre vide (phase finale). iPhone : welcome sys/agents/monitor/plans/chat/run scopes chat:write sans pty, panel/pty 403, QR/token/clients inchanges, test iPhone reel Mathieux 26/12 toujours en attente (5.3). v5 intacte (8765 pid 19940, console pid 8684), service EveCore Stopped/Manual. Point 8.2 TERMINE cote integration/deploiement shadow, bascule prod/retrait v5 hors perimetre. Aucun merge/push main/tag, branche ticket locale non poussee.
- [x] Point 8.3 : xterm Dashboard sur canal `pty`, backpressure et priorités.
  - Preuve rattachee 26/12 (Phil ID 7, Should Spec Cleo ID 45) : commit decd230 etape 8 PTY UI Core shadow (xterm canal pty, rattachement, relay fallback) ; commit bd86ed2 backend canal pty ; eve-core/README.md section Etape 8, backpressure et priorites ; commit c852a0d xterm en chunk dynamique.
- Rollback : retour relay PTY séparé et agent actuel, sessions Core fermées proprement, aucun processus orphelin.
- Critère sortie : frappe, ANSI, resize, Ctrl+C, flood, exit, reconnexion, zéro orphelin, latence mesurée avec plancher DERP assumé.

### Étape 9 — Service, durcissement, bascule et retrait v5

Superviseur Bascule. Bloquée par étapes 2 à 8 selon périmètre retenu.

- Point 9.1 : service Windows moindre privilège, récupération, logs, pare-feu, ACL Tailscale, rotation secrets.
  - Avancement 25/12 (Otto ID10, verification lecture seule Eve Run ; scripts sur ticket/etape9-service 7351b2e, non merges dans feat/mix-tauri-console) : service EveCore INSTALLE, Stopped/Manual (DEMAND_START), compte NT SERVICE\EveCore (jamais LocalSystem/admin), NSSM C:\Program Files\Eve\nssm.exe sha256 F689EE9AF94B00E9, eve-core.exe sha256 729F0B848F993094, dependance Tailscale, recuperation restart 5s/30s/60s reset 86400s, regle pare-feu 'EveCore 2027 tailnet' Enabled/Inbound/Allow, ACL exe NT SERVICE\EveCore RX, data prod C:\ProgramData\Eve\core inaccessible en session utilisateur (Access denied, moindre privilege), logs configures core\logs\evecore-out.log et evecore-err.log, config NSSM relue port 2027 + data prod. service-evecore.ps1 -Check code 0. NON prouve : rotation secrets, demarrage delayed-auto (Manual volontaire avant bascule), contenu logs data prod (ACL) - point 9.1 PARTIEL, non valide.
- Point 9.2 : coexistence observée durée convenue, métriques, incidents, rollback final testé.
  - Avancement partiel 25/12 (Otto ID10) : coexistence UAC executee par Mathieux, code 0 (rapport Bob ID1) - service en config alternative isolee loopback 127.0.0.1:2028, data alternatif C:\ProgramData\Eve\core-9.2-coexistence, observation 20s, arret propre, restauration exacte de la config NSSM d'origine, shadow 2027 et v5 intacts. Verification Otto apres coup (Eve Run, lecture seule) : etape9-coexistence-service.ps1 -Check code 0, service Stopped/Manual pid 0, config relue = prod (AppDirectory C:\ProgramData\Eve\core, env EVE_CORE_PORT=2027, EVE_CORE_DATA_DIR=C:\ProgramData\Eve\core, aucun residu 2028/data alternatif), port 2028 libre (pid 0), shadow 2027 pid 25280 (eve-core session 1, HTTPS health sans jeton 401 fail-closed en 11 ms, WS 124 MB, CPU 10 s), v5 intacte (8765 pid 19940, 8766 pid 7096, 8767/8768 pid 28848, eve-console-app pid 8684 depuis 23/12, WS 117,2 MB). Incidents : aucun evenement erreur/avertissement EveCore/nssm dans System+Application sur 24 h (seuls 7045 installation et 7040 passage demand le 25/12 17:08) ; data alternatif present mais illisible en session utilisateur (Access denied, ACL isolee) donc fichiers/logs du run non relus par Otto et transcript de la fenetre elevee non conserve. Rollback arret + restauration exacte prouve par l'etat final ; rollback final apres bascule reelle NON teste. Duree de coexistence convenue NON fixee : 20 s = preuve technique, pas observation longue - point 9.2 PARTIEL, non valide, en attente de la duree decidee par Mathieux.
  - Integration 25/12 soir (Tim ID6, superviseur sous Bob ID1) : feat HEAD verifie be5aa5c propre, merge-tree Adam a71ab5c et Otto 0388cc1 = conflit plan seul chacun (code/scripts auto-merge), merges locaux 503fec6 (ticket/bascules-core) puis a35a48b (ticket/etape9-service), resolution plan sans regression (annotations Adam 5.2/6.3/7.3/8.1 conservees, 8.2 termine feat conserve contre bloque Adam obsolete, 9.1/9.2 feat detailles conserves). Preuves PC sur HEAD integre a35a48b : cargo test eve-core 171/171 verts (138 unitaires + 33 integration, run-client isole inclus ; un run intermediaire 1 echec timeout 61,9 s sous charge parallele, vert avant et apres, precedent flaky 8.2), fmt --check et clippy --all-targets -D warnings verts, test-service-evecore.ps1 35/35, test-etape9-coexistence.ps1 20/20, bascules-manifest.ps1 -Check exit 0 (v5 pid 8684, shadow pid 27904, relay 28848, ports 2027+8765-8768), -Apply refuse exit 2 comme prevu. Dashboard non touche par les merges (106/106 a be5aa5c inchanges). Deploiement shadow NON necessaire et non fait : code Adam = sous-commandes additives isolees run-client/bascule, chemin serve shadow inchange, scripts Otto prepares seulement ; aucun restart, rollback = binaire shadow courant intact + revert des merges si besoin. Bascule prod service NON faite (UAC absent, courte liste), service EveCore Stopped/Manual pid 0, v5 intacte non supprimee (console 8684, 8765 pid 19940), aucun merge/push main/tag, branches ticket locales non poussees. Restant : fenetre supervisee Bob/Mathieux pour bascules reelles 5.2/6.3/7.3/8.1 et etape 9 (UAC), duree coexistence 9.2 a decider.
  - Integration audit/migration 25/12 soir (Tim ID6, superviseur sous Bob ID1) : feat 8e1cdfc propre, merges locaux Jade bundle 61144bd (f0a53ed) + Sara token console 4df0d00 (e004de3) + Milo CI 051e582 (e10364e, conflit console lib resolu logique Sara conservee + fmt) + Adam migration shadow 62ecee9 (300de00, conflit plan seul, annotations shadow 5.2/6.3/7.3/8.1 conservees, 8.2 termine conserve). Preuves PC HEAD 300de00 : 718 tests verts (dashboard 107/107, eve-core 176 dont shadow_migration 5/5, eve-chat 57, console 329, tauri 22, pty 27), fmt/clippy -D warnings verts (bridge cross linux), scripts 7/7 + 35/35 + 20/20, manifeste -Check exit 0. Deploiement shadow exige par le bundle Jade (Adam sans code serve) : backup eve-core-shadow-backup-20261225-201224-tim-audit-migration, phase1 nouveau core CB09D179 asset index-BBSIR310.js 352498 octets chunk Monitoring lazy 354225, phase2 rollback rejoue ancien 4D11C997 asset index-fTECvomX.js 766421, phase3 final shadow 2027 pid 28076 bridge 3056 session 1 hidden, health agent VM + pont PC, iPhone chat:write sans panel/pty, QR/token/clients inchanges, v5 intacte 19940/8684, service Stopped/Manual. Console v5 NON redeployee (Sara/Milo merges seulement, fenetre coordonnee requise), bascules reelles 5.2/6.3/7.3/8.1 et etape 9 toujours en fenetre UAC supervisee, test iPhone reel Mathieux 26/12 toujours en attente. Aucun merge/push main/tag, aucune suppression v5.
  - Tentative bascule prod 26/12 (Otto ID10) : unique UAC 09:55, clic Mathieux, bascule fonctionnelle (service démarré, TLS 2027 en écoute) mais porte santé code 5 — `-SkipCertificateCheck` absent de Windows PowerShell 5.1, exception avalée par le catch, boucle 60 s. Rollback automatique complet : service EveCore Stopped/Manual, binaire prod ancien et env restaurés, backup `core-bascule-backup-20261226-095615` ACL SYSTEM/Administrators seuls, v5 8765-8768 intacte ; shadow non revenu seul (rollback superviseur ArgumentList tableau non quoté, chemin profil à espace), restauré non-élevé pid 22872 ; data prod = copie shadow du 26/12 non restaurée par le rollback. Correctif prêt, non relancé : porte santé PS 5.1 (`ServerCertificateValidationCallback` délégué compilé Add-Type — scriptblock sans Runspace sur le thread TLS prouvé statut 0 — + `UseBasicParsing`, catch 401, mode `-HealthCheck` lecture seule), rollback superviseur ArgumentList chaîne quotée + retour shadow prouvé 60 s, re-copie data `/E` idempotente à chaque Execute (prod déjà migrée écrasée par le shadow courant, snapshot avant, aucun `/MIR`). Preuves PC : `test-bascule-prod-evecore.ps1` rouge 10/23 puis 23/25 → vert 25/25 sous powershell.exe 5.1.26100, repro quoting dossier à espaces (tableau échoue, chaîne passe), santé réelle shadow 2027 pid 22872 = 401 exact et `-HealthCheck` exit 0, wrapper `lancer-bascule-prod-uac-20261226.ps1 -PreflightOnly` non-élevé exit 0 log `bascule-prod-uac-20261226-100942.log` (invariants script + santé shadow prouvés avant UAC), aucune invite UAC relancée. Point 9.1/9.2 toujours PARTIELS : unique relance UAC à décider Bob/Mathieux, rotation secrets et retrait v5 toujours garés.
  - Bascule prod REUSSIE 26/12 10:12 (Otto ID 10, preuves post-UAC, aucun secret affiche, aucun main/tag/suppression/rotation) : unique UAC Mathieux, wrapper exit 0, log work/logs/bascule-prod-uac-20261226-101228.log, backup C:\ProgramData\Eve\core-bascule-backup-20261226-101235 (data-shadow + data-prod + eve-core.exe.bak + service.reg) ACL protegee SYSTEM/Administrators seuls, backup 095615 idem. Service EveCore Running, START_TYPE AUTO_START (DELAYED), compte NT SERVICE\EveCore, dependance Tailscale, recovery restart 5s/30s/60s reset 86400s, nssm pid 10276 + eve-core pid 6912 session 0 depuis 10:12:37, binaire prod sha256 D1C6F36DDBC501E902470C8E9E6550C92B620115C6D775AF07070CFB1A922E25, ecoutes 2027 loopback + tailnet uniquement, pare-feu EveCore 2027 tailnet Enabled/Inbound/Allow remote allowlist 3 adresses. Env NSSM AppEnvironmentExtra 10 noms relus : EVE_CORE_BIND, EVE_CORE_PORT, EVE_CORE_ALLOW, EVE_CORE_DATA_DIR, EVE_CORE_TLS_CERT, EVE_CORE_TLS_KEY, EVE_CORE_CLIENTS_FILE, EVE_CORE_REGISTRY_SEED, EVE_CORE_PLANS_SNAPSHOT, EVE_CORE_PLANS_FILES (valeurs non affichees). ACL data C:\ProgramData\Eve\core protegee : SYSTEM + Administrators FullControl, NT SERVICE\EveCore Modify. v5 intacte : 8765 pid 19940, 8766 pid 7096, 8767/8768 pid 28848, Dashboard pid 21344. Canaux authentifies (jetons lus en fichier, jamais affiches) : noauth health 401 ; dashboard-pc health/monitor-pc (online, age 0,16 s)/monitor-vm (age 1,9 s)/chat/agents/plans 200 ; agent-vm health/chat/agents/plans 200, monitor 403 (scope absent, attendu) ; iphone health/monitor/chat/agents/plans 200 (test appareil reel 5.3 toujours en attente) ; sans-scope health 200, monitor/chat/agents/plans 403. Agent VM reconnecte : TCP VM vers 2027 etablie 10:12:37, panel agent_online=true, pty agent_online=true, monitor-vm age ~2 s. Dashboard reconnecte : WebView pid 24328 TCP vers 2027 etablie 10:12:37, subscribers=2, presence chat=2, monitor-pc online. Compteurs prod = shadow : agents 61 (assignments actifs 5 prod vs 4 shadow, +2 assignments post-bascule), plans 7 / 152 noeuds (42 etapes, 103 points, imports 20), chat 717 messages (697 importes + 20 core_shadow, 3 supprimes, 3 pieces jointes, dernier import 09:57:50 added 0 duplicates 310 divergences 0), clients.json hash identique shadow/prod, chat.json hash identique shadow/prod, seq_head 12552. Event Log System+Application depuis 10:00 : aucun incident EveCore/nssm (1040 START 10:12:36, 1008 started 10:12:47). Point 9.1 : delayed-auto FAIT, rotation secrets GAREE (non faite) : 9.1 partiel. Point 9.2 : observation demarree 10:12:37, duree convenue A DECIDER Bob/Mathieux, rollback final post-bascule non teste : 9.2 partiel. ROUGE honnete : health status=degraded, GET shadow/overview 500 (status.json v5 Access denied pour NT SERVICE\EveCore, ACL sans EveCore, fichier stale 22/12) ; run bridge_online=false et pty pc_bridge_online=false (pont session pid 27008 non reconnecte) ; bascules 5.2/6.3/7.3/8.1 garees ci-dessus ; retrait v5 9.3 gare. Migration item par item : VERT service/TLS/pare-feu/ACL/backup/env/compteurs/canaux/agent-VM/Dashboard/v5-intacte, ROUGE overview-degraded/pont-session/bascules/rotation/duree-9.2/iPhone-reel.
- Point 9.3 : retrait v5, relay, anciens ports et règles seulement sur go explicite, archivage sans suppression non prouvée.
- Critère sortie : un backend, un port, une connexion frontend, aucun polling, aucun double executor, nettoyage prouvé.

Validations transverses à chaque étape : tests du point, validateur d'étape, revue Standards/Spec/Ponytail en implémentation seulement, captures avant/après sombre/clair, console 0 erreur, compteur échecs Windows 4625 avant/après si navigateur, profil Playwright pré-amorcé, aucun processus de Mathieux fermé, aucun merge main sans go.

---

## 9. Tests et preuves exigées

- Contrat protocole : golden files v1, compatibilité ascendante, payloads malformés, tailles limites, champs inconnus.
- Domaine : ID jamais réutilisé, nom unique, transitions illégales refusées, arbre sous-workers, historique projet/repo, reducer snapshot + delta égal état live en property tests.
- Executor : faux spawner puis preuve réelle PC, parallélisme, mutex, CPU 85 %, timeout kill arbre, idempotence, rédaction secrets, `gh` réel.
- PTY : shell interactif, resize, Ctrl+C, flood, reconnexion scrollback, zéro orphelin.
- Sécurité négative : sans certificat, mauvais scope, hors tailnet, frame géante, rejeu commande, origine refusée, tous journalisés.
- Charge : 100 agents simulés, rafale progress, PTY bavard parallèle, p95 push inférieur à 250 ms, zéro perte agents sous backpressure.
- Migration : import copie, comptages/hash, rollback chaque étape, redémarrage service en charge, aucune commande exécutée deux fois.
- UI : captures PC avant/après, clavier, contrastes, états déconnecté/conflit/vide, responsive 390/768/1440/1920/2560, aucun scroll horizontal.
- Preuve visible sur le PC de Mathieux, chiffres comparables par HEAD exact. Pas de preuve, pas « fait ».

---

## 10. Risques et décisions pour Mathieux

| ID | Décision ou risque | Recommandation | Défaut proposé |
|---|---|---|---|
| D1 | Service session 0 contre visibilité, `gh`, PTY | Core service + session bridge sans logique | Ne pas lancer étape 7 sans tranchage |
| D2 | Certificat TLS | `tailscale cert`, nom MagicDNS épinglé | CA interne épinglée si indisponible |
| D3 | Port Core | **2027 decide et live en shadow** (spec gelee etape 0 ADR D3 ; eve-core/src/config.rs defaut 2027, EVE_CORE_PORT) | Configuration, jamais 0.0.0.0 ; supersede la proposition 8770 du 24/12 |
| D4 | Rétention journal et sorties | Replay 7 jours, projections permanentes, sorties run 30 jours | Ajustable sans migration |
| D5 | Création agents et registre initial | Création explicite, liste noms/rôles validée par Mathieux, Bob ID 1 si confirmé | Aucun agent fantôme auto-créé |
| D6 | Edition messages chat | **Edition et suppression douce livrees en shadow** (spec gelee etape 0 ADR D6 ; eve-core/README.md section Etape 5, modele edited_at et deleted ; commits 7803b48 composer edition et suppression douce, c33c6b7 chat:write propriete auteur) | Supersede append-only v1 du 24/12 ; bascule production toujours garee (points 5.2 et 5.3) |
| D7 | Plans source unique | Core source, export markdown | Double lecture coexistence |
| D8 | Accès iPhone distant | Même WSS/API via Tailscale, scopes réduits | Hors première bascule si non demandé |
| R1 | Double executor | Verrou exclusif, bascule atomique | Blocage si lock incertain |
| R2 | Perte événements charge | Priorités, files bornées, resync | Déconnexion slow consumer |
| R3 | Fuite secret sortie run/PTY | Rédaction avant journal/diffusion | Refus diffusion si doute |
| R4 | Dashboard connecté mais périmé | `seq` visible, trou = resync | Bannière explicite |
| R5 | Point unique de panne | Récupération service, journal rejouable, v5 secours | Observation avant retrait v5 |
| R6 | RAM VM faible | Agent VM léger, coalescence, pas de gros cache | Mesure avant/après |
| R7 | Latence DERP PTY | Plancher transport assumé, coalescence frappes si décidée | Aucun écho local risqué |

ADR à écrire à l'implémentation : D1 service + session bridge ; protocole snapshot + delta séquencé ; SQLite journal + projections. Le reste dans la spec.

---

## 11. Hors périmètre de ce plan

Historique 24/12 (supersede le 26/12) : aucun code, aucune installation, aucun service cree, aucun port ouvert, aucun processus ferme, aucun merge, push ou tag a la date du plan. Etat au 26/12 10:12 : Eve Core prod en service Windows delayed-auto (bascule UAC reussie, preuves section 8 etape 9), Dashboard et agent VM reconnectes, v5 intacte en coexistence. Restent hors perimetre sans go separe de Mathieux : bascules 5.2/6.3/7.3/8.1, rotation secrets, duree observation 9.2, retrait v5 et relay, suppression regle pare-feu 8767, setup installeur et signing, swap VM, merge ou push main, tag et release.

## 12. Prochaine décision

D1 a D8 sont tranchees (spec gelee etape 0, ADR section 3 ; D3 port 2027 et D6 edition et suppression douce supersedes dans le tableau ci-dessus). Prochaines decisions et gestes, dans ordre : (1) point 5.3 termine valide Mathieux 26/12 12:17 ; (2) duree observation 9.2 a decider + correction overview degraded (ACL status.json pour NT SERVICE\EveCore) + reconnexion pont session ; (3) fenetre supervisee pour bascules reelles 5.2/6.3/7.3/8.1 et rotation secrets ; (4) retrait v5, relay et anciens ports (point 9.3) seulement sur go explicite apres coexistence prouvee. Aucun merge ou push main, tag ou release sans go explicite.

---

## 13. Fix liaisons du 25 décembre 2026 (Jade ID 19, sous Otto ID 10 / Adam ID 11)

Diagnostic prouvé en conditions réelles : Eve Core shadow mort
(port 2027 fermé loopback + tailnet, dernier événement 01:18, aucun
crash Windows journalisé, lanceur sans logs) ; exe Dashboard sans
aucune requête Core en profil WebView2 vierge (jeton seulement en
stockage local, défaut `ws://127.0.0.1:2027` clair contre shadow TLS,
message « définissez eve-core-token ») ; injection manuelle connectée
(seq 1766, 61 identités, monitor PC+VM en direct) ; sidebar VM CPU
37 % et « Eve Run prêt » codés en dur même connecté.

Correctifs livrés dans ce périmètre, sans service Windows (étape 9
inchangée, décision Mathieux : pas maintenant), sans schtasks, v5
intacte et jamais fermée, agent VM Linux uniquement (Alba, aucun
build .exe agent), aucun merge/push main/tag, aucune rotation de
jeton :

- Provisionnement Rust `core_config` : lecture de
  `dashboard-pc.token` côté Rust, défaut
  `wss://iwindows.tail542617.ts.net:2027/ws`, jeton en mémoire
  frontend uniquement, état honnête si fichier absent.
- Origines Core par défaut : ajout `http(s)://tauri.localhost`
  (origine WebView2 Windows réelle ; 403 prouvé avant, 101 après).
- Sidebar mesurée : CPU VM Core + fraîcheur, dernier pickup Eve Run
  réel ; aucun indicateur fictif codé en dur.
- Relance shadow durable selon ce plan : superviseur
  `eve-core-shadow-supervisor.ps1` (adoption sans interruption ou
  relance TLS, logs append, backoff borné, fichier stop, rollback
  v5 intacte), lanceur mis à jour, backups datés + hash avant/après.

Critères de sortie du fix, tous en conditions réelles : Core relancé
TLS (health `ok`, `tls=tls`, 61 identités) ; exe réel profil vierge
sans injection connecté (provisionnement journalisé sans valeur,
connexions WS établies, `subscribers` incluant agent VM Linux durable
et Dashboard) ; monitor PC et VM en direct non périmés ; agents 61
affichés (capture exe réel par Emma, lancement minimisé uniquement,
aucun vol de focus, pas de souris) ; redémarrage Core supervisé
prouvé par arrêt contrôlé et relance automatique ; tests Rust + TS,
clippy/fmt verts sur le PC.

Enchaînement autorisé par Mathieux après ce fix : correctifs
pyramide/recherche/rollback puis étapes 4 à 9 du plan, étape par
étape, arrêt uniquement sur la courte liste (merge/PR vers main,
push main/force-push, tag/release, suppression non prouvée,
changement de périmètre/spec, conflit de règles dures).
