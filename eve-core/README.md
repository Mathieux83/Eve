# Eve Core — étape 1 shadow + étape 2 registre et push

Spec gelée : `eve/work/spec-eve-core-etape0-2026-12-24.md`
(SHA256 `8E9332080E79E5E8503D3F78A8D16E549F074591FF51358788B5DC920C2A0BE5`).
Points 1.1 (fondation), 1.2 (V5Adapter), 1.3 (client dashboard shadow), 2.1 (registre), 2.2 (CLI + export v5), 2.3 (cartes Dashboard Liste/Pyramide même source push).
Production v5 intacte : aucun branchement, aucun service installé (D1 = cible,
obligatoire avant étape 7), executor v5 seul maître. **Rollback : arrêter ce
processus.** Aucune donnée de production à restaurer.

## Surface

Un seul port (2027 par défaut, `EVE_CORE_PORT`), écoute loopback + IP tailnet
uniquement (`EVE_CORE_BIND=127.0.0.1,<ip-tailnet-pc>`), jamais `0.0.0.0`/LAN/public
(refuse a la config). Allowlist pairs `EVE_CORE_ALLOW` (defaut loopback seul fail-closed ; pairs reels iPhone/VM/PC en /32 declares par env,
loopback toujours), origines `EVE_CORE_ORIGINS`.

- `GET /api/v1/health` — authentifié, `{status, version, protocol, seq_head, uptime_s, tls, shadow}`
- `GET /api/v1/shadow/overview` — compteurs `source: "v5-shadow"` (scope `agents:read`)
- `GET /api/v1/shadow/agents` — cartes lues par V5Adapter
- `GET /api/v1/shadow/snapshot` — snapshot complet
- `WS /ws` — enveloppe v1, `sys.hello`/`sys.welcome`, snapshot + delta poussés,
  replay/resync par `seq`, heartbeat, coalescing 150 ms, `slow_consumer`.
  Toute commande métier : erreur typée `not_implemented` + `details.stage`.

## Auth (§8)

Jeton scopé par appareil, hash SHA-256 dans `clients.json`, comparaison
constant-time, jamais journalisé. Création (jeton écrit en fichier ACL
restreinte utilisateur+SYSTEM, jamais affiché) :

```powershell
eve-core init-client dashboard-pc dashboard-pc agents:read
eve-core init-client iphone iphone agents:read,plans:read,monitor:read,chat:read,chat:write,run:read
eve-core init-client agent-vm agent-vm agents:read,agents:write
```

Refus prouvés par tests : sans jeton, mauvais jeton, client révoqué, mauvais
`client_id`, scope absent (403), origine non autorisée, pair hors allowlist,
frame > 64 Kio, type réservé.

## TLS (D2 - actif depuis le 24/12/2026)

Mathieux a activé « HTTPS Certificates » dans le dashboard Tailscale le
24/12/2026. Certificat réel obtenu par `tailscale cert` pour
`<nom-tailnet-pc>.ts.net` (Let's Encrypt, SAN = ce seul nom, valide
24/12/2026 -> 24/03/2027 au premier relevé), fichiers dans
`eve/work/eve-core-shadow-data/tls/` (ACL restreinte : utilisateur + SYSTEM
uniquement, clé privée jamais affichée/journalisée/commitée). TLS rustls
partout, loopback compris, aucun mode insecure, nom épinglé dans les clients
(CLI et sondes valident les racines publiques pour ce nom exact).

```powershell
$env:EVE_CORE_BIND = "127.0.0.1,$env:EVE_CORE_TAILNET_IP"
$env:EVE_CORE_ALLOW = "<ip-iphone>,<ip-vm>,$env:EVE_CORE_TAILNET_IP"
$env:EVE_CORE_DATA_DIR = "$env:USERPROFILE\Documents\DEV\eve\work\eve-core-shadow-data"
$env:EVE_CORE_TLS_CERT = "$env:EVE_CORE_DATA_DIR\tls\<nom-tailnet-pc>.ts.net.crt"
$env:EVE_CORE_TLS_KEY  = "$env:EVE_CORE_DATA_DIR\tls\<nom-tailnet-pc>.ts.net.key"
$env:EVE_CORE_REGISTRY_SEED = "eve-core\registry-seed.json"
eve-core
```

Lanceur détaché (fenêtre minimisée, survit à la session SSH) :
`eve/work/eve-core-tls-launch.ps1`, qui démarre le superviseur shadow
`eve/work/eve-core-shadow-supervisor.ps1` (25/12/2026, fix liaisons) :
il adopte un Eve Core déjà en écoute sur 2027 sans l'interrompre, le
relance en TLS avec logs append (`supervisor.log`,
`core-supervised.log` dans les données shadow) s'il meurt, backoff
borné. Périmètre shadow uniquement : pas un service Windows (plan
étape 9), aucun schtasks. Arrêt propre : créer
`eve-core-shadow-data/supervisor.stop`, arrêter Eve Core et le
superviseur ; rollback = v5 intacte. Health : `tls="tls"`,
`write_policy="tls_authenticated"`.

Origines par défaut (`DEFAULT_ORIGINS`, surcharge `EVE_CORE_ORIGINS`) :
`tauri://localhost`, `http://tauri.localhost` et
`https://tauri.localhost` (origine réelle de la WebView2 Windows de
l'exe Dashboard — sans elle, upgrade WS refusé 403, prouvé
25/12/2026), dev Vite `localhost:5173`/`127.0.0.1:5173`, nom tailnet
HTTPS. Toute autre origine refusée.

Scopes (spec §8) : `agent-vm` = `agents:read,agents:write` (écriture tailnet
authentifiée HTTPS/WSS), `dashboard-pc` = `agents:read,plans:read`,
`iphone` = `agents:read,plans:read,monitor:read,chat:read,chat:write,run:read`
(chat seule écriture ; jamais `run:write`/`pty:write`/`panel:write`/`admin`,
refus `forbidden_scope`). Allowlist pairs /32 (PC, VM, iPhone), origine navigateur
`https://<nom-tailnet-pc>.ts.net:2027` autorisée par défaut, toute autre
refusee. CLI : `EVE_CORE_HOST=<nom-tailnet-pc>.ts.net` (ou `EVE_CORE_URL=https://<nom-tailnet-pc>.ts.net:2027`), aucun nom en dur
ou `https://127.0.0.1:2027` (même nom épinglé en vérification) ; HTTP clair
hors loopback toujours refusé.

Renouvellement (avant expiration, ~90 jours) :
`eve/work/eve-core-tls-renew.ps1` relance `tailscale cert` vers les mêmes
fichiers, réapplique l'ACL restreinte, affiche dates/SAN/émetteur (jamais la
clé) et redémarre Eve Core. Aucun renouvellement automatique installé pour
l'instant : le relancer manuellement ou le planifier sur décision de Mathieux.

Rollback TLS : arrêter Eve Core (rollback étapes 1-2, v5 intacte), ou retirer
`EVE_CORE_TLS_CERT/KEY` pour revenir au shadow
`tls=pending_tailscale_dashboard` (écritures loopback uniquement). Supprimer
les fichiers `tls/` révoque l'usage local de la clé ; le certificat public
reste émis jusqu'à expiration côté Let's Encrypt/Tailscale.

