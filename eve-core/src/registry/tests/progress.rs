use super::*;

#[test]
fn progression_officielle_ponderee_estimation_separee_plafond_99() {
    let mut r = seeded();
    assign_bob(&mut r, "eve-core");
    assert_eq!(r.card(1).unwrap()["progress_official_pct"], 0);
    // Sans preuve : refus, inchangée.
    let e = r
        .apply(
            "agents.prove_point",
            &json!({"agent_id": 1, "point_id": "2.1"}),
        )
        .unwrap_err();
    assert_eq!(e.code, "proof_missing");
    r.apply(
        "agents.prove_point",
        &json!({"agent_id": 1, "point_id": "2.1", "evidence": "cargo test: ok"}),
    )
    .unwrap();
    assert_eq!(r.card(1).unwrap()["progress_official_pct"], 60); // 30/50
    r.apply(
        "agents.declare_estimate",
        &json!({"agent_id": 1, "estimate_pct": 80}),
    )
    .unwrap();
    let card = r.card(1).unwrap();
    assert_eq!(card["progress_official_pct"], 60);
    assert_eq!(card["progress_estimate_pct"], 80);
    assert_eq!(
        r.apply(
            "agents.declare_estimate",
            &json!({"agent_id": 1, "estimate_pct": 100})
        )
        .unwrap_err()
        .code,
        "validation_failed"
    );
    r.apply(
        "agents.prove_point",
        &json!({"agent_id": 1, "point_id": "2.2", "evidence": "commit abc"}),
    )
    .unwrap();
    assert_eq!(r.card(1).unwrap()["progress_official_pct"], 99); // plafond avant validation
    r.apply(
        "agents.validate",
        &json!({"agent_id": 1, "evidence": "validateur étape: PASS"}),
    )
    .unwrap();
    assert_eq!(r.card(1).unwrap()["progress_official_pct"], 100);
}
#[test]
fn parent_agregat_officiel_et_blocked_fige() {
    let mut r = seeded();
    assign_bob(&mut r, "eve-core");
    r.apply(
        "agents.assign",
        &json!({
            "agent_id": 28, "job": "Point worker", "parent_agent_id": 1,
            "project_id": "eve-core", "repo_id": "Eve",
            "points": [{"point_id": "w1", "weight": 50}]
        }),
    )
    .unwrap();
    r.apply(
        "agents.prove_point",
        &json!({"agent_id": 28, "point_id": "w1", "evidence": "test ok"}),
    )
    .unwrap();
    // Bob : (0 + 50) / (50 + 50) = 50, estimation de Théo exclue.
    r.apply(
        "agents.declare_estimate",
        &json!({"agent_id": 28, "estimate_pct": 99}),
    )
    .unwrap();
    let bob = r.card(1).unwrap();
    assert_eq!(bob["progress_official_pct"], 50);
    assert_eq!(bob["sub_worker_count"], 1);
    assert_eq!(bob["sub_workers"][0]["name"], "Théo");
    assert_eq!(r.card(0).unwrap()["progress_official_pct"], Value::Null);
    // Blocked : figé, preuve refusée, dénominateur inchangé.
    r.apply(
        "agents.set_status",
        &json!({"agent_id": 28, "status": "blocked", "reason": "attente"}),
    )
    .unwrap();
    assert_eq!(r.card(28).unwrap()["progress_official_pct"], 99);
    assert_eq!(r.card(1).unwrap()["points_total_weight"], 100);
    // done -> running illégal sans nouvelle affectation.
    r.apply(
        "agents.set_status",
        &json!({"agent_id": 28, "status": "done"}),
    )
    .unwrap();
    assert_eq!(
        r.apply(
            "agents.set_status",
            &json!({"agent_id": 28, "status": "running"})
        )
        .unwrap_err()
        .code,
        "invalid_transition"
    );
}
#[test]
fn identite_jamais_reutilisee() {
    let mut r = seeded();
    assert_eq!(
        r.apply(
            "agents.create",
            &json!({"agent_id": 1, "name": "Nouveau", "role": "coordinateur"})
        )
        .unwrap_err()
        .code,
        "name_taken"
    );
    assert_eq!(
        r.apply(
            "agents.create",
            &json!({"agent_id": 2, "name": "Bob", "role": "coordinateur"})
        )
        .unwrap_err()
        .code,
        "name_taken"
    );
    assert_eq!(
        r.apply(
            "agents.create",
            &json!({"agent_id": 30, "name": "Zed", "role": "superviseur"})
        )
        .unwrap_err()
        .code,
        "id_out_of_range"
    );
    r.apply("agents.archive", &json!({"agent_id": 28})).unwrap();
    assert_eq!(
        r.apply(
            "agents.create",
            &json!({"agent_id": 28, "name": "Autre", "role": "worker"})
        )
        .unwrap_err()
        .code,
        "name_taken"
    );
}
#[test]
fn poids_borne_et_progression_sans_overflow() {
    let mut r = seeded();
    // Borne haute : 1_000_001 refusé, 1_000_000 accepté.
    let e = r
        .apply(
            "agents.assign",
            &json!({"agent_id": 1, "job": "Trop lourd",
                    "points": [{"point_id": "p1", "weight": 1_000_001}]}),
        )
        .unwrap_err();
    assert_eq!(e.code, "validation_failed");
    r.apply(
        "agents.assign",
        &json!({"agent_id": 1, "job": "Borne haute",
                "points": [{"point_id": "p1", "weight": 1_000_000}]}),
    )
    .unwrap();
    // Registre hérité/persisté avec poids extrêmes : le calcul ne doit
    // ni paniquer (overflow debug) ni boucler (wrap release).
    let a = r.assignments.iter_mut().find(|a| a.agent_id == 1).unwrap();
    let mk = |id: &str, proven: bool| Point {
        point_id: id.into(),
        title: id.into(),
        weight: u64::MAX,
        proven,
        evidence: None,
        proven_at: None,
    };
    a.points = vec![mk("p1", true), mk("p2", false)];
    let card = r.card(1).unwrap();
    assert_eq!(card["progress_official_pct"], 50);
    assert_eq!(card["progress_own_pct"], 50);
    assert_eq!(card["points_proven_weight"], u64::MAX);
    assert_eq!(card["points_total_weight"], u64::MAX); // saturé, jamais wrap
}
