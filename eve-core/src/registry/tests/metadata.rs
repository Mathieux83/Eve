use super::*;

#[test]
fn registre_61_testeurs_metadonnees_refresh_et_compat_persistee() {
    // Persisté 51 sans les nouveaux champs : serde default, aucun crash.
    let old: Registry = serde_json::from_value(json!({"identities":[
        {"agent_id":37,"name":"Iris","role":"worker","category":"workers","directory":"workers/id-037-iris"}
    ]})).unwrap();
    assert_eq!(old.card(37).unwrap()["family"], "");
    assert_eq!(old.card(37).unwrap()["tags"], json!([]));
    // Resync seed61 sur existant même id/nom/rôle : métadonnées rafraîchies,
    // testeur/testeuse 51-60 importés, 0 divergence.
    let mut r = old;
    let seed = json!({"identities":[
        {"id":37,"name":"Iris","role":"worker","family":"workers","subcategory":"backend/jobs-integrations",
         "specialty":"jobs et intégrations","tags":["jobs","files"],"path":"workers/backend/jobs-integrations/id-037-iris",
         "skills":{"model_invoked":["mp-tdd"],"manual_named":["security-audit"],"user_invoked_on_mathieux_demand":[]}},
        {"id":51,"name":"Hugo","role":"testeur","family":"testeurs","subcategory":"fonctionnel-regression",
         "specialty":"tests fonctionnels","tags":["régression"],"path":"testeurs/fonctionnel-regression/id-051-hugo",
         "skills":{"model_invoked":["mp-tdd"]}},
        {"id":52,"name":"Mia","role":"testeuse","category":"testeurs","directory":"testeurs/id-052-mia"}
    ]});
    assert_eq!(r.import_seed(&seed).unwrap(), 2);
    assert!(r.divergences.is_empty(), "{:?}", r.divergences);
    let iris = r.card(37).unwrap();
    assert_eq!(iris["family"], "workers");
    assert_eq!(iris["subcategory"], "backend/jobs-integrations");
    assert_eq!(iris["specialty"], "jobs et intégrations");
    assert_eq!(iris["tags"], json!(["jobs", "files"]));
    assert_eq!(iris["skills"]["model_invoked"], json!(["mp-tdd"]));
    assert_eq!(
        iris["directory"],
        "workers/backend/jobs-integrations/id-037-iris"
    );
    assert_eq!(r.card(51).unwrap()["family"], "testeurs");
    assert_eq!(r.card(52).unwrap()["category"], "testeurs");
    // Divergence nom/rôle : signalée, métadonnées NON rafraîchies.
    let bad = json!({"identities":[{"id":37,"name":"Autre","role":"worker","specialty":"écrasé"}]});
    assert_eq!(r.import_seed(&bad).unwrap(), 0);
    assert_eq!(r.divergences.len(), 1);
    assert_eq!(r.card(37).unwrap()["specialty"], "jobs et intégrations");
    // create/set_role : métadonnées optionnelles.
    r.apply(
        "agents.create",
        &json!({"agent_id":53,"name":"Noah","role":"testeur",
        "family":"testeurs","subcategory":"ui-responsive","specialty":"UI responsive",
        "tags":["ui"],"path":"testeurs/ui-responsive/id-053-noah",
        "skills":{"model_invoked":["ui-review"]}}),
    )
    .unwrap();
    assert_eq!(r.card(53).unwrap()["subcategory"], "ui-responsive");
    r.apply(
        "agents.set_role",
        &json!({"agent_id":53,"role":"testeur","specialty":"UI + a11y"}),
    )
    .unwrap();
    assert_eq!(r.card(53).unwrap()["specialty"], "UI + a11y");
    assert_eq!(r.card(53).unwrap()["family"], "testeurs");
}
#[test]
fn snapshot_assignments_memory_pour_compteurs_et_journal() {
    let mut r = seeded();
    assign_bob(&mut r, "status-source");
    r.apply(
        "agents.set_status",
        &json!({"agent_id": 1, "status": "done", "reason": "preuve"}),
    )
    .unwrap();
    r.apply(
        "agents.unassign",
        &json!({"agent_id": 1, "outcome": "done", "summary": "preuve"}),
    )
    .unwrap();
    let snap = r.snapshot();
    assert_eq!(snap["assignments"][0]["agent_id"], 1);
    assert_eq!(snap["assignments"][0]["outcome"], "done");
    assert!(snap["assignments"][0]["ended_at"].is_string());
    assert!(!snap["memory"]["1"].as_array().unwrap().is_empty());
    assert_eq!(r.latest_assignment(1)["outcome"], "done");
}
