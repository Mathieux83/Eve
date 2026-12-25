# Eve Dashboard — prototype Tauri v2

Transposition du dashboard Mix (template `eve\Eve`, Vite React TS) dans un
exe Tauri v2, étape Prototype du plan du 24 décembre 2026
(points 1.1 shell, 1.2 seam et Sous-Agents réel, 1.3 PTY proxifié,
1.4 Eve Run et chat réels).

- Frontend : template Mix copié tel quel (`src/`, `index.html`, `public/`).
  Seul écart : le script anti-flash d'`index.html` est externalisé en
  `public/theme-init.js` pour la CSP stricte (`script-src 'self'`), et le
  titre devient « Eve Dashboard ».
- Seam : `src/lib/eve-client.ts` — interface `EveClient`, adapter mock
  (données du template, PTY/Eve Run/chat refusés honnêtement hors exe) et
  adapter Tauri IPC, détection `__TAURI_INTERNALS__`.
- Sous-Agents réel : la commande Rust `get_agents` lit en lecture seule le
  `status.json` consommé par Eve Console v5 (résolution identique :
  `EVE_DATA_DIR`, sinon `C:\ProgramData\Eve\data\status.json` s'il existe,
  sinon `C:\Users\Public\eve-chat\status.json` / `EVE_CHAT_DIR`).
  Rafraîchissement frontend toutes les 2 s. Fichier absent/illisible :
  repli mock étiqueté avec la cause, jamais de faux réel.
