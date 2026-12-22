# T14 — Intégration finale 0.5.0, déploiement, acceptation

Branche : `integration/ui-v5` (pas de branche ticket : intégration).

## Objectif

Fermer le chantier : revue finale, diagnostic UI final, merge vers `main`,
version 0.5.0, déploiement bridge + serveur + app avec backups datés,
acceptation complète et hygiène SSH.

## Diagnostic / Fonction

Clôture du chantier v5 (brief 03:03 : diagnostic UI à chaque merge ;
autonomie locale Eve Console). Spec : « Déploiement et acceptation ».

## Fichiers

- `Cargo.toml` (version 0.4.0 → 0.5.0), `Cargo.lock` (régénéré)
- `README.md` si la version y est mentionnée (vérifier, sinon intact)
- Aucun code applicatif nouveau (correctifs de revue uniquement, chacun
  avec son test)

## Bloqué par / Bloque

- Bloqué par : T01–T13 mergés dans `integration/ui-v5`, diagnostics de
  merge verts.
- Bloque : rien (fin de chantier).

## Tests d'abord

Aucun test nouveau hors correctifs de revue. Exigences de suite :

- `cargo test` app : 67 tests v4 + tests v5, tous verts.
- `cargo test` common + serveur (`eve-chat-v2`) verts.
- `cargo test` bridge verts.
- Smoke bout en bout : commande Eve Run réelle (contrat inchangé), message
  chat aller-retour, `echo` VM, édition marqueur `TOOLS.md` aller-retour,
  jauges système vivantes.

## Critères d'acceptation

- Revue deux axes finale PASS/PASS sur le diff complet `main...integration/ui-v5`.
- Diagnostic UI final : capture fraîche + grille ui-review complète
  (M1–M5, S1–S15, N1–N7 re-vérifiés point par point, F1/F2/F3 inclus),
  re-mesure contrastes/focus, tab-through complet. Zéro Must.
- Merge `integration/ui-v5` → `main` effectué (repo local, portes vertes).
- Ordre de déploiement respecté : bridge VM (build release + redémarrage
  daemon) → serveur PC (build + redémarrage tâche `EveChatServer`) → app
  (build release, exe déployé localisé, copie
  `eve-console-app.exe.bak-YYYYMMDD-HHmm`, remplacement, relance).
- Captures d'acceptation : Activité, Eve/Système, Eve/Configuration,
  Eve/Console VM, 820×520, reduced-motion.
- Hygiène SSH : aucun orphelin `cmd/powershell`, aucun `CloseWait` ancien
  (procédure AGENTS.md) ; worktrees/branches tickets nettoyés.
- Rapport final à l'utilisateur : ce qui a changé, preuves, backups, rollback
  possible (exe `.bak` + revert du merge).

## Preuves attendues

- Sorties `cargo test` des 4 suites, hash du merge `main`, chemins des
  backups, captures d'acceptation, sortie du contrôle d'hygiène SSH.
