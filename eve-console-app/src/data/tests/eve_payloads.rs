use super::*;

// --- T10 F1 : parse eve-system.json (schéma réel bridge-t10) ---

const EVE_SYSTEM_FIXTURE: &str = r#"{
  "schema": 1,
  "generated_at": "2026-12-21T09:39:34.926414891+00:00",
  "host": {"hostname": "htch-runtime", "os": "Linux", "uptime_s": 5097, "processes": 12},
  "cpu": {"cores": 4, "global_pct": 13.35559265442404,
          "per_core_pct": [14.333333333333334, 13.043478260869565, 16.05351170568562, 10.0],
          "load1": 0.78, "load5": 0.78, "load15": 0.55},
  "memory": {"total_kb": 8189768, "available_kb": 781972, "used_kb": 1719416,
             "swap_total_kb": 1048572, "swap_free_kb": 566468,
             "mem_total_kb": 8189768, "balloon_kb": 5688380, "mem_available_kb": 781972,
             "mem_used_effective_pct": 68.73847639790388, "swap_used_pct": 45.97719565275441,
             "zswapped_kb": 383484, "zswap_kb": 141540,
             "psi_memory_some_avg60": 0.13, "psi_cpu_some_avg60": 4.53,
             "total_effective_kb": 2501388, "used_effective_kb": 1719416,
             "ram_pressure_alert": false},
  "disks": [{"mount": "/", "total_bytes": 8053063680, "used_bytes": 650268672, "free_bytes": 7402795008},
            {"mount": "~", "total_bytes": 161042399232, "used_bytes": 8264966144, "free_bytes": 152777433088}],
  "gpu": null
}"#;

#[test]
fn parse_eve_system_complet() {
    let sys = parse_eve_system(EVE_SYSTEM_FIXTURE).expect("fixture exemple valide");
    assert_eq!(sys.schema, Some(1));
    assert!(sys.generated_at.is_some(), "generated_at RFC3339 parsé");
    assert_eq!(sys.host.hostname, "htch-runtime");
    assert_eq!(sys.host.os, "Linux");
    assert_eq!(sys.host.uptime_s, Some(5097));
    assert_eq!(sys.host.processes, Some(12));
    assert_eq!(sys.cpu.cores, 4);
    let g = sys.cpu.global_pct.expect("global présent");
    assert!((g - 13.3556).abs() < 0.01, "global={g}");
    assert_eq!(sys.cpu.per_core_pct.len(), 4);
    assert!((sys.cpu.per_core_pct[0].expect("cœur 0") - 14.3333).abs() < 0.01);
    assert_eq!(sys.cpu.load1, Some(0.78));
    assert_eq!(sys.memory.balloon_kb, Some(5688380));
    assert_eq!(sys.memory.zswapped_kb, Some(383484));
    assert_eq!(sys.memory.zswap_kb, Some(141540));
    assert!(!sys.memory.ram_pressure_alert);
    assert_eq!(sys.disks.len(), 2);
    assert_eq!(sys.disks[0].mount, "/");
    assert_eq!(sys.disks[0].total_bytes, 8053063680);
    assert!(sys.gpu.is_none(), "gpu null = aucun GPU (VM)");
}

#[test]
fn jauge_ram_effective_exemple() {
    // Piège T10 : used_kb/total_kb donnerait 21 % (faux) et
    // (total-available)/total ~90 % (naïf balloon). La jauge doit
    // valoir mem_used_effective_pct = 68,74 %.
    let sys = parse_eve_system(EVE_SYSTEM_FIXTURE).expect("fixture");
    let pct = sys.memory.ram_pct_effective().expect("pct effectif");
    assert!((pct - 68.7385).abs() < 0.01, "pct={pct}");
    assert!(pct > 60.0 && pct < 75.0, "ni 21 % ni 90 % : {pct}");
    assert_eq!(sys.memory.ram_used_effective_kb(), Some(1719416));
    assert_eq!(sys.memory.ram_total_effective_kb(), Some(2501388));
}

