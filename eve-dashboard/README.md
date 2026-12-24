# Eve Dashboard — prototype Tauri v2

Transposition du dashboard Mix (template `eve\Eve`, Vite React TS) dans un
exe Tauri v2, étape Prototype du plan du 24 décembre 2026
(points 1.1 shell + 1.2 seam et Sous-Agents réel).

- Frontend : template Mix copié tel quel (`src/`, `index.html`, `public/`).
  Seul écart : le script anti-flash d'`index.html` est externalisé en
  `public/theme-init.js` pour la CSP stricte (`script-src 'self'`), et le
  titre devient « Eve Dashboard ».
- Seam : `src/lib/eve-client.ts` — interface `EveClient`, adapter mock
  (données du template) et adapter Tauri IPC, détection `__TAURI_INTERNALS__`.
- Réel au prototype : Sous-Agents uniquement. La commande Rust
  `get_agents` lit en lecture seule le `status.json` consommé par Eve
  Console v5 (résolution identique : `EVE_DATA_DIR`, sinon
  `C:\ProgramData\Eve\data\status.json` s'il existe, sinon
  `C:\Users\Public\eve-chat\status.json` / `EVE_CHAT_DIR`).
  Rafraîchissement frontend toutes les 2 s. Fichier absent/illisible :
  repli mock étiqueté avec la cause, jamais de faux réel.
- Autres sections (Eve Run, Monitoring, Plans, Panneau, chat) : mock du
  template derrière le seam, étiquetage fictif existant conservé.
  Le Shell PTY du template garde son relay local `ws://127.0.0.1:8767`
  (seule connexion loopback autorisée par la CSP ; aucun contenu distant).
- Sécurité : CSP stricte, capabilities minimales (`core:default`),
  aucun plugin shell/fs/http, aucun token côté frontend.

## Commandes

```powershell
npm install
npm test            # mapping statut réel -> Agent (node --test)
npm run build       # tsc + vite build
cargo test --manifest-path src-tauri/Cargo.toml
npx tauri build --no-bundle   # exe portable seul, sans installeur
```

Exe produit : `src-tauri/target/release/eve-dashboard.exe`, copié en
portable dans `eve\Eve Dashboard\Eve Dashboard.exe` (non-signé, coexiste
avec la v5). Voir `JOURNAL.md` pour les installations.
