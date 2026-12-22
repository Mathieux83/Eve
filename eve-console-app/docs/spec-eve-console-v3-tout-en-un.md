# Spec — Eve Console bureau v3 tout-en-un (chat + exécuteur intégrés)

## Problem Statement

L'utilisateur suit Eve dans l'app bureau v2, mais pour parler à Eve il doit encore ouvrir le TUI `eve` dans un terminal, et pour que les commandes d'Eve s'exécutent il doit garder le terminal `eve-run` ouvert. Trois surfaces pour un seul flux de travail. Il veut une seule app : suivi, conversation et exécution au même endroit, sans terminal ni navigateur.

## Solution

Eve Console devient tout-en-un. Elle se connecte au serveur de chat existant avec le rôle client de l'utilisateur : il lit et écrit ses messages dans l'app (présence, « Eve écrit… », reconnexion automatique). Elle assume aussi le rôle d'Eve Run : elle exécute les commandes d'Eve selon le contrat existant (`commands.jsonl` → `results\<id>.txt` + `.exit`), avec sortie visible en direct, bouton d'arrêt, et protection anti-doublon si le terminal `eve-run` tourne encore. Eve ne change rien à ses envois ; le serveur de chat n'est pas modifié ; le TUI et `eve-run.ps1` restent disponibles en secours.

## User Stories

1. As the user, I want to write to Eve from the app, so that I no longer need the terminal TUI.
2. As the user, I want Enter to send and Alt+Enter (or Ctrl+J) to insert a newline, so that multi-line messages are natural.
3. As the user, I want pasted multi-line text to stay one message until I send it, so that pasting code or logs works.
4. As the user, I want my message to appear instantly when I send it, so that the chat feels responsive.
5. As the user, I want Eve's replies to appear live in the app, so that the conversation is in one place.
6. As the user, I want to see when Eve is typing, so that I know a reply is coming.
7. As the user, I want to see whether Eve is online and whether the app is connected, so that I know if my message will go through.
8. As the user, I want the chat history loaded when the app opens, so that I resume the conversation where it was.
9. As the user, I want automatic reconnection if the connection drops, so that I never have to restart the app to chat.
10. As the user, I want my draft preserved while disconnected, so that a network hiccup does not eat my text.
11. As the user, I want Eve's commands to execute through the app, so that I no longer need the eve-run terminal open.
12. As the user, I want command output to appear live in the Commands panel, so that I see what runs on my PC as it runs.
13. As the user, I want a stop button for a running command, so that I can interrupt a runaway command.
14. As the user, I want the app to pause its executor if the eve-run terminal is running, so that no command ever executes twice.
15. As the user, I want a clear banner explaining the pause and how to switch, so that I understand which executor is active.
16. As the user, I want a manual executor on/off switch, so that I can take back control at any time.
17. As the user, I want old commands never replayed when the app starts, so that restarting the app is safe.
18. As the user, I want malformed command lines ignored and reported, so that a corrupt journal cannot execute garbage.
19. As the user, I want the v2 tracking (agents, tasks, presence) unchanged, so that the upgrade loses nothing.
20. As the user, I want a documented rollback (close the app executor, relaunch eve-run / eve), so that I can revert in seconds.
21. As Eve, I want send-command.sh and eve-bridge send to keep working unchanged, so that my tooling does not break.
22. As Eve, I want a message sent from the app to arrive in my bridge inbox like a TUI message, so that I answer it the same way.

## Implementation Decisions

- Chat : client WebSocket synchrone en thread dédié (ADR 0002), rôle client via query token, reconnexion backoff, écho local dédupliqué par id, fusion avec l'historique WebSocket et `chat.jsonl`.
- Saisie : zone multiligne egui ; Entrée envoie, Alt+Entrée / Ctrl+J / Maj+Entrée insèrent une ligne ; collage multiligne natif egui ; envoi désactivé hors connexion (brouillon conservé) ; typing throttlé 2 s.
- Exécuteur : thread dédié, polling 300 ms de `commands.jsonl` (mtime + taille), exécution séquentielle (ADR 0004 : PowerShell frais par commande, base64 via stdin, Tee-Object vers `results\<id>.txt`, `.exit` écrit par l'app).
- Anti-doublon : détection du processus `eve-run.ps1` (pause), claim atomique par commande, verrou d'exécution à battement de cœur (ADR 0003). Interrupteur manuel dans l'en-tête.
- Garde-fou : validation stricte des lignes de commande (id sûr, cmd non vide) avant exécution ; lignes invalides ignorées et signalées.
- Modules : `data` étendu (enveloppes WebSocket pures, fusion/déduplication, validation de commande), nouveaux modules `chat_ws` (thread réseau) et `executor` (thread d'exécution + verrou/claim/détection). L'UI rend l'état reçu par canaux mpsc et demande un repaint à chaque événement.
- Le panneau Commandes affiche la sortie en cours (déjà supporté par l'agrégation v2 : extrait conservé sans `.exit`) et le bouton Arrêter pour la commande exécutée par l'app.
- Hook de preuve : variable d'environnement `EVE_CONSOLE_AUTOSEND` — si définie, l'app envoie ce texte une fois connectée (test bout-en-bout sans clic). Aucun effet sinon.
- Aucune modification du serveur de chat ; modification minimale et documentée d'`eve-run.ps1` (battement de cœur `eve-run.alive` + respect du claim partagé, ADR 0003 amendé — nécessité : le lancement par fonction de profil est invisible à la détection CIM). Aucun changement côté Eve.
- Version portée à 0.3.0. Déploiement : exe release copié vers `C:\Users\Public\eve-chat\v2\eve-console-app.exe` (ancien renommé), raccourci bureau inchangé.

## Testing Decisions

- Bon test = comportement observable aux seams publics : « une enveloppe msg produit un message affiché », « une commande valide produit .txt + .exit 0 », « un second claim échoue », « eve-run détecté ⇒ pause ».
- Modules testés : parseurs d'enveloppes, construction du message sortant, fusion/déduplication, validation de commande, claim, verrou (frais/périmé), détection eve-run (parse de liste de processus), contrat d'exécution réel dans un dossier temporaire (sortie, code 0, code d'échec, cwd honoré).
- L'UI egui n'est pas testée unitairement ; vérifiée par build + captures + test bout-en-bout réel : message envoyé depuis l'app reçu par Eve, commande Eve exécutée par l'app avec résultat revenu.
- Prior art : tests unitaires du module `data` v2 (fixtures JSON littérales indépendantes).

## Out of Scope

- Modifier le serveur de chat. (`eve-run.ps1` : seule la modification minimale ci-dessus, sauvegarde `eve-run.ps1.bak-v2`.)
- Session PowerShell persistante entre commandes (ADR 0004).
- Contrôle des sous-agents depuis l'app (lancer/arrêter un worker).
- Historique long, recherche dans le chat, pièces jointes.
- Remplacer le bridge d'Eve (Eve reste côté bridge ; l'app est le client de l'utilisateur).

## Further Notes

- Rollback : fermer l'app (ou désactiver l'exécuteur dans l'en-tête), relancer `eve-run` dans un terminal VS Code et/ou `eve` pour le TUI. L'ancien exe v2 est conservé renommé à côté du nouveau ; l'ancien `eve-run.ps1` est sauvegardé en `eve-run.ps1.bak-v2`.
- Le token de chat est lu depuis `token.txt`, jamais journalisé, affiché ni capturé.