- Shell PTY réel (1.3) : proxy Rust (`src-tauri/src/pty.rs`). Le frontend
  xterm ne connaît ni le token ni l'adresse WebSocket : Rust lit
  `pty-token.txt` (`EVE_PTY_TOKEN_FILE` ou
  `C:\Users\Public\eve-chat\pty-token.txt`), se connecte en rôle `browser`
  au relay local `ws://127.0.0.1:8767` (aucun header Origin), et relaie
  saisie/sortie/resize par commandes `pty_connect/pty_write/pty_resize/
  pty_disconnect` et événements `pty-event`. Le champ token de l'UI est
  désactivé (« token géré par l'app »). Slot mono-browser du relay : si une
  session existe déjà, refus `duplicate` signalé sans la toucher.
  Prérequis : relay sur le PC et agent PTY sur la VM en marche.
- Eve Run réel (1.4) : enqueue uniquement (`src-tauri/src/eve_run.rs`).
  Le prototype append une ligne `{id, ts, cmd, lane: "eve-dashboard"}`
  dans `commands.jsonl` et lit `results/<id>.txt/.exit/.meta`
  (pickup mesuré `start_ts - enqueue_ts`). Aucun second executor : seul
  l'executor de la v5 claim et exécute, donc aucun double claim en
  coexistence. Lanceur + historique réel dans la section Eve Run ;
  l'historique du template reste affiché, étiqueté fictif.
- Chat réel (1.4) : client WebSocket Rust (`src-tauri/src/chat.rs`), même
  protocole que la v5 (rôle `client`, token lu dans le `token.txt` migrant
  ProgramData/Public, jamais exposé ni journalisé). Historique, présence,
  typing, envoi confirmé par `send_ok` (le serveur ne rediffuse pas
  l'écho à l'émetteur), reconnexion automatique backoff 1 s → 10 s,
  aucun renvoi automatique. Cible : `EVE_CONSOLE_WS_HOST` si posé, sinon
  `127.0.0.1:8765` puis la cible tailnet injectee au build
  (`EVE_CHAT_WS_HOST`, bind production).
- Sections encore mock derrière le seam : Monitoring, Plans, Panneau et
  l'historique Eve Run du template, étiquetage fictif conservé.
- Sécurité : CSP stricte sans aucune connexion WebSocket depuis la
  webview (`connect-src 'self' ipc: http://ipc.localhost`, PTY/chat
  proxifiés côté Rust), capabilities minimales (`core:default`), aucun
  plugin shell/fs/http, aucun token côté frontend ni dans les logs.

## Commandes

```powershell
npm install
npm test            # seam/mappings (node --test)
npm run build       # tsc + vite build
cargo test --manifest-path src-tauri/Cargo.toml
npx tauri build --no-bundle   # exe portable seul, sans installeur
# Exe reel (profil vierge connecte) : nom/IP tailnet injectes au build,
# jamais en dur dans le depot (assainissement). Sans elles, repli loopback.
$env:EVE_CORE_HOST = "<nom-tailnet-pc>.ts.net"   # WSS Core 2027 (Rust)
$env:VITE_EVE_CORE_HOST = $env:EVE_CORE_HOST        # defaut dev frontend
$env:EVE_CHAT_WS_HOST = "<ip-tailnet-pc>"          # cible chat v5 8765 (Rust)
npx tauri build --no-bundle
```

Batterie réelle 1.3+1.4 (relay + agent PTY, executor v5, serveur Eve
Chat ; envoi chat unique étiqueté, ou `EVE_DASHBOARD_CHAT_MARKER` pour
rejouer sans renvoyer) :

```powershell
$env:EVE_DASHBOARD_BATTERY = "1"
cargo test --manifest-path src-tauri/Cargo.toml batterie -- --ignored --nocapture
```

Exe produit : `src-tauri/target/release/eve-dashboard.exe`, copié en
portable dans `eve\Eve Dashboard\Eve Dashboard.exe` (non-signé, coexiste
avec la v5). Voir `JOURNAL.md` pour les installations.

## Point 1.5 — validation fidélité et mesures (24 déc. 2026)

- Captures paires template/exe : 6 sections, sombre et clair,
  1440x900 et 1100x700 (48 captures), chat ouvert à 1440 et fermé à
  1100 comme le défaut du template. Aucun overflow horizontal ;
  écarts = données réelles (Sous-Agents, chat, historique Eve Run du
  lanceur), ajouts étiquetés (lanceur Eve Run réel, source
  Sous-Agents, token géré par l'app), scrollbars classiques WebView2
  contre headless Playwright, et outline de focus UIA sur les
  captures exe.
- Correctif fidélité : en-tête du chat tronqué en ellipsis avec
  detail raccourci (avant : chevauchement « Chat avec Eve »),
  étiquettes Eve Run/Panneau honnêtes en exe.
- Mesures sans seuil : exe portable 9,08 Mio ; démarrage médiane
  581 ms jusqu'à UI (5 lancements) ; RAM arbre complet au repos
  minimisé après environ 6 min idle chat connecté : 142,3 Mio
  WorkingSet / 246,5 Mio Private, 7 processus (1 exe + 6 WebView2).
- Tests rejoués : npm test 6/6, npm run build, cargo test
  18 passés + 4 batterie ignorés, cargo fmt --check, clippy
  -D warnings. Tokens absents de dist/ et de l'exe (scan par valeur,
  0 hit, valeurs jamais affichées).

## Sync frontend nouveautés template (24 déc. 2026, décision 19:46)

Frontend uniquement, branchements ensuite un par un. Template
`eve\Eve\src` stable (double relevé SHA-256 identique, 7 fichiers)
synchronisé vers `eve-dashboard/src` : `App.tsx`, `components.tsx`,
`data.ts`, `sections.tsx`, `styles.css`. Nouveautés présentes :
pyramide Sous-Agents, pyramide Eve Run, mini-cartes Vue d'ensemble,
ordre Exécuté par > tâche > commande, sortie longue à scroll interne
(`.output`, max-height 320 px), tâche et progression à chaque niveau,
basculeurs Liste/Pyramide dans Sous-Agents et Eve Run.

Choix réel/fictif (conflit pyramide fictive vs branchements existants) :
- Pyramides et mini-cartes : données fictives du template, étiquetées
  « nouveauté fictive » dans les titres et notes de section. Aucun nom
  de worker réel, aucun nouveau branchement suivi/monitoring/panneau.
- Sous-Agents Liste : liste réelle existante conservée (seam
  `src/lib/eve-client.ts`, rafraîchi 2 s), titre « Agents (réel) » ou
  « Agents (mock étiqueté) » en repli. KPI, blocages, compteur nav et
  recherche Vue d'ensemble restent sur les agents réels.
- Eve Run : lanceur et historique réels existants conservés et
  étiquetés « réel », affichés au-dessus du basculeur ; Pyramide/Liste
  du template restent fictives étiquetées en dessous.
- PTY : `PtyTerminal.tsx` du template non copié (il saisit le token du
  relay côté navigateur) ; le PTY Tauri existant est conservé, token
  géré par l'app côté Rust. Chat réel conservé. `main.tsx`,
  `index.html` (theme-init CSP), `vite.config.ts`, `package.json` et
  tout Rust inchangés.- Preuves : `npm test` 6/6, `npm run build` vert (tsc + vite,
  avertissements chunk > 500 kB et import dynamique préexistants),
  `cargo test` 18 passés + 4 batterie ignorés, smoke rendu Edge
  headless 1440x900 sur `dist` (mini-cartes étiquetées présentes).
  Exe portable régénéré non signé :
  `eve\Eve Dashboard\Eve Dashboard.exe`, 9 522 688 octets,
  SHA-256 9E14E1078B8497C7B7D2B037E5AB51F5ECE0E75FF51D186A9AB171CF8253A952,
  ancien exe sauvegardé en
  `Eve Dashboard.exe.bak-2026-12-24-195251`. Aucun merge/push/tag.

Branchements restants, un par un, derrière le seam `eve-client.ts` :
1. Pyramide Sous-Agents réelle : hiérarchie coordinateur >
   superviseurs > workers, rôle, tâche, progression agrégée.
2. Pyramide Eve Run réelle : plans > voies > commandes, exécutant,
   tâche, progression, sortie longue réelle.
3. Mini-cartes Vue d'ensemble sur ces deux sources réelles.
4. Monitoring VM réel, Panneau Eve en écriture, Plans en direct.

## Pyramide registre Core + recherche globale (25 déc. 2026, Jade ID19)

- Sous-Agents, « Pyramide Core » : pyramide du registre permanent Eve
  Core, famille → sous-catégorie → identités (61, ID permanent), toutes
  affichées même sans affectation avec l'état honnête « Libre » ; les
  affectations actives (statut, job, parent, progression officielle)
  restent sur leur carte. Avant ce correctif, la pyramide ne montrait que
  les affectés : vide à `assignments=0`, cartes en Liste seulement. Les
  mini-cartes Vue d'ensemble « Plans actifs » gardent, elles, le périmètre
  affectations actives (vide honnête sans affectation, avec renvoi vers la
  pyramide registre quand la recherche matche des identités libres).
- Recherche globale (en-tête, Ctrl+K) : indexe le registre Core reçu en
  push (nom, ID permanent, rôle, famille, sous-catégorie, spécialité,
  tags, skills tous modes, statut/libre, job), accents ignorés, mots en
  ET. Résultats cliquables (Entrée = premier) → navigation ciblée
  Sous-Agents : famille/sous-catégorie dépliées, scroll, surbrillance,
  focus. Aucune connexion supplémentaire : les connexions existantes
  (sidebar toujours montée, Vue d'ensemble, Sous-Agents) publient leurs
  cartes dans un store module (`publishCoreRegistryCards`). La même
  requête filtre la Pyramide/Liste Core dans Sous-Agents.
- Preuves : tests `eve-core-agents` rouge → vert (pyramide registre
  libres+active, recherche nom/ID/famille/spécialité/tags/skills/accents,
  store), `npm test` + `npm run build` verts sur le PC, exe portable
  reconstruit et validé minimisé sur profil vierge connecté à Core.

## Panneau Eve Core shadow (étape 6, 25 déc. 2026, Jade ID19)

- Section « Panneau Eve » branchée Eve Core shadow (backend Sara
  e678bc5) : canal WSS `panel` ajouté à la connexion monitor existante
  (snapshot allowlist + agent_online, événements file_changed /
  write_conflict métadonnées seules), API `GET/PUT
  /api/v1/panel/files/{path_key}` pour liste (hash/taille), lecture et
  écriture CAS des 7 fichiers exacts. Aucune connexion en plus, aucun
  polling, jeton en mémoire seulement.
- Garde-fous UI : diff ligne à ligne montré avant toute écriture,
  confirmation explicite séparée, base_sha256 + If-Match, conflit 409 =
  recharge du contenu actuel + diff avec brouillon conservé (rebase ou
  abandon explicites), backup .bak daté et journal eve-file-writes.jsonl
  retournés à l'écran, UTF-8 explicite, état offline/agent hors ligne
  honnête avec écriture désactivée, write-queue v5 étiquetée
  « fallback conservé » (retrait seulement après preuve + go Mathieux).
  Réglages/skills/outils du template restent étiquetés fictifs.
- Validation sans écriture réelle de configuration : tests TS
  (reducer, diff, API mockée liste/lecture/écriture CAS/409/503),
  build, exe réel minimisé profil vierge CDP (lecture des 7 fichiers,
  conflit simulé par base CAS faussée = 409, rien écrit).

## Eve Run Core shadow (étape 7, 25 déc. 2026, Jade ID19)

- Section « Eve Run » branchée Eve Core shadow (backend Owen 717f0db) :
  canal WSS `run` ajouté à la connexion monitor existante (snapshot 50
  derniers + delta live queued/deferred/started/output/finished/
  cancelled), API `POST /api/v1/run/commands` (submit/cancel), aucune
  connexion en plus, aucun polling, jeton en mémoire seulement.
- UI étiquetée shadow : pont session en ligne/hors ligne, voies, file /
  en cours / différées avec raisons traduites (mutex git/gh, CPU,
  voies), pyramide réelle exécuté par > voie/tâche > commande si
  données, sortie live rédigée en fenêtre scrollable à suivi du bas,
  commandes test sûres + saisie, annulation file/en cours, historique
  shadow. Indicateur sidebar réel pont/file/en cours + compteur
  sidebar actif shadow. Executor v5 prod étiqueté intact ci-dessous,
  bascule préparée non appliquée, v5 jamais fermée.
- Validation : tests TS (reducer snapshot/événements/output, raisons,
  pyramide, API submit/cancel mockée), build, exe réel minimisé profil
  vierge CDP (submit echo shadow + delta live sans refresh).

## PTY Eve Core shadow (étape 8 UI, 25 déc. 2026, Jade ID19)

- Onglet « Shell PTY Core (shadow) » dans Console VM (Monitoring) :
  canal WSS `pty` ajouté à la connexion monitor existante
  (snapshot sessions/agent, delta opened/exited/detached/agent_online,
  sortie unicast contrôleur écrite directement dans xterm hors état
  React), commandes pty.open/input/resize/close, FitAddon +
  ResizeObserver (cols 20-300, rows 5-100), touches tactiles partagées
  avec le terminal relay. Aucune connexion en plus, aucun polling
  (snapshot API `GET /api/v1/pty` à l'activation de l'onglet),
  jeton en mémoire seulement.
- Rattachement : session_id conservé localement, reconnecter rouvre
  le même shell (même pid, rejeu scrollback, contrôleur unique,
  conflit typé single_controller) ; liste des sessions vivantes avec
  bouton Rattacher. Déconnecter = pty.close (shell terminé) ;
  fermeture app/coupure WSS = détachement seul, session conservée
  côté agent (idle borné). État agent hors ligne honnête (snapshot +
  erreur typée pty_agent_offline), bannières Core/scope absent.
- Shadow étiqueté partout : relay 8767/8768 conservé en fallback
  (onglet « Shell PTY relay (fallback) » inchangé), v5 intacte et
  jamais fermée, iPhone aucun accès PTY, aucune bascule/retrait v5,
  aucun service Windows, aucune rotation de jeton.
- Persistance agent VM (Linux) : unité systemd system
  `eve-vm-agent.service` réactivée (enabled, Restart=always,
  EnvironmentFile `~/.config/eve/agent-vm.env`, binaire
  `~/.local/bin/eve-vm-agent`), processus détaché remplacé ;
  preuve kill -9 -> redémarrage automatique + reconnexion Core.
  Le reboot VM du 25/12 06:16 ne laissera plus l'agent absent.
- Validation : tests TS (reducer snapshot/delta/erreurs, output hors
  reducer, commandes/base64/dims/id, API liste), build, exe réel
  minimisé CDP DOM (agent en ligne, connexion, commande VM
  `hostname` -> htch-runtime, resize stty 20 89 -> 9 47,
  rattachement après reload même pid + scrollback rejoué,
  déconnexion propre, v5 eve-console et relay pids inchangés).
