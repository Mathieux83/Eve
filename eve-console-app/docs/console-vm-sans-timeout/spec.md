# Console VM sans timeout + bouton Arrêter — spec

Décision de l'utilisateur, 22/12/2026 11:32 : « Si une commande est en
court d'exécution il ne faut pas de timeout » + option choisie
« Supprime le timeout et ajoute un bouton Arrêter ».

## Règle
Une commande `eve_command` en cours sur la VM d'Eve n'est jamais
coupée par un timer, quelle que soit sa durée. Seul l'utilisateur
l'arrête, via le bouton Arrêter de l'app. Suppression du timeout
bridge 30 s (T13 §F3b, `PRODUCTION_TIMEOUT`) et de l'échéance
app 35 s (`CONSOLE_TIMEOUT_SECS`).

## Contrat de protocole
- Nouvelle trame app → serveur → bridge :
  `{"type":"eve_command_cancel","id":"<id de la commande>"}`.
- Serveur : rôle Client uniquement ; relais aux bridges
  uniquement si l'id est en attente (`pending_commands`) ET que
  la connexion émettrice est celle qui a émis la commande.
  Id inconnu, déjà terminé ou autre connexion : no-op
  silencieux, aucun relais.
- Bridge : si l'id correspond à la commande en cours (ou en
  file), kill du groupe de processus (`kill_group`, SIGKILL,
  descendants compris, 0 orphelin). Id inconnu/terminé : no-op.
- Accusé = le résultat habituel `eve_command_result` :
  `exit: null`, `error: "arrêtée par l'utilisateur"`, sorties
  partielles plafonnées comme d'habitude, `duration_ms` réel.
  Pas de trame d'accusé séparée.
- Course fin naturelle / annulation : le premier événement
  constaté côté bridge gagne ; si l'annulation est acceptée
  avant la collecte de l'exit, le résultat est « arrêtée ».
- Historique `eve-commands.jsonl` : champ additif `error`
  (null ou message) pour que le badge « Arrêtée » survive au
  rechargement ; anciennes lignes sans `error` restent lisibles.

## Conservé
Exécution sérialisée (mutex, une commande à la fois), stdin
fermé, plafonds stdout 16 Kio / stderr 4 Kio, grâce drain
500 ms après fin du shell, aucun contenu de commande
journalisé (id/exit/durée seulement).

## App
Bouton « Arrêter » visible et actif uniquement pendant
l'exécution ; clic → état « Arrêt en cours… », bouton
désactivé, jusqu'au résultat « Arrêtée ». Affichage du temps
écoulé (plus de compte à rebours). Échec d'envoi de
l'annulation : retour à l'état Running, bouton réactif,
message explicite.

## Acceptation
Commande longue (sleep 60) via le protocole app : toujours en
cours après 35 s, puis Arrêter → processus et descendants
tués (0 orphelin), résultat « arrêtée », commande suivante
normale. Capture app du bouton pendant l'exécution.

## Amendement revue 22/12 (reconnexion)
Les commandes en attente ne sont pas purgées à la déconnexion
de l'app (plafond pending inchangé). Un `eve_command_cancel`
client dont l'id est en attente rebind la connexion suivie sur
la connexion émettrice avant relais : après reconnexion,
Arrêter fonctionne et le résultat repart vers la connexion
vivante. Id inconnu ou déjà terminé : no-op. L'UUID de la
commande fait capacité (un seul utilisateur, tailnet + token).
Côté app, à la déconnexion pendant un arrêt, le bouton Arrêter
redevient actif ; si le résultat est déjà dans l'historique au
rechargement, la console se réconcilie en Done.