iPhone (D8) : peer en ligne au relevé du 24/12/2026 soir (ping Tailscale
direct OK), endpoint `https://<nom-tailnet-pc>.ts.net:2027` + WSS `/ws`
prêts, scopes lecture ; preuve sur l'appareil réel (ouverture + snapshot)
reste à faire par Mathieux sur son iPhone, jamais simulée.

Page iPhone minimale (point 5.3, branche locale `ticket/iphone-appairage`,
non déployée en shadow sans feu vert de coordination) : `GET /iphone`
servie par Core après allowlist de pairs et contrôle d'origine (même-site
autorisé, origine tierce refusée), aucun secret dans la page. Appairage :
token collé ou lien QR `https://<nom-tailnet-pc>.ts.net:2027/iphone#<token>`
— le fragment n'est jamais envoyé au serveur, la page l'efface de l'URL
(`replaceState`) et garde le token en `localStorage` sur l'iPhone seul ;
jamais en query, jamais journalisé. Connexion WSS `/ws`, hello
`client_id: iphone`, canaux `sys` + `chat`, scopes iPhone clampés (`chat:read,chat:write` pour le chat) : snapshot +
delta live, envoi/édition/suppression douce via Eve Core si `chat:write`
est provisionné (`init-client iphone iphone` sans `--rotate`, token
préservé, rechargement à chaud), toute autre écriture refusée côté
serveur même si un scope fuit. Bouton « Oublier le token » pour désappairer l'appareil.

## Store — écart documenté

Spec §9 vise SQLite WAL. Étape 1 : `rusqlite` n'est pas une dépendance déjà
disponible dans le repo, donc journal JSONL append-only (`events.jsonl`,
fsync par append) + projections atomiques tmp+rename, derrière l'interface
`Store` (seam §4, second adapter mémoire pour tests). Le passage SQLite ne
changera ni le protocole ni les appelants.

## V5Adapter (lecture seule)

Résolution identique au dashboard v5 : `status.json`/`chat.jsonl` via
`EVE_DATA_DIR`, sinon `C:\ProgramData\Eve\data`, sinon
`$env:USERPROFILE\eve-chat` ; `commands.jsonl` dans le dossier historique.
Surcharge : `EVE_CORE_V5_STATUS/CHAT/COMMANDS`. Aucune écriture, aucun token lu,
contenu chat/commandes jamais exposé (compteurs seuls). Poll 1 s
(`EVE_CORE_POLL_MS`), delta coalescé 150 ms quand les compteurs changent.

## Lancer le shadow (temporaire, visible)

```powershell
$env:EVE_CORE_BIND = "127.0.0.1,$env:EVE_CORE_TAILNET_IP"
$env:EVE_CORE_ALLOW = "<ip-iphone>,<ip-vm>,$env:EVE_CORE_TAILNET_IP"
$env:EVE_CORE_DATA_DIR = "$env:USERPROFILE\Documents\DEV\eve\work\eve-core-shadow-data"
cargo run --release -- init-client dashboard-pc dashboard-pc agents:read
cargo run --release
```

Données par défaut : `C:\ProgramData\Eve\core` (ACL restreinte au démarrage).
Sonde latence push : `cargo run --example probe -- ws://127.0.0.1:2027/ws <token-file> dashboard-pc 3`.

## Étape 2 — registre permanent et push (points 2.1-2.3)

Seed : `registry-seed.json` (61 identités du registre final VM
`~/workspace/agents/registry/registry.json` v2, sans secret : ID, nom, rôle,
famille, sous-catégorie, spécialité, tags, skills par mode d'invocation —
socle/access transversal Eve ID 0 inclus — et chemin ; alias compat
`category`/`directory` conservés). Plages : direction 0, coordinateurs 1-5,
superviseurs spécialisés 6-15, workers 16-40, reviewers 41-50,
testeurs/testeuses 51-60. Réimport sur un registre persisté 51 : les
métadonnées des existants (même id/nom/rôle) sont rafraîchies, les
testeurs 51-60 ajoutés ; divergence nom/rôle signalée, jamais écrasée.
Cartes Dashboard : rôle · famille/sous-catégorie · spécialité · tags ·
skills résumé. ID/nom/rôle jamais réutilisés (même après archivage),
une affectation active par identité, historique séparé projet/repo, mémoire
de rôle (runs, tâches faites/déléguées, leçons) via API et export compatible
dossiers VM (`PROFILE.md`/`HISTORY.md` générés, jamais source concurrente).
Écart seed/Core : signalé dans health `registry.divergences`, jamais corrigé
en silence (D5).

Skills du seed resynchronisés au complet (25 déc. 2026) : 93 noms réels uniques = 93 dossiers ~/workspace/custom-skills, 0 manquant ; les 2 chaînes descriptives Eve (	ransversal_access, user_invoked_condition) sont des notes, pas des skills. Seed local privé uniquement, jamais artefact partagé/publié : il inclut les noms cargo-fuzz et harness-writing (Trail of Bits, CC BY-SA 4.0, usage privé décision Mathieux 25/12/2026), noms seuls sans aucun contenu Trail of Bits ; ne pas publier/partager un artefact contenant le contenu de ces skills sans re-décision explicite sur la licence.

```powershell
$env:EVE_CORE_BIND = "127.0.0.1,$env:EVE_CORE_TAILNET_IP"
$env:EVE_CORE_ALLOW = "<ip-iphone>,<ip-vm>,$env:EVE_CORE_TAILNET_IP"
$env:EVE_CORE_DATA_DIR = "$env:USERPROFILE\Documents\DEV\eve\work\eve-core-shadow-data"
$env:EVE_CORE_REGISTRY_SEED = "eve-core\registry-seed.json"
cargo run --release -- init-client agent-vm agent-vm agents:read,agents:write
cargo run --release -- init-client dashboard-pc dashboard-pc agents:read
cargo run --release -- init-client iphone iphone agents:read
cargo run --release
```

### Sécurité écriture (D2, certificat actif)

Certificat Tailscale actif (voir section TLS) : **écriture authentifiée
HTTPS/WSS sur le tailnet** pour les clients scopés (`agents:write`, `admin`
pour create/rename/set_role/archive), **iPhone lecture seule scopée**
(`agents:read,plans:read,monitor:read`), refus typé `forbidden_scope`
(prouvé en live : iPhone et dashboard lecture refusés en écriture, agent-vm
accepté par la porte). Sans certificat (rollback), retour automatique aux
écritures loopback uniquement
(`details.reason=write_loopback_only_tls_pending`) et la CLI refuse toute URL
HTTP non-loopback dans tous les cas.

### Commandes et API

WS canal `agents` (carte complète à chaque événement) : `agents.create`,
`rename`, `set_role`, `archive`, `reactivate`, `assign`, `set_job`,
`define_points`, `declare_estimate`, `prove_point`, `validate`, `set_status`,
`unassign`, `record_memory`. Événements `agents.snapshot`, `created`,
`updated`, `assigned`, `progress_changed` (coalescé 150 ms, état final
toujours émis), `status_changed` (immédiat, jamais perdu), `archived`,
`unassigned`, `orphan_detected`. Resync : replay par `seq`, sinon snapshot.

