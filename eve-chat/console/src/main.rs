//! eve-console — serveur HTTP minimal d'Eve Console.
//!
//! Écoute sur EVE_CONSOLE_BIND (défaut local 127.0.0.1:8766 ;
//! poser l'IP Tailscale du PC pour l'accès distant), token du
//! chat requis, lecture seule.

use eve_chat_common::{
    bind_error_retryable, migrant_file_path, read_token, resolve_bind, runtime_dir, BindRetry,
};
use eve_console::handle_request;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

async fn handle_conn(mut stream: TcpStream, token: String) {
    let mut buf = vec![0u8; 8192];
    let mut total = 0usize;
    loop {
        match stream.read(&mut buf[total..]).await {
            Ok(0) => break,
            Ok(n) => {
                total += n;
                if buf[..total].windows(4).any(|w| w == b"\r\n\r\n") || total == buf.len() {
                    break;
                }
            }
            Err(_) => return,
        }
    }
    let request = String::from_utf8_lossy(&buf[..total]).to_string();
    // Fichiers migrants résolus par fichier à chaque requête
    // (ProgramData si migré, sinon historique — comme le token).
    let (code, content_type, body) = handle_request(
        &request,
        &token,
        &migrant_file_path("status.json"),
        &migrant_file_path("chat.jsonl"),
        &runtime_dir(),
    );
    let reason = match code {
        200 => "OK",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        _ => "Error",
    };
    let response = format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.shutdown().await;
}

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let addr = resolve_bind(std::env::var("EVE_CONSOLE_BIND").ok().as_deref(), 8766);
    let token = read_token().unwrap_or_default();
    if token.is_empty() {
        eprintln!("[eve-console] aucun token trouvé, refus de démarrer");
        std::process::exit(2);
    }
    // T16 §4.6 : bind retry seulement si l'IP Tailscale est absente
    // au démarrage (service avant Tailscale), backoff 1 s -> 30 s,
    // chaque tentative journalisée. AddrInUse et le reste sortent :
    // NSSM AppExit Restart tranche, boucler masquerait le problème.
    let mut retry = BindRetry::new();
    let listener = loop {
        match TcpListener::bind(addr).await {
            Ok(listener) => break listener,
            Err(e) if bind_error_retryable(&e) => {
                let attempt = retry.attempt();
                let delay = retry.record_failure();
                eprintln!(
                    "[eve-console] bind {addr} impossible (tentative {attempt}) : {e} ; nouvel essai dans {} s",
                    delay.as_secs()
                );
                tokio::time::sleep(delay).await;
            }
            Err(e) => {
                eprintln!("[eve-console] bind {addr} impossible, sortie : {e}");
                return Err(e);
            }
        }
    };
    println!("[eve-console] écoute sur http://{addr} (token requis)");
    loop {
        let (stream, _peer) = listener.accept().await?;
        let token = token.clone();
        tokio::spawn(handle_conn(stream, token));
    }
}
