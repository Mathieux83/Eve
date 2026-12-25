# Plan de transposition du dashboard Mix dans Eve Console .exe

> **Statut au 25 décembre 2026 (Phil ID 7, preuves vérifiées)** : Étapes 1 à 4 terminées prouvées (prototype Tauri GO `d7f1ec8`, fondations Core, UI 6 sections validée 15/15 HEAD `8ba4c9b`, monitoring réel) ; Étape 5 en cours : exe portable livré, bascule production et retrait v5 non faits (go Mathieux). Règle Mathieux 25/12 : plan à la racine du repo, commit local systématique sur branche de travail.


Date : 24 décembre 2026
Statut : plan décisionnel, aucune implémentation lancée, aucune stack installée.
Décision demandée à Mathieux : valider la stack recommandée et les seuils du prototype, ou demander le prototype Electron en comparaison.

## 1. Résumé décisionnel

Recommandation : **Tauri v2, frontend React du template Mix réutilisé, backend Rust Eve Core extrait de l'app actuelle**.

Pourquoi, en une phrase : le template validé est déjà du React/TypeScript et le backend actuel est déjà du Rust ; Tauri est la seule option où les deux moitiés sont réutilisées au lieu d'en réécrire une.

Ce que ça donne :

- Fidélité Mix exacte, le template tourne tel quel dans WebView2.
- Terminal xterm.js réel conservé, déjà validé dans le template.
- Eve Run, chat, monitoring, panneau config, Sous-Agents : code Rust conservé, rebranché derrière une interface de commandes et d'événements.
- Poids visé : exe portable quelques Mo à quelques dizaines de Mo, contre environ 80 à 120 Mo d'installateur Electron.
- Protocoles existants inchangés : file-queue Eve Run, serveur Eve Chat, status-source.json, write-queue du panneau. Bascule et rollback simples.

Ce que ça coûte :

- L'UI egui actuelle est abandonnée à la bascule, après coexistence.
- Un processus principal plus les processus enfants WebView2 de Windows. Le processus strictement unique n'existe qu'en egui.
- Dépendance à WebView2 Evergreen, préinstallé sur Windows 11 et mis à jour par Microsoft, bootstrapper embarqué en secours.

## 2. Inventaire mesuré le 24 décembre 2026

### App actuelle Eve Console v5, Rust/egui

- Monorepo : `C:\Users\Le M.IWINDOWS\Documents\DEV\eve\repos\Eve`
- Hors artefacts de build : 119 fichiers, 3,33 Mo. Avec target : 3 584,93 Mo, 99,9 % d'artefacts.
- eve-console-app : 28 239 lignes Rust, 12 fichiers. Plus gros modules : main.rs 6 734 lignes, ui_logic.rs 5 265, executor.rs 5 176, data.rs 3 665, ui_agents.rs 1 646, theme.rs 1 192, ui_eve.rs 1 090, ui_commands.rs 1 062.
- Dépendances : eframe/egui 0.32, serde, chrono, notify, tungstenite, uuid. Release opt-level 3, LTO thin, strip.
- Exe déployé : 7,88 Mo. Processus en cours au relevé : WorkingSet 34,3 Mo, Private 258,6 Mo, réserve GPU probable.
- Total Eve en cours : 4 processus, WorkingSet 39,3 Mo. Serveur chat 1,29 Mo d'exe et 3,9 Mo WS, console web 0,69 Mo, relay PTY 0,54 Mo et 1,1 Mo WS.
- Temps de démarrage : non documenté, à mesurer au prototype sans fermer les processus de Mathieux.
- Single-instance : aucun CreateMutex trouvé dans le code ; l'anti-doublon prouvé concerne l'executor, executor.lock. À traiter dans le nouvel exe.

### Fonctionnalités à conserver

- Eve Run executor : executor.rs 5 176 lignes, file-queue commands.jsonl et results, anti-doublon executor.lock, multi-voies, mutex git par repo. Point de couplage critique : l'executor vit dans le processus GUI.
- Chat : client WebSocket, historique, présence et typing.
- Monitoring VM : données bridge eve-system.json et eve-info.json.
- Panneau config : lecture et écriture par write-queue, base_sha256, backups, journal.
- Sous-Agents : lecture status-source.json, gap connu des sessions SSH non affichées comme workers à corriger au passage.
- Console VM et Shell PTY : crate eve-pty 3 304 lignes, relay et agent, branche locale feat/pty-shell-dashboard, working tree propre, main inchangé.
- Services Windows déjà existants : EveChatServer et EveConsoleWeb, Running, démarrage Auto, via NSSM, comptes virtuels. À conserver tels quels.

