# Scripts Windows Eve

Installation générique (aucun nom, IP ou chemin personnel en dur).
Par défaut tout écoute/pointe sur `127.0.0.1` ; l'accès distant
Tailscale est un choix explicite via `-TailnetIp <ip-tailnet-du-pc>`
(IPv4 uniquement : `0.0.0.0` et l'IPv6 sont refusés, ports
1-65535 et distincts). L'IP est rendue normalisée partout où elle
est posée ou annoncée : les formes que .NET accepte mais que Rust
rejette (`010.0.0.1` lu en octal, `100.64.10` forme courte)
deviennent `8.0.0.1` / `100.64.0.10`. Les chemins sont
absolutisés avant tout usage (ACL, variables d'environnement,
configuration de service) : `%VAR%` expansées (variable
inconnue refusée, jamais un dossier littéral `%VAR%`), seules
les formes `C:\...` (ou `C:/...`) et UNC sont absolues telles
quelles, la forme drive-relative `C:relatif` est refusée
explicitement plutôt que résolue en silence, le reste est
résolu depuis le dossier courant PowerShell. `-UserName` /
`-AgentName` suivent le contrat Rust : 1-32 caractères ASCII
`[A-Za-z0-9._-]` après trim, `system` exact réservé au
protocole, noms effectifs distincts sur la paire effective
(paramètres fournis, sinon variables existantes conservées —
portée User côté app, portée Machine côté services —, sinon
défauts `user`/`agent`) ; sinon refus clair avant toute
modification. Un nom omis ne valide donc jamais contre le
défaut alors que l'ancienne variable reste posée.

**Dossiers gérés disjoints.** Les dossiers qu'un script crée et
dont il reconstruit l'ACL doivent être distincts et frères :
identiques ou imbriqués (l'un dans l'autre), ils sont refusés en
préflight lecture seule, avant toute écriture et aussi en
`-WhatIf`, avec un message nommant les deux paramètres —
sinon leurs ACL exactes se réalignent mutuellement et l'échec
n'arrive qu'après copie des binaires et arrêt des services.
Sont comparés : `-InstallDir` / `-DataDir` / `-LogDir` /
`-ExecutorDir` et `results/` (pas à son parent exécuteur,
ancêtre voulu) côté `install-services.ps1` ; `-InstallDir` et
le dossier exécuteur effectif (`-ChatDir`, `EVE_CHAT_DIR` ou
défaut), `results/` compris, côté `install-app.ps1`. Le parent
`Eve` de `data`/`logs` (`C:\ProgramData\Eve` par défaut)
reste l'ancêtre voulu : `data` et `logs` frères sous lui sont
le cas normal, exclus du réalignement du parent. La
comparaison est insensible à la casse, séparateurs normalisés,
frontière de segment exigée : `C:\Eve` et `C:\EveData` sont
frères, pas imbriqués. Même refus dans
`uninstall-services.ps1` dès qu'une suppression récursive est
demandée (`-RemoveData` ou `-RemoveBinaries`) si `-InstallDir`
et `-DataRoot` se recouvrent ; sans suppression, aucun des
deux arbres n'est touché et le recouvrement est accepté.
`deploy-services.ps1` n'a qu'un dossier géré (`-InstallDir`,
`-SourceDir` est une entrée en lecture) : pas de contrôle
d'overlap.

| Script | Rôle | Admin |
| --- | --- | --- |
| `install-services.ps1` | Services NSSM `EveChatServer` (8765) + `EveConsoleWeb` (8766), comptes virtuels `NT SERVICE\<service>`, delayed-auto, dépendance Tailscale si présente, ACL, pare-feu programme+port+interface, rotation des logs | oui |
| `deploy-services.ps1` | Mise à jour des exe des services, backup daté + SHA256, rollback des deux binaires en cas d'échec | oui |
| `uninstall-services.ps1` | Stop + suppression services et règles `Eve* (Tailscale)`, données conservées par défaut | oui |
| `install-app.ps1` | App bureau + client TUI + `eve-run.ps1`, variables utilisateur, fonctions de profil `eve` / `eve-run` / `eve-console` (PS 5.1 et 7, idempotent, encodage du profil préservé) | non |
| `eve-run.ps1` | Exécuteur legacy visible (repli manuel) | non |
| `test-install-scripts.ps1` | Tests AST + validations + ACL exacte et rollback sur temporaires + profil + `-WhatIf` (aucune installation réelle, aucun vrai service touché) | non |

