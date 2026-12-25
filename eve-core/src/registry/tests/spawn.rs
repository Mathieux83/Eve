use super::*;

#[test]
fn selection_libre_criteres_et_aucun_libre_type() {
    let mut r = seeded61();
    r.apply("agents.assign", &json!({"agent_id": 28, "job": "API"}))
        .unwrap();
    let sel = r
        .select_free(
            &json!({"family": "workers", "subcategory": "backend/api-serveur", "tags": ["api"]}),
        )
        .unwrap();
    assert_eq!(sel["agent_id"], 29);
    r.apply("agents.assign", &json!({"select": {"family": "workers", "subcategory": "backend/api-serveur"}, "job": "API 2"})).unwrap();
    assert_eq!(r.card(29).unwrap()["status"], "running");
    let e = r
        .select_free(&json!({"family": "workers", "subcategory": "backend/api-serveur"}))
        .unwrap_err();
    assert_eq!(e.code, "no_free_agent");
    let e = r
        .apply("agents.assign", &json!({"agent_id": 29, "job": "bis"}))
        .unwrap_err();
    assert_eq!(e.code, "already_assigned");
}
#[test]
fn spawn_preuve_identite_et_skills_injectes_selon_etape() {
    let mut r = seeded61();
    let spawn = json!({"agent_id": 28, "name": "Theo", "role": "worker", "family": "workers",
        "subcategory": "backend/api-serveur", "directory": "workers/backend/id-028-theo",
        "files_loaded": ["AGENTS.md", "PROFILE.md", "HISTORY.md"]});
    let e = r
        .apply(
            "agents.assign",
            &json!({"agent_id": 28, "job": "API", "spawn": spawn,
        "stage": "implementation", "user_skills": ["mp-implement"]}),
        )
        .unwrap_err();
    assert_eq!(e.code, "user_invoked_requires_mathieux");
    assert_eq!(r.card(28).unwrap()["status"], "idle");
    let e = r
        .apply(
            "agents.assign",
            &json!({"agent_id": 28, "job": "API", "spawn": spawn,
        "manual_skills": ["ponytail-help"]}),
        )
        .unwrap_err();
    assert_eq!(e.code, "skill_not_authorized");
    let mut bad = spawn.clone();
    bad["files_loaded"] = json!(["AGENTS.md", "PROFILE.md"]);
    let e = r
        .apply(
            "agents.assign",
            &json!({"agent_id": 28, "job": "API", "spawn": bad}),
        )
        .unwrap_err();
    assert_eq!(e.code, "proof_missing");
    r.apply(
        "agents.assign",
        &json!({"agent_id": 28, "job": "API", "spawn": spawn,
        "stage": "grill", "manual_skills": ["security-audit"],
        "project_id": "eve-core", "repo_id": "Eve"}),
    )
    .unwrap();
    let card = r.card(28).unwrap();
    assert_eq!(card["identity_loaded"], true);
    assert_eq!(card["free"], false);
    let injected: Vec<&str> = card["injected_skills"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(injected.contains(&"mp-tdd") && injected.contains(&"security-audit"));
    assert!(
        !injected.contains(&"ponytail-review"),
        "ponytail jamais en grill: {injected:?}"
    );
    assert_eq!(card["spawn"]["files_loaded"].as_array().unwrap().len(), 3);
    let export = r.export_v5();
    let a = &export["agents"][0];
    assert_eq!(a["identity_id"], 28);
    assert_eq!(a["family"], "workers");
    assert_eq!(a["subcategory"], "backend/api-serveur");
    assert!(a["tags"].as_array().unwrap().iter().any(|t| t == "api"));
    assert_eq!(a["identity_loaded"], true);
    assert!(a["injected_skills"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t == "mp-tdd"));
}
#[test]
fn fin_run_libere_memoire_par_projet_repo_et_reaffectation() {
    let mut r = seeded61();
    r.apply(
        "agents.assign",
        &json!({"agent_id": 2, "job": "Points 3bis",
        "project_id": "eve-core", "repo_id": "Eve"}),
    )
    .unwrap();
    r.apply(
        "agents.unassign",
        &json!({"agent_id": 2, "outcome": "failed",
        "summary": "echec prouve", "lesson": "timeout global"}),
    )
    .unwrap();
    let card = r.card(2).unwrap();
    assert_eq!(card["status"], "idle");
    assert_eq!(card["free"], true);
    let export = r.memory_export(2).unwrap();
    let history = export["history_md"].as_str().unwrap();
    assert!(history.contains("timeout global"), "{history}");
    assert!(history.contains("eve-core / Eve"), "{history}");
    assert!(history.contains("failed"), "{history}");
    r.apply("agents.assign", &json!({"agent_id": 2, "job": "Reprise"}))
        .unwrap();
    assert_eq!(r.card(2).unwrap()["status"], "running");
}