### Template dashboard Mix

- Emplacement : `C:\Users\Le M.IWINDOWS\Documents\DEV\eve\Eve`, sans Git.
- Vite, React 19, TypeScript, xterm 6, lucide-react.
- Source : 1 687 lignes, dist 0,63 Mo. Données fictives et instantané Plans daté.
- 6 sections : Vue d'ensemble, Sous-Agents, Eve Run, Monitoring VM avec simulation et Shell PTY réel, Plans hiérarchiques, Panneau Eve. Chat latéral, thème sombre et clair.
- Le travail réel de transposition est le branchement aux données et actions réelles, pas le look.

### Sécurité et réseau, sans secret lu

- Listeners chat, console web et relay agent sur l'IP tailnet uniquement ; relay navigateur PTY en localhost.
- 4 règles pare-feu inbound Allow. La règle du port 8767, ancien proxy iPhone, subsiste alors que le listener actuel est localhost : à trancher, suppression seulement sur go.
- Tokens en fichiers à ACL restreinte, valeurs jamais lues ni affichées. Dans le .exe, le token PTY doit être lu côté Rust comme le token chat, pas saisi manuellement ni exposé au frontend.
- Transports ws en clair compensés par loopback et tailnet. Aucun contenu distant ne doit être chargé dans la webview.

## 3. Comparaison des stacks, sources primaires

| Critère | Rust/egui refonte | Tauri v2 + React | Electron + React | Avalonia .NET |
| --- | --- | --- | --- | --- |
| Fidélité Mix | Faible à moyenne, tout recréer en immediate-mode | Exacte, template tel quel dans WebView2 | Exacte, Chromium figé | Moyenne à haute, réécriture XAML |
| Réutilisation template | 0 % | Environ 100 %, ajout IPC | Environ 100 %, ajout preload IPC | 0 % |
| Terminal | egui_term 0.1 incomplet, pas de xterm | xterm.js + portable-pty Rust ConPTY | xterm.js + node-pty natif à rebuilder | Contrôle custom ou WebView |
| Poids | Exe actuel 7,88 Mo mesuré | Minimal officiel moins de 600 Ko, réaliste 3 à 10 Mo NSIS, bootstrapper WebView2 +1,8 Mo | Installateur environ 80 à 120 Mo, exemple officiel 103 Mo | Environ 12 Mo framework-dependent, 25 Mo NativeAOT, sources secondaires |
| RAM repos | 34,3 Mo WS mesurés pour l'app actuelle | Estimé 80 à 180 Mo, à mesurer | Estimé 150 à 300 Mo, à mesurer | Estimé 60 à 120 Mo, à mesurer |
| Sécurité | Surface minimale, pas de moteur web | Capabilities deny-by-default, CSP stricte, frontend non fiable par design | contextIsolation et sandbox par défaut, Chromium et Node à patcher | Pas de moteur web, process .NET pleins droits |
| Mises à jour | À construire | Plugin updater officiel, signature obligatoire | autoUpdater Squirrel ou MSIX, delta | À construire |
| Accès Windows | Rust direct total | Rust direct dans le core | Node main, addons natifs | .NET et P/Invoke total |
| Packaging | Exe nu actuel | NSIS ou MSI WiX, signing intégré | Forge Squirrel, WiX, MSIX | Publish, MSIX, MSI, single-file, NativeAOT |
| Maintenance par Eve | API egui instable, breaking fréquents | React et Rust, corpus maximal, config déclarative | Web excellent, plus de pièces mobiles et rebuilds natifs | C# connu, écosystème Avalonia plus petit |
| Migration Rust | 100 % conservé | Core conservé, UI egui jetée | Réécriture Node ou sidecar Rust | Réécriture C# complète |
| Maturité | egui work in progress, breaking à chaque release selon README officiel | 2.0 stable depuis octobre 2024, audit externe | Le plus mature, major toutes les 8 semaines, 3 majeures supportées | 11.x stable, 12.x en 2026 |

