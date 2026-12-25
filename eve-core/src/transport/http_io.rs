//! E/S HTTP bas niveau : en-tete, CORS, ecritures JSON/texte/assets.
use super::*;

/// Flux préfixé par les octets déjà lus (en-tête HTTP) pour le handshake WS.
pub(super) struct Prefixed<S> {
    pub(super) prefix: Cursor<Vec<u8>>,
    pub(super) inner: S,
}
impl<S: AsyncRead + Unpin> AsyncRead for Prefixed<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        if self.prefix.position() < self.prefix.get_ref().len() as u64 {
            let pos = self.prefix.position() as usize;
            let data = &self.prefix.get_ref()[pos..];
            let n = data.len().min(buf.remaining());
            buf.put_slice(&data[..n]);
            self.prefix.set_position((pos + n) as u64);
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}
impl<S: AsyncWrite + Unpin> AsyncWrite for Prefixed<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

pub(super) struct RequestHead {
    pub(super) method: String,
    pub(super) path: String,
    pub(super) headers: HashMap<String, String>,
    pub(super) raw: Vec<u8>,
    pub(super) body: Vec<u8>,
}

pub(super) async fn read_head<S: AsyncRead + Unpin>(stream: &mut S) -> Option<RequestHead> {
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 1024];
    let deadline = tokio::time::sleep(Duration::from_secs(10));
    tokio::pin!(deadline);
    loop {
        if let Some(head_end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            // Corps borné (commandes registre) : attendre content-length complet.
            let head_text = String::from_utf8_lossy(&buf[..head_end]).to_lowercase();
            let content_length: usize = head_text
                .lines()
                .find_map(|l| l.strip_prefix("content-length:"))
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or(0);
            if content_length > 8 * 1024 * 1024 {
                return None;
            }
            if buf.len() >= head_end + 4 + content_length {
                break;
            }
        }
        if buf.len() > 8 * 1024 * 1024 + 16 * 1024 {
            break;
        }
        tokio::select! {
            _ = &mut deadline => return None,
            n = stream.read(&mut chunk) => {
                match n {
                    Ok(0) => break,
                    Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    Err(_) => return None,
                }
            }
        }
    }
    let text = String::from_utf8_lossy(&buf).to_string();
    let mut lines = text.lines();
    let first = lines.next()?;
    let mut parts = first.split_whitespace();
    let method = parts.next()?.to_string();
    let path = parts.next()?.to_string();
    let mut headers = HashMap::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_lowercase(), v.trim().to_string());
        }
    }
    let body = buf
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|pos| buf[pos + 4..].to_vec())
        .unwrap_or_default();
    Some(RequestHead {
        method,
        path,
        headers,
        raw: buf,
        body,
    })
}

pub(super) fn is_cors_path(path: &str) -> bool {
    path.starts_with("/api/v1/plans/source-files")
        || path.starts_with("/api/v1/chat/")
        || path.starts_with("/api/v1/panel/")
        || path.starts_with("/api/v1/run")
        || path.starts_with("/api/v1/pty")
        || path == "/api/v1/files"
}

/// En-têtes CORS de l'API chat (étape 5) et panneau (étape 6) : la WebView dashboard
/// (http://tauri.localhost) fetch pagination/pièces jointes avec Bearer,
/// ce qui déclenche un preflight. Écho de l'origine seulement si elle est
/// dans l'allowlist cfg.origins (déjà exigée par origin_allowed) ; aucune
/// ouverture aux autres origines, auth et scopes inchangés.
pub(super) fn cors_headers(origin: Option<&str>, allowed: &[String]) -> String {
    match origin {
        Some(o) if allowed.iter().any(|a| a == o) => {
            format!("access-control-allow-origin: {o}\r\nvary: Origin\r\n")
        }
        _ => String::new(),
    }
}

pub(super) async fn write_json<S: AsyncWrite + Unpin>(stream: &mut S, status: u16, body: &Value) {
    write_json_h(stream, status, body, "").await;
}