#[test]
fn parse_eve_system_champs_absents() {
    // Tolérance totale : champs manquants/null -> défauts, jamais de panic.
    let sys = parse_eve_system("{}").expect("objet vide accepté");
    assert!(sys.generated_at.is_none());
    assert!(sys.cpu.global_pct.is_none());
    assert!(sys.cpu.per_core_pct.is_empty());
    assert!(sys.host.processes.is_none());
    assert!(sys.memory.ram_pct_effective().is_none());
    assert!(sys.gpu.is_none());
    assert!(sys.disks.is_empty());

    // Premier échantillon bridge : global null, per_core tout null
    // (longueur == cores) ; ancien format tableau vide toléré aussi.
    let premier = parse_eve_system(
        r#"{"cpu":{"cores":2,"global_pct":null,"per_core_pct":[null,null]},"host":{"processes":null},"memory":{"swap_used_pct":null,"balloon_kb":null,"psi_memory_some_avg60":null}}"#,
    )
    .expect("premier échantillon");
    assert!(premier.cpu.global_pct.is_none(), "pas de faux 0 %");
    assert_eq!(premier.cpu.per_core_pct, vec![None, None]);
    assert!(premier.host.processes.is_none());
    assert!(premier.memory.swap_used_pct.is_none());
    assert!(premier.memory.balloon_kb.is_none());

    let ancien =
        parse_eve_system(r#"{"cpu":{"cores":4,"per_core_pct":[]}}"#).expect("ancien format");
    assert!(ancien.cpu.per_core_pct.is_empty());

    let gpu = parse_eve_system(
        r#"{"gpu":{"name":"RTX Test","usage_pct":42.0,"vram_used_mb":100,"vram_total_mb":8000,"temp_c":55}}"#,
    )
    .expect("gpu présent");
    let gpu = gpu.gpu.expect("gpu parsé");
    assert_eq!(gpu.name, "RTX Test");
    assert_eq!(gpu.usage_pct, Some(42.0));
    assert_eq!(gpu.vram_total_mb, Some(8000));

    assert!(parse_eve_system("pas du json").is_err());
}

#[test]
fn parse_eve_system_nulls_partout() {
    // Tolérance totale (fix review) : un null sur un champ
    // non-Option retombe sur le défaut, jamais de rejet du
    // snapshot entier.
    let sys = parse_eve_system(
        r#"{"schema":1,"generated_at":null,"host":null,"cpu":null,"memory":null,"disks":null,"gpu":null}"#,
    )
    .expect("nulls racine acceptes");
    assert_eq!(sys.host.hostname, "");
    assert_eq!(sys.cpu.cores, 0);
    assert!(sys.cpu.per_core_pct.is_empty());
    assert!(!sys.memory.ram_pressure_alert);
    assert!(sys.disks.is_empty());

    let sys = parse_eve_system(
        r#"{"host":{"hostname":null,"os":null,"uptime_s":null},"cpu":{"cores":null,"per_core_pct":null,"global_pct":null},"memory":{"ram_pressure_alert":null},"disks":[{"mount":null,"total_bytes":null,"used_bytes":null,"free_bytes":null}],"gpu":{"name":null}}"#,
    )
    .expect("nulls imbriques acceptes");
    assert_eq!(sys.host.os, "");
    assert!(sys.cpu.per_core_pct.is_empty());
    assert!(!sys.memory.ram_pressure_alert);
    assert_eq!(sys.disks.len(), 1);
    assert_eq!(sys.disks[0].mount, "");
    assert_eq!(sys.disks[0].total_bytes, 0);
    assert_eq!(sys.gpu.expect("gpu").name, "");

    // Types faux : rejet propre conserve.
    assert!(parse_eve_system(r#"{"host":42}"#).is_err());
    assert!(parse_eve_system(r#"{"cpu":{"cores":"x"}}"#).is_err());
    assert!(parse_eve_system(r#"{"disks":{}}"#).is_err());
}

#[test]
fn parse_eve_system_schema() {
    // Schema absent ou 1 accepte ; tout autre schema rejete
    // proprement (erreur explicite affichee en system_error).
    assert!(parse_eve_system("{}").is_ok());
    assert!(parse_eve_system(r#"{"schema":1}"#).is_ok());
    let err = parse_eve_system(r#"{"schema":2}"#).expect_err("schema 2 rejete");
    assert!(err.contains("schéma 2"), "{err}");
    assert!(parse_eve_system(r#"{"schema":0}"#).is_err());
}

#[test]
fn classify_eve_system() {
    let base = std::path::Path::new(r"C:\Users\Public\eve-chat");
    assert_eq!(
        classify_path(&base.join("eve-system.json")),
        SourceKind::EveSystem
    );
}

// --- T12 F3a : panneau Eve (eve-info + eve_file_write) ---

const EVE_INFO_FIXTURE: &str = r##"{
  "schema": 1,
  "generated_at": "2026-12-21T09:44:19+00:00",
  "settings": {"agent_name": "Eve", "model": "Muse Spark", "timezone": "Europe/Paris",
    "proactivity": "Messages proactifs légers et peu nombreux.", "hostname": "htch-runtime",
    "os": "Ubuntu 24.04.5 LTS"},
  "config_files": [
    {"key": "agents", "name": "AGENTS.md", "path": "~/AGENTS.md", "size_bytes": 21812,
     "mtime": "2026-12-21T09:43:08+00:00", "sha256": "d62ce702bb350000000000000000000000000000000000000000000000000000", "content": "# AGENTS\n"},
    {"key": "soul", "name": "SOUL.md", "path": "~/SOUL.md", "size_bytes": 10908,
     "mtime": "2026-12-20T23:51:46+00:00", "sha256": "2829915b94bd0000000000000000000000000000000000000000000000000000", "content": "# SOUL\n"},
    {"key": "identity", "name": "IDENTITY.md", "path": "~/IDENTITY.md", "size_bytes": 184,
     "mtime": "2026-12-12T16:07:44+00:00", "sha256": "f6b7136158710000000000000000000000000000000000000000000000000000", "content": "- **Name:** Eve\n"},
    {"key": "user", "name": "USER.md", "path": "~/USER.md", "size_bytes": 2492,
     "mtime": "2026-12-20T17:43:09+00:00", "sha256": "a6127318c4e90000000000000000000000000000000000000000000000000000", "content": "# USER\n"},
    {"key": "memory", "name": "MEMORY.md", "path": "~/MEMORY.md", "size_bytes": 37459,
     "mtime": "2026-12-21T09:44:00+00:00", "sha256": "6ce43bc0bb6c0000000000000000000000000000000000000000000000000000", "content": "# MEMORY\n"},
    {"key": "tools", "name": "TOOLS.md", "path": "~/TOOLS.md", "size_bytes": 15051,
     "mtime": "2026-12-21T02:36:28+00:00", "sha256": "02b928ae40fb0000000000000000000000000000000000000000000000000000", "content": "# TOOLS\nligne marqueur\n"},
    {"key": "proactive", "name": "PROACTIVE_PREFERENCES.md", "path": "~/PROACTIVE_PREFERENCES.md", "size_bytes": 496,
     "mtime": "2026-12-08T21:02:08+00:00", "sha256": "f2f64550148a0000000000000000000000000000000000000000000000000000", "content": "# PROACTIF\n", "truncated": true}
  ],
  "skills": [
    {"name": "code-review", "description": "Review the changes since a fixed point.", "dir": "mp-code-review"},
    {"name": "ui-review", "description": "Review any user interface.", "dir": "ui-review"}
  ],
  "tools": [
    {"name": "rustc", "version": "rustc 1.100.1 (20ddd0171 2026-11-25)"},
    {"name": "node", "version": "v24.11.1"}
  ]
}"##;

#[test]
fn parse_eve_info_complet() {
    let info = parse_eve_info(EVE_INFO_FIXTURE).expect("fixture exemple réel valide");
    assert_eq!(info.schema, Some(1));
    assert!(info.generated_at.is_some(), "generated_at RFC3339 parsé");
    assert_eq!(info.settings.agent_name, "Eve");
    assert_eq!(info.settings.model.as_deref(), Some("Muse Spark"));
    assert_eq!(info.settings.timezone, "Europe/Paris");
    assert!(info.settings.proactivity.contains("proactifs"));
    assert_eq!(info.settings.hostname, "htch-runtime");
    assert_eq!(info.settings.os, "Ubuntu 24.04.5 LTS");
    assert_eq!(info.config_files.len(), 7);
    let keys: Vec<&str> = info.config_files.iter().map(|f| f.key.as_str()).collect();
    assert_eq!(
        keys,
        vec![
            "agents",
            "soul",
            "identity",
            "user",
            "memory",
            "tools",
            "proactive"
        ]
    );
    let tools = &info.config_files[5];
    assert_eq!(tools.name, "TOOLS.md");
    assert_eq!(tools.size_bytes, 15051);
    assert!(tools.mtime.is_some());
    assert!(tools.sha256.starts_with("02b928ae"));
    assert!(tools.content.contains("ligne marqueur"));
    assert!(!tools.truncated);
    assert!(
        info.config_files[6].truncated,
        "truncated explicite conservé"
    );
    assert_eq!(info.skills.len(), 2);
    assert_eq!(info.skills[0].dir, "mp-code-review");
    assert_eq!(info.tools.len(), 2);
    assert_eq!(info.tools[1].version, "v24.11.1");
}

#[test]
fn parse_eve_info_nulls_et_schema() {
    // Tolérance totale : null sur champ non-Option -> défaut.
    let info = parse_eve_info(
        r#"{"schema":1,"generated_at":null,"settings":null,"config_files":null,"skills":null,"tools":null}"#,
    )
    .expect("nulls racine acceptés");
    assert_eq!(info.settings.agent_name, "");
    assert!(info.settings.model.is_none());
    assert!(info.config_files.is_empty());

    let info = parse_eve_info(
        r#"{"settings":{"agent_name":null,"model":null,"timezone":null,"proactivity":null,"hostname":null,"os":null},"config_files":[{"key":null,"name":null,"path":null,"size_bytes":null,"mtime":null,"sha256":null,"content":null,"truncated":null}],"skills":[{"name":null,"description":null,"dir":null}],"tools":[{"name":null,"version":null}]}"#,
    )
    .expect("nulls imbriqués acceptés");
    assert_eq!(info.config_files[0].content, "");
    assert_eq!(info.config_files[0].size_bytes, 0);
    assert!(info.config_files[0].mtime.is_none());
    assert!(!info.config_files[0].truncated);
    assert_eq!(info.skills[0].name, "");

    // Objet vide + schéma absent tolérés ; modèle null = non renseigné.
    let info = parse_eve_info("{}").expect("objet vide accepté");
    assert!(info.settings.model.is_none());

    // Schéma ≠ 1 rejeté explicitement.
    let err = parse_eve_info(r#"{"schema":2}"#).expect_err("schéma 2 rejeté");
    assert!(err.contains("schéma 2"), "{err}");
    assert!(parse_eve_info(r#"{"schema":0}"#).is_err());

    // Types faux : rejet propre conservé.
    assert!(parse_eve_info(r#"{"settings":42}"#).is_err());
    assert!(parse_eve_info(r#"{"config_files":{}}"#).is_err());
    assert!(parse_eve_info(r#"{"config_files":[{"size_bytes":"x"}]}"#).is_err());
    assert!(parse_eve_info("pas du json").is_err());
}

#[test]
fn parse_eve_info_plafonds() {
    // Plafonds de rendu : un eve-info adverse ne fait pas exploser l'UI.
    let skills: Vec<serde_json::Value> = (0..900)
        .map(|i| serde_json::json!({"name": format!("skill-{i}"), "description": "d".repeat(5000), "dir": "x"}))
        .collect();
    let tools: Vec<serde_json::Value> = (0..900)
        .map(|i| serde_json::json!({"name": format!("tool-{i}"), "version": "v".repeat(2000)}))
        .collect();
    let big_content = "a".repeat(600 * 1024);
    let json = serde_json::json!({
        "schema": 1,
        "settings": {"proactivity": "p".repeat(20000)},
        "config_files": (0..40).map(|i| serde_json::json!({
            "key": format!("k{i}"), "name": "F.md", "path": "~/F.md",
            "size_bytes": 1, "sha256": "abc", "content": big_content
        })).collect::<Vec<_>>(),
        "skills": skills,
        "tools": tools
    })
    .to_string();
    let info = parse_eve_info(&json).expect("adverse plafonné");
    assert!(
        info.config_files.len() <= 16,
        "config_files={}",
        info.config_files.len()
    );
    assert!(info.skills.len() <= 512, "skills={}", info.skills.len());
    assert!(info.tools.len() <= 256, "tools={}", info.tools.len());
    assert!(info.settings.proactivity.chars().count() <= 4096);
    assert!(info.skills[0].description.chars().count() <= 1000);
    assert!(info.tools[0].version.chars().count() <= 256);
    let f = &info.config_files[0];
    assert!(f.content.len() <= 512 * 1024, "content={}", f.content.len());
    assert!(f.truncated, "contenu plafonné marqué truncated");
}

#[test]
fn classify_eve_info() {
    let base = std::path::Path::new(r"C:\Users\Public\eve-chat");
    assert_eq!(
        classify_path(&base.join("eve-info.json")),
        SourceKind::EveInfo
    );
}

#[test]
fn eve_file_write_result_enveloppes() {
    // ok
    let ev = parse_ws_envelope(
        r#"{"type":"eve_file_write_result","id":"w1","status":"ok","new_sha256":"abc123","mtime":"2026-12-21T12:00:00+00:00","backup_name":"TOOLS.md.bak-20261221-120000"}"#,
    )
    .expect("ok parsé");
    match ev {
        WsEvent::EveFileWriteResult(r) => {
            assert_eq!(r.id, "w1");
            assert_eq!(r.status, EveWriteStatus::Ok);
            assert_eq!(r.new_sha256.as_deref(), Some("abc123"));
            assert_eq!(
                r.backup_name.as_deref(),
                Some("TOOLS.md.bak-20261221-120000")
            );
        }
        other => panic!("attendu EveFileWriteResult, reçu {other:?}"),
    }
    // conflict
    let ev = parse_ws_envelope(
        r#"{"type":"eve_file_write_result","id":"w2","status":"conflict","current_content":"version VM","current_sha256":"def456","current_truncated":true}"#,
    )
    .expect("conflict parsé");
    match ev {
        WsEvent::EveFileWriteResult(r) => {
            assert_eq!(r.status, EveWriteStatus::Conflict);
            assert_eq!(r.current_content.as_deref(), Some("version VM"));
            assert_eq!(r.current_sha256.as_deref(), Some("def456"));
            assert!(r.current_truncated);
        }
        other => panic!("attendu conflit, reçu {other:?}"),
    }
    // error
    let ev = parse_ws_envelope(
        r#"{"type":"eve_file_write_result","id":"w3","status":"error","error":"contenu vide refusé"}"#,
    )
    .expect("error parsé");
    match ev {
        WsEvent::EveFileWriteResult(r) => {
            assert_eq!(r.status, EveWriteStatus::Error);
            assert_eq!(r.error.as_deref(), Some("contenu vide refusé"));
        }
        other => panic!("attendu erreur, reçu {other:?}"),
    }
    // Incomplets / inconnus : rejet propre.
    assert!(parse_ws_envelope(r#"{"type":"eve_file_write_result","status":"ok"}"#).is_err());
    assert!(
        parse_ws_envelope(r#"{"type":"eve_file_write_result","id":"w4","status":"bizarre"}"#)
            .is_err()
    );

    // Enveloppe sortante : champs exacts du protocole.
    let json = build_eve_file_write_envelope("w9", "tools", "nouveau contenu", "base123");
    let v: serde_json::Value = serde_json::from_str(&json).expect("json sortant");
    assert_eq!(v["type"], "eve_file_write");
    assert_eq!(v["id"], "w9");
    assert_eq!(v["path_key"], "tools");
    assert_eq!(v["content"], "nouveau contenu");
    assert_eq!(v["base_sha256"], "base123");
}

#[test]
fn eve_file_write_result_pending() {
    // pending : demande en file, application par Eve en attente ;
    // aucun champ supplémentaire requis.
    let ev = parse_ws_envelope(
        r#"{"type":"eve_file_write_result","id":"w-pending","status":"pending"}"#,
    )
    .expect("pending parsé");
    match ev {
        WsEvent::EveFileWriteResult(r) => {
            assert_eq!(r.id, "w-pending");
            assert_eq!(r.status, EveWriteStatus::Pending);
            assert!(r.new_sha256.is_none());
            assert!(r.current_content.is_none());
            assert!(r.error.is_none());
            assert!(!r.current_truncated);
        }
        other => panic!("attendu pending, reçu {other:?}"),
    }
    // pending sans id : rejeté comme les autres statuts.
    assert!(parse_ws_envelope(r#"{"type":"eve_file_write_result","status":"pending"}"#).is_err());
}

#[test]
fn eve_file_write_result_pending_avec_queued_at() {
    // Format réel du bridge : champ additif queued_at, ignoré
    // au parse (régression filaire).
    let ev = parse_ws_envelope(
        r#"{"type":"eve_file_write_result","id":"w-pending","status":"pending","queued_at":"2026-12-21T21:40:00+01:00"}"#,
    )
    .expect("pending avec queued_at parsé");
    match ev {
        WsEvent::EveFileWriteResult(r) => {
            assert_eq!(r.id, "w-pending");
            assert_eq!(r.status, EveWriteStatus::Pending);
        }
        other => panic!("attendu pending, reçu {other:?}"),
    }
}

#[test]
fn eve_file_write_result_plafonds_et_conflit_incomplet() {
    // current_content au-dela de 600 Kio : plafonne ET marque
    // tronque (le plafond app ne doit pas passer pour complet).
    let big = "a".repeat(700 * 1024);
    let json = serde_json::json!({
        "type": "eve_file_write_result",
        "id": "w-big",
        "status": "conflict",
        "current_content": big,
        "current_sha256": "def456",
        "current_truncated": false,
    })
    .to_string();
    let ev = parse_ws_envelope(&json).expect("conflit volumineux parse");
    match ev {
        WsEvent::EveFileWriteResult(r) => {
            let content = r.current_content.expect("contenu present");
            assert!(content.len() <= 600 * 1024, "content={}", content.len());
            assert!(r.current_truncated, "plafond app -> tronque");
        }
        other => panic!("attendu conflit, recu {other:?}"),
    }

    // Champs resultat surdimensionnes : plafonnes en
    // caracteres (frontiere de caractere respectee).
    let json = serde_json::json!({
        "type": "eve_file_write_result",
        "id": "w-caps",
        "status": "ok",
        "new_sha256": "\u{e9}".repeat(500),
        "backup_name": "b".repeat(1000),
    })
    .to_string();
    let ev = parse_ws_envelope(&json).expect("ok plafonne parse");
    match ev {
        WsEvent::EveFileWriteResult(r) => {
            assert_eq!(r.new_sha256.expect("sha").chars().count(), 128);
            assert_eq!(r.backup_name.expect("backup").chars().count(), 256);
        }
        other => panic!("attendu ok, recu {other:?}"),
    }
    let json = serde_json::json!({
        "type": "eve_file_write_result",
        "id": "w-err",
        "status": "error",
        "error": "e".repeat(2000),
    })
    .to_string();
    let ev = parse_ws_envelope(&json).expect("erreur plafonnee parsee");
    match ev {
        WsEvent::EveFileWriteResult(r) => {
            assert_eq!(r.error.expect("erreur").chars().count(), 512);
        }
        other => panic!("attendu erreur, recu {other:?}"),
    }
    // sha actuel surdimensionne : plafonne a 128 aussi.
    let json = serde_json::json!({
        "type": "eve_file_write_result",
        "id": "w-sha",
        "status": "conflict",
        "current_content": "version VM",
        "current_sha256": "c".repeat(500),
    })
    .to_string();
    let ev = parse_ws_envelope(&json).expect("conflit sha plafonne");
    match ev {
        WsEvent::EveFileWriteResult(r) => {
            assert_eq!(r.current_sha256.expect("sha").chars().count(), 128);
        }
        other => panic!("attendu conflit, recu {other:?}"),
    }

    // Conflit sans version VM complete : rejete au parse,
    // jamais un Recharger vers un tampon vide.
    for json in [
        r#"{"type":"eve_file_write_result","id":"w5","status":"conflict"}"#,
        r#"{"type":"eve_file_write_result","id":"w5","status":"conflict","current_content":"version VM"}"#,
        r#"{"type":"eve_file_write_result","id":"w5","status":"conflict","current_sha256":"def456"}"#,
        r#"{"type":"eve_file_write_result","id":"w5","status":"conflict","current_content":"version VM","current_sha256":""}"#,
    ] {
        assert!(
            parse_ws_envelope(json).is_err(),
            "conflit incomplet rejete : {json}"
        );
    }
}
#[test]
fn eve_command_result_enveloppes() {
    // Complet : succes code 0.
    let ev = parse_ws_envelope(
        r#"{"type":"eve_command_result","id":"c1","exit":0,"stdout":"ok\n","stderr":"","duration_ms":123,"truncated":false,"error":null}"#,
    )
    .expect("resultat complet parse");
    match ev {
        WsEvent::EveCommandResult(r) => {
            assert_eq!(r.id, "c1");
            assert_eq!(r.exit, Some(0));
            assert_eq!(r.stdout, "ok\n");
            assert_eq!(r.stderr, "");
            assert_eq!(r.duration_ms, 123);
            assert!(!r.truncated);
            assert_eq!(r.error, None);
        }
        other => panic!("attendu EveCommandResult, recu {other:?}"),
    }
    // Timeout bridge : exit null + error conservee.
    let r = parse_eve_command_result(
        r#"{"type":"eve_command_result","id":"c2","exit":null,"stdout":"","stderr":"","duration_ms":30000,"truncated":false,"error":"timeout 30 s"}"#,
    )
    .expect("timeout parse");
    assert_eq!(r.exit, None);
    assert_eq!(r.error.as_deref(), Some("timeout 30 s"));
    assert_eq!(r.duration_ms, 30000);
    // Echec : code non nul + stderr.
    let r = parse_eve_command_result(
        r#"{"type":"eve_command_result","id":"c3","exit":3,"stdout":"","stderr":"boom\n","duration_ms":5,"truncated":false,"error":null}"#,
    )
    .expect("echec parse");
    assert_eq!(r.exit, Some(3));
    assert_eq!(r.stderr, "boom\n");
    // Champs optionnels absents : defauts tolerants (patron common).
    let r = parse_eve_command_result(r#"{"type":"eve_command_result","id":"c4"}"#)
        .expect("minimal parse");
    assert_eq!(r.exit, None);
    assert_eq!(r.stdout, "");
    assert_eq!(r.stderr, "");
    assert_eq!(r.duration_ms, 0);
    assert!(!r.truncated);
    assert_eq!(r.error, None);
    // Rejets propres : id absent/vide, mauvais type, types faux.
    assert!(parse_eve_command_result(r#"{"type":"eve_command_result","exit":0}"#).is_err());
    assert!(parse_eve_command_result(r#"{"type":"eve_command_result","id":""}"#).is_err());
    assert!(parse_eve_command_result(r#"{"type":"msg","id":"c5"}"#).is_err());
    assert!(
        parse_eve_command_result(r#"{"type":"eve_command_result","id":"c6","exit":"zero"}"#)
            .is_err()
    );
    assert!(parse_ws_envelope(r#"{"type":"eve_command_result","exit":0}"#).is_err());
    assert!(parse_eve_command_result("pas json").is_err());
}

#[test]
fn eve_command_result_plafonds_sorties() {
    // stdout > 16 Kio : plafonne sur frontiere de caractere + truncated.
    let big_out = "a".repeat(20 * 1024);
    let big_err = "b".repeat(5 * 1024);
    let json = serde_json::json!({
        "type": "eve_command_result",
        "id": "c-big",
        "exit": 0,
        "stdout": big_out,
        "stderr": big_err,
        "duration_ms": 10,
        "truncated": false,
        "error": null,
    })
    .to_string();
    let r = parse_eve_command_result(&json).expect("plafonne parse");
    assert!(
        r.stdout.len() <= EVE_COMMAND_STDOUT_MAX_BYTES,
        "stdout={}",
        r.stdout.len()
    );
    assert!(
        r.stderr.len() <= EVE_COMMAND_STDERR_MAX_BYTES,
        "stderr={}",
        r.stderr.len()
    );
    assert!(r.truncated, "plafond app marque truncated");
    // Frontiere de caractere : des 'e' accentues (2 octets) ne
    // doivent jamais etre coupes au milieu.
    let accents = "\u{e9}".repeat(10 * 1024);
    let json = serde_json::json!({
        "type": "eve_command_result",
        "id": "c-acc",
        "exit": 0,
        "stdout": accents,
        "stderr": "",
        "duration_ms": 1,
        "truncated": false,
        "error": null,
    })
    .to_string();
    let r = parse_eve_command_result(&json).expect("accents parse");
    assert!(r.stdout.len() <= EVE_COMMAND_STDOUT_MAX_BYTES);
    assert_eq!(r.stdout.len() % 2, 0, "frontiere de caractere respectee");
    assert!(r.truncated);
}

#[test]
fn eve_command_enveloppe_sortante() {
    let json = build_eve_command_envelope("c9", "echo ok");
    let v: serde_json::Value = serde_json::from_str(&json).expect("json sortant");
    assert_eq!(v["type"], "eve_command");
    assert_eq!(v["id"], "c9");
    assert_eq!(v["cmd"], "echo ok");
}

#[test]
fn eve_command_cancel_enveloppe_sortante() {
    let json = build_eve_command_cancel_envelope("c9");
    let v: serde_json::Value = serde_json::from_str(&json).expect("json sortant");
    assert_eq!(v["type"], "eve_command_cancel");
    assert_eq!(v["id"], "c9");
    assert_eq!(
        v.as_object().map(|o| o.len()),
        Some(2),
        "forme exacte : {json}"
    );
}

#[test]
fn parse_eve_commands_historique() {
    let jsonl = concat!(
        "{\"id\":\"h1\",\"ts\":\"2026-12-21T12:00:00+01:00\",\"cmd\":\"echo un\",\"exit\":0,\"duration_ms\":10,\"truncated\":false,\"stdout\":\"un\\n\",\"stderr\":\"\"}\n",
        "pas du json\n",
        "\n",
        "{\"id\":\"h2\",\"ts\":\"2026-12-21T12:01:00+01:00\",\"cmd\":\"sleep 60\",\"exit\":null,\"duration_ms\":42000,\"truncated\":false,\"stdout\":\"partiel\\n\",\"stderr\":\"\",\"error\":\"arrêtée par l'utilisateur\"}\n",
        "{\"ts\":\"2026-12-21T12:02:00+01:00\",\"cmd\":\"sans id\",\"exit\":0}\n",
        "{\"id\":\"h3\",\"cmd\":\"false\",\"exit\":1,\"duration_ms\":3,\"truncated\":true,\"stdout\":\"\",\"stderr\":\"err\\n\",\"error\":null}\n",
    );
    let hist = parse_eve_commands(jsonl);
    assert_eq!(hist.len(), 3, "lignes invalides ignorees : {hist:?}");
    assert_eq!(hist[0].id, "h1");
    assert_eq!(hist[0].cmd, "echo un");
    assert_eq!(hist[0].exit, Some(0));
    assert_eq!(hist[0].stdout, "un\n");
    assert!(hist[0].ts.is_some(), "ts parse");
    assert_eq!(hist[0].error, None, "ancienne ligne sans error");
    assert_eq!(hist[1].id, "h2");
    assert_eq!(hist[1].exit, None, "exit null (arrêtée) conserve");
    assert_eq!(hist[1].duration_ms, 42000);
    assert_eq!(hist[1].error.as_deref(), Some("arrêtée par l'utilisateur"));
    assert_eq!(hist[2].error, None, "error null conserve");
    assert_eq!(hist[2].id, "h3");
    assert_eq!(hist[2].exit, Some(1));
    assert!(hist[2].truncated);
    assert_eq!(hist[2].ts, None, "ts absent tolere");
    // Rotation : 25 lignes valides -> 20 plus recentes, ordre conserve.
    let mut many = String::new();
    for i in 0..25 {
        many.push_str(&format!(
            "{{\"id\":\"m{i}\",\"cmd\":\"echo {i}\",\"exit\":0,\"duration_ms\":1,\"truncated\":false,\"stdout\":\"\",\"stderr\":\"\"}}\n"
        ));
    }
    let hist = parse_eve_commands(&many);
    assert_eq!(hist.len(), 20);
    assert_eq!(hist[0].id, "m5");
    assert_eq!(hist[19].id, "m24");
    // Vide -> vide, aucun panic.
    assert!(parse_eve_commands("").is_empty());
    assert!(parse_eve_commands("\n\n").is_empty());
}

#[test]
fn classify_eve_commands() {
    let base = std::path::Path::new(r"C:\Users\Public\eve-chat");
    assert_eq!(
        classify_path(&base.join("eve-commands.jsonl")),
        SourceKind::EveCommands
    );
}

// --- Ticket 15a : lane/tags additifs + helpers mutex ---
