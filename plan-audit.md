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

## Integration audit/migration 25/12 soir (Tim ID6, sous Bob ID1)

Feat HEAD verifie 8e1cdfc propre (audit Carl tour 1). Merges locaux, aucun push : Jade bundle 61144bd = f0a53ed, Sara token console 4df0d00 = e004de3, Milo CI 051e582 = e10364e (conflit unique eve-chat/console/src/lib.rs : logique Sara header/ct_eq conservee contre reformat Milo du code query supprime, fmt crate reapplique, grep token_ok query absent), Adam migration shadow 62ecee9 = 300de00 (conflit plan seul : annotations shadow Adam 5.2/6.3/7.3/8.1 conservees, 8.2 termine feat conserve contre bloque Adam obsolete). HEAD integre 300de00, arbre propre.

Preuves PC sur HEAD integre : 718 tests verts (dashboard 107/107 + build, eve-core 176 = 138 unitaires + 38 integration dont shadow_migration Adam 5/5, eve-chat 57 bench_frame_cost saute comme CI, eve-console-app 329, src-tauri 22 + 4 ignores, eve-pty 27) ; fmt --check et clippy --all-targets -D warnings verts core/chat/console/tauri/pty, bridge fmt vert + clippy cross x86_64-unknown-linux-gnu vert (natif Windows impossible, code unix-only, CI ubuntu) ; scripts Adam send-command-core-shadow 7/7 Git Bash, test-service 35/35, test-etape9 20/20, bascules-manifest -Check exit 0 ; actions CI toutes epinglees SHA complet (5 actions), dependabot weekly actions/cargo/npm.

Should fermes par cette integration : 4 standards fmt/clippy partout, 5 securite legacy token query supprime (header Bearer, ct_eq, query refusee 403, fragment page, tests negatifs), 8 bundle dashboard index 766421 -> 352498 octets servis, chunk Monitoring lazy 354225 octets a la demande. Should 6 partiel : SHA pin + dependabot faits, audit vulnerabilites lockfiles cargo/npm en CI toujours absent (cargo-audit absent du PC, note Milo). Restants inchanges : Must 1 test iPhone reel Mathieux 26/12, Must 2 bascules reelles + etape 9 fenetre UAC supervisee, Should 3 flaky iphone_integration, Should 7 fichiers geants a la bascule, Nice 9.

Deploiement : bundle Jade exige shadow, migration Adam shadow sans code serve. Backup complet eve-core-shadow-backup-20261225-201224-tim-audit-migration (data + exe avant 4D11C997 + exe nouveau CB09D179 + bridge avant 3168D959 + scripts + seed, ACL utilisateur+SYSTEM). Phase1 nouveau core asset index-BBSIR310.js 352498 octets, chunk Monitoring-DImwp3FA.js 354225 servi, health shadow agent VM + pont PC en ligne, iPhone welcome chat:write sans panel/pty 403. Phase2 rollback rejoue ancien core asset index-fTECvomX.js 766421 octets, health OK. Phase3 redeploiement final shadow 2027 pid 28076 bridge pid 3056 session 1 hidden, verify failures=0, QR/token/clients iPhone inchanges, v5 intacte (8765 pid 19940, console pid 8684), service EveCore Stopped/Manual. Console v5 NON redeployee : changements Sara/Milo console merges seulement, redeploiement en fenetre coordonnee Bob/Mathieux (executor Eve Run porte par la console). Aucun merge/push main/tag, aucune suppression v5, branches ticket locales non poussees.

Assainissement (Sara ID33, sous Bob, 25 dec 2026) : 14 hits preexistants signales par Milo traites sur ticket/sara-assainissement-14-hits depuis 8e1cdfc - 5 faux positifs eve-dashboard/src allowlistes ligne exacte epinglee au hash avec justification dans ci.yml (appels de fonction, nom de cle de stockage, aucun litteral secret), 9 hits plans racine rediges en placeholders (ip tailnet, chemin utilisateur Windows, nom personnel). Preuve : scan extrait de ci.yml relance sur le worktree du ticket, 0 hit.