Tous les scripts d'installation acceptent `-WhatIf` (plan seul,
rien n'est touché) — mais les validations tournent quand même :
binaires déjà présents dans `-SourceDir` (et `nssm.exe`, binaires
déjà installés pour `deploy-services.ps1`) et IP valide sont exigés
aussi en `-WhatIf` ; seuls les droits admin ne le sont pas pour
`install-services.ps1` / `uninstall-services.ps1`. Jamais `LocalSystem`, jamais de tâche
planifiée pour lancer les binaires, aucune exclusion Defender.
Tout appel natif (`icacls`, `sc.exe`, `nssm`) passe par un helper
qui fait échouer le script sur code de sortie non nul. Si une
installation ou un déploiement échoue après l'arrêt de services
en marche ou après copie des binaires, les backups des binaires
touchés sont restaurés avant redémarrage des services qui
tournaient (état initial restauré, aucun succès annoncé) ; les
backups d'installation sont supprimés après un succès complet,
ceux de `deploy-services.ps1` sont conservés. Si la configuration
des services a été partiellement appliquée, l'erreur le dit
explicitement : relancer `install-services.ps1` pour réappliquer
une configuration cohérente. Avant démarrage,
`install-services.ps1` relit le compte de chaque service
(`StartName` = `NT SERVICE\<service>`) et les ACL en allowlist
exacte, et refuse de démarrer en cas d'écart. Les anciennes
règles de pare-feu `Eve* (Tailscale)` sont supprimées avant la
création des nouvelles.

## Canal exécuteur Eve Run

