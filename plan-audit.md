# Plan d'audit — source unique

> Statut au 25 décembre 2026 (Phil ID 7) : Leonida terminé prouvé (`acae347`, PR #23), Ytap terminé prouvé 23/12 (`dc9aad3`, écart audit ponytail 22/12 signalé), anime-sama incrémental en cours, Eve Console / Liste-Courses / LivePaper / Portfolio à faire. Détail vivant : Eve Core Plans + `~/workspace/plans/plan-audit.md` (VM). Règle : plan à la racine du repo, commit local systématique sur branche de travail.

## Ordre
1. Eve Console complet. 2. Liste-Courses/what2eat. 3. LivePaper. 4. anime-sama incrémental. 5. Portfolio léger.

## Audit complet tour 1 - Eve - 25 dec 2026 (Carl ID8, sous Bob ID1)

HEAD gele audite : be5aa5c, branche feat/mix-tauri-console, worktree mix-tauri-console, arbre propre avant et apres tests. Axes sequentiels (profondeur 2, aucun sous-worker) : baseline, Standards, Spec, Ponytail, securite, tests, UI. Aucune correction dans ce tour. Migration v5 rouge garee (UAC + test iPhone reel) : audit en parallele, plan NON termine.

Baseline tests PC : eve-core 171 verts au rerun complet (1er run : 1 flaky iphone_integration assets_dashboard_exact_match, vert isole puis full vert) ; dashboard 106/106 + build OK (chunk index 767,87 kB, warning >500 kB) ; src-tauri 22 verts, 4 ignores ; eve-pty 27 ; eve-chat 55 (bench_frame_cost saute, cf ci.yml:80) ; eve-console-app 329. Total mesure : 710 tests verts. Non executes ce tour : eve-bridge (Linux, CI ubuntu), scripts vm/windows, bench perf, capture UI visuelle, audit dependances externe (accord run requis).

### Must (cloture du plan, pas correction code de ce tour)
1. Spec : point 5.3 iPhone reel non prouve, en attente scan Mathieux (plan-eve-core-wss-api-2026-12-24.md:381). Fix : geste reel + preuve reliee. Si on saute : plan jamais clos honnetement.
2. Spec : bascules reelles 5.2/6.3/7.3/8.1 + etape 9 service en fenetre supervisee UAC, service EveCore Stopped/Manual, v5 intacte (plan-eve-core-wss-api-2026-12-24.md:425). Fix : fenetre Bob/Mathieux decidee. Si on saute : double stack v5+Core permanente.

### Should
3. Tests : flaky iphone_integration assets au 1er run complet, vert ensuite (precedent plan:381). Fix : isoler la dependance dist/parallelisme du test. Si on saute : CI rouge aleatoire, confiance perdue.
4. Standards : fmt --check rouge eve-console-app, eve-chat, eve-bridge (vert eve-core) ; clippy 14 warnings console, warnings chat ; CI fmt/clippy seulement core/dashboard/pty (.github/workflows/ci.yml:157,180,192). Fix : fmt + clippy -D warnings partout, par composant. Si on saute : derive silencieuse v5/bridge. [Milo ID38 25/12 ticket/milo-audit-ci : fmt applique console/chat/bridge, clippy -D warnings en CI sur les 3, corrections sans comportement, preuves PC fmt --check 3/3, clippy console/chat natif + bridge cross x86_64-linux, tests console 329 chat 55 verts.]
5. Securite legacy : token en query string + comparaison non constante, console statut lecture seule tailnet (eve-chat/console/src/page.html:45,52 ; eve-chat/console/src/lib.rs:166). Fix : header + ct_eq comme eve-core/src/auth.rs:224, ou retrait a la bascule. Si on saute : token dans historique/logs.
6. Securite CI : actions epinglees par tag seulement (ci.yml:24,67,169), aucun audit dependances cargo/npm en CI. Fix : SHA pin + audit lockfiles. Si on saute : supply-chain non surveillee. [Milo ID38 25/12 : 5 actions epinglees SHA complet verifie gh api (checkout v4.4.0, paths-filter v3.0.4, rust-toolchain stable, setup-uv v3.2.4, setup-node v4.4.0), dependabot weekly github-actions/cargo/npm, audit local lockfiles sources crates.io uniquement ; cargo-audit absent du PC, controle vulnerabilites RustSec non prouve.]
7. Ponytail : fichiers geants eve-console-app/src/main.rs 6553 l., ui_logic.rs 4961, executor.rs 4940, eve-core/src/transport.rs 3943, eve-bridge/src/info.rs 3900. Fix : decoupage par job a la bascule, pas avant. Si on saute : revue et merge de plus en plus chers.

### Nice
8. UI/perf : bundle dashboard 767,87 kB gzip 214,80 (build PC), a alleger pour iPhone (manualChunks/lazy PTY). Positif UI : aria partout, focus-visible styles.css:103, outline compense focus-within styles.css:331,1285.
9. Ponytail : GetSystemTimes duplique executor.rs:535, monitor_pc.rs:275, run_executor.rs:679 ; stacks v5+Core paralleles volontaires jusqu'a bascule, suppression apres preuve seulement.
10. Positifs verifies : refus bind 0.0.0.0 eve-core/src/config.rs:218, token hash + ct_eq auth.rs:224, CORS allowlist transport.rs:1895, bornes trames eve-chat/server/src/main.rs:87, CSP stricte tauri.conf.json, scan assainissement CI, aucun TODO/FIXME/shortcut hors PoC.md exclu.

Verdict tour 1 : code sain et teste (710 verts), aucun Must code nouveau ; cloture bloquee par les gestes reels UAC/iPhone, pas par le code. Prochain tour : corrections Should 3-6 sur go, re-audit incremental apres bascule.
