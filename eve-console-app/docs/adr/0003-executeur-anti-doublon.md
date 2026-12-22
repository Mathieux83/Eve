# ADR 0003 — Exécuteur intégré : anti-doublon par détection + claim + verrou

Date : 2026-12-20. Statut : acceptée (v3 tout-en-un).

## Contexte

Eve envoie ses commandes dans `commands.jsonl` (une ligne JSON `{id, ts, cmd, cwd?}` par commande) et attend `results\<id>.exit` puis lit `results\<id>.txt`. Aujourd'hui `eve-run.ps1` exécute : il saute les lignes préexistantes à son démarrage, exécute séquentiellement via `Invoke-Expression`, écrit la sortie et le code. Si l'app et `eve-run.ps1` exécutaient en même temps, une commande partirait deux fois. `eve-run.ps1` ne participe à aucun verrou : un verrou seul ne l'arrête pas.

## Décision (trois mécanismes complémentaires)

1. **Détection du terminal Eve Run** : avant chaque exécution et toutes les ~3 s, l'app cherche un processus PowerShell dont la ligne de commande contient `eve-run.ps1` (requête CIM construite pour ne pas se détecter elle-même). Si détecté : pause anti-doublon, bannière explicite, aucune exécution. Dès que le terminal se ferme, l'exécuteur reprend et traite les commandes en attente.
2. **Claim par commande** : création atomique de `results\<id>.claim` avant exécution ; si le claim ou le `.exit` existe, la commande est sautée. Protège contre deux instances de l'app et contre les relectures.
3. **Verrou d'exécution** : `executor.lock` créé en create_new avec pid et mtime rafraîchi toutes les 5 s ; une seconde instance de l'app voit l'exécuteur « détenu par une autre instance » et n'exécute pas. Verrou périmé (> 15 s) reprenable.

- Au démarrage, l'app saute les lignes préexistantes (même contrat que `eve-run.ps1`) : pas de rejeu d'anciennes commandes. Les commandes arrivées pendant une pause anti-doublon restent en attente et sont exécutées à la reprise si `eve-run.ps1` ne les a pas déjà traitées (`.exit` absent).
- Interrupteur manuel dans l'en-tête : l'exécuteur peut être désactivé/réactivé par l'utilisateur.
- Garde-fou de format : seules les lignes JSON valides avec `id` sûr (`[A-Za-z0-9_-]{1,64}`), `cmd` non vide et `cwd` optionnel chaîne sont exécutées ; le reste est ignoré et signalé dans le panneau.

## Alternatives écartées

- Modifier `eve-run.ps1` pour respecter un verrou : fiable mais touche un composant qui marche ; la détection suffit et le rollback reste trivial (relancer le terminal). Documenté comme évolution possible si la détection s'avérait fragile.
- Claim seul : `eve-run.ps1` ignore les claims, la course resterait possible.

## Conséquences

- Bascule app ↔ terminal : fermer le terminal `eve-run` (Ctrl+C) active l'exécuteur de l'app ; relancer `eve-run` le met en pause. Aucun changement côté Eve (`send-command.sh` inchangé).
- Fenêtre de course résiduelle : si `eve-run` démarre pendant qu'une commande de l'app est en cours, `eve-run` saute les lignes préexistantes à son démarrage, donc pas de doublon sur la commande en cours.

## Amendement 2026-12-20 (revue 2 axes + preuve terrain)

La détection CIM seule est aveugle au lancement réel : `eve-run` lancé via la fonction de profil dans le terminal VS Code ne laisse pas `eve-run.ps1` dans la ligne de commande du processus. Nécessité documentée, modification minimale d'`eve-run.ps1` assumée (sauvegarde `eve-run.ps1.bak-v2` à côté) :

- Le script écrit un battement de cœur `eve-run.alive` à chaque tour de boucle (700 ms) ; l'app le lit en priorité (frais < 3 s ⇒ présent), CIM en repli, échec de détection ⇒ présent (fail-closed).
- Le script respecte le claim partagé : il crée `results\<id>.claim` en CreateNew avant d'exécuter et saute la commande si le claim ou le `.exit` existe. Le claim devient la porte atomique commune aux deux exécuteurs.
- Côté app : le battement du verrou continue pendant l'exécution (tick de la boucle d'attente), la reprise d'un verrou périmé est atomique (rename), `Drop` ne supprime que son propre verrou, et désactiver l'exécuteur relâche le verrou.
- Reprise au démarrage : les commandes terminées sont sautées, les commandes en attente non expirées (< 10 min, horizon de `send-command.sh`) sont exécutées, les expirées sont signalées et ignorées, les claims orphelins (propriétaire mort) sont libérés.
