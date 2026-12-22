# Wrapper eve-ssh — sessions SSH visibles dans Eve Console

`eve-ssh.sh` (outillage Eve, `scripts/vm/eve-ssh.sh` du dépôt, côté VM) remplace
l'appel SSH direct vers le PC de l'utilisateur : chaque session est enregistrée dans
`status-source.json` avant lancement, puis mise à jour à la fin. Le bridge pousse le
snapshot toutes les ~5 s ; la Console affiche la session dans la section de son
Sous-Agent parent, ou dans « Sessions SSH » sans parent.

## Usage

```bash
eve-ssh.sh "hostname"
EVE_WORKER_NAME="Worker X" eve-ssh.sh "cargo test"
EVE_SSH_WORKTREE=projet-w1 EVE_SSH_BRANCH=branche-exemple eve-ssh.sh "git status"
```

La commande est du PowerShell, exécutée via `powershell -EncodedCommand` (aucun
souci de quoting). La sortie passe telle quelle ; le code de sortie SSH est propagé.

## Variables

| Variable | Rôle |
|---|---|
| `EVE_WORKER_NAME` | Nom du Sous-Agent parent (`parent` dans le snapshot) |
| `EVE_SSH_WORKTREE` | Worktree affiché en puce (défaut : extrait du `cd`/`Set-Location`) |
| `EVE_SSH_BRANCH` | Branche affichée en puce |
| `EVE_SSH_MACHINE` | Machine cible affichée (défaut : dérivée de la cible) |
| `EVE_STATUS_SOURCE` | Chemin de `status-source.json` (tests) |
| `EVE_SSH_TARGET` | Cible SSH, obligatoire, aucun défaut (`<utilisateur>@<ip-tailnet-pc>`) |

## Contrat d'enregistrement

- Avant lancement : entrée `kind: "ssh"`, statut `running`, `started_at`,
  `command` complète expurgée des secrets sous leurs formes plausibles
  (affectations, flags, en-têtes, cookies, JWT, formes FR… remplacés par
  `•••` — jamais de token/mot de passe/code reconnaissable dans le statut ;
  le résumé affiché dérive de la commande, première ligne tronquée),
  `machine` cible, `parent`/`worktree`/`branch` si connus.
- À la fin : `done` ou `failed`, `exit_code`, `duration_s`.
- Écritures atomiques sous `flock` (fichier temporaire + renommage) : les
  lancements parallèles ne corrompent jamais le JSON.
- Rétention : 20 dernières sessions SSH terminées par heure de départ ; les
  sessions en cours ne sont jamais purgées.
- Si l'enregistrement initial échoue (statut illisible), la session n'est pas
  lancée — jamais d'écrasement silencieux du statut publié.
- Interruption (INT/TERM) : la session est clôturée `failed` code 130.
- Code de sortie propagé : un `exit N` explicite propage N ; une erreur terminante (`throw`, cmdlet `-ErrorAction Stop`) donne 1 ; sinon 0 si la dernière opération réussit, sinon le code du dernier programme natif exécuté s'il a échoué (`$LASTEXITCODE` non nul), sinon 1 (échec cmdlet seul) - pas seulement le 1 de PowerShell.
- La commande stockée est plafonnée à 4000 caractères (borne de sécurité).
- Codes de sortie supérieurs à 255 : tronqués modulo 256 par bash (limite inhérente du wrapper) ; les codes usuels (0, 1, 3, 130…) ne sont pas concernés.
- L'expurgation couvre les formes plausibles de secrets (affectations, flags, en-têtes, cookies, JWT, formes FR…) et préserve les commandes ordinaires ; les deux sont testés. Un secret sans aucun contexte reconnaissable (chaîne courte isolée) reste hors de portée d'une expurgation par motifs.
- Transport : bridge et serveur transportent les agents en JSON verbatim
  (vérifié le 21/12/2026) — les champs additifs passent sans modification.

## Tests

`~/workspace/eve-chat/tests-eve-ssh.sh` (38 vérifications) : session simple,
matrice de codes de sortie (natif/cmdlet/mixtes/erreur terminante/commentaire
terminal), parent, puces env et extraction `cd`, secrets expurgés (90 formes, vérifiées par lots sous le plafond de rétention),
fidélité des commandes ordinaires (section 5c du harnais : ping, -Path, chemins / et \, -p/-u, --author…),
commande longue et troncature marquée, 5 parallèles (running visibles pendant,
JSON valide après), rétention, JSON illisible refusé, interruption 130.
Tous verts le 21/12/2026.

Spec : `docs/spec-ui-v4-moderne.md`, section « Addendum SSH ».