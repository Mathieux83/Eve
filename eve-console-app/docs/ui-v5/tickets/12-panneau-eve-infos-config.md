# T12 — F3a : panneau Eve — infos et édition de configuration

Branche : `ticket/t12-panneau-eve` (worktree dédié app ; serveur/bridge
coordonnés comme T10).

## Objectif

Panneau Eve : `eve-info.json` (settings, 7 fichiers de configuration avec
sha256, skills, outils) et édition lecture/écriture des fichiers de
configuration depuis la Console, protégée par conflit sha, backup daté,
écriture atomique et journal.

## Diagnostic / Fonction

F3a (brief 03:03, correction 03:08 : lecture **et écriture**). Spec : « F3a »
et « Protocoles additifs ».

## Fichiers

- Bridge (VM) : `bridge/src/info.rs` (nouveau : génération eve-info,
  écriture allowlistée), `src/main.rs` (tick 30 s, réception
  `eve_file_write`, régénération après écriture)
- Serveur : `common/src/lib.rs` (`EveInfo`, `EveFileWrite`,
  `EveFileWriteResult`), `server/src/main.rs` (ciblage `Fanout` par rôle,
  persistance `eve-info.json`)
- App : `src/data.rs` (`parse_eve_info`, `SourceKind::EveInfo`,
  enveloppes, `WsEvent::EveFileWriteResult`), `src/chat_ws.rs`
  (`ChatCmd::EveFileWrite`), `src/ui_eve.rs` (nouveau : onglets Settings /
  Configuration / Outils & Skills, éditeur, dialogue conflit),
  `src/ui_logic.rs` (machine à états éditeur, recherche occurrences),
  `src/main.rs` (onglets vue Eve, watcher, état éditeurs)
- VM (déploiement) : `~/workspace/eve-chat-v2/eve-settings.json` créé par le
  coordinateur (modèle, timezone, proactivité)

## Bloqué par / Bloque

- Bloqué par : T10 (vue Eve, watcher dossier, `persist_json`).
- Bloque : T13 (bridge/common partagés), T14.

## Tests d'abord (rouges à écrire)

Bridge (répertoire temporaire, jamais les vrais fichiers) :
- `allowlist_path_key_refuse_inconnu` : `path_key` hors énumération →
  `error`, aucune écriture.
- `ecriture_conflit_sha` : base périmée → `conflict` + contenu actuel,
  fichier inchangé.
- `ecriture_refus_vide_et_trop_gros` : vide et > 512 Ko refusés.
- `ecriture_backup_date_atomique_journal` : succès → `.bak-YYYYMMDD-HHmmss`
  présent avec l'ancien contenu, nouveau contenu en place, ligne de journal
  avec sha avant/après.
- `eve_info_schema_complet` : 7 fichiers, sha256 corrects, settings avec
  replis.
- `parse_frontmatter_skill` : nom/description extraits, cas dégradés tolérés.
- `probe_outils_version` : première ligne `--version`, absent omis (sonde
  injectée en test).

Serveur/common :
- `relais_eve_file_write_vers_bridge_seulement` : un client ne reçoit pas
  la requête d'un autre client ; un `eve_file_write` émis par un bridge est
  ignoré.
- `enveloppes_eve_info_roundtrip`.

App :
- `parse_eve_info` : schéma complet + champs absents tolérés.
- `etat_editeur_modifie` : tampon ≠ chargé → modifié ; égal → propre.
- `dialogue_conflit_flux` : transitions `SaveState` (ok/conflit/erreur/
  timeout) et réémission « écraser » avec le nouveau base.
- `recherche_occurrences_editeur` : compte et position suivante.

## Critères d'acceptation

- Allowlist exacte des 7 fichiers ; aucun secret lu/affiché (revue du code
  de génération + grep des chemins dans le diff).
- Aller-retour prouvé : depuis l'app, ajouter une ligne marqueur à
  `TOOLS.md` → contenu VM vérifié + `.bak` daté + ligne de journal ; la
  retirer depuis l'app.
- Conflit prouvé : modifier le fichier côté VM entre chargement et
  sauvegarde → rejet propre affiché, choix Recharger/Écraser fonctionnels.
- `eve-info.json` rafraîchi ≤ 30 s et après chaque écriture ; l'éditeur
  affiche nom du dernier backup et « Pris en compte au prochain échange
  avec Eve ».
- Settings : résumé + boutons Éditer vers le bon fichier ; Outils & Skills :
  inventaire filtrable en lecture.
- Texte éditeur sélectionnable/copiable ; recherche avec compteur.

## Preuves attendues

- `cargo test` verts : app, common, serveur, bridge.
- Captures : onglets Settings/Configuration/Outils & Skills, édition,
  dialogue de conflit, succès avec backup.
- Sorties VM de l'aller-retour (contenu, `.bak`, journal) jointes au rapport.
- Revue deux axes PASS/PASS, merge, diagnostic UI du merge.
