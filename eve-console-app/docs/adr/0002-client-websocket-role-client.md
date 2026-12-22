# ADR 0002 — Client WebSocket intégré, rôle client, écho local

Date : 2026-12-20. Statut : acceptée (v3 tout-en-un demandée par l'utilisateur).

## Contexte

La v2 est lecture seule : le chat affiché vient de `chat.jsonl`. L'utilisateur veut écrire à Eve depuis l'app et ne plus dépendre du TUI `eve`. Le serveur de chat existant authentifie par l'URL de connexion (`?token=…&role=client|bridge`, 403 sinon), envoie l'historique (100 derniers messages) puis la présence, rediffuse chaque message aux autres pairs mais jamais à l'émetteur, et attribue l'expéditeur d'après le rôle.

## Décision

- L'app se connecte en WebSocket synchrone (crate `tungstenite`, thread dédié, pas de runtime async dans l'UI egui) à `ws://<ip-tailnet-pc>:8765/?token=<lu depuis token.txt>&role=client`. Le token n'est jamais journalisé, affiché ni capturé.
- Reconnexion automatique avec backoff 1 s → 10 s ; état de connexion affiché (connecté / reconnexion).
- Envoi : enveloppe `msg` avec id UUID v4 et ts RFC3339 ; affichage immédiat en écho local ; fusion dédupliquée par `id` avec l'historique WebSocket et les relectures de `chat.jsonl`.
- `typing` envoyé au plus toutes les 2 s pendant la frappe ; « Eve écrit… » affiché 4 s après réception d'un typing d'Eve.
- Présence Eve : enveloppe `presence` en priorité, repli sur la fraîcheur du snapshot (v2) si le WebSocket est coupé.
- Aucune modification du serveur : le protocole existant suffit (vérifié dans ses sources).

## Alternatives écartées

- Écrire directement dans `chat.jsonl` : contournerait le serveur (pas de rediffusion au bridge d'Eve, pas de présence) — rejeté.
- tokio + tokio-tungstenite : runtime async inutile pour un client unique ; le synchrone avec timeout de lecture suffit et garde l'UI simple.

## Conséquences

- Deux clients `client` peuvent coexister (app + TUI) : le serveur compte les présences ; l'utilisateur peut garder le TUI en secours.
- Si le serveur est arrêté, l'app affiche l'historique fichier en lecture et désactive l'envoi jusqu'à reconnexion.
