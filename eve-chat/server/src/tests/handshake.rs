use super::*;

#[test]
fn handshake_header_bearer_ok_roles() {
    assert_eq!(
        authorize_handshake(Some("role=client"), Some("Bearer tok"), "tok"),
        Some(Role::Client)
    );
    assert_eq!(
        authorize_handshake(Some("role=bridge"), Some("bearer tok"), "tok"),
        Some(Role::Bridge)
    );
}

#[test]
fn handshake_refuse_token_query_meme_correct() {
    // Le secret en query est refuse, meme correct, meme avec header valide :
    // aucun canal d'URL ne doit survivre (historique/logs).
    assert_eq!(
        authorize_handshake(Some("token=tok&role=client"), None, "tok"),
        None
    );
    assert_eq!(
        authorize_handshake(Some("token=tok&role=client"), Some("Bearer tok"), "tok"),
        None
    );
    assert_eq!(
        authorize_handshake(Some("role=bridge&token=faux"), Some("Bearer tok"), "tok"),
        None
    );
}

#[test]
fn handshake_refuse_absent_faux_basic_role_inconnu() {
    assert_eq!(authorize_handshake(Some("role=client"), None, "tok"), None);
    assert_eq!(
        authorize_handshake(Some("role=client"), Some("Bearer faux"), "tok"),
        None
    );
    assert_eq!(
        authorize_handshake(Some("role=client"), Some("Basic tok"), "tok"),
        None
    );
    assert_eq!(
        authorize_handshake(Some("role=admin"), Some("Bearer tok"), "tok"),
        None
    );
    assert_eq!(authorize_handshake(None, Some("Bearer tok"), "tok"), None);
    // Token serveur vide = ferme.
    assert_eq!(
        authorize_handshake(Some("role=client"), Some("Bearer tok"), ""),
        None
    );
}