API : `GET /api/v1/agents?status=&project_id=&repo_id=&cursor=&limit=`,
`GET /api/v1/agents/{id}`, `.../history?project_id=&repo_id=`,
`.../memory`, `.../memory/export`, `GET /api/v1/projects/{id}/agents`,
`GET /api/v1/registry/snapshot`, `GET /api/v1/registry/export-v5`,
`POST /api/v1/agents/commands` (loopback, idempotence par `id`).

Progression (§10) : officielle entière calculée depuis les points vérifiables
pondérés prouvés, plafond 99 avant validation de l'étage supérieur, `null`
sans point ; estimation déclarée séparée 0-99 jamais agrégée ; parents,
plans et mini-cartes sur l'officielle uniquement ; blocked/failed figés.

### Adapter CLI (compatible status-agent.sh) et processus agents (2.2, 3bis)

```powershell
$env:EVE_CORE_TOKEN_FILE = "<data-dir>\agent-vm.token"
$env:EVE_AGENTS_REGISTRY_DIR = "<registre-agents>"  # ou --registry-dir a chaque appel
eve-core agent spawn-brief --identity-id 8
eve-core agent upsert --identity-id 8 --task "Processus agents" --stage implementation --parent-identity-id 1 --project eve-core --repo Eve --progress "40 %"
eve-core agent upsert --select-family workers --select-subcategory backend/api-serveur --select-tags api --task "API" --stage implementation
eve-core agent set-status --identity-id 8 --status blocked --progress "en attente"
eve-core agent finish --identity-id 8 --outcome done --summary "points prouves" --lesson "timeout global"
eve-core agent command agents.prove_point '{"agent_id":1,"point_id":"2.1","evidence":"cargo test ok"}'
eve-core agent export-v5
eve-core agent memory 8
```

- Inscription : `--name` (compat `status-agent.sh`), `--identity-id`/`--agent-id`,
  ou sélection libre `--select-family/--select-subcategory/--select-specialty/--select-role/--select-tags`
  (3bis.4). Nom inconnu = refus `not_found`, aucun agent fantôme ; une seule
  affectation active par identité, refus typé `already_assigned` côté Core ;
  aucun libre = `no_free_agent` (escalade au coordinateur, jamais d'usurpation).
  Sans dossier registre, la sélection est atomique dans Core (`select`) ;
  avec `--registry-dir`, la CLI essaie les candidats libres par ID croissant
  et passe au suivant sur `already_assigned`.
- Spawn chargé (3bis.3) : avec un dossier registre, `upsert` lit
  `registry.json` puis `AGENTS.md`, `PROFILE.md`, `HISTORY.md` du dossier
  identité, joint les empreintes sha256 au brief (`spawn`) et Core vérifie la
  cohérence id/nom/rôle/famille/sous-catégorie/dossier (`proof_missing` sinon).
  `spawn-brief` imprime ce brief en local, sans Core ni jeton. Sans dossier
  registre, l'inscription reste possible (compat) mais `identity_loaded=false`.
- Skills injectés (3bis.5), calculés par Core : socle + `model_invoked`
  (ou sous-ensemble `--skills`), `--manual-skills` seulement si `manual_named`,
  `--user-skills` seulement avec `--mathieux-demand true` et skill
  `user_invoked_on_mathieux_demand` ; Ponytail seulement en
  `--stage implementation|review|audit`, jamais en grill/spec. Refus typés
  `skill_not_authorized` / `user_invoked_requires_mathieux`, identité laissée libre.
- Fin de run (3bis.7) : `finish` libère l'affectation (`done|failed|blocked`),
  journalise résumé, `--lesson` et `--delegations` ; `agent memory <id>`
  relit `PROFILE.md`/`HISTORY.md` générés, historique séparé par projet/repo,
  échec noté comme échec. `set-status done` seul ne libère pas.
- Surfaces (3bis.6) : cartes API/WSS et export v5 exposent
  famille/sous-catégorie/spécialité/tags/skills, `free`, `identity_loaded`,
  `injected_skills` ; Dashboard Liste et Pyramide affichent badges
  famille/sous-catégorie et filtres famille/sous-catégorie/statut/tag sur la
  même source push, zéro polling.

### Export v5 et rollback

Export compatibilité généré à chaque mutation dans le fichier shadow dédié
`status-source.core-shadow.json` du data dir (surcharge
`EVE_CORE_V5_EXPORT_SHADOW`, refusé si le nom est `status.json`/`status-source.json` ou si le chemin vise la production v5 (`ProgramData\Eve\data`, `Users\Public`), sous tout nom) :
jamais d'écrasement de la production v5, ID conservés sans réattribution.
Rollback étape 2 : arrêter Core, Dashboard rebascule sur v5, export shadow
consultable, dossiers VM inchangés. Executor v5 intact, aucun autre
branchement (étapes 3-9 réservées, `not_implemented` + `details.stage`).

Store : même écart documenté qu'en étape 1 (journal JSONL + projections
atomiques derrière le seam `Store`, SQLite WAL §9 pas encore branché) ; le
registre runtime est persisté en projection `registry.json` du data dir et
reconstruit au démarrage, seed VM réimporté en rafraîchissant les métadonnées 61 des existants
(même id/nom/rôle) sans écraser une identité divergente.

## Étape 3 point 3.2 — agent VM monitoring

- Canal `monitor` ; l'agent VM publie la commande `monitor.vm_publish`
  (scope `monitor:write`, kind `agent-vm` uniquement, TLS requis hors
  loopback), Core stocke le dernier snapshot et pousse l'événement
  `monitor.vm_snapshot` éphémère coalescé (hub 150 ms, jamais journalisé
  ni seq — comme `monitor.pc_snapshot`) aux abonnés `monitor:read`.
  Erreur d'append journal (événements journalisés) : loggée par le hub,
  jamais avalée silencieusement, événement non poussé compté honnêtement.
- `GET /api/monitor/vm` (alias `/api/v1/monitor/vm`), scope `monitor:read` ;
  iPhone `monitor:read` seulement, toute écriture = 403. Publish HTTP POST
  sur la même route, même gate que le WS.
- Snapshot : `collected_at`, `source="vm"`, `cpu{percent,logical_cores,
  load1/5/15}`, RAM segmentée sur le physique 8 Go, `psi{*_some_avg10}`,
  `swap`, `disks[]`, `uptime_s`, `gpu{present:false,label:"GPU absent"}`
  honnête. `stale`/`age_s`/`offline` calculés par Core depuis la réception
  (>10 s sans publish = stale/offline, valeurs étiquetées, jamais inventées).
- RAM : source balloon = ligne `Balloon:` de `/proc/meminfo`, logique
  eve-bridge (`total_effective = MemTotal − Balloon`). Mesuré VM Eve :
  MemTotal 8 189 768 kB inclut déjà le balloon, donc
  `physical_total_bytes = MemTotal` (8 Go), segments working/available/
  balloon somme 100 ; `envelope` secondaire étiquetée =
  enveloppe effective MemTotal − Balloon. Pas MemTotal + Balloon
  (double comptage, ~15 Go) — écart prouvé par /proc/meminfo + free.
