# T16 - Services Windows (serveurs headless)

Branche : `docs/t16-services` pour le présent ticket (documentation
seulement) ; l'implémentation, si elle est lancée, partira de **`main`
après la livraison 0.5.0** (worktree dédié, à créer au lancement).
**Décision de l'utilisateur le 21/12/2026 à 11:54 : chantier POST-0.5.0, à
côté de T15. Périmètre et pilote validés à 11:57 ; corrections 1 à 6
du plan v2, puis ajouts de l'utilisateur du 21/12/2026 à 12:05 (plan v3 :
droits `Public\eve-chat` déjà restreints, pare-feu Tailscale, table
des consommateurs des fichiers migrants, bind retry) intégrés
ci-dessous. Rien ne se lance avant la livraison 0.5.0.**

**Bloqué par - deux conditions cumulatives, aucune implémentation
avant les deux :**

1. **Livraison 0.5.0** : T14 mergé sur `main` et déployé.
2. **Feu vert explicite de l'utilisateur sur le plan + diff** présenté
   avant toute action (droits admin requis : installation de
   service, ACL NTFS).

Ce ticket ne crée aucun service réel, ne modifie aucune tâche
planifiée et n'autorise aucune action système. Il fige le périmètre,
la cible, les preuves exigées et les risques, pour que le plan
présenté à l'utilisateur parte d'une base vérifiée. Seul le test factice
`EveDummyTest` (§4.3), exécuté le 21/12/2026 vers 12:00 à la demande
de l'utilisateur puis supprimé, a été réalisé ; il prouve la mécanique
d'installation sans rien installer de définitif. La restriction des
droits de `C:\Users\Public\eve-chat` (§3.1), appliquée par Eve le
21/12/2026 à 12:06 à la demande de l'utilisateur, est un fait déjà
réalisé et prouvé ; elle ne vaut pas installation de service.

## Objectif

Passer les deux serveurs headless Eve - `eve-chat-server.exe` (port
8765) et `eve-console.exe` (serveur web, port 8766) - de tâches
planifiées ONLOGON en session interactive à de vrais services
Windows, démarrés au boot sans session ouverte, sous comptes de
service virtuels à privilèges minimaux, avec redémarrage automatique,
bind retry sur IP Tailscale absente (§4.6), règles pare-feu par
programme limitées à l'interface Tailscale (§4.5) et journaux.
L'exécuteur Eve Run et l'application Eve Console restent en session
interactive, inchangés.

Bénéfice : les serveurs survivent à la fermeture de session et
redémarrent seuls après un crash ou un reboot du PC.

## 1. Inventaire actuel (mesuré le 21/12/2026 à 11:55)

| Processus | Démarrage actuel | Session requise ? | Service cible |
|---|---|---|---|
| `eve-chat-server.exe` (8765) | Tâche `EveChatServer` ONLOGON Interactive | Non | `EveChatServer` |
| `eve-console.exe` (8766) | Tâche `EveConsole` ONLOGON Interactive | Non | `EveConsoleWeb` (pilote) |
| `sshd.exe` | Déjà service Windows | - | rien |
| `eve-console-app.exe` + Eve Run | Session interactive | **Oui** (token `gh`, visible) | reste en session |
| Helpers `EveOpen*` / `EveShot` / `EveFixDiag*` | Tâches one-shot Interactive | Oui (fenêtres) | hors périmètre |

Détails qui restent vrais :

