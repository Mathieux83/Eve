# eve-pty — shell VM dans le dashboard Eve

Crate autonome du monorepo Eve. Il ne touche pas à la production Eve Chat
(ports, token et binaires séparés). Spec complète : `docs/spec-pty-shell.md`.

## Architecture

```
Navigateur (dashboard, xterm.js)
   │  ws://127.0.0.1:8767        (listener « browser », local uniquement)
   ▼
eve-pty-relay   (PC Windows)     valide auth + chaque frame, forward, ne loggue rien
   ▲
   │  ws://<ip-tailnet-pc>:8768 (EVE_PTY_AGENT_BIND / EVE_PTY_RELAY_ADDR)    (listener « agent », IP tailnet du PC)
   │  connexion sortante VM -> PC via le proxy Tailscale (route eve-bridge)
eve-pty-agent   (VM Linux)       PTY réel (openpty/fork/setsid), bash -i
```

- Un agent et un browser maximum ; les doublons sont refusés (fermeture 1008).
- Anti-slowloris/backpressure : thread par connexion propriétaire de son
  WebSocket (socket non bloquant, writer prioritaire, aucun mutex WS),
  deadline totale de handshake 5 s, plafond 16 connexions / 60 auth par
  minute, canaux de relais bornés (256 frames data + 16 contrôle par
  direction ; canal plein = backpressure vers l'émetteur, jamais de
  fermeture sous flood si le browser lit, contrôle browser prioritaire),
  teardown notifié au seul pair de la même génération d'appariement.
- Agent : drain de sortie borné par tour (Ctrl+C jamais affamé par un flot
  continu), file d'entrée bornée 64 Kio en écriture non bloquante (octets de
  contrôle préservés en débordement), terminate SIGHUP→SIGKILL sur les
  groupes shell + foreground même si le shell est déjà sorti (limite : job
  d'arrière-plan dans son propre groupe ignorant SIGHUP/`setsid` — voir spec).
- Browser sans agent : `{"type":"error","error":"agent_offline"}` puis fermeture propre.
- Une session PTY par connexion agent ; après `exit` ou `close`, l'agent se
  reconnecte (backoff 1 s → 30 s) prêt pour la session suivante.
- Idle timeout 15 min par connexion.

## Sécurité

- Token dédié, jamais loggué, jamais créé par les binaires : absent ou vide =
  refus de démarrer. Fichier par défaut : `C:\Users\Public\eve-chat\pty-token.txt`
  (PC) et `~/workspace/eve-chat-v2/pty-token.txt` (VM), surcharge
  `EVE_PTY_TOKEN_FILE`. Le même token doit être déposé des deux côtés par
  Mathieux (génération et dépôt = étape de déploiement, pas ce crate).
- Première frame sous 5 s : `{"type":"auth","role":...,"token":...}`,
  comparaison en temps constant, rôle obligatoirement celui du listener,
  sinon fermeture 1008.
- Origin navigateur, si présent : uniquement `http://127.0.0.1:5173` ou
  `http://localhost:5173` ; header non-UTF8 refusé.
- Binds restreints même en override : browser loopback uniquement, agent
  loopback ou tailnet (100.64-127.x.x/10) ; hors plage = refus de démarrer.
- Frames texte JSON ≤ 65 536 octets (limite WebSocket + validation),
  types bornés par direction, base64 validé, dimensions 20–300 × 5–100.
- Le shell agent tourne avec un environnement nettoyé (HOME, USER, LOGNAME,
  TERM, PATH, LANG, SHELL), cwd `~/workspace` si présent sinon `~`.
  C'est un vrai shell avec les droits de l'utilisateur VM : le token est la
  seule barrière, d'où les binds local/tailnet uniquement.
- Aucun contenu de terminal n'est loggué, ni par le relay ni par l'agent.

## Configuration (environnement)

| Variable | Défaut | Rôle |
|---|---|---|
| `EVE_PTY_TOKEN_FILE` | selon OS (ci-dessus) | fichier token |
| `EVE_PTY_BROWSER_BIND` | `127.0.0.1:8767` | écoute browser (relay) |
| `EVE_PTY_AGENT_BIND` | `<ip-tailnet-pc>:8768` | écoute agent (relay) |
| `EVE_PTY_RELAY_ADDR` | `<ip-tailnet-pc>:8768` | cible relay (agent) |
| `EVE_PTY_IDLE_TIMEOUT_SECS` | `900` | idle timeout (tests) |
| `EVE_PTY_HANDSHAKE_TIMEOUT_MS` | `5000` | deadline handshake+auth relay (tests) |
| `EVE_PTY_DIRECT` | — | `1` = sans proxy (tests locaux agent) |
| `EVE_PTY_PROXY_PORT` | `3130` | port du proxy Tailscale (agent) |

## Build et tests

```powershell
# PC (relay + protocole + intégration WS ; agent = stub non-Unix)
cargo test
cargo build --release --bin eve-pty-relay
```

```bash
# VM Linux (agent + PTY réel)
cargo test
cargo build --release --bin eve-pty-agent
```

## Déploiement (étape séparée, sur go de Mathieux — rien n'est déployé ici)

1. Générer le token dédié et le déposer des deux côtés (fichiers ci-dessus,
   permissions restreintes).
2. PC : lancer `eve-pty-relay.exe` (service/tâche à décider ; vérifier que
   8767/8768 sont libres et que le pare-feu laisse 8768 sur le tailnet seul).
3. VM : lancer `eve-pty-agent` (systemd user ou équivalent, `HTTPS_PROXY`
   présent comme pour eve-bridge).
4. Dashboard : brancher xterm.js sur `ws://127.0.0.1:8767` avec le token
   saisi/stocké côté navigateur selon le choix retenu.

## Rollback

Arrêter les deux processus et supprimer le crate : aucun service de
production n'est modifié, Eve Chat (8765) n'est pas touché. Retirer les
fichiers token si le déploiement a eu lieu.
