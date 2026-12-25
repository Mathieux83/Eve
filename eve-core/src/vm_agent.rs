//! Réseau agent VM (étape 3, fix revues) : validation URL/token en clair,
//! proxy CONNECT, timeout global de connexion, backoff. Logique pure +
//! connexion, testable sur Windows comme sur Linux (le binaire agent,
//! lui, reste cfg(unix) pour le collecteur /proc).
//!
//! Règles dures :
//! - `wss://` partout ; `ws://` (token en clair) uniquement si l'hôte
//!   parsé est exactement loopback : `localhost`, `127.0.0.1` ou `::1`.
//!   Userinfo refusé, hôte suffixé (`127.0.0.1.domaine`) refusé, formes
//!   IP ambiguës (`127.1`, `0x7f000001`, entier) refusées.
//! - Cible CONNECT par défaut : hôte de l'URL + port explicite ou port
//!   du schéma (443 wss / 80 ws) — choix lean documenté, TARGET reste
//!   l'override explicite. Proxy et cible validés `hôte:port` stricts
//!   (anti-CRLF : aucun contrôle/espace/`@`/`/`).
//! - Connexion globale bornée à 10 s, directe comme via proxy
//!   (DNS+TCP+CONNECT+TLS+handshake WS dans le même budget).
use std::net::{Ipv4Addr, Ipv6Addr};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_HEAD_MAX: usize = 8192;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentUrl {
    pub scheme: String,
    pub host: String,
    pub port: Option<u16>,
    pub loopback: bool,
}

impl AgentUrl {
    fn authority(&self, port: u16) -> String {
        if self.host.contains(':') {
            format!("[{}]:{port}", self.host)
        } else {
            format!("{}:{port}", self.host)
        }
    }
    fn default_port(&self) -> u16 {
        if self.scheme == "wss" {
            443
        } else {
            80
        }
    }
}

fn parse_port(s: &str) -> Result<u16, String> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("port invalide: {s:?}"));
    }
    let n: u32 = s.parse().map_err(|_| format!("port invalide: {s:?}"))?;
    if n == 0 || n > 65535 {
        return Err(format!("port hors plage: {n}"));
    }
    Ok(n as u16)
}

fn validate_host(host: &str) -> Result<String, String> {
    if host.is_empty() || host.len() > 253 {
        return Err("hôte vide ou trop long".into());
    }
    if let Ok(ip) = host.parse::<Ipv4Addr>() {
        return Ok(ip.to_string());
    }
    // Formes IP ambiguës refusées : 127.1, 2130706433, 0x7f000001…
    if host.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        || host.to_ascii_lowercase().starts_with("0x")
    {
        return Err(format!("hôte IP ambigu refusé: {host}"));
    }
    for label in host.split('.') {
        if label.is_empty()
            || label.len() > 63
            || label.starts_with('-')
            || label.ends_with('-')
            || !label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(format!("hôte invalide: {host}"));
        }
    }
    Ok(host.to_ascii_lowercase())
}

/// Parse `hôte[:port]` / `[ipv6][:port]` strict, sans userinfo ni chemin.
fn parse_authority(authority: &str, port_required: bool) -> Result<(String, Option<u16>), String> {
    if authority.is_empty()
        || authority.bytes().any(|b| b <= b' ' || b == 0x7f)
        || authority.contains(['@', '/', '?', '#', '%', '\\', '_'])
    {
        return Err(format!("autorité invalide: {authority:?}"));
    }
    let (host, port) = if let Some(rest) = authority.strip_prefix('[') {
        let (inside, after) = rest
            .split_once(']')
            .ok_or_else(|| format!("IPv6 non fermée: {authority}"))?;
        let ip: Ipv6Addr = inside
            .parse()
            .map_err(|_| format!("IPv6 invalide: {inside}"))?;
        let port = match after {
            "" => None,
            _ => Some(parse_port(
                after.strip_prefix(':').ok_or("autorité IPv6 invalide")?,
            )?),
        };
        (ip.to_string(), port)
    } else {
        match authority.split_once(':') {
            Some((h, p)) => {
                if p.contains(':') {
                    return Err(format!("autorité invalide: {authority}"));
                }
                (validate_host(h)?, Some(parse_port(p)?))
            }
            None => (validate_host(authority)?, None),
        }
    };
    if port_required && port.is_none() {
        return Err(format!("port requis (hôte:port): {authority}"));
    }
    Ok((host, port))
}