Le canal exécuteur (`commands.jsonl`, `results/`,
`executor.lock`, `eve-run.alive`) reste dans son dossier
historique, `C:\Users\Public\eve-chat` par défaut — choix le
moins invasif : aucun déplacement, la production ne change pas.
Il est personnalisable par `EVE_CHAT_DIR`, lu par l'app bureau
aussi en release, par les services et par `eve-run.ps1` :
`install-services.ps1 -ExecutorDir <dossier>` le pose aux
services, `install-app.ps1 -ChatDir <dossier>` le pose en
variable utilisateur (sans `-ChatDir`, aucune variable n'est
écrite et le défaut s'applique).

Les deux scripts d'installation créent ce dossier (et `results/`)
avec une ACL exacte reconstruite de zéro : héritage coupé, tout
grant explicite préexistant inconnu supprimé (Allow comme Deny,
pas seulement Everyone/Users — un `Authenticated Users: Modify`
préexistant ne survit pas), enfants existants réalignés, puis
relecture en allowlist exacte des deux côtés (seuls les SID
attendus, avec exactement les droits attendus, enfants compris :
aucun grant explicite survivant sur un enfant). SYSTEM
(`S-1-5-18`) et Administrateurs (`S-1-5-32-544`, SID indépendant
du nom localisé du groupe) en contrôle total, compte de l'app en
modification, comptes virtuels des deux services en lecture
(console web : commandes/résultats ; serveur : repli token
historique). Le SID d'un compte virtuel `NT SERVICE\<service>`
est calculé (SHA1 du nom), donc posable avant la création du
service. Même traitement pour les dossiers data/logs (services
en modification), pour leur parent `Eve` quand il est créé et
possédé par l'installation (`C:\ProgramData\Eve` par défaut :
owner Administrateurs, lecture/traversée pour l'app et les
services — sinon son propriétaire pourrait renommer/remplacer
`data` ou `logs` ; `data`/`logs` sont exclus du réalignement
du parent, ils ont leur propre ACL exacte) et pour le dossier
d'installation des
services (app et services en lecture seule : les binaires
exécutés par les services ne sont pas modifiables par l'app).

**Propriétaire (owner) et jonctions.** Un propriétaire étranger
garde `READ_CONTROL`/`WRITE_DAC` implicites : il pourrait se
re-granter `Modify` malgré une DACL exacte (lecture du token,
écriture de `commands.jsonl`). L'owner fait donc partie de
l'allowlist relue, enfants préexistants compris. Côté services
(admin) : owner **Administrateurs** posé et normalisé partout
(installation, data, logs, parent `Eve`, exécuteur, enfants),
aucun autre owner accepté. Côté app (sans admin) : owners
acceptés tels quels = compte courant (création par l'app),
Administrateurs ou SYSTEM (posés par `install-services.ps1`) ;
enfants : plus les comptes virtuels des services
(propriétaires légitimes de `token.txt`). Un owner étranger
corrigeable avec les droits du processus (admin, owner du
token, grant `WRITE_OWNER`) est corrigé vers le compte
courant ; sinon refus avant toute écriture avec message
explicite : lancer `install-services.ps1` en administrateur
pour poser owner et ACL. Si tout est déjà exact, rien n'est
reposé (réinstallation app sans admin après les services).
Une jonction/symlink préexistant sur un dossier cible,
`results/`, le parent `Eve`, un parent immédiat ou un enfant
qui serait réaligné/écrasé est refusé avant toute pose,
écriture ou suppression récursive (préflight en lecture seule,
validé aussi en `-WhatIf`) : `New-Item` et `icacls /reset /T`
suivraient le lien vers un autre arbre. Même refus avant les
`Remove-Item -Recurse` de `uninstall-services.ps1`, avant les
copies de `deploy-services.ps1` et avant l'exécution de
`eve-run.ps1`. Fenêtre TOCTOU résiduelle : entre contrôle et
pose, seul un compte ayant déjà l'écriture sur le parent peut
échanger un enfant ; une fois owner et DACL posés, un compte
étranger ne le peut plus.

## Variables d'environnement

| Variable | Lue par | Défaut |
| --- | --- | --- |
| `EVE_CHAT_BIND` | serveur chat | `127.0.0.1:8765` |
| `EVE_CONSOLE_BIND` | console web | `127.0.0.1:8766` |
| `EVE_CONSOLE_WS_HOST` | app bureau (release incluse) | `127.0.0.1:8765` |
| `EVE_CONSOLE_WEB_HOST` | app bureau, API web | `127.0.0.1:8766` |
| `EVE_CHAT_WS` | client TUI (URL ; token du fichier ajouté si absent) | `ws://127.0.0.1:8765/` |
| `EVE_USER_NAME` / `EVE_AGENT_NAME` | serveur, app, client, console web (rôle de couleur) | `user` / `agent` |
| `EVE_DATA_DIR` / `EVE_LOG_DIR` | services et app | voir code |
| `EVE_CHAT_DIR` | app (release incluse), services, client, `eve-run.ps1` | `C:\Users\Public\eve-chat` |
| `EVE_CHAT_TOKEN` | serveur et clients (prioritaire sur `token.txt`, aucun fichier créé côté serveur) | - |

Les anciens `from` de l'historique sont relus tels quels : tout
expéditeur autre que l'utilisateur configuré (et `system`) reste
côté agent.

## Exemple (accès Tailscale)

```powershell
.\install-services.ps1 -SourceDir .\release -NssmPath .\nssm.exe -TailnetIp 100.64.0.10
.\install-app.ps1 -SourceDir .\release -TailnetIp 100.64.0.10
```

Installation complète (PC, services, VM, Tailscale) : [guide d'installation public](../../docs/installation.md).
