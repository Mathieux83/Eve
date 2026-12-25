//! Eve Dashboard mobile iPhone (point 5.3 corrige par Mathieux) :
//! le vrai Dashboard (build Vite eve-dashboard/dist) embarque dans Eve
//! Core par build.rs, servi meme origine sur GET /iphone + /assets/*.
//! Aucun secret dans les assets, servis avant auth apres allowlist de
//! pairs et controle origine (transport). Le token iPhone arrive en
//! fragment QR ou colle, reste en localStorage, ne sert que dans le
//! hello WSS meme origine, lecture seule cote serveur et client.
//! Sans dist au moment du cargo build : table vide, 503 honnete.

include!(concat!(env!("OUT_DIR"), "/dashboard_assets.rs"));

pub const DASHBOARD_CSP: &str = "content-security-policy: default-src 'self'; \
    script-src 'self'; style-src 'self' 'unsafe-inline'; \
    img-src 'self' data: blob:; media-src 'self' blob:; \
    font-src 'self' data:; connect-src 'self' ws: wss:; \
    object-src 'none'; base-uri 'none'; form-action 'self'; \
    frame-ancestors 'none'\r\n";

pub const DASHBOARD_MISSING_HTML: &str = "<!DOCTYPE html>\n\
<html lang=\"fr\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
<title>Eve Dashboard - build absent</title></head><body>\
<h1>Eve Dashboard mobile : build absent</h1>\
<p>Eve Core a ete compile avant le build du Dashboard. Ordre requis : \
<code>npm run build</code> dans eve-dashboard, puis rebuild Eve Core. \
Aucune page de substitution.</p></body></html>\n";

pub struct DashboardAsset {
    pub content_type: &'static str,
    pub bytes: &'static [u8],
    pub immutable: bool,
}

fn content_type(path: &str) -> &'static str {
    if path.ends_with(".html") {
        "text/html; charset=utf-8"
    } else if path.ends_with(".js") {
        "text/javascript; charset=utf-8"
    } else if path.ends_with(".css") {
        "text/css; charset=utf-8"
    } else if path.ends_with(".svg") {
        "image/svg+xml"
    } else if path.ends_with(".json") {
        "application/json"
    } else if path.ends_with(".png") {
        "image/png"
    } else if path.ends_with(".ico") {
        "image/x-icon"
    } else if path.ends_with(".woff2") {
        "font/woff2"
    } else {
        "application/octet-stream"
    }
}

/// Lookup exact-match uniquement : aucune traversee, aucun prefixe.
/// /iphone et /iphone/ servent index.html du Dashboard.
pub fn dashboard_asset(path: &str) -> Option<DashboardAsset> {
    let key = match path {
        "/iphone" | "/iphone/" => "/index.html",
        "/favicon.svg" | "/theme-init.js" => path,
        p if p.starts_with("/assets/") && !p.contains("..") => p,
        _ => return None,
    };
    DASHBOARD_ASSETS
        .iter()
        .find(|(url, _)| *url == key)
        .map(|(url, bytes)| DashboardAsset {
            content_type: content_type(url),
            bytes,
            immutable: url.starts_with("/assets/"),
        })
}

pub fn dashboard_embedded() -> bool {
    DASHBOARD_ASSETS
        .iter()
        .any(|(url, _)| *url == "/index.html")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_exact_match_aucune_traversee() {
        assert!(dashboard_asset("/assets/../clients.json").is_none());
        assert!(dashboard_asset("/../clients.json").is_none());
        assert!(dashboard_asset("/api/v1/chat").is_none());
        assert!(dashboard_asset("/iphone-autre").is_none());
        assert_eq!(
            content_type("/assets/x.js"),
            "text/javascript; charset=utf-8"
        );
        assert_eq!(content_type("/index.html"), "text/html; charset=utf-8");
    }
}