/// Valide un `hôte:port` (proxy ou cible CONNECT), retourne la forme normalisée.
pub fn validate_host_port(s: &str) -> Result<String, String> {
    let (host, port) = parse_authority(s.trim(), true)?;
    let port = port.unwrap();
    Ok(if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    })
}

/// Parse et valide l'URL agent. Le token ne part en clair (`ws://`)
/// que vers un hôte exactement loopback.
pub fn parse_agent_url(url: &str) -> Result<AgentUrl, String> {
    if url
        .bytes()
        .any(|b| b <= b' ' || b == 0x7f || b == b'\\' || b == b'#')
    {
        return Err("URL invalide (contrôle, espace, antislash ou fragment)".into());
    }
    let (scheme, rest) = url
        .split_once("://")
        .ok_or("URL invalide: schéma:// requis")?;
    if scheme != "wss" && scheme != "ws" {
        return Err(format!(
            "schéma refusé: {scheme} (wss requis, ws loopback exact toléré)"
        ));
    }
    let authority = rest.split(['/', '?']).next().unwrap_or_default();
    let (host, port) = parse_authority(authority, false)?;
    let loopback = host == "localhost" || host == "127.0.0.1" || host == "::1";
    if scheme == "ws" && !loopback {
        return Err(format!(
            "ws:// refusé hors loopback exact (hôte {host}) : token jamais en clair, wss:// requis"
        ));
    }
    Ok(AgentUrl {
        scheme: scheme.to_string(),
        host,
        port,
        loopback,
    })
}

/// Cible du CONNECT : override validé, sinon hôte URL + port (explicite
/// ou port du schéma).
pub fn connect_target(url: &AgentUrl, override_target: Option<&str>) -> Result<String, String> {
    match override_target {
        Some(t) => validate_host_port(t),
        None => Ok(url.authority(url.port.unwrap_or_else(|| url.default_port()))),
    }
}

/// Parse la tête de réponse CONNECT complète (`\r\n\r\n` final requis).
/// Tout statut 2xx est accepté ; sinon erreur avec le seul code.
pub fn parse_connect_head(head: &[u8]) -> Result<u16, String> {
    if !head.ends_with(b"\r\n\r\n") {
        return Err("proxy CONNECT: réponse tronquée".into());
    }
    let text = String::from_utf8_lossy(head);
    let line = text.lines().next().unwrap_or_default();
    let mut parts = line.split_whitespace();
    let version = parts.next().unwrap_or_default();
    if version != "HTTP/1.1" && version != "HTTP/1.0" {
        return Err("proxy CONNECT: réponse non HTTP".into());
    }
    let code: u16 = parts
        .next()
        .filter(|c| c.len() == 3 && c.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|c| c.parse().ok())
        .ok_or("proxy CONNECT: statut illisible")?;
    if (200..300).contains(&code) {
        Ok(code)
    } else {
        Err(format!("proxy CONNECT refusé: HTTP {code}"))
    }
}

/// Lit la tête CONNECT octet par octet : aucune sur-lecture, les octets
/// TLS suivants restent dans le flux.
pub async fn read_connect_head<S: AsyncRead + Unpin>(stream: &mut S) -> Result<u16, String> {
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    while !buf.ends_with(b"\r\n\r\n") {
        let n = stream
            .read(&mut byte)
            .await
            .map_err(|e| format!("proxy CONNECT lecture: {e}"))?;
        if n == 0 {
            return Err("proxy CONNECT: réponse tronquée".into());
        }
        buf.push(byte[0]);
        if buf.len() > CONNECT_HEAD_MAX {
            return Err("proxy CONNECT: réponse trop longue".into());
        }
    }
    parse_connect_head(&buf)
}

