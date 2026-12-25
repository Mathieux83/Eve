# Journal d'installation — Eve Dashboard (prototype Tauri)

Chantier : étape Prototype (points 1.1 shell + 1.2 seam/Sous-Agents réel) du
plan `plan-transposition-exe-dashboard-2026-12-24.md`. Branche locale
`feat/mix-tauri-console`, worktree `eve\worktrees\mix-tauri-console`.
Production v5 / Eve Chat intactes, aucun merge/push/tag.

## Installations (quoi / où / quand)

- 2026-12-24 (après-midi, Europe/Paris) — `npm install` dans
  `eve-dashboard/` du worktree : dépendances du template Mix (React 19,
  Vite 6, TypeScript, xterm 6, lucide-react) + ajouts prototype
  `@tauri-apps/api` ^2 (dependency) et `@tauri-apps/cli` ^2
  (devDependency locale, aucun global). Versions exactes résolues :
  voir `package-lock.json` (versionné).
- Crates Rust téléchargées par cargo dans le cache utilisateur standard
  (`~/.cargo`) au premier `cargo test` / build Tauri : `tauri` 2,
  `tauri-build` 2, `serde`, `serde_json` (voir `src-tauri/Cargo.lock`).
- Aucun autre outil installé, aucun service, aucune règle pare-feu touchée.

## Décisions appliquées (Mathieux, 24 déc. 2026)

- Critère dur unique : fidélité 100 % Mix. Poids/RAM/démarrage mesurés,
  sans seuil.
- Exe portable seulement, dossier à part « Eve Dashboard », non-signé.
- Coexistence avec la v5 ; règle pare-feu 8767 gardée.
- Seule la section Sous-Agents est branchée en réel au prototype
  (lecture seule de `status.json`) ; les autres sections restent mock
  derrière le seam `src/lib/eve-client.ts`, étiquetage fictif conservé.

## Points 1.3 + 1.4 (24 déc. 2026, après-midi)

- PTY proxifié côté Rust, Eve Run enqueue réel, chat connecté réel
  (voir `README.md`). Aucun processus de production fermé, aucun second
  executor, aucun merge/push/tag.
- Crates ajoutées au cache cargo utilisateur au premier build :
  `tungstenite` 0.26, `base64` 0.22, `uuid` 1 (mêmes versions que la v5
  et eve-pty ; voir `src-tauri/Cargo.lock`). Aucun autre outil installé,
  aucun service, aucune règle pare-feu touchée.
- Agent PTY VM : arrêté à l'arrivée du chantier (relay en écoute sans
  agent), relancé temporairement pour la batterie puis refermé ; le
  shell PTY de l'exe exige relay + agent en marche.
- Batterie réelle en tests Rust ignorés (`EVE_DASHBOARD_BATTERY=1`) :
  PTY echo/accents, resize `stty size`, Ctrl+C, flood 2000 lignes,
  exit/reconnexion, slot occupé refusé sans toucher la session en
  place ; Eve Run succès/échec/simultanés sérialisés avec pickups ;
  chat historique/présence/envoi unique étiqueté/reconnexion.

## Sync frontend nouveautés (24 déc. 2026, 19:46-19:53)

- Décision Mathieux : frontend uniquement, branchements ensuite un par
  un. Aucune installation, aucun service, aucun processus fermé, v5
  intacte, aucun second executor, aucun merge/push/tag.
- Template vérifié stable par double hash avant sync ; 5 fichiers
  frontend synchronisés, greffes réelles existantes conservées
  (Liste Sous-Agents, lanceur/historique Eve Run, PTY token app, chat).
- Exe portable régénéré non signé (9 522 688 octets) dans
  `eve\Eve Dashboard\`, backup daté de l'ancien exe à côté.
## Fix liaisons Eve Core (25/12/2026, Jade ID 19)

- Causes prouvées : Eve Core shadow mort (port 2027 fermé, dernier
  événement 01:18, aucun crash Windows journalisé, lanceur sans
  redirection de logs) ; exe sans aucune connexion Core en profil
  WebView2 vierge (jeton uniquement en stockage local
  `eve-core-token`/`VITE_EVE_CORE_TOKEN`, défaut `ws://127.0.0.1:2027`
  clair alors que le shadow est en TLS) ; puis, provisionnement
  corrigé, upgrade WS refusé 403 : l'origine réelle WebView2 Windows
  `http://tauri.localhost` manquait dans les origines par défaut Core.