RAM et démarrage : aucun benchmark officiel comparable publié. Les fourchettes sont des estimations d'architecture à valider par le prototype sur le PC de Mathieux.

Option native retenue pour la comparaison : Avalonia plutôt que WinUI 3, car WinUI impose MSIX ou le runtime Windows App SDK, pour un XAML à réécrire et un terminal qui passerait par WebView2.

Signing Windows, réalité pour un individuel en France : hors Microsoft Store, certificat OV payant avec clé HSM, ou non-signé assumé en usage local. Smart App Control peut bloquer les apps non signées inconnues. Décision à prendre tôt, pas bloquante pour un usage local.

Sources primaires principales :

- Tauri taille et démarrage : <https://v2.tauri.app/start/>
- WebView2 Evergreen contre Fixed : <https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/evergreen-vs-fixed-version>
- Distribution WebView2 : <https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/distribution>
- Tauri updater, signature obligatoire : <https://v2.tauri.app/plugin/updater/>
- Tauri signing Windows : <https://v2.tauri.app/distribute/sign/windows/>
- Electron modèle de processus et sécurité : <https://www.electronjs.org/docs/latest/tutorial/process-model>
- Electron cadence de versions : <https://www.electronjs.org/docs/latest/tutorial/electron-timelines>
- egui état et breaking changes : <https://github.com/emilk/egui>
- xterm.js : <https://github.com/xtermjs/xterm.js>
- node-pty Microsoft : <https://github.com/microsoft/node-pty>
- portable-pty : <https://docs.rs/portable-pty>
- egui_term : <https://docs.rs/egui_term>
- Avalonia NativeAOT : <https://docs.avaloniaui.net/docs/deployment/native-aot>
- WinUI unpackaged : <https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/unpackage-winui-app>
- Options de signature Windows : <https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/code-signing-options>

## 4. Réutilisé, adapté, réécrit, abandonné

Architecture cible : un module profond Eve Core en Rust, logique actuelle derrière une interface petite de commandes et d'événements typés. Un seam unique côté frontend, src/lib/eve-client.ts, avec deux adapters : mock du template et Tauri IPC. Les 6 sections ne connaissent que cette interface. Protocoles existants inchangés. Token côté Rust uniquement.

| Bloc | Tauri v2 | Coût | Risque principal |
| --- | --- | --- | --- |
| UI 6 sections et thème | Réutilisée, branchement data adapté | S | Dérive visuelle pendant le branchement |
| Chat latéral | UI réutilisée, client WS Rust déplacé dans Eve Core | S | Token exposé si mal placé, reconnexion |
| Eve Run executor | Code Rust extrait tel quel, interface ajoutée | S déplacement, fondation M | Double claim de la file-queue si v5 et nouvel exe tournent ensemble |
| Monitoring VM | UI réutilisée, mock puis source réelle derrière le seam | M | Source réelle VM à définir |
| Panneau Eve | UI réutilisée, write-queue inchangée | S | Zone sensible, protocole à ne pas toucher |
| Sous-Agents | Lecture et watcher Rust, événements au frontend | S | Fraîcheur d'affichage, gap sessions SSH |
| PTY xterm | Frontend réutilisé, relay Rust intégré | M | Orphelins ConPTY, resize, Ctrl+C, UTF-8 |
| Services Windows | Conservés, autostart repointé | S | Relance après reboot |
| Packaging | NSIS et exe portable, bootstrapper WebView2 | S | WebView2 absent, SmartScreen |
| Code egui v5 | Abandonné après coexistence, logique sauvée | S | Retrait seulement après bascule validée |

En Electron, deux blocs passent en L : executor réécrit en Node ou sidecar Rust, PTY node-pty natif. En egui, toute l'UI Mix est réécrite et le template abandonné.

## 5. Prototype de validation avant engagement

Périmètre exact, branche locale dédiée, production intacte :

1. Shell Tauri v2 embarquant le template Mix, 6 sections, thème sombre et clair.
2. Une section branchée en réel : Sous-Agents lisant status-source.json via Eve Core minimal.
3. Onglet PTY xterm fonctionnel vers la VM, comme le template actuel.
4. Une commande Eve Run réelle de bout en bout, echo et commande en échec, codes de sortie.
5. Chat connecté au serveur existant, lecture et envoi, token côté Rust.
6. Exe portable et installeur NSIS produits sur le PC de Mathieux.