- Binaire agent Linux `eve-vm-agent` (`src/bin/eve-vm-agent.rs`, cfg unix) :
  WSS sortant unique (tokio-tungstenite déjà dépendance du crate), token
  `EVE_VM_AGENT_TOKEN_FILE`/`EVE_VM_AGENT_TOKEN` jamais loggé, publish
  toutes les 2–5 s (`EVE_VM_AGENT_INTERVAL_S`, défaut 3), reconnexion
  backoff 1→30 s (reset à 1 s après session saine/welcome). `--once`
  imprime un snapshot JSON (mesure). Sécurité URL : `wss://` partout,
  `ws://` uniquement si l'hôte parsé est exactement loopback
  (`localhost`, `127.0.0.1`, `::1`) — userinfo, `127.0.0.1.domaine` et
  formes IP ambiguës refusés avant lecture du token, qui ne part donc
  jamais en clair hors loopback exact. Connexion globale bornée à
  10 s, directe comme via proxy CONNECT (statut 2xx parsé, lecture
  sans sur-lecture des octets TLS). Cible CONNECT par défaut : hôte de
  l'URL + port explicite ou port du schéma (443/80) ; `EVE_VM_AGENT_TARGET`
  et `EVE_VM_AGENT_PROXY` validés `hôte:port` stricts (anti-CRLF).
  Client Core à créer : kind `agent-vm`, scope `monitor:write` seul.
  Depuis la VM Eve (pas de route directe tailnet), proxy CONNECT opt-in :
  `EVE_VM_AGENT_PROXY=hatch-egress-proxy:3130`,
  `EVE_VM_AGENT_TARGET=<ip-tailnet-pc>:2027`, URL
  `wss://<nom-tailnet-pc>.ts.net:2027/ws` (TLS bout-en-bout, certificat
  validé pour ce nom, le proxy ne voit que le CONNECT).
- Intégration 3.1/3.3 : ne touche pas monitor PC ni dashboard ; les points
  d'intégration partagés sont `AppState.monitor_vm`, le filtre canal
  `monitor`, la branche commande WS et les routes `/api/monitor/vm`.

### Rollback étape 3 (agent VM + monitoring)

Ordre sûr, sans toucher la prod v5 (Eve Console/executor) :

1. **Arrêter l'agent VM** (processus `eve-vm-agent` sur la VM). Preuve :
   `GET /api/monitor/vm` passe `stale=true`, `offline=true`, `age_s`
   croissant (>10 s), dernières valeurs étiquetées — jamais inventées.
   C'est le rollback minimal : Core et dashboard continuent, seule la
   source VM devient honnêtement périmée.
2. **Arrêter le shadow Eve Core** seulement si le rollback complet est
   décidé : identifier le processus par son exe
   (`worktrees\eve-core\eve-core\target\release\eve-core.exe`, port
   2027) avant tout arrêt — ne jamais arrêter un `eve-core.exe` ou
   `eve-console.exe` non identifié. Le dashboard rebascule sur v5,
   executor v5 intact, data dir shadow conservé tel quel (journal,
   projections, clients) pour reprise ou audit.
3. **Restaurer l'exe backup** si un déploiement shadow doit être annulé :
   avant chaque remplacement de l'exe shadow, copier l'exe courant en
   `eve-core.exe.bak-<yyyymmdd-hhmmss>` à côté (jamais écraser un backup
   existant) ; restauration = shadow arrêté, backup recopié sur
   `target\release\eve-core.exe`, relance par le script de lancement
   TLS habituel, preuve `GET /api/v1/health` + port 2027. Aucune
   rotation de token dans un rollback ; les tokens clients restent
   ceux du data dir.
4. **Code** : revenir au commit précédent sur `feat/eve-core` (et
   re-fusionner dans `feat/mix-tauri-console`) ; aucun merge vers main
   sans le go de Mathieux. Le binaire agent VM précédent se restaure
   de la même façon (backup daté avant remplacement).
### Rollback complet shadow (retour à un état antérieur) — procédure corrigée 25/12/2026

Correction de la procédure « retour 51 » du redéploiement seed93
(`work/eve-core-shadow-backup-20261225-010353/ROLLBACK-seed93.md`, corrigé
sur place le 25/12) : elle était fausse sur trois points. (1) `robocopy /E`
sans miroir laisse en place les fichiers créés après le backup
(`eve-core.pid`, `supervisor.*`, logs, projections nouvelles) : la
restauration n'est pas complète. (2) Relancer avec le seed courant
(61 identités / 93 skills) réimporte les testeurs 51-60 et rafraîchit les
métadonnées au démarrage (`transport.rs`, import seed si
`EVE_CORE_REGISTRY_SEED` est défini) : le retour à 51 est défait dès la
relance. (3) Le superviseur shadow relance Core tout seul, avec le seed
courant codé dans son script : sans l'arrêter d'abord, il défait aussi la
restauration.

Procédure sûre, shadow uniquement, prod v5 jamais touchée :

1. **Backup daté de l'état courant avant tout** : copie miroir du data dir
   shadow + exe courant + seed courant (hash SHA-256 notés), dans
   `eve/work/eve-core-shadow-backup-<yyyymmdd-hhmmss>/`. Ne jamais écraser
   un backup existant.
2. **Arrêter le superviseur d'abord** : créer
   `eve-core-shadow-data/supervisor.stop`, identifier le superviseur par
   `supervisor.pid` + ligne de commande
   (`eve-core-shadow-supervisor.ps1`), l'arrêter, vérifier qu'il est mort.
   Sans cette étape, toute restauration est relancée/défaite en ~5 s.
3. **Arrêter Eve Core identifié** : processus en écoute sur 2027 dont
   l'exe est `worktrees\mix-tauri-console\eve-core\target\release\eve-core.exe`
   (jamais un `eve-core.exe`/`eve-console.exe` non identifié, jamais v5).
   Vérifier le port 2027 fermé.
4. **Restaurer en miroir** : `robocopy <backup>\data <shadow-data> /MIR /R:1 /W:1`
   (code retour robocopy < 8 = succès ; `/MIR` supprime les fichiers en
   trop dans la cible : vérifier deux fois que la cible est exactement le
   data dir shadow, jamais un chemin prod v5). Alternative équivalente :
   renommer le data dir courant en `<data>.avant-rollback-<date>` puis
   recopier le backup. Réappliquer le grant ACL `<utilisateur>:(OI)(CI)F` récursif
   si le backup vient d'une session SYSTEM. Aucune rotation de token.
5. **Relancer avec le seed de l'état restauré, pas le seed courant** :
   retour à l'état 51 = `EVE_CORE_REGISTRY_SEED` **absent** (aucun réimport,
   le registre restauré fait foi) ou pointant le seed archivé avec ce
   backup ; retour à l'état 61/93 = seed courant
   `worktrees\mix-tauri-console\eve-core\registry-seed.json`. Lancement
   minimisé via Eve Run, même config TLS/bind/data dir. Ne **pas**
   relancer le superviseur tel quel après un retour 51 : son script code
   le seed courant en dur, il réimporterait 61/93 à la première relance ;
   superviseur seulement après retour à l'état courant, ou script adapté
   au seed restauré.
