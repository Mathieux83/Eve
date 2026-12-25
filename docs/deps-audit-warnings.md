# Warnings cargo-audit : etat et justifications

Source : run CI 51861324612 (26 dec 2026), job lockfile-audit, 7 Cargo.lock
scannes, 0 vulnerabilite bloquante. Les warnings ci-dessous sont les
warnings allowed (unmaintained) restants apres correction des warnings
lru (unsound) et rustls-pemfile (unmaintained). Aucun ignore dans un
audit.toml : le gate CI reste tel quel, chaque warning reste visible a
chaque run et doit etre reverifie quand un amont publie.

## Corrige

- eve-chat : lru 0.12.5 (unsound RUSTSEC-2026-0002, RUSTSEC-2026-0253,
  Dependabot GHSA-rhfx-m35p-ff5j) via ratatui 0.29.0, contrainte semver
  bloquante (cargo update -p lru : 0 package). Bump parent ratatui
  0.29 -> 0.30.2 et crossterm 0.28 -> 0.29.0 (unification) : lru 0.18.5,
  paste retire de ce lockfile. Cout : lockfile 142 -> 222 packages
  (backends optionnels ratatui 0.30 dans le lock, non compiles).
  Tests eve-chat 64 passes + 1 ignore, clippy -D warnings et fmt verts.
- eve-core : rustls-pemfile 2.2.0 (unmaintained RUSTSEC-2025-0134),
  dependance directe de parse PEM TLS. Retire par le commit 385f610
  (25 dec 2026) : parse via rustls-pki-types 1.16.0 (trait PemObject,
  deja dans le lock), erreurs et fail-closed inchanges, 2 tests de
  regression PEM valide/invalide. Absent du Cargo.lock eve-core ;
  warning disparu au run source ci-dessus.

## Allowed documentes (aucune version corrigee disponible au 25 dec 2026)

Preuve commune : cargo search donne la version du lock comme derniere
publiee et cargo update -p <crate> --dry-run repond 0 package dans
chaque lockfile concerne.

| Crate | Lockfiles | Parent | Risque reel dans notre usage |
|---|---|---|---|
| chrono 0.4.46 (RUSTSEC-2026-0543) | eve-chat, eve-bridge, eve-core, eve-console-app | dependance directe partout | Aucune vulnerabilite connue, maintenance arretee. Horodatage/formatage local, aucune entree non fiable parsee en profondeur. Remplacement = chantier (149 references) : jiff 1.1.1, time 0.3.55 ou fork sad-chrono 0.5.2, decision a prendre. |
| paste 1.0.15 (RUSTSEC-2024-0436) | eve-console-app | metal 0.31.0 <- wgpu-hal/wgpu <- egui-wgpu (feature wgpu optionnelle de eframe, non activee) | Non compile : absent de cargo tree (cible Windows et --target all), present seulement parce que Cargo.lock inclut les dependances optionnelles. Proc-macro de build, aucun runtime. |
| ttf-parser 0.25.1 | eve-console-app | owned_ttf_parser 0.25.3 <- ab_glyph 0.2.33 <- epaint/egui 0.32.3 | Parse les polices embarquees par egui, pas de police non fiable chargee. Sortie possible via bump majeur eframe/egui 0.32 -> 0.38 (chantier UI, effet sur cette chaine non prouve). |
| zbus_names 4.3.5, zvariant 5.15.1, zvariant_derive 5.15.1 | eve-console-app | accesskit_unix/atspi/zbus 5.19.0 <- accesskit_winit <- egui-winit/eframe | Chaine Linux uniquement (accessibilite AT-SPI), non compilee dans le binaire Windows. Crates depreciees fusionnees dans zbus (6.8.0) : sortie via bump majeur eframe/accesskit, meme chantier que ci-dessus. |

## Reverifier

- A chaque run lockfile-audit : un warning qui disparait ou une version
  corrigee publiee declenche la montee ciblee (cargo update -p) + tests
  de la crate.
- Les deux chantiers proposes (chrono, eframe 0.38) restent des
  decisions coordonnateur/Mathieux, pas des montees automatiques.
