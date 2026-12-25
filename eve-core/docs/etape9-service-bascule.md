# Étape 9 — Service Windows EveCore, durcissement, bascule préparée

Statut : **préparation shadow uniquement, rien appliqué** (25/12/2026, Alba ID35).
Courte liste STOP, go explicite séparé de Mathieux pour chacun : installation
service Windows admin, bascule production, retrait v5, merge/push main, tag,
rotation de secrets. Production = v5 intacte, jamais fermée. Core supervisé
en session utilisateur, agent VM systemd enabled, app minimisée.

## Plan service (miroir `src/service.rs`, `scripts/service-evecore.ps1 -Plan`)

- Service `EveCore`, session 0, aucune UI, compte virtuel
  `NT SERVICE\EveCore` (moindre privilège, jamais LocalSystem/admin),
  démarrage `delayed-auto`, dépendance `Tailscale`.
- Recovery SCM bornée : restart 5 s / 30 s / 60 s, reset compteur 86400 s,
  `failureflag 1` ; pas de boucle silencieuse, échec répété = remontée Eve.
- Données `C:\ProgramData\Eve\core`, logs `...\core\logs`, rotation
  10 Mio / 14 fichiers / 30 jours (`LogPolicy::should_rotate`).
- ACL données/logs : héritage coupé, `NT SERVICE\EveCore:(OI)(CI)M` +
  `SYSTEM:F`, aucun `Users`/`Everyone`/`Authenticated Users`.
- Réseau : bind loopback + IP tailnet du PC, port 2027, TLS requis sur le
  bind tailnet (D2) ; règle pare-feu programme exact + TCP 2027 +
  `remoteip` = pairs documentés en /32 (iPhone, VM, PC), jamais LAN/public.
- Pont session utilisateur : `eve-session-bridge` reste hors service
  (UI, coffre interactif `gh`, Eve Run visible), aucun `schtasks`.
- Secrets : aucun en clair dans le plan/registre ; `clients.json` = hash,
  jetons = fichiers ACL, cert/key TLS référencés par chemin. Rotation =
  courte liste, non faite.
- Scripts : `-Plan` texte seul, `-Check` lecture seule,
  `-Install`/`-Uninstall` **refusés toujours (exit 2)** à cette étape.
  Désinstallation préparée : stop, suppression règle pare-feu, `sc delete`,
  données/logs préservés.

## Durcissement config livré (shadow, compatible live)

- `validate_allow_hardened` : allowlist non vide, loopback/tailnet bornés
  (v4 ≥ /24 ; porte service /32), refus `0.0.0.0/0` et LAN.
- `validate_origins_hardened` : jamais `*`, schémas tauri/http/https seuls.
- `EVE_CORE_PORT=0` refusé ; heartbeat [1000,120000] ms et poll
  [100,60000] ms : valeur invalide = erreur explicite, plus de défaut muet.
- Inchangés : bind loopback/tailnet seul, export shadow anti-prod v5,
  fail-closed sans client, écriture loopback seule sans TLS.

## SQLite WAL : seam préparée, non branchée

`rusqlite` n'est pas une dépendance du repo (ajout = chantier séparé) :
schéma + pragmas WAL figés dans `store.rs` (`SQLITE_WAL_SCHEMA`,
`SQLITE_WAL_PRAGMAS`), adapter futur derrière le trait `Store` existant.
Sans perte : `verify_and_backup_journal` vérifie le journal JSONL
(compteurs, head seq, lignes corrompues = refus), copie sans écraser,
refuse une cible dans le dossier source, re-vérifie sha256 après copie.
La bascule store fait partie de la bascule production (courte liste).

## Checklist bascule production (à rejouer le jour du go, dans l'ordre)

1. Go explicite Mathieux nommé sur : installation service, bascule, retrait v5.
2. Sauvegarde vérifiée : journal (`verify_and_backup_journal`), `clients.json`,
   projections, config ; sha256 notés.