Hors périmètre : monitoring réel, écriture panneau, services, auto-update, branchement réel des autres sections.
Timebox : 2 jours maximum de workers parallèles visibles. Dépassement du timebox = signal no-go.

Critères go et no-go mesurables, seuils proposés à valider par Mathieux :

- Taille exe portable 25 Mo maximum, installeur 30 Mo maximum.
- RAM au repos 250 Mo maximum, arbre complet après 5 minutes idle, chat connecté.
- Démarrage à froid 2 secondes maximum jusqu'à UI interactive, médiane de 5 lancements.
- Fidélité : checklist 100 % des éléments des 6 sections, aucun overflow, viewports 1440x900 et 1100x700, sombre et clair, captures côte à côte relues par Mathieux.
- PTY : echo, accents UTF-8, resize, Ctrl+C, code de sortie, zéro orphelin après fermeture.
- Eve Run : résultats et exit codes corrects, pickup 10 secondes maximum, sérialisation sur 2 envois simultanés.
- Chat : round-trip et reconnexion après redémarrage serveur.
- Processus : 1 exe principal, 0 sidecar applicatif, enfants WebView2 listés et acceptés.

No-go si un critère dur échoue, PTY, Eve Run ou double claim, ou si deux critères de confort échouent. Repli : même prototype en Electron avant décision, egui restant le statu quo.

## 6. Plan pyramidal, scénario Tauri v2

Conventions : travail sur le PC de Mathieux, visible. Branche de travail feat/mix-tauri-console seule poussée. Branches de points locales uniquement, mergées en local vers la branche de travail. Worktrees frères dédiés. Merge vers main uniquement sur go explicite de Mathieux. Nettoyage branches, worktrees, caches et résidus processus dans terminé, avec preuve. Parallélisme réel uniquement entre points à fichiers disjoints.

Racine : coordinateur Eve. Arbitre les étapes, tient le statut Sous-Agents, ne remonte que la courte liste.

### Étape 1, Prototype de validation

Superviseur distinct : Superviseur Prototype. Bloque tout le reste.

- 1.1 Shell Tauri et template embarqué. Dépend de rien. Fichiers src-tauri nouveau, copie template. Timeout 120 minutes. Captures baseline avant code, puis captures prototype.
- 1.2 Seam minimal et Sous-Agents réel. Dépend de 1.1. Timeout 90 minutes. Fraîcheur inférieure à 2 secondes après modification status-source.
- 1.3 PTY xterm. Dépend de 1.1, parallèle à 1.2 si fichiers disjoints. Timeout 120 minutes. Batterie PTY complète.
- 1.4 Eve Run et chat réels. Dépend de 1.2. Timeout 90 minutes. Claim exclusif vérifié, v5 éteinte pendant le test seulement avec accord et relance prouvée.
- 1.5 Packaging et mesures go no-go. Dépend de 1.1 à 1.4. Timeout 60 minutes. Décision Mathieux : go Tauri, prototype Electron, ou rester egui.

### Étape 2, Fondations Eve Core

Superviseur distinct : Superviseur Fondations Rust. Dépend du go étape 1.

- 2.1 Gel de l'interface du seam, commandes et événements typés versionnés. Timeout 60 minutes.
- 2.2 Extraction executor et chat depuis la v5, déplacement sans changement de comportement, tests rejoués. Dépend de 2.1. Timeout 120 minutes.
- 2.3 Extraction agents, panneau et PTY. Dépend de 2.1, parallèle à 2.2 si fichiers disjoints. Timeout 120 minutes.
- 2.4 Validateur d'étape, nœud de l'arbre : tests Rust, non-régression, comparaison captures. Timeout 45 minutes.

### Étape 3, UI 6 sections branchées en réel

Superviseur distinct : Superviseur UI. Dépend de 2.1, points parallèles à fichiers disjoints.

- 3.1 Vue d'ensemble, 3.2 Sous-Agents avec sessions SSH visibles, 3.3 Eve Run, 3.4 Plans, 3.5 Panneau Eve, 3.6 Chat latéral finalisé.
- Chaque point : timeout 60 à 90 minutes, branche locale et worktree dédiés, captures avant template et après exe même viewport sombre et clair, checklist éléments, aucun overflow, TypeScript et build Vite verts.
- 3.7 Validateur UI : passe captures complète, 6 sections, deux thèmes, deux viewports.

