# Eve Core — étape 1 shadow lecture seule

Spec gelée : `eve/work/spec-eve-core-etape0-2026-12-24.md`
(SHA256 `8E9332080E79E5E8503D3F78A8D16E549F074591FF51358788B5DC920C2A0BE5`).
Points 1.1 (fondation), 1.2 (V5Adapter), 1.3 (client dashboard shadow).
Production v5 intacte : aucun branchement, aucun service installé (D1 = cible,
obligatoire avant étape 7), executor v5 seul maître. **Rollback : arrêter ce
processus.** Aucune donnée de production à restaurer.

## Surface

Un seul port (2027 par défaut, `EVE_CORE_PORT`), écoute loopback + IP tailnet
uniquement (`EVE_CORE_BIND=127.0.0.1,100.108.146.3`), jamais `0.0.0.0`/LAN/public
(refusé à la config). Allowlist pairs `EVE_CORE_ALLOW` (défaut `100.64.0.0/10`,
loopback toujours), origines `EVE_CORE_ORIGINS`.

- `GET /api/v1/health` — authentifié, `{status, version, protocol, seq_head, uptime_s, tls, shadow}`
- `GET /api/v1/shadow/overview` — compteurs `source: "v5-shadow"` (scope `agents:read`)
- `GET /api/v1/shadow/agents` — cartes lues par V5Adapter
- `GET /api/v1/shadow/snapshot` — snapshot complet
- `WS /ws` — enveloppe v1, `sys.hello`/`sys.welcome`, snapshot + delta poussés,
  replay/resync par `seq`, heartbeat, coalescing 150 ms, `slow_consumer`.
  Toute commande métier : erreur typée `not_implemented` + `details.stage`.

## Auth (§8)

Jeton scopé par appareil, hash SHA-256 dans `clients.json`, comparaison
constant-time, jamais journalisé. Création (jeton écrit en fichier ACL
restreinte utilisateur+SYSTEM, jamais affiché) :

```powershell
eve-core init-client dashboard-pc dashboard-pc agents:read
eve-core init-client iphone iphone agents:read,plans:read
eve-core init-client agent-vm agent-vm agents:read,agents:write
```

Refus prouvés par tests : sans jeton, mauvais jeton, client révoqué, mauvais
`client_id`, scope absent (403), origine non autorisée, pair hors allowlist,
frame > 64 Kio, type réservé.

## TLS (D2 — bloqué dashboard, honnête)

`tailscale cert` a échoué (500, compte sans certificats TLS) : l'activation
« HTTPS Certificates » du dashboard Tailscale reste à faire par Mathieux,
aucune modification dashboard n'a été tentée. En attendant, mode shadow
explicite : loopback + tailnet chiffré WireGuard, health
`tls=pending_tailscale_dashboard` avec avertissement. Dès que le certificat
existe, TLS réel rustls (aucun mode insecure) :

```powershell
$env:EVE_CORE_TLS_CERT = "...\iwindows.tail542617.ts.net.crt"
$env:EVE_CORE_TLS_KEY  = "...\iwindows.tail542617.ts.net.key"
eve-core
```

iPhone (D8) : endpoint tailnet prêt, scopes lecture ; preuve sur appareil réel
en attente (peer offline au relevé), jamais simulée.

## Store — écart documenté

Spec §9 vise SQLite WAL. Étape 1 : `rusqlite` n'est pas une dépendance déjà
disponible dans le repo, donc journal JSONL append-only (`events.jsonl`,
fsync par append) + projections atomiques tmp+rename, derrière l'interface
`Store` (seam §4, second adapter mémoire pour tests). Le passage SQLite ne
changera ni le protocole ni les appelants.

## V5Adapter (lecture seule)

Résolution identique au dashboard v5 : `status.json`/`chat.jsonl` via
`EVE_DATA_DIR`, sinon `C:\ProgramData\Eve\data`, sinon
`C:\Users\Public\eve-chat` ; `commands.jsonl` dans le dossier historique.
Surcharge : `EVE_CORE_V5_STATUS/CHAT/COMMANDS`. Aucune écriture, aucun token lu,
contenu chat/commandes jamais exposé (compteurs seuls). Poll 1 s
(`EVE_CORE_POLL_MS`), delta coalescé 150 ms quand les compteurs changent.

## Lancer le shadow (temporaire, visible)

```powershell
$env:EVE_CORE_BIND = "127.0.0.1,100.108.146.3"
$env:EVE_CORE_DATA_DIR = "C:\Users\Le M.IWINDOWS\Documents\DEV\eve\work\eve-core-shadow-data"
cargo run --release -- init-client dashboard-pc dashboard-pc agents:read
cargo run --release
```

Données par défaut : `C:\ProgramData\Eve\core` (ACL restreinte au démarrage).
Sonde latence push : `cargo run --example probe -- ws://127.0.0.1:2027/ws <token-file> dashboard-pc 3`.