6. **Preuves** : `GET /api/v1/health` (`identities_total` attendu,
   `active_assignments`, `tls="tls"`, subscribers), `GET /api/v1/agents`
   (compte + skills uniques : 51 avant seed93, 61/93 après), écoutes
   127.0.0.1:2027 + IP tailnet:2027 seulement, processus/ports v5
   inchangés. Rejoué le 25/12/2026 (Jade ID19) : backup, restauration
   miroir, relance seed correct, retour prouvé à 61 identités / 93 skills
   sans toucher la prod.

## Étape 4 — Plans live (backend, UI Jade ensuite)

Modèle `plan`/`etape`/`point` (`src/plans.rs`) : dépendances `depends_on`
(cycle/inconnue refusés) + texte historique `dependency`, liens
`agent_id` (0-60) / `task_id`, poids, preuve. **Progression officielle**
entière calculée depuis les points prouvés uniquement (terminé + `proof`
non vide, pondéré, floor comme le registre, plafond 99 avant tout prouvé,
100 seulement si tout est prouvé, `null` sans point) ;
`declared_progress_pct` (0-99) reste une estimation séparée, jamais agrégée.
Commande `plans.set_status` vers `termine` sans preuve = 422
`proof_missing`. Journal + projection `plans.json` via le seam `Store`.

Import double lecture, idempotent par source + hash du contenu
(`replayed=true`, aucun doublon) : instantané JSON
(`EVE_CORE_PLANS_SNAPSHOT`, défaut livré `eve-core/plans-snapshot.json`,
41 nœuds de l'instantané dashboard du 24/12/2026) et fichiers markdown
(`EVE_CORE_PLANS_FILES`, chemins séparés par `;`, projet optionnel suffixé `#projet` : `#` plan, `##` étape,
`###` point, `- Point X : …`, cases à cocher) importés au démarrage.
Réimport divergent : l'état live gagne (statut/titre jamais écrasés ; structure kind/parent corrigée depuis la source et rapportée `kept=imported`),
les champs vides sont complétés, chaque écart est rapporté dans
`divergences[]` — aucune perte. Export markdown lisible par plan.
Rétention : plans racines terminés depuis plus de 30 jours purgés
(descendants inclus) au démarrage et via `purge_finished_plans`, événement
`plans.purged`.

API HTTPS (même port/TLS) :

- `GET /api/v1/plans?project_id=&status=&q=&cursor=&limit=` (`plans:read`) :
  `{source, plans[] arbre, nodes[] plat filtré, counts, next_cursor, seq_head}`
- `GET /api/v1/plans/{id}` (`plans:read`) : arbre du nœud, enfants inclus,
  `progress_official_pct`/`proven_points`/`total_points`/`root_id` par nœud
- `GET /api/v1/projects/{id}/plan` (`plans:read`)
- `GET /api/v1/plans/{id}/export.md` (`plans:read`, `text/markdown`)
- `POST /api/v1/plans/commands` `{type, id, payload}` : `plans.upsert_node`,
  `plans.set_status`, `plans.link`, `plans.import` (idempotence par `id`)
- `POST /api/v1/plans/import` `{source, format: json|markdown, nodes[]|content, project_id?}`
- Fichiers source déclarés (point 4.2) : `GET /api/v1/plans/source-files`,
  `GET|PUT /api/v1/plans/source-files/{source_key}` — allowlist exacte
  `EVE_CORE_PLANS_FILES`, clé opaque (hash du chemin déclaré, aucun chemin
  libre, traversal/hors allowlist = 422 `hors_allowlist`), gate Panneau
  réutilisée (`dashboard-pc` `panel:read`/`panel:write`, iPhone aucun accès
  même si le scope fuit, loopback seul sans TLS), CAS `base_sha256` +
  `If-Match` (409 conflit, rien écrit), `.bak` daté avant écriture, journal
  `plans-source-writes.jsonl` sous data dir, UTF-8 vérifié octet par octet,
  symlink refusé, plafond 512 Kio, idempotence par `id`, réimport markdown
  après écriture (arbre live à jour). Exécutant = Core PC (fichiers locaux),
  pas l'agent VM.

WSS canal `plans` (alias `plans:<project_id>` normalisé, filtrage projet
côté client), scope `plans:read` : `plans.snapshot` à l'abonnement et en
resync sans replay couvrant, `plans.node_changed` (nœud + plan racine
recalculé, `seq` journalisé), `plans.imported`, `plans.purged`,
réponse `plans.command_result`. Replay par `seq` comme les autres canaux ;
trou = `sys.resync_required` + snapshot.

Scopes : `dashboard-pc` = `plans:read` (lecture), `iphone` = `plans:read`
(lecture seule, écriture 403 même si `plans:write` fuit dans sa config),
`agent-vm` = `plans:read,plans:write` (seul kind écrivain, TLS requis hors
loopback). L'agent VM Linux s'abonne `sys` + `plans`.

Rollback étape 4 : arrêter le shadow supervisé (procédure complète
ci-dessous), restaurer l'exe backup daté + data dir backup (la projection
`plans.json` nouvelle disparaît avec la restauration miroir), relancer ;
la section Plans dashboard relit son instantané `data.ts` et les fichiers
plans, export Core conservé dans le backup, aucune perte d'état, v5
intacte, aucune rotation de token (ajout de scope `plans:*` à `agent-vm`
dans `clients.json` réversible depuis son backup daté).

## Étape 5 - Chat Core shadow (backend, UI Jade ensuite)

Périmètre shadow strict : la v5 (chat 8765) reste la source prod et n'est
jamais écrite ni fermée ; le dashboard écrit dans le Core shadow uniquement
(`shadow: true`, `source: "core-shadow"`), la bascule et le retrait v5
restent l'étape 9 (go Mathieux). Rollback : arrêter Core/superviseur,
v5 intacte, messages shadow exportables depuis la projection `chat.json`
du data_dir shadow, dédupliqués par id avant tout réimport éventuel.

- **Import historique** au démarrage puis réconciliation à chaque poll
  (métadonnées taille/mtime) : source actuelle
  `C:\ProgramData\Eve\data\chat.jsonl` en lecture seule, ancien
  `$env:USERPROFILE\eve-chat\chat.jsonl` seulement en contrôle de
  déduplication. Lignes `{id, from, text, ts, type:"msg"}` ; dédup par id,
  hash SHA-256 du contenu, divergence même id comptée et jamais écrasée,
  lignes invalides comptées. Compteurs dans `health.chat.last_import` et
  le log Core (aucun contenu de message journalisé).
- **Modèle** : `id, channel (défaut main), author (mathieux|eve, dérivé du
  kind authentifié, jamais du payload), author_client_id, text,
  created_at, edited_at, deleted/deleted_at (suppression douce, texte
  masqué dans les vues), attachments[], source (v5-import|core-shadow)`.
  Édition/suppression par l'auteur seul ; message supprimé non éditable
  (409). Texte 8 000 caractères max.
- **Idempotence** : id de commande rejoué = `replayed: true` ; id de
  message client déjà présent (même auteur) = `duplicate: true`, aucune
  création. Reconnexion : `hello.last_seq` -> replay journal filtré par
  canaux abonnés, sinon `chat.snapshot` (100 derniers) + delta live ;
  `sys.resync` renvoie aussi le snapshot chat.