- Correctifs : commande Tauri `core_config` (Rust lit
  `dashboard-pc.token` : `EVE_CORE_TOKEN_FILE`, `EVE_CORE_DATA_DIR`,
  `C:\ProgramData\Eve\core`, puis shadow sous le profil ; défaut
  `wss://iwindows.tail542617.ts.net:2027/ws`, surcharge refusée hors
  tailnet/loopback ; jeton mémoire frontend uniquement, jamais
  journalisé/persisté, journal `core-config.log` sans valeur) ;
  `DEFAULT_ORIGINS` Core inclut `http(s)://tauri.localhost` ;
  indicateurs sidebar mesurés (CPU VM Core + fraîcheur, dernier pickup
  Eve Run réel), plus aucun fictif codé en dur.
- Relance shadow durable : superviseur
  `eve/work/eve-core-shadow-supervisor.ps1` (adopte ou relance, logs,
  backoff, fichier stop), lanceur mis à jour avec backups datés.
  Pas de service Windows (plan étape 9), aucun schtasks, v5 intacte
  et jamais fermée, aucun build .exe agent (agent VM Linux, Alba).
- Preuves conditions réelles : exe portable rebuildé (backup daté),
  profil WebView2 vierge (ancien sauvegardé), lancement minimisé via
  Eve Run session 1, `core_config ok` x2, connexions WS Dashboard
  établies vers 2027, health `subscribers=3` (agent VM + Dashboard),
  61 identités, monitor PC et VM en direct non périmés, redémarrage
  Core supervisé prouvé par arrêt contrôlé. Captures exe réel :
  Emma. Aucun merge/push main/tag, aucune rotation de jeton.

## Étape 4 — Plans live UI (25/12/2026, Jade ID 19)

- Section Plans branchée Eve Core en push WSS canal `plans` sur la
  connexion monitor existante de la sidebar (sys + agents + monitor +
  plans, zéro polling, zéro connexion en plus, lecture seule
  `plans:read`) : snapshot + deltas `node_changed` / `imported` /
  `purged`, reducer pur testé (`lib/eve-core-plans.ts`), store module
  partagé section / recherche globale / compteur sidebar.
- Arbre plan -> étape -> point, recherche locale, filtres projet et
  statut, détail source/date/preuve/dépendances/agent lié (nom + ID
  permanent), progression officielle Core + points prouvés x/y,
  estimation déclarée séparée jamais agrégée. État déconnecté honnête
  (derniers reçus étiquetés non-live), repli instantané 24/12/2026
  étiqueté sans officielle inventée tant qu'aucun snapshot Core.
  Recherche globale indexe les nœuds Plans (live ou repli étiqueté),
  clic = navigation ciblée dépliant les ancêtres, détail ouvert, focus.
- Preuves PC : tests TS rouge -> vert, suite 33/33, build tsc/vite,
  exe portable rebuildé 9 542 656 octets SHA256 FBE963B6…, backup daté
  de l'ancien portable, v5 jamais fermée, aucun merge/push main/tag,
  aucune rotation ni service.
- Validation exe réel profil WebView2 vierge scratch, minimisé sans
  activation (IsIconic), connecté Core (subscribers 2 -> 4) : DOM lu
  via CDP loopback sans souris ni focus écran — bannière live 149
  nœuds / 7 racines, point 4.3, étape 4 à 75 % (3/4). Delta live
  prouvé sans refresh (marqueur DOM inchangé) : écriture agent-vm via
  API VM (lien Jade ID 19, en_cours, estimation 90 % séparée), UI
  reçoit `plans.node_changed`, seq avance. Navigation recherche
  globale prouvée après fix abonnement nav-target (section déjà
  montée), détail ouvert sur le nœud exact.
