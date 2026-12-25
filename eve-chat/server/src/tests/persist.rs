use super::*;

#[test]
fn eve_system_garde_schema_et_taille() {
    assert!(eve_system_valide(
        &serde_json::json!({"schema": 1, "cpu": {}})
    ));
    // non-objet rejete
    assert!(!eve_system_valide(&serde_json::json!([1, 2, 3])));
    assert!(!eve_system_valide(&serde_json::json!("texte")));
    assert!(!eve_system_valide(&serde_json::Value::Null));
    // schema absent ou different de 1 rejete
    assert!(!eve_system_valide(&serde_json::json!({"cpu": {}})));
    assert!(!eve_system_valide(&serde_json::json!({"schema": 2})));
    assert!(!eve_system_valide(&serde_json::json!({"schema": "1"})));
    // borne 64 Kio serialise : exactement 65536 accepte, 65537 rejete
    let base = serde_json::to_string(&serde_json::json!({"schema": 1, "pad": ""}))
        .unwrap()
        .len();
    let ok = serde_json::json!({"schema": 1, "pad": "x".repeat(65536 - base)});
    assert_eq!(serde_json::to_string(&ok).unwrap().len(), 65536);
    assert!(eve_system_valide(&ok));
    let trop = serde_json::json!({"schema": 1, "pad": "x".repeat(65537 - base)});
    assert!(!eve_system_valide(&trop));
}

#[test]
fn tmp_persist_unique_par_appel() {
    let path = std::path::Path::new("eve-system.json");
    let a = tmp_path_for(path);
    let b = tmp_path_for(path);
    assert_ne!(a, b, "deux tmp successifs doivent differer");
    let pid = std::process::id().to_string();
    assert!(a.to_string_lossy().contains(&pid), "tmp={a:?}");
    assert_eq!(a.parent(), path.parent());
}

#[test]
fn persist_json_atomique() {
    let dir = std::env::temp_dir().join(format!("eve-t10-persist-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("eve-system.json");
    let value = serde_json::json!({"schema": 1, "gpu": null, "cpu": {"global_pct": 23.5}});
    persist_json(&path, &value).unwrap();
    let read_back: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(read_back, value);
    let restes: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(restes.is_empty(), "aucun tmp ne doit rester : {restes:?}");
    // Deuxieme ecriture : remplace atomiquement.
    let value2 = serde_json::json!({"schema": 1, "gpu": null, "cpu": {"global_pct": 50.0}});
    persist_json(&path, &value2).unwrap();
    let read_back2: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(read_back2, value2);
    let _ = std::fs::remove_dir_all(&dir);
}
