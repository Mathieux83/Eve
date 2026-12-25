# Scripts VM

Scripts qui tournent sur la machine virtuelle (Linux) d'Eve pour piloter le
PC Windows cible : sessions SSH enregistrées, envoi de commandes à
l'exécuteur Eve Run et inscription des sous-agents dans le snapshot de
statut lu par Eve Console.

Aucun défaut personnel : la cible SSH et le dossier runtime distant sont
obligatoires et fournis par l'environnement. Les exemples ci-dessous
utilisent des valeurs fictives.

## Scripts

- `eve-ssh.sh "commande PowerShell"` — SSH direct vers le PC cible. La
  session est enregistrée dans `status-source.json` avant lancement
  (`kind=ssh`, statut `running`), puis clôturée (`done`/`failed`, code de
  sortie propagé, durée). Résumé et commande sont expurgés des secrets et
  des identifiants de machine (adresses `100.x`, dossiers utilisateur
  Windows/Linux) avant écriture. Si l'enregistrement initial échoue, la
  session n'est pas lancée.
- `send-command.sh [--lane <worker>] [--tag <tag>]... [--git <repo>]
  [--heavy] [--net] [--] "commande" [cwd]` — dépose la commande dans
  `commands.jsonl` du dossier runtime distant (exécuteur Eve Run) et
  attend le résultat (`results\<id>.txt` / `.exit`). Sortie acceptée
  après deux lectures identiques ; `124` = timeout.
  `EVE_SEND_TIMEOUT` est le budget total : chaque opération SSH
  (append, poll, lecture `.txt`) et chaque attente sont bornées
  par le temps restant avant le deadline global via `timeout`
  (coreutils, requis sur la VM Linux) — un réseau qui pend après
  l'append rend `124` au deadline au lieu de bloquer, et un
  `EVE_SEND_POLL` énorme ne prolonge pas l'attente.
  `EVE_SEND_PRINT_PAYLOAD=1` imprime le JSON sans rien envoyer (tests).
- `status-agent.sh upsert|set-status ...` — inscrit ou met à jour un
  sous-agent (non-SSH) dans `status-source.json`, même `flock` et même
  écriture atomique que `eve-ssh.sh`. Options dupliquées refusées ;
  `--started-at` validé au format ISO 8601 avec offset (fraction et
  `Z` acceptés).
- `connect-proxy.py <hôte> <port>` — shim `ProxyCommand` SSH : tunnel
  HTTP CONNECT via le proxy désigné par `HTTPS_PROXY` (hôte et
  identifiants éventuels), port `EVE_PROXY_PORT` (défaut `3130`, même
  variable que le bridge ; l'ancien nom `EVE_CONNECT_PROXY_PORT` reste
  accepté en repli, une valeur vide vaut absence). Le port cible est
  validé (1-65535), l'en-tête de réponse CONNECT est borné à
  8192 octets avec une deadline totale de 30 s, et le timeout est
  levé une fois le tunnel établi.

Le pré-contrôle de fusion à blanc (outil de développement
optionnel, non requis pour installer ni exploiter Eve) vit dans
[`../dev/merge-dry-run.sh`](../dev/merge-dry-run.sh) ; il appelle
`eve-ssh.sh` (chemin relatif au dépôt, ou `EVE_SSH_WRAPPER`) et hérite de
`EVE_SSH_TARGET`.

## Variables d'environnement

| Variable | Défaut | Rôle |
|---|---|---|
| `EVE_SSH_TARGET` | — (obligatoire) | Cible SSH `utilisateur@hôte` (`eve-ssh.sh`, `send-command.sh`) |
| `EVE_REMOTE_DIR` | — (obligatoire) | Dossier runtime Eve Run sur le PC cible (`commands.jsonl`, `results\`) |
| `EVE_STATE_DIR` | `$HOME/.local/state/eve` | Dossier d'état local (VM) |
| `EVE_STATUS_SOURCE` | `$EVE_STATE_DIR/status-source.json` | Snapshot de statut |
| `EVE_SSH_KEY` | `$HOME/.ssh/id_ed25519` | Clé privée SSH |
| `EVE_CONNECT_PROXY` | `connect-proxy.py` voisin | Shim `ProxyCommand` ; valeur vide explicite = SSH direct |
| `EVE_ENV_FILE` | `$HOME/.config/eve/eve.env` | Fichier de config chargé par `eve-ssh.sh`/`send-command.sh` seulement si les variables obligatoires sont absentes ; valeur vide = chargeur désactivé |
| `EVE_PROXY_PORT` | `3130` | Port du proxy tunnel (`connect-proxy.py`, bridge) ; repli : `EVE_CONNECT_PROXY_PORT` |
| `EVE_WORKER_NAME` | — | Sous-agent parent affiché pour la session SSH |
| `EVE_SSH_WORKTREE` / `EVE_SSH_BRANCH` | extrait du `cd` / — | Puces d'affichage de la session |
| `EVE_SSH_MACHINE` | hôte de la cible (`pc-cible` si IP) | Machine cible affichée |
| `EVE_SEND_TIMEOUT` / `EVE_SEND_POLL` | `600` / `3` | Budget total d'attente Eve Run, append/polls/lectures bornés (secondes, entiers positifs, poll ≥ 1) |
| `EVE_TIMEZONE` | fuseau local | Fuseau de `generated_at` (`status-agent.sh`) |
| `EVE_SSH_WRAPPER` | `../vm/eve-ssh.sh` | Wrapper SSH de `merge-dry-run.sh` |
| `MERGE_DRY_RUN_STATE` | `$EVE_STATE_DIR/merge-dry-run-state.json` | État du dernier essai de fusion |

## Exemple

```bash
export EVE_SSH_TARGET="utilisateur@pc-exemple"
export EVE_REMOTE_DIR='C:\Users\Public\eve-chat'

scripts/vm/eve-ssh.sh "hostname"
EVE_WORKER_NAME="Worker X" scripts/vm/eve-ssh.sh "git status"
scripts/vm/send-command.sh --lane worker-x --git Eve "cargo test"
scripts/vm/status-agent.sh set-status --name "Worker X" --status done
```

## Tests

```bash
# Aucun envoi réel (payload imprimé, stub ssh, faux ssh en PATH) :
scripts/vm/tests/tests-send-command.sh
scripts/vm/tests/tests-status-agent.sh
scripts/vm/tests/tests-scan-assainissement.sh
scripts/vm/tests/tests-eve-ssh-mock.sh
python3 -m unittest discover -s scripts/vm/tests -p 'test_*.py'

# Sessions réelles vers le PC cible (EVE_SSH_TARGET obligatoire,
# fichier de statut temporaire ; sémantique PowerShell des codes) :
EVE_SSH_TARGET="utilisateur@pc-exemple" scripts/vm/tests/tests-eve-ssh.sh
```

Installation complète (PC, services, VM, Tailscale) : [guide d'installation public](../../docs/installation.md).