- **API** (Bearer, scope `chat:read` lecture dashboard/iPhone/agent-vm) :
  `GET /api/v1/chat/channels`,
  `GET /api/v1/chat/{channel}/messages?limit&cursor&before_id`,
  `POST /api/v1/chat/commands {type,id,payload}` avec
  `chat.post|chat.edit|chat.delete|chat.typing|chat.read`,
  `POST /api/v1/chat/attachments {filename,content_type,content_base64}`,
  `GET /api/v1/chat/attachments/{file_id}` (binaire) et `.../meta`.
- **Écriture** : scope `chat:write` + kind dashboard-pc ou iphone (auteur
  mathieux, `author_client_id` = provenance appareil) ou agent-vm (auteur
  eve, pont messages Eve) ; édition/suppression douce réservées à
  l'auteur, pièces jointes référençables par leur seul auteur,
  idempotence des commandes par client ; sans TLS, loopback seul.
  iPhone : `chat:write` est la seule écriture du clamp de scopes
  (agents/plans/monitor/run en lecture, panel/PTY aucun accès, admin
  ineffectif), effective seulement si provisionnée.
- **Pièces jointes shadow** : 5 Mio max décodés, types image/png|jpeg|
  gif|webp, text/plain, application/pdf, audio/mpeg|ogg|wav ; hash
  SHA-256 vérifié au download ; octets dans
  `<data_dir>/chat-attachments/<file_id>.bin`, jamais un chemin prod v5 ;
  5 pièces max par message, `attachment_ids` inconnus refusés (422).
- **WSS** : canal `chat` (alias `chat:<canal>` normalisé, filtrage canal
  côté client), scope `chat:read` sinon erreur typée `forbidden_scope` ;
  événements journalisés seq `chat.message_posted|message_edited|
  message_deleted`, éphémères coalescés `chat.typing_changed`,
  `chat.presence_changed`, `chat.read_changed` ; snapshot à l'abonnement
  avec présence. L'agent VM s'abonne à `chat` et reprend `last_seq` entre
  sessions.
- **Scopes shadow à provisionner** (clients.json, sans rotation de jeton) :
  dashboard-pc `chat:read,chat:write`, agent-vm `chat:read,chat:write`,
  iphone `chat:read,chat:write` (clamp : aucune autre écriture).
- **Chat vivant, réveil Eve (point 12, correction review)** : l'agent VM
  dépose chaque message/édition/suppression d'auteur mathieux dans une
  inbox durable `~/.local/share/eve-vm-agent/state/chat-inbox.jsonl`
  (append + fsync, 600 ; dédup persistée `(id, edited_at, deleted_at)` :
  une édition est une ligne `correction: true` relue, une suppression
  douce une ligne `kind: "deleted"` au texte masqué ; les messages eve
  sont ignorés, pas de boucle). Snapshot de reconnexion = rattrapage
  borné par baseline persistée (aucun flood d'historique). Chaque dépôt
  écrit un signal sans contenu dans `chat-wake.jsonl` et émet
  `chat.typing` + `chat.read` (présence eve déjà publiée à la connexion).
  Le hook Muse `eve-chat-inbox` (poll 15 s, copie canonique
  `eve-core/scripts/eve-chat-inbox-hook.sh`) réveille Eve sur message non
  acquitté (anti-doublon 10 min par signature, re-réveil si non acquitté) ;
  Eve répond en déposant `chat.typing`/`chat.post` dans
  `state/chat-outbox.jsonl`, relue toutes les 500 ms par l'agent VM qui
  envoie à Core (auteur eve, id stable dédupliqué par Core, offset
  persisté après envoi), puis acquitte les clés dans `chat-inbox.ack`.
- **CORS API chat** : preflight `OPTIONS /api/v1/chat/*` sans auth et écho
  `Access-Control-Allow-Origin` seulement pour une origine de l'allowlist
  `EVE_CORE_ORIGINS` (WebView dashboard `http://tauri.localhost`) ; la
  requête réelle reste Bearer + scopes. Sans lui, pagination et pièces
  jointes fetchées depuis l'exe échouent en preflight.

## Étape 6 - Panneau Eve fichiers API + WSS (backend, UI Jade ensuite)

Périmètre shadow strict : Core orchestre et autorise, l'agent VM est le
seul exécutant lecture/écriture des 7 fichiers de configuration vivant
sur la VM (`agents|soul|identity|user|memory|tools|proactive` =
`~/AGENTS.md|SOUL.md|IDENTITY.md|USER.md|MEMORY.md|TOOLS.md|
PROACTIVE_PREFERENCES.md`, allowlist exacte, aucun chemin libre).
Aucun fichier VM n'est écrit directement depuis le PC. La write-queue
v5 reste en place comme fallback (point 6.3 non appliqué : retrait
seulement après preuve complète et go Mathieux). Rollback : arrêter
Core/agent, write-queue v5 intacte, `.bak` datés + journal conservés.

- **API** (Bearer, CORS WebView comme chat, preflight sans auth) :
  `GET /api/v1/panel/files` (liste 7 fichiers, sha256/taille),
  `GET /api/v1/panel/files/{path_key}` (contenu + sha256),
  alias plan `GET /api/v1/files?path={path_key}` ;
  `PUT /api/v1/panel/files/{path_key}` et alias `PUT /api/v1/files?path=`
  corps `{id, content, base_sha256}` ou en-tête `If-Match: base_sha256`
  (divergence des deux = 422) ;
  `POST /api/v1/panel/commands {type,id,payload}` avec
  `panel.list|panel.read|panel.write`. Réponse
  `{ok,type,result,shadow:true,seq_head}` ; lecture
  `result{path_key,file_name,display_path,content,sha256,size}`,
  écriture `result{path_key,base_sha256,new_sha256,backup_name,size,replayed}`.
- **WSS** : canal `panel` (dashboard `panel:read`, agent-vm
  `panel:execute` ; iPhone refusé `iphone_aucun_acces_panel` même si un
  scope fuit), `panel.snapshot` à l'abonnement (allowlist + agent_online,
  aucun contenu), commandes `panel.list|read|write` ->
  `panel.command_result` corrélé, événements journalisés seq
  `panel.file_changed` / `panel.write_conflict` (métadonnées seules,
  jamais de contenu). Trame panneau bornée 4 Mio (contenu 512 Kio
  échappé JSON), 64 Kio hors `panel.*`.
- **Scopes shadow à provisionner** (clients.json, sans rotation) :
  dashboard-pc `panel:read,panel:write`, agent-vm `panel:execute` seul,
  iphone aucun scope panneau. Demandeur = dashboard-pc uniquement,
  exécutant = agent-vm uniquement (`panel.result` dashboard/iPhone
  refusé `agent_vm_seul_executant`) ; sans TLS, loopback seul.
