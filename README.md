# Eve

Monorepo de l'infrastructure personnelle d'Eve, l'assistante de son utilisateur. Il regroupe les applications qui rendent son travail visible et pilotable depuis le PC Windows de l'utilisateur : supervision des sous-agents, chat terminal, exécution de commandes et accès contrôlé à la machine virtuelle d'Eve.

Ce dépôt est une infrastructure personnelle, pas un produit supporté : le [guide d'installation public](docs/installation.md) permet néanmoins à un tiers de reproduire l'installation complète (PC, services, VM Muse, Tailscale). Les données d'exécution, les journaux et le token d'authentification restent hors du dépôt.

## Applications

- [Eve Console](eve-console-app/README.md) — application bureau Windows native (Rust + egui) pour suivre Eve et ses sous-agents, discuter avec Eve, exécuter Eve Run, monitorer la VM d'Eve et administrer son panneau de configuration.
- [Eve Chat](eve-chat/README.md) — système de chat terminal et relais WebSocket : serveur sur le PC, client TUI, protocole partagé et petit serveur HTTP de statut en lecture seule.
- [Guide d'installation public](docs/installation.md) - installation complète pour un tiers : PC Windows, services, VM Muse, connexion Tailscale, sécurité, dépannage. Modèle de configuration : [docs/config.example.env](docs/config.example.env).
- [eve-bridge](eve-bridge/README.md) - daemon Linux côté VM Muse (chat, statut, console VM).
- [Scripts VM](scripts/vm/README.md) et [scripts Windows](scripts/windows/README.md) - accès SSH enregistré, Eve Run, installation des services et de l'app.

## Arborescence

```text
Eve/
├── .github/workflows/ci.yml   # CI filtrée par chemin + assainissement
├── docs/                      # guide d'installation public + config exemple
├── eve-console-app/           # application bureau Eve Console 0.5.0
│   ├── src/                   # code Rust de l'app
│   ├── docs/                  # specs, ADR et tickets UI v5
│   ├── GLOSSARY.md            # vocabulaire du projet
│   └── README.md
├── eve-chat/                  # workspace Cargo Eve Chat
│   ├── common/                # protocole partagé
│   ├── server/                # serveur WebSocket
│   ├── client/                # client TUI ratatui
│   ├── console/               # statut HTTP minimal en lecture seule
│   ├── docs/                  # ADR et spec historique
│   ├── GLOSSARY.md
│   └── README.md
├── eve-bridge/                # daemon Linux côté VM (chat, statut, console VM)
├── scripts/
│   ├── vm/                    # eve-ssh, send-command, status-agent, proxy
│   ├── windows/               # installation services/app, eve-run legacy
│   └── dev/                   # merge-dry-run (outil dev optionnel)
└── README.md
```

## Prérequis

- Windows 11 pour l'usage réel des applications PC, compte administrateur pour les services et OpenSSH.
- Rust stable, installé avec rustup (aucune version épinglée dans le dépôt) ; MSVC Build Tools pour le linker Windows.
- PowerShell 5.1 ou 7 pour les scripts d'installation et Eve Run.
- Tailscale sur le PC et connexion de la VM Muse au tailnet ; OpenSSH Server (`sshd`) sur le PC.
- NSSM 2.24 (téléchargé séparément, non versionné) pour les services Windows.
- Côté VM Linux : bash, git, Rust stable, Python 3, client SSH, `flock`.
- Pour l'usage complet : le dossier runtime local d'Eve Chat et l'accès réseau privé entre le PC et la VM d'Eve. Les tests unitaires n'ont pas besoin du runtime de production. Détail complet : [guide d'installation](docs/installation.md).

## Build et tests rapides

Depuis la racine du monorepo, en PowerShell :

```powershell
# Eve Console
cargo test --manifest-path eve-console-app/Cargo.toml
cargo build --release --manifest-path eve-console-app/Cargo.toml

# Eve Chat
cargo test --manifest-path eve-chat/Cargo.toml
cargo build --release --manifest-path eve-chat/Cargo.toml
```

Côté VM Linux :

```sh
# eve-bridge
cargo test --manifest-path eve-bridge/Cargo.toml
cargo build --release --manifest-path eve-bridge/Cargo.toml

# Scripts VM (aucun envoi réel : payload imprimé, stub ssh)
scripts/vm/tests/tests-send-command.sh
shellcheck scripts/vm/*.sh scripts/dev/*.sh scripts/vm/tests/*.sh
```

Le test `bench_frame_cost` du client Eve Chat est un bench de performance sensible à la charge machine ; il est `#[ignore]` par défaut, la CI le lance en release (frame ~0,26 ms, budget 4 ms), et il se lance localement, PC au calme, avec `cargo test --manifest-path eve-chat/Cargo.toml -p eve-chat bench_frame_cost -- --ignored --nocapture`.

## Intégration continue

Le workflow [`.github/workflows/ci.yml`](.github/workflows/ci.yml) se déclenche sur push vers `main`, sur pull request et manuellement. Un premier job détecte les chemins modifiés, puis lance seulement les jobs utiles :

- `eve-console` : tests Rust d'Eve Console sur Windows, avec le fuseau Europe/Paris pour les tests d'horodatage. Déclenché aussi par un changement sous `eve-chat/common/**` (protocole partagé).
- `eve-chat` : tests du workspace Eve Chat sur Windows, hors bench de performance.
- `eve-bridge` : tests Rust du bridge sur Linux. Déclenché aussi par un changement sous `eve-chat/common/**`.
- `python` : Ruff, uniquement si un fichier Python change.
- `vm-scripts` : ShellCheck (scripts et tests) et suites mockées des scripts VM.
- `windows-scripts` : parsing PowerShell (AST, sans exécution) et exécution des tests Windows des scripts d'installation (`scripts/windows/test-install-scripts.ps1`).
- `assainissement` : à **tout** changement, scan de tout l'arbre versionné (`git ls-files`) sur motifs de forme — IP tailnet hors fixtures fictives allowlistées (allowlist épinglée au fichier, à la ligne et au hash du contenu de la ligne), chemins utilisateur Windows/Linux, identifiants machine/compte connus en empreintes, formes de secrets connues, y compris les noms de variables de secret à suffixe multi-segments.

Limites assumées du scan : il ne couvre pas l'historique git, ne reconnaît pas un secret sous une forme inconnue et ne juge pas un blob base64/opaque — tout ajout de ce type exige une revue humaine explicite avant merge. Un scan vert n'est pas une preuve d'absence de secret.

La CI est un filet de sécurité. Pour les comportements liés au PC, à la VM ou à l'interface, la vérification sur la machine de l'utilisateur reste l'arbitre.

## Conventions du dépôt

- Une branche par ticket ou par sujet, puis une pull request.
- Les merges vers `main` sont confirmés explicitement par le mainteneur du dépôt.
- Les tests concernés doivent être verts avant merge.
- Pour l'interface d'Eve Console, un diagnostic UI est relancé aux merges de vague et avant un merge vers `main`.
- Les specs et tickets de la v5 vivent dans [`eve-console-app/docs/ui-v5/`](eve-console-app/docs/ui-v5/spec.md).
- Aucun secret, token, journal d'exécution ou fichier runtime ne doit être commité ; le `.gitignore` racine bloque les motifs sensibles connus et le job CI `assainissement` scanne tout l'arbre versionné. Tout blob base64/opaque ajouté passe en revue humaine explicite (la CI ne sait pas le juger).

## Données runtime

Les applications partagent un dossier runtime local sur le PC, hors dépôt. Il contient notamment l'historique du chat, les snapshots JSON de statut, les commandes Eve Run et leurs résultats. Le token d'authentification du chat est lu depuis ce runtime ou depuis l'environnement du processus ; sa valeur ne doit jamais apparaître dans le code, la documentation ou les journaux versionnés.

## Versions

- Eve Console : `0.5.0` (`eve-console-app/Cargo.toml`).
- Eve Chat : crates du workspace en `0.1.0` (`eve-chat/Cargo.toml` et crates membres).
- eve-bridge : `0.1.0` (`eve-bridge/Cargo.toml`).

## Où s'installe quoi

Session, services, données partagées sur ta machine : [INFO.md](INFO.md).

## Licence

Ce dépôt est publié sous licence MIT : tu peux reprendre, modifier et redistribuer le code, y compris dans un projet à toi, en conservant l'avis de copyright et le texte de la licence. Texte complet : [LICENSE](LICENSE).