### Étape 4, Monitoring et durcissement temps réel

Superviseur distinct : Superviseur Temps Réel. Dépend de l'étape 3.

- 4.1 Monitoring simulation vers source réelle, selon décision Mathieux sur la source VM. Si non tranchée, simulation conservée derrière le seam sans bloquer. Timeout 120 minutes.
- 4.2 Reconnexions et états dégradés : serveur arrêté, file absente, status corrompu, UI honnête sans crash. Timeout 90 minutes.
- 4.3 Hygiène processus : fermeture PTY et executor, zéro orphelin, zéro CloseWait ancien. Timeout 45 minutes.

### Étape 5, Packaging, bascule, rollback

Superviseur distinct : Superviseur Bascule. Dépend des étapes 2 à 4 vertes.

- 5.1 Packaging final NSIS et portable, version, autostart repointé. Timeout 60 minutes.
- 5.2 Coexistence contrôlée à côté de la v5, un seul executor claim la file, le second refuse et l'affiche. Durée d'observation décidée par Mathieux.
- 5.3 Bascule par défaut, v5 conservée en secours non lancée, validations réelles le jour même.
- Rollback préparé et testé à blanc avant bascule : relancer l'exe v5, repointer l'autostart. Aucune migration de données à défaire, protocoles inchangés.
- 5.4 Merge main uniquement sur go explicite après bascule validée, puis nettoyage complet et retrait du code egui dans un point séparé post-merge.

Validations transverses à chaque étape : captures avant après, cargo test, TypeScript, build Vite, non-régression Eve Run echo échec et simultanés, chat round-trip et token absent du bundle frontend par grep, PTY et hygiène processus, revue trois lentilles Standards Spec Ponytail avant merge vers la branche de travail.

Variante Electron : prototype identique avec seuils taille et RAM relâchés à valider, node-pty à prouver, étape 2 remplacée par main preload renderer et choix réécriture Node ou sidecar Rust, UI étapes 3 et 4 inchangée grâce au seam, packaging electron-builder.

## 7. Risques et mitigations

- Double exécution Eve Run : claim exclusif testé, un seul executor actif.
- Dérive visuelle Mix : captures baseline avant code, captures après chaque point UI.
- WebView2 rendu ou absence : fidélité mesurée au prototype, bootstrapper embarqué, présent sur Windows 11.
- Orphelins PTY : batterie PTY et hygiène à chaque étape.
- Token exposé : côté Rust uniquement, grep du bundle en validation, aucun contenu distant dans la webview, capabilities minimales, CSP stricte, pas de plugin shell générique.
- Extraction casse la production : déplacement sans changement de comportement, tests rejoués, v5 intacte jusqu'à bascule.
- Périmètre qui gonfle : services, monitoring réel et auto-update hors périmètre ou chantiers séparés.
- Updater Tauri : clés générées dès le départ et sauvegardées hors repo, perte égale canal de mise à jour mort.
- Signing : décision tôt entre non-signé local, OV payant, ou Store MSIX.

## 8. Décisions pour Mathieux

1. Valider Tauri v2 comme stack cible, ou demander aussi le prototype Electron en comparaison mesurée.
2. Valider les seuils go no-go, notamment RAM 250 Mo maximum et 1 exe, 0 sidecar, enfants WebView2 acceptés.
3. Monitoring : source réelle dès ce chantier, et laquelle, ou simulation conservée derrière le seam.
4. Panneau Eve : écriture config dès la première version du nouvel exe, ou lecture seule d'abord.
5. Packaging : NSIS, portable, ou les deux. Nom et numéro de version du nouvel exe.
6. Durée de coexistence v5 et nouvel exe avant bascule définitive et retrait egui.
7. Signing Windows : non-signé local assumé, certificat OV, ou Store MSIX plus tard.
8. Règle pare-feu 8767 devenue inutile : la retirer ou la garder, suppression seulement sur go.

## 9. Hors périmètre de ce plan

Aucune implémentation, aucune installation de stack, aucun merge, push ou tag. Les services Windows en vrais services, l'auto-update publié, le monitoring réel et l'accès téléphone distant sont des chantiers séparés à décider.
