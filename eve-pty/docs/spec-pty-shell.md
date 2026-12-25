# Spec — shell PTY VM dans le dashboard Eve

## Objectif

Ouvrir un vrai shell bash de la VM Eve dans le dashboard (navigateur local
au PC), sans toucher à la production Eve Chat : crate, ports et token
séparés.

## Composants

- `eve-pty-relay` (PC Windows) : deux listeners WebSocket, validation et
  relais des frames, aucun log de contenu.
- `eve-pty-agent` (VM Linux, `cfg(unix)`) : connexion sortante vers le relay
  via le proxy Tailscale (même route qu'eve-bridge : CONNECT HTTP vers
  `<ip-tailnet-pc>:8768`), PTY réel par session, reconnect backoff 1→30 s.

## Protocole (JSON texte, frames ≤ 65 536 octets)

Auth, première frame sous 5 s, sinon fermeture 1008 :

```json
{"type":"auth","role":"browser","token":"..."}
{"type":"auth_ok"}
```

- Rôle obligatoirement celui du listener (`browser` sur 127.0.0.1:8767,
  `agent` sur <ip-tailnet-pc>:8768 ; binds surchargeables par env pour tests,
  mais restreints : browser loopback uniquement, agent loopback ou tailnet
  100.64-127.x.x/10 — un override hors plage refuse le démarrage).
- Token comparé en temps constant, lu dans un fichier dédié
  (`EVE_PTY_TOKEN_FILE` ; défauts `C:\Users\Public\eve-chat\pty-token.txt`
  et `~/workspace/eve-chat-v2/pty-token.txt`). Absent/vide = refus de
  démarrer, aucun token créé, jamais loggué.
- Origin browser si présent : `http://127.0.0.1:5173` ou
  `http://localhost:5173` uniquement ; header non-UTF8 = refus (1008).
- Un agent, un browser max ; doublons fermés en 1008.
- Anti-slowloris : thread par connexion dès l'accept, deadline totale de
  handshake 5 s (watchdog, pas seulement par lecture), plafond de 16
  connexions simultanées et de 60 tentatives d'auth par minute.
- Canaux de relais bornés par direction (256 frames data, 16 frames
  contrôle) : consommateur lent = backpressure (lecture de la source
  suspendue, producteur throttlé par TCP), jamais de file sans limite ni
  de fermeture sous flood tant que le browser lit. Un thread par
  connexion, propriétaire de son WebSocket non bloquant, writer
  prioritaire à chaque tour (contrôle, data bornée, lecture bornée) :
  open/resize/close/Ctrl+C du browser passent par le canal contrôle et
  ne font jamais la queue derrière un flood de sortie.
- Teardown par génération d'appariement : la notification de fin
  (`close`/`agent_offline`) ne va qu'au pair de la même génération, jamais
  à un pair reconnecté depuis.
- Browser sans agent : `{"type":"error","error":"agent_offline"}` puis
  fermeture propre. Agent qui tombe : même erreur au browser, fermeture.
  Browser qui part : `{"type":"close"}` à l'agent (kill du PTY).
- Idle timeout 15 min (`EVE_PTY_IDLE_TIMEOUT_SECS` pour tests).

Frames browser → agent :

```json
{"type":"open","cols":80,"rows":24}
{"type":"input","data_b64":"..."}
{"type":"resize","cols":120,"rows":40}
{"type":"close"}
```

Frames agent → browser :

```json
{"type":"output","data_b64":"..."}
{"type":"exit","code":0}
{"type":"error","error":"pty_failed"}
```

Validation relay (et agent) : type autorisé dans la direction, base64
valide, `cols` 20–300, `rows` 5–100, `code` 0–255, taille bornée.
Frame invalide = fermeture 1008, rien n'est relayé.

## Session agent

- À `open` : `openpty`, `fork`, `setsid`, `TIOCSCTTY`, slave en
  stdin/stdout/stderr, environnement nettoyé (HOME, USER, LOGNAME,
  TERM=xterm-256color, PATH, LANG=C.UTF-8, SHELL=/bin/bash),
  cwd `~/workspace` si présent sinon `~`, `exec bash -i`.
- Sortie master → `output` base64 par chunks de 8 Kio, drain borné par
  tour de boucle (16 chunks) puis relecture WebSocket : une sortie continue
  ne peut pas affamer Ctrl+C/`resize`/`close`. `input` passe par une file
  bornée (64 Kio) et une écriture master non bloquante ; en débordement le
  bulk est jeté mais les octets de contrôle (Ctrl+C/D/Z/\\) sont préservés.
  `resize` = `TIOCSWINSZ`.
- `close` ou déconnexion : SIGHUP aux groupes shell + foreground
  (`tcgetpgrp` sur le master, si accessible), 2 s de grâce, SIGKILL aux
  mêmes groupes, `exit` avec le code (128+signal si tué). Appliqué même si
  le shell est déjà sorti (jobs restants dans son groupe ou au premier
  plan). Limite honnête : un job d'arrière-plan dans son propre groupe,
  ni foreground ni groupe du shell, qui ignore SIGHUP ou a fait `setsid`,
  peut survivre — pas de garantie d'extinction de tout l'arbre.
- Une session par connexion : après `exit`/`close`, l'agent ferme le
  WebSocket et se reconnecte.

## Hors périmètre

Déploiement (token, services, pare-feu), frontend xterm.js, multi-session,
persistance de session après déconnexion browser.
