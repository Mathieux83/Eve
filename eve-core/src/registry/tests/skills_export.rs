use super::*;

#[test]
fn skills_user_demande_mathieux_ponytail_implementation_select_specialite() {
    let mut r = seeded61();
    let sel = r
        .select_free(&json!({"specialty": "api serveur",
        "tags": ["websocket"]}))
        .unwrap();
    assert_eq!(sel["agent_id"], 28);
    assert_eq!(sel["free"], true);
    r.apply(
        "agents.assign",
        &json!({"agent_id": 28, "job": "API",
        "stage": "implementation", "user_skills": ["mp-implement"],
        "mathieux_demand": true}),
    )
    .unwrap();
    let card = r.card(28).unwrap();
    let injected: Vec<&str> = card["injected_skills"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(injected.contains(&"ponytail-review"), "{injected:?}");
    assert!(injected.contains(&"mp-implement"), "{injected:?}");
}
#[test]
fn redistribution_ajout_retrait_historique_preserve_rollback_v5() {
    // 3bis.10 : ajout + retrait par reimport seed, aucun doublon,
    // historique preserve ; rollback = export v5 Core, ID conserve.
    let mut r = seeded61();
    r.apply(
        "agents.assign",
        &json!({"agent_id": 28, "job": "API",
        "project_id": "eve-core", "repo_id": "Eve"}),
    )
    .unwrap();
    r.apply(
        "agents.unassign",
        &json!({"agent_id": 28, "outcome": "done",
        "summary": "ok", "lesson": "lecon redistribution"}),
    )
    .unwrap();
    let seed2 = json!({"identities": [
        {"id": 28, "name": "Theo", "role": "worker", "family": "workers",
         "subcategory": "backend/api-serveur", "specialty": "API serveur",
         "tags": ["api", "websocket"], "path": "workers/backend/id-028-theo",
         "skills": {"model_invoked": ["mp-tdd", "rest-api-design"],
                    "manual_named": [], "user_invoked_on_mathieux_demand": []}}
    ]});
    assert_eq!(r.import_seed(&seed2).unwrap(), 0);
    let card = r.card(28).unwrap();
    let model: Vec<&str> = card["skills"]["model_invoked"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(model.contains(&"rest-api-design"), "ajout: {model:?}");
    assert_eq!(card["skills"]["manual_named"].as_array().unwrap().len(), 0);
    assert!(r.memory_export(28).unwrap()["history_md"]
        .as_str()
        .unwrap()
        .contains("lecon redistribution"));
    r.apply("agents.assign", &json!({"agent_id": 28, "job": "Rollback"}))
        .unwrap();
    let export = r.export_v5();
    assert_eq!(export["agents"][0]["identity_id"], 28);
    assert_eq!(export["agents"][0]["family"], "workers");
    r.apply(
        "agents.unassign",
        &json!({"agent_id": 28, "outcome": "done",
        "summary": "rollback rejoue"}),
    )
    .unwrap();
    assert_eq!(r.export_v5()["agents"].as_array().unwrap().len(), 0);
    assert_eq!(r.card(28).unwrap()["free"], true);
}
#[test]
fn export_v5_id_conserve() {
    let mut r = seeded();
    assign_bob(&mut r, "eve-core");
    let export = r.export_v5();
    assert_eq!(export["agents"][0]["agent_id"], 1);
    assert_eq!(export["agents"][0]["name"], "Bob");
    assert_eq!(export["agents"][0]["parent"], "Eve");
}
