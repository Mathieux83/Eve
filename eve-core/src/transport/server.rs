//! Listeners TCP/TLS et journalisation transport.
use super::*;

pub(super) fn log(msg: &str) {
    eprintln!("[eve-core {}] {}", crate::protocol::now_iso(), msg);
}

/// Démarre les listeners (un par bind, même port). Retourne les adresses liées.
pub async fn start(state: Arc<AppState>) -> Result<Vec<SocketAddr>, String> {
    let tls_acceptor = build_tls(&state.cfg)?;
    if state.cfg.tls_cert.is_none() {
        log("ATTENTION shadow sans TLS applicatif (tls=pending_tailscale_dashboard) : loopback+tailnet WireGuard uniquement");
    }
    let mut addrs = Vec::new();
    for ip in &state.cfg.binds {
        let listener = TcpListener::bind((*ip, state.cfg.port))
            .await
            .map_err(|e| format!("bind {ip}:{} impossible: {e}", state.cfg.port))?;
        addrs.push(listener.local_addr().map_err(|e| e.to_string())?);
        let state = state.clone();
        let tls = tls_acceptor.clone();
        tokio::spawn(async move {
            loop {
                match listener.accept().await {
                    Ok((stream, peer)) => {
                        let state = state.clone();
                        let tls = tls.clone();
                        tokio::spawn(async move {
                            handle_conn(state, stream, peer, tls).await;
                        });
                    }
                    Err(e) => {
                        log(&format!("accept erreur: {e}"));
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                }
            }
        });
    }
    // Poller v5 lecture seule -> delta coalescé 150 ms.
    {
        let state = state.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_millis(state.cfg.poll_ms.max(100)));
            loop {
                tick.tick().await;
                let _ = state.refresh_shadow(true);
            }
        });
    }
    crate::hub::spawn_coalescer(state.hub.clone());
    // PTY PC point 8.2 : client flux fichiers vers le pont session.
    {
        let state = state.clone();
        tokio::spawn(async move {
            pty_pc_client_loop(state).await;
        });
    }
    // PTY etape 8 : purge tombstones sessions terminees (1 s).
    {
        let state = state.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                state.pty.lock().unwrap().tick();
            }
        });
    }
    // Eve Run shadow étape 7 : tick planificateur 200 ms (dispatch,
    // sortie, résultats du pont session, reprise sans doublon).
    {
        let state = state.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(200)).await;
                let events = state.run.lock().unwrap().tick();
                state.publish_run_events(events);
            }
        });
    }
    // Monitoring PC point 3.1 : collecte 2 s uniquement si un abonné monitor
    // est présent, push éphémère coalescé 150 ms, jamais journalisé.
    {
        let state = state.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(500)).await;
                if !state.hub.has_channel_subscribers("monitor") {
                    continue;
                }
                {
                    let mut monitor = state.monitor.lock().unwrap();
                    if monitor
                        .last_push
                        .is_some_and(|at| at.elapsed() < Duration::from_secs(2))
                    {
                        continue;
                    }
                    monitor.last_push = Some(Instant::now());
                }
                match monitor_snapshot(&state).await {
                    Ok(snap) => state.hub.publish_coalesced_ephemeral(state.hub.event(
                        "monitor.pc_snapshot",
                        "monitor",
                        snap,
                    )),
                    Err(e) => log(&format!("monitoring PC périodique échoué : {e}")),
                }
            }
        });
    }
    Ok(addrs)
}

#[allow(deprecated)] // provider ring explicite (pas d'aws-lc en shadow)
pub(super) fn build_tls(cfg: &Config) -> Result<Option<tokio_rustls::TlsAcceptor>, String> {
    let (Some(cert_path), Some(key_path)) = (&cfg.tls_cert, &cfg.tls_key) else {
        return Ok(None);
    };
    let cert_file =
        std::fs::File::open(cert_path).map_err(|e| format!("cert TLS illisible: {e}"))?;
    let certs = parse_certs(cert_file)?;
    let key_file = std::fs::File::open(key_path).map_err(|e| format!("clé TLS illisible: {e}"))?;
    let key = parse_key(key_file)?;
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|e| format!("TLS versions: {e}"))?
    .with_no_client_auth()
    .with_single_cert(certs, key)
    .map_err(|e| format!("config TLS invalide: {e}"))?;
    Ok(Some(tokio_rustls::TlsAcceptor::from(Arc::new(config))))
}

/// Parse les certificats PEM (fail-closed : invalide ou vide = refus).
fn parse_certs(
    reader: impl std::io::Read,
) -> Result<Vec<rustls_pki_types::CertificateDer<'static>>, String> {
    use rustls_pki_types::pem::PemObject;
    let certs: Vec<_> = rustls_pki_types::CertificateDer::pem_reader_iter(reader)
        .collect::<Result<_, _>>()
        .map_err(|e| format!("cert TLS invalide: {e}"))?;
    if certs.is_empty() {
        return Err("cert TLS vide".into());
    }
    Ok(certs)
}

/// Parse la premiére clé privée PEM (fail-closed : invalide ou absente = refus).
fn parse_key(
    reader: impl std::io::Read,
) -> Result<rustls_pki_types::PrivateKeyDer<'static>, String> {
    use rustls_pki_types::pem::{Error, PemObject};
    rustls_pki_types::PrivateKeyDer::from_pem_reader(reader).map_err(|e| match e {
        Error::NoItemsFound => "clé TLS absente du fichier".into(),
        e => format!("clé TLS invalide: {e}"),
    })
}

#[cfg(test)]
mod tests {
    use super::{parse_certs, parse_key};

    const CERT_PEM: &[u8] = b"-----BEGIN CERTIFICATE-----\nAQID\n-----END CERTIFICATE-----\n";
    const KEY_PEM: &[u8] = b"-----BEGIN PRIVATE KEY-----\nAQID\n-----END PRIVATE KEY-----\n";

    #[test]
    fn pem_cert_et_cle_valides_acceptes() {
        let certs = parse_certs(CERT_PEM).unwrap();
        assert_eq!(certs.len(), 1);
        assert_eq!(certs[0].as_ref(), [1, 2, 3]);
        let key = parse_key(KEY_PEM).unwrap();
        assert_eq!(key.secret_der(), [1, 2, 3]);
    }

    #[test]
    fn pem_invalide_ou_absent_refuse_fail_closed() {
        let cert_invalide: &[u8] = b"-----BEGIN CERTIFICATE-----\n!!!\n-----END CERTIFICATE-----\n";
        assert!(parse_certs(cert_invalide)
            .unwrap_err()
            .contains("cert TLS invalide"));
        assert_eq!(parse_certs(&b""[..]).unwrap_err(), "cert TLS vide");
        let cle_invalide: &[u8] = b"-----BEGIN PRIVATE KEY-----\n!!!\n-----END PRIVATE KEY-----\n";
        assert!(parse_key(cle_invalide)
            .unwrap_err()
            .contains("TLS invalide"));
        assert!(parse_key(&b""[..]).unwrap_err().contains("absente"));
        let sans_fin: &[u8] = b"-----BEGIN CERTIFICATE-----\nAQID\n";
        assert!(parse_certs(sans_fin).is_err());
    }
}
