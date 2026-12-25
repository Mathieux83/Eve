use super::*;

#[test]
fn role_range_hierarchie_corrigee_et_seed_61() {
    // Hierarchie corrigee Mathieux 25/12 : 1-5 coordinateurs, 6-15 superviseurs.
    assert_eq!(role_range("coordinateur"), Some((1, 5, "coordinateurs")));
    assert_eq!(role_range("coordinatrice"), Some((1, 5, "coordinateurs")));
    assert_eq!(role_range("superviseur"), Some((6, 15, "superviseurs")));
    assert_eq!(role_range("superviseuse"), Some((6, 15, "superviseurs")));
    assert_eq!(role_range("superviseure"), Some((6, 15, "superviseurs")));
    let seed: Value = serde_json::from_str(include_str!("../../../registry-seed.json")).unwrap();
    let mut r = Registry::default();
    assert_eq!(r.import_seed(&seed).unwrap(), 61);
    assert_eq!(r.identity(1).unwrap().role, "coordinateur");
    assert_eq!(r.identity(1).unwrap().family, "coordinateurs");
    assert_eq!(r.identity(5).unwrap().role, "coordinateur");
    assert_eq!(r.identity(6).unwrap().role, "superviseur");
    assert_eq!(r.identity(7).unwrap().name, "Phil");
    assert_eq!(r.identity(11).unwrap().role, "superviseur");
    assert_eq!(r.identity(11).unwrap().family, "superviseurs");
    assert_eq!(r.identity(15).unwrap().role, "superviseur");
    assert_eq!(r.import_seed(&seed).unwrap(), 0, "double import idempotent");
    assert!(r.divergences.is_empty(), "{:?}", r.divergences);
}
#[test]
fn seed_idempotent_et_divergence_signalee() {
    let mut r = seeded();
    let seed = json!({"identities": [{"id": 1, "name": "Robert", "role": "coordinateur"}]});
    assert_eq!(r.import_seed(&seed).unwrap(), 0);
    assert_eq!(r.identity(1).unwrap().name, "Bob");
    assert_eq!(r.divergences.len(), 1);
}
#[test]
fn double_affectation_refusee_et_historique_separe() {
    let mut r = seeded();
    assign_bob(&mut r, "projet-a");
    let e = r
        .apply("agents.assign", &json!({"agent_id": 1, "job": "Autre"}))
        .unwrap_err();
    assert_eq!(e.code, "already_assigned");
    r.apply(
        "agents.unassign",
        &json!({"agent_id": 1, "outcome": "done", "summary": "A fini"}),
    )
    .unwrap();
    assign_bob(&mut r, "projet-b");
    assert_eq!(
        r.history(1, "projet-a", "")["history"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        r.history(1, "projet-b", "")["history"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let export = r.memory_export(1).unwrap();
    let history = export["history_md"].as_str().unwrap();
    assert!(history.contains("### projet-a / Eve"));
    assert!(history.contains("### projet-b / Eve"));
}
