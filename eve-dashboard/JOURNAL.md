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