- **`eve-chat-server`** : écoute le port **8765** (WebSocket Eve
  Chat, tailnet uniquement). Données aujourd'hui dans
  `C:\Users\Public\eve-chat\` (token fichier, historique).
- **`eve-console.exe`** (serveur web d'état) : écoute le port
  **8766**.
- **`sshd`** : déjà un service Windows (Win32-OpenSSH). **Hors
  périmètre : rien à changer.**
- **`eve-console-app` + Eve Run (exécuteur)** : **restent en session
  interactive, ne jamais les passer en service.** Raisons :
  - le token `gh` vit dans le coffre d'identifiants de la session
    interactive (401 en session réseau/service - prouvé le
    21/12/2026) ;
  - les lancements doivent rester visibles par l'utilisateur ;
  - l'application a une interface graphique.
- **Règle Defender (21/12/2026, 11:23)** : aucun lancement/relance
  d'exécutable Eve par `schtasks` (pattern détecté
  `Behavior:Win32/Susptask.K`). Les relances visibles passent par
  Eve Run. Ce ticket ne contourne pas cette règle : un service
  Windows légitime, créé proprement, n'est pas le pattern schtasks,
  mais l'absence d'événement Defender fait partie des preuves
  exigées (§5, §9).

## 2. Cible et emplacements (correction 2)

- `eve-chat-server.exe` -> service Windows **`EveChatServer`** sous
  le compte virtuel **`NT SERVICE\EveChatServer`**.
- `eve-console.exe` -> service Windows **`EveConsoleWeb`** sous le
  compte virtuel **`NT SERVICE\EveConsoleWeb`**.
- **Comptes de service virtuels Windows** (gérés par le système, pas
  de mot de passe à gérer), **privilèges minimaux - jamais
  LocalSystem**.

Emplacements retenus (ils remplacent l'ancien périmètre « Modify
sur `C:\Users\Public\eve-chat` » du ticket v1) :

- **Binaires : `C:\Program Files\Eve\`** (`nssm.exe` + les exe des
  serveurs) - lecture/exécution pour le compte du service,
  écriture Administrateurs/SYSTEM uniquement.
- **Données et logs : `C:\ProgramData\Eve\`** (`logs\`, `data\`) -
  écriture limitée au compte du service concerné.
- `C:\Users\Public\eve-chat` reste le dossier de travail de
  l'app/session et le canal de l'exécuteur interactif (§2.1) : les
  fichiers migrants **migrent vers `C:\ProgramData\Eve\data\`**
  (`server.log` vers `C:\ProgramData\Eve\logs\`) **au moment de
  l'installation du service concerné**, chemins ajustés dans la
  config des serveurs **et de leurs consommateurs** à ce moment-là -
  pas avant. Sur ce qui subsiste dans `Public\eve-chat`, les
  services restent **en lecture seule** : toutes leurs écritures
  vivent dans `C:\ProgramData\Eve\`.
- Démarrage **automatique différé** (delayed-auto, §4), redémarrage
  sur échec configuré, journaux fichier + EventLog.

### 2.1 Consommateurs des fichiers migrants (ajout de l'utilisateur 12:05)

Chemin avant = `C:\Users\Public\eve-chat\<fichier>` pour tous les
fichiers ci-dessous. La migration déplace le fichier **et** met à
jour, dans le même chantier, le producteur et chaque consommateur
(config ou code) ; un consommateur oublié = acceptation échouée
(round-trip §9.2).

| Fichier | Producteur (écrit par) | Consommateurs (lu par) | Chemin après migration |
|---|---|---|---|
| `chat.jsonl` | `eve-chat-server` | `eve-console-app` (historique), `eve-console.exe` (web) | `C:\ProgramData\Eve\data\chat.jsonl` |
| `status.json` (enveloppe) | `eve-chat-server` (persistance) | `eve-console.exe` (web), `eve-console-app` | `C:\ProgramData\Eve\data\status.json` |
| `eve-system.json` | `eve-chat-server` (persistance T10) | `eve-console-app` | `C:\ProgramData\Eve\data\eve-system.json` |
| `eve-info.json` | `eve-chat-server` (persistance T12) | `eve-console-app` | `C:\ProgramData\Eve\data\eve-info.json` |
| `server.log` | `eve-chat-server` | diagnostic (Eve/utilisateur) | `C:\ProgramData\Eve\logs\server.log` |
| `token.txt` | utilisateur/Eve (rotation) | `eve-chat-server`, `eve-console.exe` (web), bridge (copie VM) | `C:\ProgramData\Eve\data\token.txt` (ACL : <utilisateur> + services en lecture seule, §3) |

**Non migrants** - ils restent dans `C:\Users\Public\eve-chat\`,
canal de l'exécuteur interactif (Eve Run reste en session, §1) :

| Fichier | Producteur | Consommateurs | Chemin (inchangé) |
|---|---|---|---|
| `commands.jsonl` | Eve (append SSH) | `eve-console-app` (exécuteur) | `C:\Users\Public\eve-chat\commands.jsonl` |
| `results\` | `eve-console-app` | Eve | `C:\Users\Public\eve-chat\results\` |
| `executor.lock` | `eve-console-app` | Eve (diagnostic) | `C:\Users\Public\eve-chat\executor.lock` |
| `eve-run.alive` | `eve-console-app` | Eve (diagnostic) | `C:\Users\Public\eve-chat\eve-run.alive` |

Conséquences à traiter au plan+diff, pas en production : mise à
jour des chemins lus par `eve-console-app` (historique chat,
statut, système VM, panneau Eve), par `eve-console.exe` (statut,
chat, token) et par `eve-chat-server` (toutes ses écritures) ;
procédure de rotation de `token.txt` et de resynchronisation de la
copie VM du bridge inchangée dans son principe, seul le chemin
source sur le PC change.

## 3. Comptes et token.txt (correction 3)

Droits NTFS par service (privilèges minimaux, preuve par `icacls`
jointe au rapport) :

- `RX` sur `C:\Program Files\Eve` ;
- `Modify` sur `C:\ProgramData\Eve\logs` et `C:\ProgramData\Eve\data`
  du service ;
- lecture seule (`R`) sur les fichiers `Public\eve-chat`
  nécessaires qui y subsistent (§2.1), **jamais d'écriture dans
  Public** : les écritures des services vivent dans
  `C:\ProgramData\Eve\`. Aucun droit supplémentaire sur le profil
  de l'utilisateur, sur `DEV` ou ailleurs.

`token.txt` - **déjà restreint le 21/12/2026 à 11:58** :

- Avant : `Everyone: FullControl` (héritage Public).
- Après (vérifié par `icacls`) : `SYSTEM:F, *S-1-5-32-544:F (administrateurs),
  <hôte>\<utilisateur>:F`, héritage coupé. Le serveur de chat (session de
  l'utilisateur) continue de fonctionner.
- À l'installation, `token.txt` **migre** vers
  `C:\ProgramData\Eve\data\token.txt` (§2.1) avec l'ACL :
  `SYSTEM:F, *S-1-5-32-544:F (administrateurs), <hôte>\<utilisateur>:F`, plus
  **`NT SERVICE\EveChatServer:R`** et
  **`NT SERVICE\EveConsoleWeb:R`** (lecture seule, les deux
  serveurs le lisent), et rien de plus. Le token reste un
  **fichier**, pas un secret en ligne de commande du service ;
  aucun des deux services n'a besoin du coffre d'identifiants
  Windows.

### 3.1 Droits `Public\eve-chat` déjà restreints (ajout de l'utilisateur 12:05, appliqué 12:06)

- Avant : `commands.jsonl` et `results\` en `Everyone:(I)(F)`
  (héritage Public).
- Après (vérifié par `icacls` fichier par fichier) :
  `SYSTEM:F, *S-1-5-32-544:F (administrateurs), <hôte>\<utilisateur>:F` uniquement,
  héritage coupé, sur tout `C:\Users\Public\eve-chat`
  (`commands.jsonl`, `results\`, `status.json`, `chat.jsonl`,
  `token.txt`, scripts).
- **Leçon `icacls`** : `/inheritance:r /T` laisse les enfants sans
  ACE (DACL protégée vide) - les grants explicites **par fichier**
  sont requis, puis vérifiés un par un. Toute ACL posée par ce
  chantier (§3, §4.2) suit cette leçon : jamais de
  `/inheritance:r /T` sans grants explicites vérifiés ensuite.
- Preuves post-restriction (21/12/2026) : Eve Run
  `EVE_RUN_OK_ACL` à 12:06:30 ; message Eve Chat persisté dans
  `chat.jsonl` par le serveur (round-trip OK). Le canal de
  l'exécuteur interactif et le chat fonctionnent donc déjà sous
  l'ACL restreinte.
- À l'installation des services : ajout **lecture seule**
  `NT SERVICE\<svc>:R` sur les seuls fichiers Public que le
  service lit encore (§3) ; leurs écritures vivent dans
  `C:\ProgramData\Eve\` (§2).

## 4. Installation (corrections 1 et 4)

### 4.1 NSSM épinglé et limite prouvée (correction 1)

- **NSSM 2.24 épinglé** : zip sha256 `727d1e42…`,
  `win64\nssm.exe` sha256 `f689ee9a…` (préfixes consignés au plan,
  vérifiés identiques téléchargés sur VM et PC ; le sha256
  complet est recalculé et consigné au plan+diff avant
  l'installation réelle). Binaires déposés dans
  `C:\Program Files\Eve\` (§2), sha256 vérifiés avant copie.
- **Limite prouvée de NSSM 2.24** : `nssm set ObjectName
  "NT SERVICE\X" ""` échoue (« Nom de compte incorrect ») - les
  comptes virtuels ne sont pas acceptés par NSSM.
- **Diff retenu** : installation par **`nssm install`**, puis **un
  seul `sc.exe config obj= "NT SERVICE\<svc>"`** pour le compte
  virtuel (`sc` gère les comptes NT SERVICE sans mot de passe) ;
  **tout le reste en `nssm set`**.
- Bruit connu : NSSM réémet « Nom de compte incorrect » sur stderr
  lors des `nssm set` suivants (revalidation du compte virtuel) ;
  les valeurs sont bien appliquées - vérifier par `nssm get` à
  l'installation réelle.

### 4.2 Diff d'installation du pilote `EveConsoleWeb`

Administrateur, après 0.5.0 + feu vert de l'utilisateur (§11) :

```powershell
New-Item -ItemType Directory -Force 'C:\Program Files\Eve','C:\ProgramData\Eve\logs','C:\ProgramData\Eve\data'
# nssm.exe + eve-console.exe copiés dans C:\Program Files\Eve (sha256 vérifiés)
nssm install EveConsoleWeb 'C:\Program Files\Eve\eve-console.exe'
sc.exe config EveConsoleWeb obj= "NT SERVICE\EveConsoleWeb"
nssm set EveConsoleWeb AppDirectory 'C:\ProgramData\Eve\data'
nssm set EveConsoleWeb AppStdout 'C:\ProgramData\Eve\logs\eveconsoleweb-out.log'
nssm set EveConsoleWeb AppStderr 'C:\ProgramData\Eve\logs\eveconsoleweb-err.log'
nssm set EveConsoleWeb AppRotateFiles 1
nssm set EveConsoleWeb AppExit Default Restart
nssm set EveConsoleWeb DependOnService Tailscale
nssm set EveConsoleWeb Start SERVICE_AUTO_START
sc.exe config EveConsoleWeb start= delayed-auto
icacls 'C:\Program Files\Eve' /grant 'NT SERVICE\EveConsoleWeb:(OI)(CI)RX'
icacls 'C:\ProgramData\Eve\logs' /grant 'NT SERVICE\EveConsoleWeb:(OI)(CI)M'
icacls 'C:\ProgramData\Eve\data' /grant 'NT SERVICE\EveConsoleWeb:(OI)(CI)M'
New-NetFirewallRule -DisplayName 'EveConsoleWeb 8766 (Tailscale)' -Direction Inbound -Program 'C:\Program Files\Eve\eve-console.exe' -Protocol TCP -LocalPort 8766 -InterfaceAlias 'Tailscale' -Action Allow
nssm start EveConsoleWeb
```

Configuration commune aux deux services :

- **Dépendance de démarrage (correction 4)** :
  `DependOnService Tailscale` et **démarrage automatique différé**
  (`delayed-auto`, posé après `SERVICE_AUTO_START` comme ci-dessus).
- Répertoire de travail, arguments et chemins de données/logs :
  parité avec le lancement actuel par tâche ONLOGON, sauf les
  écritures migrées vers `C:\ProgramData\Eve\data\` (§2) ; tout
  écart se documente au plan+diff, pas en production.
- Journaux : fichier dédié par service dans
  `C:\ProgramData\Eve\logs\` (rotation activée) **et** EventLog
  Windows (source identifiable).
- Aucune dépendance de service entre 8765 et 8766 n'est retenue au
  plan v3 : chaque service dépend de Tailscale, pas de l'autre.

### 4.3 Test factice déjà exécuté (21/12/2026, vers 12:00)

Service factice `EveDummyTest` (`ping -t`), créé pour prouver la
mécanique, puis supprimé :

- `nssm install` + `sc config obj= NT SERVICE\EveDummyTest` :
  **SUCCESS**, `SERVICE_START_NAME : NT SERVICE\EveDummyTest`,
  dépendance Tailscale enregistrée.
- Service Running, ping en session 0, propriétaire du processus :
  **NT SERVICE\EveDummyTest**.
- Ping tué -> redémarré automatiquement (nouveau PID), logs stdout
  écrits.
- Defender : aucun événement nouveau pendant tout le test (dernier
  événement 5007 de 11:45).
- `nssm stop` + `nssm remove confirm` : service supprimé, vérifié
  absent.

Ce test ne vaut pas installation : aucun service réel Eve n'existe
à l'issue du présent ticket.

### 4.4 `EveChatServer` (après le pilote prouvé)

Même modèle que §4.2 (`nssm install`, un seul `sc.exe config obj=`,
reste en `nssm set`, `DependOnService Tailscale`, delayed-auto),
plus :

- migration de `token.txt` vers
  `C:\ProgramData\Eve\data\token.txt` et grants lecture seule
  des deux comptes de service (§3) ;
- migration des écritures du serveur chat vers
  `C:\ProgramData\Eve\data\` (`server.log` vers `logs\`) et
  ajustement des chemins du producteur **et de tous les
  consommateurs** (§2.1) ;
- règle pare-feu `EveChatServer 8765 (Tailscale)` (§4.5) ;
- preuves d'acceptation §9 complètes, rapport à l'utilisateur.

### 4.5 Pare-feu : règles par programme, interface Tailscale (ajout de l'utilisateur 12:05)

Règles entrantes **par programme**, limitées à l'interface
Tailscale, créées à l'installation du service concerné :

```powershell
New-NetFirewallRule -DisplayName 'EveConsoleWeb 8766 (Tailscale)' -Direction Inbound -Program 'C:\Program Files\Eve\eve-console.exe' -Protocol TCP -LocalPort 8766 -InterfaceAlias 'Tailscale' -Action Allow
New-NetFirewallRule -DisplayName 'EveChatServer 8765 (Tailscale)' -Direction Inbound -Program 'C:\Program Files\Eve\eve-chat-server.exe' -Protocol TCP -LocalPort 8765 -InterfaceAlias 'Tailscale' -Action Allow
```

Les serveurs lient déjà uniquement l'IP Tailscale ; la règle
verrouille en plus le chemin du binaire et l'interface. Aucune
règle « tous programmes », aucune ouverture sur une autre
interface. Les règles sont retirées au rollback (§8) et leur
présence/absence fait partie des preuves (§9).

### 4.6 Bind retry obligatoire dans les deux serveurs (ajout de l'utilisateur 12:05)

La dépendance Tailscale ne garantit pas que l'IP Tailscale
(`<ip-tailnet-pc>`) existe à la seconde du démarrage du service.
Changement de **code**, dans le périmètre T16, dans
`eve-chat-server` **et** `eve-console` (web) :

- si le bind sur l'IP Tailscale échoue parce que l'IP est absente,
  le serveur **réessaie en boucle avec backoff 1 s -> 30 s**,
  chaque tentative **journalisée** (fichier + EventLog), jusqu'à
  succès - il ne sort pas ;
- filet de sécurité NSSM : `AppExit Default Restart` (§4.2) si le
  processus sort quand même ;
- test exigé (§9.3) : démarrage **sans** IP Tailscale -> service
  vivant en retry journalisé -> IP présente -> bind OK **sans
  redémarrage manuel**.

Le bind retry est livré et testé avant ou avec l'installation du
service concerné ; un serveur qui sort sur IP absente ne passe pas
l'acceptation.

## 5. Contrôles Defender (correction 5)

**Après chaque étape d'installation** - copie des binaires,
install, premier start, création de la règle pare-feu (§4.5),
kill-test, redémarrage PC - relever les derniers événements
Defender (1116/1117/5007) et `Get-MpThreatDetection`.

- **Tout événement nouveau = arrêt immédiat** et rapport à
  l'utilisateur avant de continuer.
- **Aucune exclusion Defender, jamais** - ni sur les binaires, ni
  sur les dossiers, ni sur NSSM.
- L'historique Defender propre à chaque étape fait partie des
  critères d'acceptation (§9.5).

## 6. Pilote : `EveConsoleWeb` d'abord

Le service le moins critique passe en premier. **`EveChatServer` ne
démarre qu'après preuve complète du pilote** (§9) et rapport à
l'utilisateur avec les preuves du pilote.

Si une preuve échoue : arrêt, diagnostic, rollback (§8) si
nécessaire, rapport à l'utilisateur avant toute nouvelle tentative.

## 7. Transition depuis les tâches ONLOGON

- Les tâches `EveChatServer` et `EveConsole` (ONLOGON) sont
  **conservées telles quelles jusqu'à preuve complète du service
  correspondant** (§9).
- Après preuve complète : la tâche correspondante est
  **désactivée, jamais supprimée** sans décision explicite de
  l'utilisateur. Une tâche désactivée reste le chemin de rollback (§8).
- Pendant la transition, un seul exemplaire de chaque serveur
  écoute son port : bascule tâche -> service séquencée (arrêt de la
  tâche, démarrage du service, sondes), jamais de double écoute.

## 8. Rollback

Chemin de retour complet, testable à tout moment :

1. `nssm stop <service>` puis `nssm remove <service> confirm`
   (service pilote ou service chat, selon l'étape atteinte).
2. Si les chemins d'écriture du serveur ont été migrés (§2) :
   remettre la config sur les chemins `C:\Users\Public\eve-chat`
   et recopier les données nécessaires depuis
   `C:\ProgramData\Eve\data\` (aucune perte de données ; le dossier
   `C:\ProgramData\Eve\` n'est pas supprimé sans décision de
   l'utilisateur).
3. Réactivation de la tâche ONLOGON correspondante (`EveConsole`
   ou `EveChatServer`).
4. Retour à l'état actuel **prouvé par les mêmes sondes** : port
   répond (403/200 pour 8766, connexion Eve Chat pour 8765), logs
   alimentés, tâche à l'état Ready/Running selon son cycle.
5. Retrait de la règle pare-feu du service (§4.5) :
   `Remove-NetFirewallRule -DisplayName '<svc> <port> (Tailscale)'`,
   absence vérifiée.
6. Retrait des droits NTFS ajoutés pour le compte virtuel
   (`C:\Program Files\Eve`, `C:\ProgramData\Eve\...`, grants
   lecture seule Public et `token.txt` migré) si le rollback est
   définitif ; sinon, droits conservés et documentés pour une
   nouvelle tentative. Si `token.txt` avait migré, retour au
   chemin Public sous l'ACL restreinte du §3.1, copie VM du
   bridge resynchronisée.

Le rollback ne touche ni Eve Run, ni `sshd`, ni les données de
`C:\Users\Public\eve-chat\`, et ne rétablit **jamais** les anciens
droits `Everyone` : l'ACL restreinte du §3.1 reste en place.

## 9. Critères d'acceptation mesurables (corrections 4 et 6 incluses)

Pour **chaque** service (`EveConsoleWeb` puis `EveChatServer`),
preuves datées, sorties jointes au rapport de livraison :

1. **Démarrage sans session ouverte** : service à l'état Running
   avant tout logon (horodatage de démarrage antérieur à
   l'ouverture de session) ; **dépendance Tailscale effective**
   (service démarré après Tailscale - `sc qc` + journal) et
   **démarrage différé** (delayed-auto) vérifié.
2. **Round-trip complet après migration** (§2.1) - chaque point
   prouvé, pas seulement le port :
   - **chat** : message utilisateur -> Eve -> réponse persistée
     (8765, bridge connecté) ;
   - **Eve Run** : commande exécutée + résultat relu
     (`results\<id>.txt/.exit` cohérents) ;
   - **statut frais** : rubrique Sous-Agents à jour en **< 10 s** ;
   - **système VM** : jauges Eve VM à jour dans l'app ;
   - **panneau Eve** : écriture d'un fichier de config en
     aller-retour (T12) ;
   - **web** : 8766 -> `403` sans token / `200` avec token.
3. **Redémarrage automatique et bind retry** (§4.6) : kill du
   processus serveur -> processus relancé en **<= 30 s**, port de
   nouveau répondant ; **et** test IP absente -> présente :
   démarrage sans IP Tailscale -> service vivant en retry
   journalisé (backoff 1 s -> 30 s visible dans les logs) -> IP
   présente -> bind OK sans redémarrage manuel.
4. **Logs présents** : fichiers de log alimentés dans
   `C:\ProgramData\Eve\logs\` et événements EventLog lisibles
   (démarrage, arrêt, échec).
5. **Historique Defender propre à chaque étape** (§5) : aucun
   événement 1116/1117/5007 nouveau, `Get-MpThreatDetection` sans
   détection nouvelle.
6. **Redémarrage complet du PC (correction 6)** : services repartis seuls sans
   session, puis **le même round-trip complet qu'au §9.2** rejoué
   intégralement (chat, Eve Run, statut frais, système VM,
   panneau Eve, 8766 `403`/`200`) ; l'app Eve Console est relancée
   par l'utilisateur en session (inchangé).
7. **Compte, droits et pare-feu** : compte du service =
   `NT SERVICE\<nom>` (jamais LocalSystem) ; `icacls` joints -
   `RX` sur `C:\Program Files\Eve`, `Modify` sur
   `C:\ProgramData\Eve\logs` et `data` du service, lecture seule
   sur les fichiers Public subsistants et sur le `token.txt` migré
   (§3, §3.1) ; règle pare-feu du service présente, par programme
   et limitée à l'interface Tailscale (§4.5), vérifiée par
   `Get-NetFirewallRule`.
8. Tâche ONLOGON correspondante **désactivée seulement après
   1 à 7** (non supprimée), état vérifié ; suppression sur
   décision de l'utilisateur.

Non-régression (après les deux services) :

9. **Exécuteur Eve Run inchangé** en session interactive : une
   commande via `send-command.sh` aboutit, `results\<id>.txt/.exit`
   cohérents.
10. **`gh` toujours OK via Eve Run** (`gh api user` répond) - la
    session interactive n'a pas été touchée.
11. **Hygiène SSH inchangée** : 0 orphelin `cmd/powershell`, aucun
    CloseWait nouveau, `sshd` toujours en service.

## 10. Risques et points ouverts

- **Droits admin** : installation de service, configuration des
  actions de récupération, ACL NTFS et règles pare-feu exigent une
  élévation. Le plan+diff (commandes exactes §4, ACL exactes
  §3/§3.1, règles §4.5, table §2.1, NSSM 2.24 + sha256 complet)
  est montré à l'utilisateur **avant** - c'est la condition bloquante
  n°2.
- **Defender** : un service légitime créé par `nssm`/`sc` n'est pas
  le pattern schtasks détecté le 21/12, mais le risque est mesuré,
  pas supposé : contrôle après chaque étape (§5), aucune exclusion
  (§5).
- **NSSM** : provenance (source officielle), version épinglée
  2.24, sha256 consigné avant installation ; limite ObjectName
  prouvée et contournée par le seul `sc.exe config obj=` (§4.1) ;
  bruit stderr connu, valeurs vérifiées par `nssm get`.
- **Comptes virtuels et coffre d'identifiants** : aucun des deux
  services n'en a besoin. Le token Eve Chat est un **fichier**
  restreint (§3), lu par le service chat en lecture seule ; pas
  d'accès au coffre Windows requis, pas de secret en ligne de
  commande du service.
- **Ordre de démarrage** : dépendance Tailscale + delayed-auto
  tranchés (§4.2) et à prouver (§9.1) ; pas de dépendance entre
  8765 et 8766 au plan v3. La dépendance ne garantit pas l'IP :
  le bind retry (§4.6) couvre l'écart, prouvé par le test
  IP absente -> présente (§9.3).
- **Consommateurs des fichiers migrants** (§2.1) : le risque
  principal de la migration est un lecteur oublié (app, web,
  bridge). La table §2.1 est la liste de contrôle du plan+diff ;
  le round-trip §9.2/§9.6 est la preuve, pas une relecture.
- **ACL `icacls`** : `/inheritance:r /T` sans grants explicites
  laisse des enfants sans ACE (§3.1, leçon du 21/12) - chaque ACL
  du chantier est posée par fichier/dossier puis vérifiée.
- **Parité de lancement** : arguments, répertoire de travail et
  variables du service reproduisent le lancement par tâche, sauf
  les écritures migrées (§2, §2.1) et le bind retry (§4.6) ; tout
  écart se documente au plan+diff.
- **Logs** : rotation activée (`AppRotateFiles 1`, §4.2) ; borne
  de taille à confirmer au plan+diff (pas de croissance illimitée
  dans `C:\ProgramData\Eve\logs\`).

## 11. Arêtes et séquence

```
T14 (0.5.0 livrée : mergé main + déployé)
  -> feu vert de l'utilisateur sur plan v3 + diff (admin)
    -> bind retry livré dans les deux serveurs (§4.6, tests)
      -> pilote EveConsoleWeb (install §4.2 + pare-feu §4.5, acceptation §9, contrôles §5)
        -> rapport à l'utilisateur
          -> EveChatServer (§4.4, migration §2.1, acceptation §9)
            -> désactivation des tâches ONLOGON (§7)
