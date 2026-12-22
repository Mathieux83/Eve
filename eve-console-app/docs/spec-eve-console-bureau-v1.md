# Spec — Eve Console bureau v1 (.exe natif)

## Problem Statement

L'utilisateur ne voit pas ce qu'Eve et ses sous-agents font : le travail délégué se déroule sans interface visible sur son PC. La console web v1 ne lui convient pas : il veut une vraie application bureau Windows, façon T3 Code, uniquement pour Eve et ses sous-agents — pas dans le navigateur, pas dans le terminal.

## Solution

Une application bureau native Windows (un seul .exe, Rust + egui/eframe), sombre et soignée, qui affiche en continu : la présence d'Eve, ses sous-agents (tâche, statut, durée, progrès), les tâches en cours/terminées, les commandes Eve Run récentes avec leurs résultats, et les derniers messages du chat. Données lues en local sur son PC, rafraîchissement automatique.

## User Stories

1. As the user, I want to open a desktop app from a shortcut, so that I can see Eve's work without a browser or terminal.
2. As the user, I want to see whether Eve is online and how fresh the data is, so that I know if what I see is current.
3. As the user, I want to see each sub-agent with its task, status, elapsed time and latest progress, so that I know who does what and why.
4. As the user, I want running agents visually distinct from done/failed ones, so that I can scan status at a glance.
5. As the user, I want the task list with done/pending state, so that I see what remains.
6. As the user, I want recent Eve Run commands with success/failure and result excerpt, so that I see what ran on my PC.
7. As the user, I want the recent chat messages, so that I can follow the conversation in the same window.
8. As the user, I want the view to refresh automatically, so that I never have to reload manually.
9. As the user, I want relative timestamps (il y a 2 min), so that times are readable at a glance.
10. As the user, I want a clear message when a data source is missing or stale, so that an empty panel is explained, not silent.
11. As the user, I want the app to keep working if the web console is down, so that local files remain the source of truth.
12. As the user, I want a dark, polished window that resizes cleanly, so that it feels like a real product.

## Implementation Decisions

- Rust + egui/eframe, fenêtre native Windows, binaire unique `eve-console-app.exe`, aucun WebView (ADR 0001).
- Module de données pur et testable : parseurs du snapshot de statut, du journal de commandes (+ fichiers résultats), de l'historique du chat ; formateur de durées relatives. L'UI ne fait que rendre l'état produit par ce module.
- Sources locales primaires : snapshot `status.json`, `commands.jsonl` + `results\`, `chat.jsonl` sous `C:\Users\Public\eve-chat\`. Repli : API locale port 8766 si un fichier manque (token lu depuis le fichier token local, jamais journalisé ni affiché).
- Rafraîchissement : polling 1 s des horodatages de modification ; relecture seulement si changement ; repeinture demandée à chaque changement d'état.
- Présence : « en ligne » si le snapshot a moins de 30 s ; sinon âge du snapshot affiché en avertissement.
- Robustesse : toute source absente/illisible produit un état explicite dans son panneau, jamais un crash ; lignes JSON invalides ignorées individuellement.
- Déploiement : exe release copié vers `C:\Users\Public\eve-chat\v2\`, raccourci « Eve Console » sur le bureau. Aucun remote git ; commits locaux par ticket.

## Testing Decisions

- Bon test = comportement observable aux seams publics du module de données : « un snapshot valide produit N agents avec statuts », « une commande sans fichier résultat est en cours », « un horodatage vieux de 90 s s'affiche il y a 1 min ».
- Modules testés : parseurs (statut, commandes, chat), présence/fraîcheur, durées relatives, agrégation commande+résultat.
- L'UI egui n'est pas testée unitairement ; elle est vérifiée par build + capture d'écran de la fenêtre réelle.
- Prior art : tests unitaires Rust des crates eve-chat-v2 (wrap, cache) — même style, fixtures JSON littérales indépendantes.

## Out of Scope

- Actions de contrôle (lancer/arrêter des agents, envoyer des messages) : lecture seule en v1.
- Historique long, recherche, graphiques.
- Découverte automatique des sous-agents au-delà du snapshot publié par Eve.
- Installateur, mises à jour automatiques, icône personnalisée sophistiquée.

## Further Notes

- Le snapshot est « Eve-reported » : Eve maintient `status-source.json`, le bridge pousse, le serveur persiste `status.json`. L'app affiche l'âge du snapshot pour rester honnête.
- La console web v1 reste en ligne ; l'app bureau est le produit demandé, la web devient secondaire.

## Addendum v2 (2026-12-20, retour de l'utilisateur après premier lancement)

### UI moderne

- Thème sombre soigné : fond profond, panneaux légèrement relevés, accent unique.
- Cartes agents/commandes : coins arrondis, ombre douce, bordure subtile, survol réactif.
- Pastilles de statut colorées (en cours / terminé / échoué / bloqué) avec point dessiné.
- Agents en cours : indicateur d'activité animé (point pulsant + barre d'activité).
- En-tête : présence d'Eve, horloge locale, âge des données.
- Hiérarchie typographique : titres de panneaux nets, métadonnées atténuées, espacements généreux.

### Temps réel

Choix documenté : **watcher de fichiers `notify`** plutôt que WebSocket observateur.

- Le serveur de chat persiste chaque poussée de statut dans `status.json` et chaque message/commande dans ses journaux : les fichiers sont la source de vérité locale.
- Un watcher `notify` sur `status.json`, `commands.jsonl`, `chat.jsonl` et le dossier `results\` déclenche relecture + repeinture immédiates (sous la seconde).
- Un client WebSocket observateur risquerait de perturber la présence d'Eve (le serveur suit les rôles connectés) pour un gain nul : le serveur écrit les fichiers au même moment.
- Repli : si le watcher échoue à démarrer, polling 1 s (comportement v1) ; l'horloge et les durées vivent via repeinture 1 s, l'animation via repeinture rapide quand un agent tourne.
- Plancher de fraîcheur des agents : cadence de poussée du bridge (~5 s), affichée honnêtement via l'âge du snapshot.

