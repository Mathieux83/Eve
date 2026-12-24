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