# ADR 0001 — GUI native egui/eframe, données locales, aucun réseau par défaut

Date : 2026-12-20. Statut : acceptée (direction donnée par l'utilisateur).

## Contexte

L'utilisateur veut voir en direct ce qu'Eve et ses sous-agents font, dans une vraie application bureau Windows (.exe), façon T3 Code — explicitement pas une web app, pas un terminal. Toutes les données utiles existent déjà en fichiers locaux sur son PC (snapshot de statut, journal Eve Run, historique du chat), écrits par les services Eve Chat v2.

## Décision

- Rust + egui/eframe : fenêtre native Windows, un seul .exe, aucune WebView, aucun navigateur.
- Lecture directe des fichiers locaux ; surveillance par horodatage de modification (polling 1 s) plutôt que watcher OS (plus simple, suffisant à cette échelle).
- Repli réseau uniquement si un fichier local manque : API locale de la console web (port 8766, token lu depuis le fichier token local, jamais journalisé).
- Lecture seule : l'app n'écrit jamais dans les fichiers d'Eve Chat ; aucune action de contrôle en v1.

## Alternatives écartées

- Tauri/WebView : réintroduit une surface web, contraire à la demande.
- Extension de la console web existante : rejetée par l'utilisateur (« je veux pas de l'app dans le browser »).
- Watcher filesystem (notify) : complexité et modes d'échec supérieurs au polling pour 3 fichiers.

## Conséquences

- L'app fonctionne hors-ligne et sans les services web, tant que les fichiers existent.
- La fraîcheur affichée dépend du snapshot (~5 s) ; l'app affiche l'âge des données plutôt que de prétendre au temps réel.
- Un seul binaire à déployer ; raccourci bureau comme point d'entrée.