pub(super) async fn write_json_h<S: AsyncWrite + Unpin>(
    stream: &mut S,
    status: u16,
    body: &Value,
    extra_headers: &str,
) {
    let text = body.to_string();
    let reason = match status {
        200 => "OK",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        413 => "Payload Too Large",
        426 => "Upgrade Required",
        409 => "Conflict",
        429 => "Too Many Requests",
        501 => "Not Implemented",
        422 => "Unprocessable Entity",
        _ => "Internal Server Error",
    };
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\ncontent-type: application/json\r\ncache-control: no-store\r\ncontent-length: {}\r\n{extra_headers}connection: close\r\n\r\n{text}",
        text.len()
    );
    let _ = stream.write_all(resp.as_bytes()).await;
    let _ = stream.flush().await;
}

pub(super) async fn write_error<S: AsyncWrite + Unpin>(stream: &mut S, err: &ApiError) {
    write_error_h(stream, err, "").await;
}

pub(super) async fn write_error_h<S: AsyncWrite + Unpin>(
    stream: &mut S,
    err: &ApiError,
    extra_headers: &str,
) {
    write_json_h(
        stream,
        err.http_status(),
        &serde_json::to_value(err).unwrap_or(Value::Null),
        extra_headers,
    )
    .await;
}

/// Preflight CORS de l'API chat : sans auth (le navigateur n'envoie pas le
/// Bearer en preflight), la requête réelle reste authentifiée et scopée.
pub(super) async fn write_cors_preflight<S: AsyncWrite + Unpin>(stream: &mut S, cors: &str) {
    let resp = format!(
        "HTTP/1.1 204 No Content\r\n{cors}access-control-allow-methods: GET, POST, PUT, OPTIONS\r\naccess-control-allow-headers: authorization, content-type, if-match\r\naccess-control-max-age: 600\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
    );
    let _ = stream.write_all(resp.as_bytes()).await;
    let _ = stream.flush().await;
}

pub(super) async fn write_text<S: AsyncWrite + Unpin>(
    stream: &mut S,
    status: u16,
    content_type: &str,
    text: &str,
) {
    write_text_h(stream, status, content_type, text, "").await;
}

pub(super) async fn write_text_h<S: AsyncWrite + Unpin>(
    stream: &mut S,
    status: u16,
    content_type: &str,
    text: &str,
    extra_headers: &str,
) {
    let reason = match status {
        200 => "OK",
        404 => "Not Found",
        503 => "Service Unavailable",
        _ => "Error",
    };
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\ncontent-type: {content_type}\r\ncache-control: no-store\r\ncontent-length: {}\r\n{extra_headers}connection: close\r\n\r\n{text}",
        text.len()
    );
    let _ = stream.write_all(resp.as_bytes()).await;
    let _ = stream.flush().await;
}

pub(super) async fn write_bytes_h<S: AsyncWrite + Unpin>(
    stream: &mut S,
    content_type: &str,
    filename: &str,
    bytes: &[u8],
    extra_headers: &str,
) {
    let safe_name: String = filename
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .collect();
    let resp = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: {content_type}\r\ncache-control: no-store\r\ncontent-length: {}\r\ncontent-disposition: attachment; filename=\"{safe_name}\"\r\n{extra_headers}connection: close\r\n\r\n",
        bytes.len()
    );
    let _ = stream.write_all(resp.as_bytes()).await;
    let _ = stream.write_all(bytes).await;
    let _ = stream.flush().await;
}

pub(super) async fn write_asset<S: AsyncWrite + Unpin>(
    stream: &mut S,
    content_type: &str,
    bytes: &[u8],
    extra_headers: &str,
) {
    let resp = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\n{extra_headers}connection: close\r\n\r\n",
        bytes.len()
    );
    let _ = stream.write_all(resp.as_bytes()).await;
    let _ = stream.write_all(bytes).await;
    let _ = stream.flush().await;
}

pub(super) fn bearer(head: &RequestHead) -> Option<String> {
    head.headers
        .get("authorization")
        .and_then(|v| v.strip_prefix("Bearer ").map(|s| s.trim().to_string()))
}
