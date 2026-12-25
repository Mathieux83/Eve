# Glossaire — Eve Console

- **Eve** : l'agente principale (Muse) qui coordonne le travail pour l'utilisateur.
- **Sous-agent (worker)** : agent délégué par Eve pour une responsabilité unique (diagnostic, build, recherche). Son état est publié dans le snapshot.
- **Snapshot de statut** : fichier `status.json` écrit sur le PC de l'utilisateur par le serveur de chat, à partir des enveloppes `status` poussées par le bridge d'Eve (~5 s). Contient agents, tâches, horodatage de génération.
- **Eve Run** : exécuteur de commandes d'Eve sur le PC de l'utilisateur — l'exécuteur intégré de l'app (principal : processus PowerShell frais par commande, timeout 600 s, `results\<id>.meta`) ou le terminal legacy `eve-run.ps1` en repli manuel (état et répertoire conservés, sans timeout ni `.meta`, séquentiel) ; jamais les deux sur la même commande (claim anti-doublon). L'exécuteur intégré tourne en parallèle sur 3 voies par défaut (`eve-run-lanes.txt` du dossier exécuteur : `lanes=3`, borné 1 à 8, `single_queue=true` pour le séquentiel strict). Journal : `commands.jsonl` ; résultats : `results\<id>.txt` + `results\<id>.exit`.
- **Chat** : conversation Eve ↔ l'utilisateur dans Eve Chat v2. Historique : `chat.jsonl`.
- **Présence** : Eve est « en ligne » d'après l'enveloppe `presence` du WebSocket en priorité ; si le WebSocket est coupé, repli sur la fraîcheur du snapshot (généré il y a moins de 30 s), sinon l'âge du dernier snapshot est affiché.
- **Console (Eve Console)** : cette application bureau native (.exe) qui rend visibles présence, agents, tâches, commandes et chat. En v3 elle devient tout-en-un : suivi + chat + exécution. À ne pas confondre avec la **console web** (`eve-console`, service `EveConsoleWeb`) : page HTTP de statut en lecture seule (port 8766), même token.
- **Rôle client** : identité WebSocket de l'utilisateur auprès du serveur de chat (`role=client` dans l'URL de connexion, token en header `Authorization: Bearer`, jamais en query). Le serveur attribue l'expéditeur d'après le rôle, jamais d'après le payload : `EVE_USER_NAME` (défaut `user`) pour `client`, `EVE_AGENT_NAME` (défaut `agent`) pour `bridge` (seul autorisé à publier le snapshot). Les deux noms sont configurables (1 à 32 caractères ASCII alphanumériques, `-`, `_`, `.` ; distincts, jamais `system` ; paire invalide = repli runtime sur les défauts, refus côté installeurs) et doivent être identiques côté PC et côté VM.
- **Écho local** : affichage immédiat d'un message envoyé par l'app, sans attendre le serveur — le serveur ne renvoie jamais un message à son émetteur. La déduplication par `id` empêche les doublons quand l'historique ou le fichier `chat.jsonl` confirment le message.
- **Exécuteur intégré** : rôle Eve Run assumé par l'app bureau : surveillance de `commands.jsonl`, exécution PowerShell, écriture de `results\<id>.txt` + `results\<id>.exit` selon le contrat existant.
- **Claim** : fichier `results\<id>.claim` créé atomiquement (create_new) avant l'exécution d'une commande ; garantit qu'une commande n'est exécutée qu'une fois, entre instances de l'app comme face au terminal `eve-run` (qui le respecte aussi).
- **Verrou d'exécution** : fichier `executor.lock` (pid + battement de cœur par mtime) qui désigne l'instance de l'app propriétaire de l'exécuteur ; un verrou périmé (mtime > 15 s) peut être repris atomiquement.
- **Pause anti-doublon** : état où l'exécuteur intégré se met en pause parce que le terminal `eve-run.ps1` est détecté (battement `eve-run.alive` frais ou processus CIM) ; il reprend dès que ce terminal se ferme.
- **Commande en attente** : ligne de `commands.jsonl` sans `results\<id>.exit` et sans claim, pas encore exécutée.

- **Section Sous-Agent X** : regroupement visuel d'un sous-agent dans la Console, numéroté selon l'ordre d'affichage du snapshot ; elle contient sa tâche d'agent, son avancement et ses métadonnées.
- **Tâche d'agent** : responsabilité unique portée par un sous-agent dans le snapshot, distincte des tâches de la checklist.
- **Tâche (checklist)** : item coché ou non coché publié dans le snapshot et suivi par l'utilisateur.
- **Badge de statut** : pastille colorée avec icône qui rend un statut lisible d'un coup d'œil (en cours, terminé, échec, expiré, bloqué, inconnu).
- **Commande expirée** : commande en attente depuis plus de 10 minutes sans résultat ; l'exécuteur l'ignore et la Console la signale en ambre.
- **Session SSH** : exécution SSH directe d'Eve ou d'un worker vers le PC de l'utilisateur, enregistrée dans le snapshot (`kind: "ssh"`) et rendue comme tâche de son Sous-Agent parent ou dans la section « Sessions SSH ».
- **Agent parent** : Sous-Agent au nom duquel une session SSH a été lancée (`parent` dans le snapshot, depuis `$EVE_WORKER_NAME`) ; absent ou inconnu, la session est orpheline.
- **Wrapper eve-ssh** : outillage Eve (`eve-ssh.sh`) qui remplace l'appel SSH direct : il enregistre la session avant lancement, exécute, puis publie statut, code de sortie et durée ; écritures atomiques sous flock, rétention de 20 sessions terminées.
- **Token** : secret partagé unique d'authentification (fichier `token.txt` hors dépôt, ou `EVE_CHAT_TOKEN`). Terme unique dans tout le dépôt.
