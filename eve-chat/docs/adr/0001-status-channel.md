# ADR 0001 — Canal de publication du status snapshot

## Contexte

Eve Console (sur le PC) doit afficher l'état côté Eve (VM) : agent runs, tâches, présence. Il faut un canal VM → PC toutes les ~5 s.

## Décision

Réutiliser le WebSocket persistant du bridge daemon : nouvel envelope `status` envoyé par le bridge, persisté par eve-chat-server dans `status.json` (écriture atomique tmp + rename) dans le dossier de données partagé. Eve Console lit ce fichier en local.

## Alternatives écartées

- scp périodique : processus externes répétés, plus fragile, latence SSH à chaque cycle.
- Nouveau port/serveur côté VM : surface réseau supplémentaire, alors qu'un canal authentifié existe déjà.

## Conséquences

- Aucune nouvelle dépendance ni nouveau port entrant.
- Le snapshot est « Eve-reported » : la liste des agent runs vient d'un fichier source maintenu par Eve ; le bridge l'enveloppe et le pousse. Si le bridge tombe, le snapshot vieillit et la console l'affiche comme périmé (> 15 s).