3. Binaire release installé dans `C:\Program Files\Eve\`, version/hash notés.
4. Service créé selon plan (compte virtuel, recovery, ACL, pare-feu /32, env).
5. Porte santé service : SCM Running + `GET /api/v1/health` tous canaux
   (agents, plans, chat, panel, run, pty), TLS actif sur tailnet.
6. Dashboard basculé sur Core service, pont session reconnecté, agent VM OK.
7. Fenêtre d'observation coexistence : v5 encore présente, non executor.
8. Retrait v5 seulement après observation validée par Mathieux (voir inventaire).

## Checklist rollback (rejouée en shadow : `etape9-shadow-check.ps1 -Rehearse`)

1. Arrêter le service EveCore (ou le shadow), dashboard rebascule v5/relay.
2. Vérifier v5 executor prod (même pid en exercice shadow), ports 8765-8768.
3. Données Core préservées pour analyse, aucun état prod touché.
4. Critère d'abandon bascule : health non ok, canal manquant, double executor.

## Inventaire retrait v5 / ports (observé 25/12/2026, rien retiré)

| Élément | État observé | Retrait futur |
|---|---|---|
| `eve-console-app` v5 (session 1) | prod, executor Eve Run | après bascule validée |
| `eve-console.exe` `C:\Program Files\Eve`, port 8766 tailnet | en écoute | désinstallation v5 |
| Service `EveChatServer` Automatic, port 8765 tailnet | Running, session 0 | stop + delete service |
| `eve-pty-relay`, ports 8767 loopback / 8768 tailnet | fallback PTY prod | après PTY Core prod prouvé |
| Tâches `EveChat`, `EveOpenApp`, `EveOpenConsole`, `EveOpenV2*` | Ready ; `EveChatServer`/`EveConsole` Disabled | suppression une par une, go nommé |
| `C:\Users\Public\eve-chat` (commands/results/chat/token) | prod v5 | archivage puis retrait, token = rotation courte liste |
| Core shadow 2027 loopback+tailnet, bridge session | supervisé, shadow | remplacé par service, même port |

Coexistence mesurée : voir sortie `etape9-shadow-check.ps1` (WS/CPU par
processus, ports, health) jointe au rapport de l'étape.

## Critères go/no-go bascule

Go si : health tous canaux ok en service, TLS tailnet actif, sauvegarde
journal vérifiée, rollback rejoué, observation coexistence sans double
executor, go Mathieux explicite. No-go si : un canal absent, TLS pendant
sur bind tailnet, journal corrompu, v5 instable, secret à rotater non planifié.

## Blocages courte liste (non appliqués, en attente de go séparé)

1. Installation service Windows admin EveCore.
2. Bascule production v5 → Core (executor exclusif, dashboard, store SQLite).
3. Retrait v5 (processus, service EveChatServer, tâches, ports 8765-8768, dossiers).
4. Merge/push main, tag/release.
5. Rotation de secrets (jetons clients, token eve-chat, cert TLS).

## Preparation UAC point 9.1 (25/12/2026, Otto ID10)

Statut : **pret jusqu'au clic UAC de Mathieux, apres re-revue
Standards Vera (2 Must corriges le 25/12/2026), rien installe.**
Service EveCore absent, regle pare-feu absente, prod v5 et shadow
intacts (verifie par `-Check` lecture seule).

- `scripts/service-evecore.ps1` : `-Plan`/`-Check` lecture seule ;
  `-Install`/`-Uninstall` exigent `-ConfirmGoMathieux` (sinon exit 2)
  ET session elevee (sinon exit 3 UAC, aucun geste). Validation avant
  tout geste : IP tailnet (plage CGNAT, second octet 64-127), allow pairs /32,
  port prod v5 8765-8768 refuse, TLS cert/key ensemble.
- Mecanisme NSSM (eve-core.exe sans dispatcher SCM), modele prod
  EveChatServer : `C:\Program Files\Eve\nssm.exe` v2.24, 331264 octets,
  sha256 F689EE9AF94B00E9E3F0BB072B34CAAF207F32DCB4F5782FC9CA351DF9A06C97,
  non signe (comme en prod). Compte virtuel `NT SERVICE\EveCore`
  pose immediatement apres `nssm install`, avant tout demarrage
  (jamais LocalSystem en service).
- Install cree le service **arrete, start=demand** : aucun conflit avec
  le shadow sur 2027, aucun demarrage au reboot avant bascule 9.2.
  `-StartType delayed-auto` et `-StartNow` (refuse si port en ecoute)
  sont pour le jour de la bascule, go separe. Recovery SCM
  restart/5000/30000/60000 reset 86400 failureflag 1 ; logs NSSM
  rotation 10 Mio/24 h ; ACL donnees heritage coupe (EveCore M,
  SYSTEM/Administrators F, aucun Users/Everyone) ; pare-feu programme
  exact TCP 2027 remoteip /32.
- Propagation stricte : `ErrorActionPreference Stop`, un seul ordre
  natif par etape (aucun echec masque par un succes suivant),
  Copy/New-Item en `-ErrorAction Stop`.
- Echec install = rollback automatique verifie (regle + service
  retires et verifies absents, binaire precedent restaure ou copie
  retiree, donnees preservees, exit 5 ; `ROLLBACK INCOMPLET` signale
  sinon). Rollback manuel :
  `service-evecore.ps1 -Uninstall -ConfirmGoMathieux` en session
  elevee (idempotent, donnees/logs/binaire preserves).
- Binaire pret : `worktrees\etape9-service-otto\eve-core\target\release\eve-core.exe`
  (cargo build --release vert, 5937664 octets, sha256
  729F0B848F993094E2CE684D78571CD2EFCED9DA620DF82BEC0A248B2DF768DA,
  `--help` exit 0). L'install le copie vers
  `C:\Program Files\Eve\eve-core.exe` (backup date si existant).
- Tests hors admin : `scripts/test-service-evecore.ps1` 35/35 OK
  (plan NSSM/compte/recovery/rotation/pare-feu /32/ACL, refus go,
  refus allow /10 et bind LAN, refus UAC exit 3 install/uninstall,
  aucun service cree, check lecture seule, aucune IP/chemin reel en
  dur, lanceur parametres obligatoires + refus avant UAC,
  Invoke-Step un seul ordre + propagation, rollback binaire en temp).
- Geste Mathieux (une seule invite UAC) : Eve lance visible
  `scripts\lancer-install-evecore-uac.ps1 -TailnetIp <IP tailnet PC> -Allow <IP tailnet PC>,<IP tailnet VM>`
  (parametres obligatoires, valeurs reelles fournies au lancement
  depuis la config locale, jamais commitees ; `-SourceBin` optionnel,
  defaut relatif `..\target\release\eve-core.exe` ; validation avant
  invite, un parametre invalide refuse sans UAC), Mathieux clique
  **Oui** sur l'invite UAC Windows PowerShell, attendre 30 a 60 s,
  relire le code sortie (0 = OK) puis `-Check`. Ajouter l'IP tailnet
  iPhone a `-Allow` avant lancement si voulu des l'install.
- Apres install : service arrete, demarrage/bascule = etape 9.2
  (arret shadow 2027, TLS/clients/seed/plans a brancher par chemin,
  porte sante), go separe. Rotation secrets toujours courte liste.