- **Exécutant agent VM** (`eve-vm-agent`, canal `panel` ajouté au hello) :
  demande unicast Core corrélée, timeout 15 s (`panel_timeout` 504,
  agent hors ligne `panel_agent_offline` 503) ; CAS sha256 base
  (conflit = 409 `conflict`, aucune écriture, journalisé), `.bak` daté
  avant écriture, écriture en place UTF-8 explicite (rename EPERM
  runtime VM) + relecture vérifiée octet par octet (accents inclus),
  rollback depuis `.bak` si vérification ou journal échoue, journal
  `eve-file-writes.jsonl` (source panneau Eve via Eve Core shadow),
  idempotence durable par id de commande (cache Core + journal agent,
  `replayed:true` sans réécriture). Refus : hors allowlist/traversal
  (422 `hors_allowlist`), symlink/non régulier, vide, >512 Kio (413
  `content_too_large`), base_sha256 invalide. Env agent :
  `EVE_VM_AGENT_PANEL_HOME` (défaut `$HOME`, preuve sur copie temp),
  `EVE_VM_AGENT_PANEL_JOURNAL`.
- **Health** : `panel{agent_online,agent_client_id,allowlist,shadow,
  write_queue_v5:"fallback_conserve"}`.

## Étape 7 — Eve Run executor unique backend shadow (UI Jade ensuite)

Périmètre shadow strict : Eve Core planifie, le pont session
utilisateur (`eve-session-bridge`, processus séparé en session
interactive, fenêtre minimisée) exécute en PowerShell frais par
commande. File shadow dédiée `<data_dir>/run-shadow/`
(`dispatch/`, `running/`, `results/`, `cancel/`, heartbeat
`bridge.alive`) — jamais la file prod v5, jamais fermée : **l'executor
prod reste v5** (`eve-console-app`), la bascule exclusive v5 → Core
(point 7.3, `send-command` devient client Core) est seulement
préparée (`scripts/run-bascule-prep.ps1 -Check|-RehearseRollback`,
`-Apply` refusé sans go explicite de Mathieux), rollback rejoué en
shadow. Rollback étape 7 : fichier `run-shadow/bridge.stop`, arrêter
Core shadow, v5 intacte.

- **Planificateur Core** (`run_executor`) : voies parallèles
  (défaut 3, `EVE_CORE_RUN_LANES` borné 1..=8), affinité par label
  `lane` (ordre intra-worker), mutex git par repo (tag `git:<repo>`,
  cible `git -C`, `cwd`, sinon `global`), mutex `gh` global, porte
  CPU 85 % sur les commandes taguées `heavy` (CPU inconnu = différée,
  comme v5), timeouts (défaut/plafond 600 s, kill d'arbre par le
  pont), annulation (file = immédiate, en cours = drapeau + kill),
  idempotence par id (replay sans ré-exécution, conflit si commande
  différente en cours), historique/résultats persistés en projection
  `run` (200 derniers, sortie rédigée plafonnée 256 Kio).
- **Rédaction** : commande et sortie exposées rédigées uniquement
  (API, WSS, journal, logs, console pont) ; formes couvertes
  `clé=valeur`, `--flag valeur`, `Bearer`, préfixes connus, JWT,
  userinfo URL. La commande brute ne vit que dans le record persisté
  (data_dir ACL) et le dispatch shadow, écrasée par sa forme rédigée
  à la fin ; la sortie est rédigée par le pont avant écriture.
- **Reprise sans double exécution** : projection relue au démarrage,
  en file replanifiée, dispatchée/en cours adoptée si le pont vit,
  sinon `interrupted` jamais relancée ; le pont refuse un id dont le
  résultat existe, un marqueur de pont mort devient `interrupted`.
  Un seul pont actif (heartbeat frais d'un autre pid = refus).
- **API** (Bearer, CORS WebView comme chat/panneau) :
  `POST /api/v1/run/commands {type,id,payload}` avec
  `run.submit|run.cancel|run.get|run.list` ;
  `GET /api/v1/run?status=&limit=`, `GET /api/v1/run/{id}`,
  `GET /api/v1/run/{id}/output?offset=&limit=` (caractères).
  Soumission payload `{cmd, cwd?, lane?, tags?, timeout_s?}`, id
  d'idempotence = `id` du corps (ou id d'enveloppe WSS). Réponse
  `{ok, run{...cmd_redacted, output_tail, status, exit_code,
  deferred_reason, shadow:true}, shadow:true}`.
- **WSS** : canal `run` (dashboard/agent-vm `run:read` ; iPhone refusé
  `iphone_aucun_acces_run` même si un scope fuit), `run.snapshot` à
  l'abonnement (50 derniers, queue de sortie), commandes
  `run.submit|run.cancel|run.get|run.list` → `run.command_result`
  corrélé, événements journalisés seq `run.queued`, `run.deferred`
  (raison `bridge_offline|mutex_git_*|mutex_gh|cpu_*_heavy_differee|
  voies_pleines|voie_*_occupee`), `run.started`, `run.output`
  (chunk rédigé), `run.finished` (finished/failed/timeout/
  interrupted), `run.cancelled`.
- **Scopes shadow à provisionner** (clients.json, sans rotation) :
  dashboard-pc `run:read,run:write`, agent-vm `run:read,run:write`
  (soumission), iphone aucun scope run. Sans TLS, soumission
  loopback uniquement.
- **Pont** : `eve-session-bridge --dir <run-shadow>` (ou
  `EVE_RUN_BRIDGE_DIR`, sinon `EVE_CORE_DATA_DIR/run-shadow`) ;
  lanceur minimisé `scripts/run-bridge-launch.ps1` (adoption si
  heartbeat frais, aucun schtasks, garde dure contre la file prod
  v5). Sortie miroir rédigée dans sa console = visible Eve Run
  shadow ; fils PowerShell `CREATE_NO_WINDOW`, aucun vol de focus.
- **Health** : `run{bridge_online, bridge_pid, lanes, queued,
  running, history_total, executor:"core-shadow",
  v5_executor:"prod-intacte", bascule:"preparee_non_appliquee",
  shadow:true}`.


## Etape 8 - PTY unifie backend shadow (UI Jade ensuite)

Perimetre shadow strict : canal `pty` du WSS Core, shell VM dans
l'agent unique (`eve-vm-agent`, point 8.1) et shell PC PowerShell
en ConPTY via le pont session utilisateur (point 8.2, ci-dessous),
**relay separe 8767/8768 conserve en fallback prod** (jamais ferme
ni retire ici ; suppression = etape 9 sur go explicite), v5 intacte,
aucun service Windows, aucune rotation de jeton.

- **Point 8.2 PTY PC ConPTY (shadow/isole)** : `pty.open`
  `{target:"pc"}` route par le meme broker (controleur unique,
  scrollback anneau 256 Kio, rattachement meme pid + rejeu) vers le
  pont session, proprietaire des sessions ConPTY
  (`src/pty_pc.rs`, FFI kernel32 sans dependance, job
  kill-on-close = zero orphelin, `STARTF_USESTDHANDLES` handles
  invalides = aucune fenetre visible et aucun prompt dans le log du
  pont). Core <-> pont par flux fichiers borne sous
  `<data>/run-shadow/pty-pc/` (requetes atomiques, sortie brute par
  offset, etat JSON ; meme frontiere ACL que le dispatch Eve Run,
  aucun reseau). Heartbeat pont absent = refus type
  `pty_pc_bridge_offline`, aucune session fantome. Resize =
  `ResizePseudoConsole` verifie depuis PowerShell, Ctrl+C reel,
  flood borne (canal sortie 64, fichier sortie tronque a ~1 Mio).
  Dashboard : selecteur Terminal VM / Terminal PC (ConPTY),
  sessions vivantes visibles avec cible/pid/scrollback, etat pont
  reel (`pc_bridge_online` = heartbeat) dans snapshot/API/health.
  Sonde : `cargo run --example pty-pc-probe -- ws://127.0.0.1:<port>/ws <token-file> dashboard-pc`.
