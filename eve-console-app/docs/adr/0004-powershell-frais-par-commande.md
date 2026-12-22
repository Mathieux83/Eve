# ADR 0004 — Un processus PowerShell frais par commande

Date : 2026-12-20. Statut : acceptée (v3 tout-en-un).

## Contexte

`eve-run.ps1` exécute dans une session PowerShell persistante : le répertoire courant et les variables survivent d'une commande à l'autre. L'exécuteur intégré doit reproduire le contrat observable (sortie dans `results\<id>.txt`, code dans `results\<id>.exit`, cwd honoré) sans hériter d'un état de session fragile.

## Décision

- Un processus `powershell.exe -NoProfile` frais par commande, fenêtre masquée (`CREATE_NO_WINDOW`), script transmis par stdin avec la commande et le cwd encodés en base64 (aucun souci de quoting).
- Le script reproduit la sémantique d'`eve-run.ps1` : `Set-Location` si cwd, `Invoke-Expression $cmd 2>&1 | Tee-Object results\<id>.txt` (sortie progressive, visible en direct dans le panneau), code = `$LASTEXITCODE` ou 0 si nul, erreur → append + code 1. L'app écrit le `.exit` d'après le code du processus, donc même un crash de PowerShell produit un `.exit`.
- Pas de timeout (comme `eve-run.ps1`) ; bouton « Arrêter » dans le panneau : tue le processus, `.exit` = 130, sortie conservée.
- Exécution strictement séquentielle, une commande à la fois, dans l'ordre du journal.

## Différence assumée

L'état de session ne persiste pas entre commandes (variables, fonctions, cwd implicite). L'usage réel d'Eve est sans état : chaque commande porte son cwd ou son `Set-Location`. Si un besoin d'état apparaissait, un hôte PowerShell persistant supervisé serait l'évolution (documentée, non implémentée).

## Conséquences

- Isolation : une commande qui casse PowerShell ne casse pas l'exécuteur.
- Le contrat `send-command.sh` est inchangé : mêmes fichiers, mêmes codes.

## Amendement 2026-12-20 (revue 2 axes)

- Sortie écrite en UTF-8 explicite ligne par ligne plutôt que `Tee-Object` : en PowerShell 5.1, `Tee-Object` écrit en UTF-16, illisible en UTF-8 strict (UI de l'app, lecteurs). Les chaînes (sortie native) passent telles quelles ; les objets sont formatés en `Out-String -Width 1000`.
- Le flux information (6, `Write-Host`) est fusionné (`6>&1`) : l'app n'a pas de terminal pour le montrer, contrairement à `eve-run.ps1`.
- Sémantique cwd miroir d'`eve-run.ps1` : `Set-Location` sans `-ErrorAction Stop` — un cwd invalide n'empêche pas l'exécution.
- Arrêt : `taskkill /T /F` tue l'arbre de processus de la commande (repli `kill` direct), code 130.
- Les contrôles UI et le battement du verrou sont traités pendant l'exécution (tick toutes les 50 ms), pas seulement entre commandes.
