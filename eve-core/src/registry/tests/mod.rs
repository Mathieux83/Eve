use super::*;
use serde_json::json;

mod metadata;
mod progress;
mod seed;
mod skills_export;
mod spawn;

pub(super) fn seeded() -> Registry {
    let mut r = Registry::default();
    let seed = json!({"identities": [
        {"id": 0, "name": "Eve", "role": "coordinatrice générale", "category": "direction", "directory": "direction/id-000-eve"},
        {"id": 1, "name": "Bob", "role": "coordinateur", "category": "coordinateurs", "directory": "coordinateurs/id-001-bob"},
        {"id": 28, "name": "Théo", "role": "worker", "category": "workers", "directory": "workers/id-028-theo"}
    ]});
    assert_eq!(r.import_seed(&seed).unwrap(), 3);
    r
}
pub(super) fn assign_bob(r: &mut Registry, project: &str) {
    r.apply(
        "agents.assign",
        &json!({
            "agent_id": 1, "job": "Supervision étape 2", "parent_agent_id": 0,
            "project_id": project, "repo_id": "Eve",
            "points": [{"point_id": "2.1", "weight": 30}, {"point_id": "2.2", "weight": 20}]
        }),
    )
    .unwrap();
}

pub(super) fn seeded61() -> Registry {
    let mut r = Registry::default();
    let seed = json!({"identities": [
        {"id": 2, "name": "Kevin", "role": "coordinateur", "family": "coordinateurs",
         "subcategory": "coordination", "specialty": "backend API/WebSocket",
         "tags": ["backend", "api", "websocket"], "path": "coordinateurs/id-002-kevin",
         "skills": {"core_socle": ["mp-grilling"], "model_invoked": ["mp-code-review", "ponytail-review"],
                    "manual_named": ["security-audit"], "user_invoked_on_mathieux_demand": ["mp-implement"]}},
        {"id": 28, "name": "Theo", "role": "worker", "family": "workers",
         "subcategory": "backend/api-serveur", "specialty": "API serveur",
         "tags": ["api", "websocket"], "path": "workers/backend/id-028-theo",
         "skills": {"model_invoked": ["mp-tdd", "ponytail-review"],
                    "manual_named": ["security-audit"], "user_invoked_on_mathieux_demand": ["mp-implement"]}},
        {"id": 29, "name": "Eva", "role": "worker", "family": "workers",
         "subcategory": "backend/api-serveur", "specialty": "API serveur",
         "tags": ["api"], "path": "workers/backend/id-029-eva",
         "skills": {"model_invoked": ["mp-tdd"], "manual_named": [], "user_invoked_on_mathieux_demand": []}}
    ]});
    assert_eq!(r.import_seed(&seed).unwrap(), 3);
    r
}