/// Backoff reconnexion : session saine (welcome reçu) = reset à 1 s ;
/// sinon délai courant borné 1..30 s. Retourne (délai, suivant).
pub fn backoff_delay(current: Duration, healthy: bool) -> (Duration, Duration) {
    let delay = if healthy {
        Duration::from_secs(1)
    } else {
        current.clamp(Duration::from_secs(1), Duration::from_secs(30))
    };
    (delay, (delay * 2).min(Duration::from_secs(30)))
}

type WsStream =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Connexion WS/WSS directe ou via proxy CONNECT, budget global 10 s.
pub async fn connect_ws(
    url: &str,
    proxy: Option<&str>,
    target: Option<&str>,
) -> Result<WsStream, String> {
    connect_ws_timeout(url, proxy, target, CONNECT_TIMEOUT).await
}

async fn connect_ws_timeout(
    url: &str,
    proxy: Option<&str>,
    target: Option<&str>,
    budget: Duration,
) -> Result<WsStream, String> {
    tokio::time::timeout(budget, connect_ws_inner(url, proxy, target))
        .await
        .map_err(|_| format!("connexion timeout après {budget:?}"))?
}

async fn connect_ws_inner(
    url: &str,
    proxy: Option<&str>,
    target: Option<&str>,
) -> Result<WsStream, String> {
    let parsed = parse_agent_url(url)?;
    let Some(proxy) = proxy else {
        let (ws, _) = tokio_tungstenite::connect_async(url)
            .await
            .map_err(|e| format!("connexion WSS: {e}"))?;
        return Ok(ws);
    };
    let proxy = validate_host_port(proxy)?;
    let target = connect_target(&parsed, target)?;
    let mut stream = tokio::net::TcpStream::connect(&proxy)
        .await
        .map_err(|e| format!("proxy CONNECT {proxy} injoignable: {e}"))?;
    let req = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n");
    stream
        .write_all(req.as_bytes())
        .await
        .map_err(|e| format!("proxy CONNECT écriture: {e}"))?;
    read_connect_head(&mut stream).await?;
    let (ws, _) = tokio_tungstenite::client_async_tls(url, stream)
        .await
        .map_err(|e| format!("connexion WSS via proxy: {e}"))?;
    Ok(ws)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;

    #[test]
    fn ws_loopback_exact_seulement() {
        for ok in [
            "ws://127.0.0.1:2027/ws",
            "ws://localhost:2027/ws",
            "ws://LOCALHOST/ws",
            "ws://[::1]:2027/ws",
            "wss://pc.exemple.ts.net:2027/ws",
            "wss://127.0.0.1:2027/ws",
        ] {
            assert!(parse_agent_url(ok).is_ok(), "{ok}");
        }
        for ko in [
            "ws://127.0.0.1.domaine:2027/ws",
            "ws://127.0.0.2:2027/ws",
            "ws://example.com/ws",
            "ws://user@127.0.0.1/ws",
            "wss://user:pass@example.com/ws",
            "ws://127.1/ws",
            "ws://0x7f000001/ws",
            "ws://2130706433/ws",
            "ws://[::ffff:127.0.0.1]/ws",
            "http://127.0.0.1/ws",
            "wss://example.com:0/ws",
            "wss://example.com:99999/ws",
            "wss://example.com:/ws",
            "wss:///ws",
            "wss://exa mple.com/ws",
            "wss://example.com/ws#frag",
        ] {
            assert!(parse_agent_url(ko).is_err(), "{ko}");
        }
    }

    #[test]
    fn cible_defaut_port_schema_et_override_valide() {
        let u = parse_agent_url("wss://core.example/ws").unwrap();
        assert_eq!(connect_target(&u, None).unwrap(), "core.example:443");
        let u = parse_agent_url("ws://127.0.0.1/ws").unwrap();
        assert_eq!(connect_target(&u, None).unwrap(), "127.0.0.1:80");
        let u = parse_agent_url("wss://core.example:2027/ws").unwrap();
        assert_eq!(connect_target(&u, None).unwrap(), "core.example:2027");
        let fictive = std::net::IpAddr::from([100, 108, 3, 3]);
        assert_eq!(
            connect_target(&u, Some(&format!("{fictive}:2027"))).unwrap(),
            format!("{fictive}:2027")
        );
        for ko in [
            format!("{fictive}"),
            format!("{fictive}:2027\r\nInjected: x"),
            "a b:2027".to_string(),
            "user@host:2027".to_string(),
            "host:2027/path".to_string(),
            "host:0".to_string(),
            ":2027".to_string(),
        ] {
            assert!(connect_target(&u, Some(&ko)).is_err(), "{ko:?}");
            assert!(validate_host_port(&ko).is_err(), "{ko:?}");
        }
        assert_eq!(
            validate_host_port("hatch-egress-proxy:3130").unwrap(),
            "hatch-egress-proxy:3130"
        );
        assert_eq!(validate_host_port("[::1]:2027").unwrap(), "[::1]:2027");
    }

    #[test]
    fn parser_connect_statuts() {
        assert_eq!(parse_connect_head(b"HTTP/1.1 200 OK\r\n\r\n").unwrap(), 200);
        assert_eq!(
            parse_connect_head(b"HTTP/1.0 204 No Content\r\nX: y\r\n\r\n").unwrap(),
            204
        );
        assert!(parse_connect_head(b"HTTP/1.1 403 Forbidden\r\n\r\n")
            .unwrap_err()
            .contains("403"));
        assert!(parse_connect_head(b"HTTP/1.1 200 OK\r\n").is_err()); // tronqué
        assert!(parse_connect_head(b"HTTP/1.1 20X OK\r\n\r\n").is_err());
        assert!(parse_connect_head(b"garbage\r\n\r\n").is_err());
    }

    #[tokio::test]
    async fn lecture_connect_sans_surlecture() {
        let data = b"HTTP/1.1 200 OK\r\n\r\nTLSBYTES";
        let mut cur = std::io::Cursor::new(data.to_vec());
        assert_eq!(read_connect_head(&mut cur).await.unwrap(), 200);
        assert_eq!(cur.position() as usize, data.len() - 8);
        let mut rest = Vec::new();
        cur.read_to_end(&mut rest).await.unwrap();
        assert_eq!(rest, b"TLSBYTES");
        // Tronqué : EOF avant le terminateur.
        let mut cur = std::io::Cursor::new(b"HTTP/1.1 200 OK\r\n".to_vec());
        assert!(read_connect_head(&mut cur).await.is_err());
    }

    #[test]
    fn backoff_reset_session_saine() {
        let (d, next) = backoff_delay(Duration::from_secs(16), true);
        assert_eq!((d, next), (Duration::from_secs(1), Duration::from_secs(2)));
        let (d, next) = backoff_delay(Duration::from_secs(16), false);
        assert_eq!(
            (d, next),
            (Duration::from_secs(16), Duration::from_secs(30))
        );
        let (d, _) = backoff_delay(Duration::from_secs(60), false);
        assert_eq!(d, Duration::from_secs(30));
    }

    #[tokio::test]
    async fn timeout_global_direct_et_proxy() {
        // Serveur muet : accepte, ne répond jamais.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((s, _)) = listener.accept().await {
                held.push(s);
            }
        });
        let budget = Duration::from_millis(300);
        let t0 = std::time::Instant::now();
        let e = connect_ws_timeout(&format!("ws://{addr}/ws"), None, None, budget)
            .await
            .unwrap_err();
        assert!(e.contains("timeout"), "{e}");
        let proxy = addr.to_string();
        let e = connect_ws_timeout(
            "wss://core.example:2027/ws",
            Some(&proxy),
            Some("127.0.0.1:2027"),
            budget,
        )
        .await
        .unwrap_err();
        assert!(e.contains("timeout"), "{e}");
        assert!(t0.elapsed() < Duration::from_secs(5), "{:?}", t0.elapsed());
        assert_eq!(CONNECT_TIMEOUT, Duration::from_secs(10));
    }
}
