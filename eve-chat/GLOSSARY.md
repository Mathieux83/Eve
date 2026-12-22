# Glossary — Eve Chat / Eve Console

- **Eve Console** : application bureau Windows native (`eve-console-app`) qui montre en direct l'activité d'Eve et de ses sous-agents, intègre le chat et exécute Eve Run. À ne pas confondre avec la **console web** (`eve-console`, service `EveConsoleWeb`) : petit serveur HTTP de statut en lecture seule (page + `/api/status`, port 8766), protégé par le même token.
- **Agent run** : l'exécution d'un sous-agent délégué par Eve (une tâche, un statut, une durée, un dernier progrès).
- **Status snapshot** : photographie JSON de l'état côté Eve (présence, agent runs, tâches), publiée toutes les ~5 s.
- **Eve Run** : exécution visible des commandes PowerShell déposées par l'agent dans `commands.jsonl`, journalisée avec résultat et code de sortie. Exécuteur principal : l'app Eve Console (processus frais par commande, timeout 600 s, 3 voies parallèles par défaut via `eve-run-lanes.txt`, `lanes=3` borné 1 à 8, `single_queue=true` pour le séquentiel) ; repli manuel : le terminal legacy `eve-run.ps1` (état conservé, sans timeout, séquentiel). Un seul des deux prend chaque commande (claim anti-doublon).
- **Presence** : fait qu'Eve (bridge) et/ou le client chat soient connectés au serveur.
- **Noms d'expéditeur** : `EVE_USER_NAME` (défaut `user`, rôle `client`) et `EVE_AGENT_NAME` (défaut `agent`, rôle `bridge`) ; 1 à 32 caractères ASCII alphanumériques, `-`, `_`, `.`, distincts, jamais `system` (paire invalide = repli runtime sur les défauts, refus côté installeurs), identiques côté PC et côté VM ; le serveur attribue l'expéditeur d'après le rôle authentifié, jamais d'après le contenu déclaré.
- **Token** : secret partagé unique d'authentification (fichier `token.txt` hors dépôt, ou `EVE_CHAT_TOKEN`). Terme unique dans tout le dépôt.