```

- **Bloqué par** : T14 (0.5.0 livrée), puis le feu vert explicite
  de l'utilisateur sur le plan+diff. À l'intérieur du chantier :
  `EveChatServer` est bloqué par le pilote `EveConsoleWeb` prouvé.
- **Bloque** : rien dans la vague v5 ; la désactivation des tâches
  ONLOGON est la dernière étape du chantier.
- **Relation avec T15** : **indépendant**. T15 concerne les voies
  Eve Run dans l'exécuteur interactif ; T16 ne change ni
  l'exécuteur ni Eve Run. Aucun blocage croisé dans un sens ou
  dans l'autre ; les deux chantiers post-0.5.0 peuvent avancer
  dans l'ordre que l'utilisateur choisit.

## Preuves attendues (livraison T16)

- Plan+diff approuvé par l'utilisateur (commandes §4, ACL §3/§3.1,
  règles pare-feu §4.5, table des consommateurs §2.1, NSSM 2.24
  + sha256 complet) joint au rapport.
- Pour chaque service : preuves §9.1 à §9.8 datées (boot sans
  session + dépendance Tailscale/delayed-auto, **round-trip
  complet §9.2 rejoué après redémarrage du PC §9.6**,
  kill/restart chronométré <= 30 s, **test bind retry IP absente
  -> présente §9.3**, logs fichier + EventLog, historique
  Defender propre à chaque étape, `icacls` + règle pare-feu
  vérifiés, tâche désactivée).
- Non-régression §9.9 à §9.11 : commande Eve Run aboutie,
  `gh api user` OK, hygiène SSH propre.
- Rollback décrit et, si exercé, prouvé par les mêmes sondes (§8).
- Revue deux axes PASS/PASS sur tout script ajouté (installation/
  rollback relus comme du code, exécutés à blanc si possible).
- Aucune exclusion Defender créée, aucune tâche supprimée, aucun
  service hors périmètre touché, aucune règle pare-feu hors
  interface Tailscale, aucun droit `Everyone` rétabli -
  vérifié et dit explicitement.