- **Terminaux arriere-plan sans fenetre visible** : Core, pont
  session et superviseur shadow demarrent en `Hidden`/`/b`
  (lanceurs repo + scripts work, backups dates), visibilite par
  logs, Dashboard health/sessions et Eve Run, jamais par une
  fenetre console. Handles verifies a 0 en preuve live isolee.

- **Protocole WSS** (enveloppe v1, canal `pty`, alias
  `pty:<session_id>` normalise) : commandes dashboard `pty.open`
  `{session_id?, target:"vm"|"pc", cols, rows}`, `pty.input`
  `{session_id, data_b64}`, `pty.resize` `{session_id, cols, rows}`,
  `pty.close` `{session_id}`, `pty.list`, `pty.get` ->
  `pty.command_result` correle. Evenements : `pty.snapshot` a
  l'abonnement, `pty.opened`, `pty.output` **unicast controleur
  uniquement** `{session_id, pty_seq, data_b64, replay}`,
  `pty.exited`, `pty.controller_detached`, `pty.agent_online`.
  Octets en base64 dans l'enveloppe (precedent eve-pty/chat), chunks
  sortie <= 24 Kio bruts, entree <= 32 Kio par commande, dimensions
  cols 20-300 / rows 5-100. La sortie n'est **jamais journalisee**
  ni diffusee aux abonnes : seuls les evenements d'etat (sans
  contenu) passent par le hub.
- **Session/controleur** : id client idempotent (8-64
  `[A-Za-z0-9_-]`), un seul controleur (deuxieme connexion =
  `conflict/single_controller`), deconnexion = detachement sans
  tuer le shell, rattachement meme id = meme pid + rejeu scrollback
  (anneau 256 Kio Core et agent, `replay:true`, aucun second
  shell). Agent reconnecte : `pty.announce` + scrollback, adoption
  si Core a redemarre, sessions absentes = `exited/agent_sans_session`.
  Bornes 8 sessions / 4 par proprietaire, tombstone 10 min.
- **Backpressure/priorites** (plan 5.2) : files bornees partout
  (controleur 64, Core->agent 256, agent sortie 64), controleur
  lent detache `slow_consumer` (session+scrollback survivent,
  compteur `dropped_to_controller`), manager agent suspend la
  lecture master quand sa file est pleine (le shell bloque, aucun
  octet perdu), `InputQueue` agent bornee 64 Kio avec octets de
  controle preserves (Ctrl+C passe pendant un flood). Envois Core
  et agent en priorites bornees : controle > agents/chat/run >
  panel/commandes > sortie PTY > monitoring coalesce, rafales
  plafonnees + reset 5 ms pour ne jamais affamer l'entrant.
  Flux `pty.input/output/scrollback` exemptes du compteur
  generique 120 msg/10 s (bornes octets a la place).
- **Agent VM executant** : thread manager dedie, `PtySession`
  eve-pty reutilisee (openpty/fork/setsid, env nettoye, terminate
  groupes shell+foreground, Drop SIGKILL, `PR_SET_PDEATHSIG`
  SIGHUP si l'agent meurt = zero orphelin). Idle : detache
  600 s (`EVE_VM_AGENT_PTY_DETACHED_IDLE_S`), attache sans
  activite 3600 s (`EVE_VM_AGENT_PTY_IDLE_S`). Panel en tache,
  writer WSS prioritaire haut/bas (panel/monitor jamais retardes
  par un flood PTY).
- **API** (Bearer, CORS WebView) : `GET /api/v1/pty`,
  `GET /api/v1/pty/{id}`, `GET /api/v1/pty/{id}/scrollback`
  (plan 5.3), `POST /api/v1/pty/commands` (close/list/get ;
  open/input/resize WSS uniquement, connexion controleur).
- **Scopes shadow a provisionner** (clients.json, sans rotation) :
  dashboard-pc `pty:read,pty:write`, agent-vm `pty:execute`,
  iphone aucun scope PTY et aucun acces meme si un scope fuit
  (`iphone_aucun_acces_pty`). Sans TLS, ecriture loopback
  uniquement. Dashboard qui envoie `pty.output` = spoof refuse
  (`agent_vm_seul_executant`).
- **Health** : `pty{agent_online, agent_client_id, sessions,
  sessions_total, relay_fallback:"8767/8768_conserve", shadow}`.
  Sonde live/latence : `examples/pty-probe.rs` (open, echo
  p50/p95 plancher DERP, resize stty, flood+Ctrl+C, close).
- **Rollback etape 8** : arreter le shadow Core et/ou l'agent VM,
  dashboard rebascule sur le relay 8767/8768 et v5, sessions Core
  fermees par l'agent (zero orphelin), aucun etat prod touche.

## Etape 9 - service/durcissement/bascule PREPARES, rien applique

Preparation shadow uniquement (Alba ID35, 25/12/2026) : production v5
intacte jamais fermee, Core supervise session utilisateur, aucun service
installe, aucune bascule, aucun retrait v5, aucune rotation de secret.
Courte liste STOP : installation service admin, bascule production,
retrait v5, merge/push main, tag, rotation secrets = go explicite separe.

- **Plan service** (`src/service.rs`, plan pur valide, aucun appel SCM) :
  `EveCore` session 0, compte virtuel `NT SERVICE\EveCore` (jamais
  LocalSystem), delayed-auto + dependance Tailscale, recovery restart
  5/30/60 s reset 86400 s, donnees `C:\ProgramData\Eve\core`, logs
  rotation 10 Mio/14 fichiers/30 j, ACL heritage coupe service+SYSTEM,
  pare-feu programme exact TCP 2027 remoteip pairs /32, TLS requis sur
  bind tailnet (D2), pont `eve-session-bridge` inchange en session
  utilisateur (jamais dans le service, aucun schtasks).
- **Scripts** : `scripts/service-evecore.ps1 -Plan|-Check` (texte/lecture
  seule), `-Install|-Uninstall` refuses toujours (exit 2) ;
  `scripts/etape9-shadow-check.ps1 [-Rehearse]` sante tous canaux +
  coexistence mesuree + inventaire ports + rollback shadow rejoue.
- **Durcissement config** : allowlist loopback/tailnet bornee (refus
  `0.0.0.0/0`, LAN, vide), origines jamais `*`, port 0 refuse,
  heartbeat/poll bornes avec erreur explicite (plus de defaut muet).
- **SQLite WAL** : seam preparee non branchee (rusqlite absent du repo) :
  schema/pragmas figes + `verify_and_backup_journal` sans perte
  (corruption = refus, pas d'ecrasement, sha256 re-verifie). Bascule
  store = bascule production, courte liste.
- **Doc** : `docs/etape9-service-bascule.md` (checklists bascule/rollback,
  inventaire retrait v5/ports 8765-8768, criteres go/no-go, blocages).
