use super::*;
use std::path::PathBuf;

#[test]
fn parse_status_champs_ssh_additifs() {
    let json = r#"{"generated_at":"2026-12-21T00:40:00+01:00","agents":[{"name":"SSH ping","task":"ping","status":"failed","started_at":"2026-12-21T00:39:00+01:00","progress":"","kind":"ssh","parent":"Worker X","command":"ping -n 20 127.0.0.1","worktree":"Ytap-w1","branch":"test-w1","exit_code":3,"duration_s":42,"ssh_id":"ssh-42","machine":"PC-EXEMPLE"}],"tasks":[]}"#;
    let snap = parse_status(json).unwrap();
    let a = &snap.agents[0];
    assert_eq!(a.kind, AgentKind::Ssh);
    assert_eq!(a.parent.as_deref(), Some("Worker X"));
    assert_eq!(a.command.as_deref(), Some("ping -n 20 127.0.0.1"));
    assert_eq!(a.worktree.as_deref(), Some("Ytap-w1"));
    assert_eq!(a.branch.as_deref(), Some("test-w1"));
    assert_eq!(a.exit_code, Some(3));
    assert_eq!(a.duration_s, Some(42));
    assert_eq!(a.ssh_id.as_deref(), Some("ssh-42"));
    assert_eq!(a.machine.as_deref(), Some("PC-EXEMPLE"));
}

#[test]
fn parse_status_retrocompatible_sans_champs_ssh() {
    // Ancien snapshot (avant addendum) : aucun champ SSH, rendu actuel.
    let json = r#"{"agents":[{"name":"W","task":"t","status":"running","started_at":null,"progress":"p"}],"tasks":[]}"#;
    let snap = parse_status(json).unwrap();
    let a = &snap.agents[0];
    assert_eq!(a.kind, AgentKind::Agent);
    assert_eq!(a.parent, None);
    assert_eq!(a.command, None);
    assert_eq!(a.worktree, None);
    assert_eq!(a.branch, None);
    assert_eq!(a.exit_code, None);
    assert_eq!(a.duration_s, None);
    assert_eq!(a.ssh_id, None);
    assert_eq!(a.machine, None);
}

#[test]
fn parse_status_kind_inconnu_retombe_agent() {
    let json = r#"{"agents":[{"name":"W","status":"done","kind":"autre"}],"tasks":[]}"#;
    assert_eq!(parse_status(json).unwrap().agents[0].kind, AgentKind::Agent);
}

const FIXTURE: &str = r#"{
    "agents": [
        {"name": "Worker A", "task": "Tâche A", "status": "running",
         "started_at": "2026-12-20T21:58:00+01:00", "progress": "Build en cours"},
        {"name": "Worker B", "task": "Tâche B", "status": "done",
         "started_at": "2026-12-20T21:30:00+01:00", "progress": "Terminé"},
        {"name": "Worker C", "task": "Tâche C", "status": "weird", "progress": ""},
        {"name": "Worker D", "task": "Tâche D", "status": "blocked", "progress": "Attend l'utilisateur"}
    ],
    "generated_at": "2026-12-20T22:59:55+01:00",
    "tasks": [
        {"done": true, "label": "Fait"},
        {"done": false, "label": "À faire"}
    ]
}"#;

#[test]
fn parse_status_lit_agents_et_taches() {
    let snap = parse_status(FIXTURE).expect("fixture valide");
    assert_eq!(snap.agents.len(), 4);
    assert_eq!(snap.agents[0].status, AgentStatus::Running);
    assert_eq!(snap.agents[1].status, AgentStatus::Done);
    assert_eq!(snap.agents[2].status, AgentStatus::Unknown("weird".into()));
    assert_eq!(snap.agents[3].status, AgentStatus::Blocked);
    assert_eq!(snap.agents[0].name, "Worker A");
    assert_eq!(snap.tasks.len(), 2);
    assert!(snap.tasks[0].done);
    assert!(!snap.tasks[1].done);
    assert!(snap.generated_at.is_some());
}

#[test]
fn parse_status_rejette_json_invalide() {
    assert!(parse_status("{pas du json").is_err());
}

#[test]
fn parse_status_tolere_champs_absents() {
    let snap = parse_status("{}").expect("objet vide accepté");
    assert!(snap.agents.is_empty());
    assert!(snap.tasks.is_empty());
    assert!(snap.generated_at.is_none());
}

#[test]
fn presence_en_ligne_si_snapshot_frais() {
    let gen = ts("2026-12-20T22:59:55+01:00");
    assert_eq!(presence(Some(gen), now()), Presence::Online);
}

#[test]
fn presence_borne_30s_stricte() {
    let gen = ts("2026-12-20T22:59:30+01:00");
    assert_eq!(presence(Some(gen), now()), Presence::Stale(30));
}

#[test]
fn presence_ancienne_si_snapshot_vieux() {
    let gen = ts("2026-12-20T22:00:00+01:00");
    assert_eq!(presence(Some(gen), now()), Presence::Stale(3600));
}

#[test]
fn presence_inconnue_sans_horodatage() {
    assert_eq!(presence(None, now()), Presence::Unknown);
}

#[test]
fn temps_relatif_secondes_minutes_heures() {
    assert_eq!(
        relative_time(ts("2026-12-20T22:59:58+01:00"), now()),
        "à l'instant"
    );
    assert_eq!(
        relative_time(ts("2026-12-20T22:59:30+01:00"), now()),
        "il y a 30 s"
    );
    assert_eq!(
        relative_time(ts("2026-12-20T22:58:00+01:00"), now()),
        "il y a 2 min"
    );
    assert_eq!(
        relative_time(ts("2026-12-20T20:00:00+01:00"), now()),
        "il y a 3 h"
    );
    assert_eq!(
        relative_time(ts("2026-12-19T22:00:00+01:00"), now()),
        "il y a 1 j"
    );
}

#[test]
fn duree_ecoulee_formats() {
    assert_eq!(
        elapsed_label(ts("2026-12-20T22:59:48+01:00"), now()),
        "12 s"
    );
    assert_eq!(
        elapsed_label(ts("2026-12-20T22:56:40+01:00"), now()),
        "3 min 20 s"
    );
    assert_eq!(
        elapsed_label(ts("2026-12-20T21:55:00+01:00"), now()),
        "1 h 05"
    );
}

const CMDS: &str = "{\"id\":\"1\",\"ts\":\"2026-12-20T21:00:00+01:00\",\"cmd\":\"cargo test\"}\n\
    ligne cassee\n\
    {\"id\":\"2\",\"ts\":\"2026-12-20T21:05:00+01:00\",\"cmd\":\"git status\"}\n\
    {\"id\":\"3\",\"ts\":\"2026-12-20T21:10:00+01:00\",\"cmd\":\"cargo build\"}\n";

#[test]
fn parse_commands_ignore_lignes_invalides() {
    let raw = parse_commands(CMDS);
    assert_eq!(raw.len(), 3);
    assert_eq!(raw[0].0, "1");
    assert_eq!(raw[2].2, "cargo build");
}

#[test]
fn build_command_runs_etats_et_ordre() {
    let raw = parse_commands(CMDS);
    let mut results = HashMap::new();
    results.insert("1".to_string(), (Some(0), "ok".to_string()));
    results.insert("2".to_string(), (Some(2), "boom".to_string()));
    let runs = build_command_runs(raw, &results, 10);
    assert_eq!(runs.len(), 3);
    assert_eq!(runs[0].id, "3");
    assert_eq!(runs[0].state, CmdState::Pending);
    assert_eq!(runs[1].state, CmdState::Failed(2));
    assert_eq!(runs[2].state, CmdState::Success);
    assert_eq!(runs[2].excerpt, "ok");
}

#[test]
fn build_command_runs_garde_extrait_en_cours() {
    let raw = parse_commands(CMDS);
    let mut results = HashMap::new();
    results.insert("3".to_string(), (None, "compilation…".to_string()));
    let runs = build_command_runs(raw, &results, 10);
    assert_eq!(runs[0].state, CmdState::Running);
    assert_eq!(runs[0].excerpt, "compilation…");
}

#[test]
fn build_command_runs_respecte_limite() {
    let raw = parse_commands(CMDS);
    let runs = build_command_runs(raw, &HashMap::new(), 2);
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[0].id, "3");
}

#[test]
fn excerpt_prend_dernieres_lignes_non_vides() {
    let out = "ligne1\n\nligne2\nligne3\n\n";
    assert_eq!(excerpt_of(out, 2, 100), "ligne2\nligne3");
}

#[test]
fn excerpt_borne_en_longueur() {
    let out = "abcdefghijklmnopqrstuvwxyz";
    let ex = excerpt_of(out, 5, 10);
    assert!(ex.chars().count() <= 11, "extrait trop long : {ex}");
    assert!(ex.ends_with('…'));
}

const CHAT: &str = "{\"type\":\"msg\",\"from\":\"user\",\"ts\":\"2026-12-20T21:00:00+01:00\",\"text\":\"salut\"}\n\
    {\"type\":\"typing\",\"from\":\"agent\"}\n\
    {\"type\":\"msg\",\"from\":\"agent\",\"ts\":\"2026-12-20T21:01:00+01:00\",\"text\":\"bonjour\"}\n\
    pas json\n\
    {\"type\":\"msg\",\"from\":\"user\",\"ts\":\"2026-12-20T21:02:00+01:00\",\"text\":\"go\"}\n";

#[test]
fn parse_chat_ne_garde_que_les_messages() {
    let msgs = parse_chat(CHAT, 30);
    assert_eq!(msgs.len(), 3);
    assert!(!msgs[0].from_eve);
    assert!(msgs[1].from_eve);
    assert_eq!(msgs[2].text, "go");
}

#[test]
fn parse_chat_limite_aux_derniers() {
    let msgs = parse_chat(CHAT, 2);
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[0].text, "bonjour");
    assert_eq!(msgs[1].text, "go");
}

#[test]
fn classify_path_sources_connues() {
    let base = PathBuf::from(r"C:\Users\Public\eve-chat");
    assert_eq!(classify_path(&base.join("status.json")), SourceKind::Status);
    assert_eq!(
        classify_path(&base.join("commands.jsonl")),
        SourceKind::Commands
    );
    assert_eq!(classify_path(&base.join("chat.jsonl")), SourceKind::Chat);
    assert_eq!(
        classify_path(&base.join(r"results\123.exit")),
        SourceKind::Results
    );
    assert_eq!(
        classify_path(&base.join(r"results\123.txt")),
        SourceKind::Results
    );
    assert_eq!(classify_path(&base.join("token.txt")), SourceKind::Other);
    assert_eq!(classify_path(&base.join("server.log")), SourceKind::Other);
}
// --- v3 : protocole chat WebSocket ---

#[test]
fn ws_envelope_msg_produit_un_message() {
    let ev = parse_ws_envelope(
        r#"{"type":"msg","id":"abc-1","ts":"2026-12-20T23:00:00+01:00","from":"agent","text":"salut"}"#,
    )
    .expect("enveloppe valide");
    match ev {
        WsEvent::Msg(m) => {
            assert_eq!(m.id, "abc-1");
            assert!(m.from_eve);
            assert_eq!(m.text, "salut");
            assert!(m.ts.is_some());
        }
        _ => panic!("variante Msg attendue"),
    }
}

#[test]
fn ws_envelope_history_typing_presence() {
    let ev = parse_ws_envelope(
        r#"{"type":"history","messages":[{"type":"msg","id":"1","ts":"2026-12-20T22:00:00+01:00","from":"user","text":"yo"},{"type":"msg","id":"2","ts":"2026-12-20T22:01:00+01:00","from":"agent","text":"re"}]}"#,
    )
    .expect("history valide");
    match ev {
        WsEvent::History(msgs) => {
            assert_eq!(msgs.len(), 2);
            assert!(!msgs[0].from_eve);
            assert!(msgs[1].from_eve);
        }
        _ => panic!("variante History attendue"),
    }
    assert_eq!(
        parse_ws_envelope(r#"{"type":"typing","from":"agent"}"#).unwrap(),
        WsEvent::TypingEve
    );
    assert_eq!(
        parse_ws_envelope(r#"{"type":"presence","eve":true,"client":false}"#).unwrap(),
        WsEvent::Presence {
            eve: true,
            client: false
        }
    );
    assert_eq!(
        parse_ws_envelope(r#"{"type":"status","snapshot":{}}"#).unwrap(),
        WsEvent::Ignored
    );
    assert!(parse_ws_envelope("pas json").is_err());
}

#[test]
fn ws_message_sortant_roundtrip() {
    let json = build_msg_envelope("id-42", "2026-12-20T23:05:00+01:00", "bonjour agent");
    match parse_ws_envelope(&json).expect("roundtrip") {
        WsEvent::Msg(m) => {
            assert_eq!(m.id, "id-42");
            assert!(!m.from_eve);
            assert_eq!(m.text, "bonjour agent");
        }
        _ => panic!("variante Msg attendue"),
    }
    assert!(build_typing_envelope().contains("\"typing\""));
}

#[test]
fn merge_dedup_par_id_et_ordre() {
    let existing = vec![
        msg("1", "2026-12-20T22:00:00+01:00", false, "a"),
        msg("2", "2026-12-20T22:02:00+01:00", false, "echo local"),
    ];
    let incoming = vec![
        msg("2", "2026-12-20T22:02:00+01:00", false, "echo local"),
        msg("3", "2026-12-20T22:01:00+01:00", true, "reponse"),
    ];
    let merged = merge_messages(existing, incoming, 100);
    assert_eq!(merged.len(), 3);
    assert_eq!(merged[0].id, "1");
    assert_eq!(merged[1].id, "3");
    assert_eq!(merged[2].id, "2");
}

#[test]
fn merge_respecte_limite() {
    let existing = vec![msg("1", "2026-12-20T22:00:00+01:00", false, "a")];
    let incoming = vec![
        msg("2", "2026-12-20T22:01:00+01:00", true, "b"),
        msg("3", "2026-12-20T22:02:00+01:00", false, "c"),
    ];
    let merged = merge_messages(existing, incoming, 2);
    assert_eq!(merged.len(), 2);
    assert_eq!(merged[0].id, "2");
    assert_eq!(merged[1].id, "3");
}

#[test]
fn parse_chat_expose_id() {
    let msgs = parse_chat(
        "{\"type\":\"msg\",\"id\":\"xyz\",\"from\":\"agent\",\"ts\":\"2026-12-20T21:00:00+01:00\",\"text\":\"hi\"}\n",
        30,
    );
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0].id, "xyz");
}

// --- v3 : validation des lignes de commande ---

#[test]
fn command_line_valide_avec_cwd() {
    let line = parse_command_line(
        r#"{"id":"1797805893","ts":"2026-12-20T23:00:00+01:00","cmd":"git status","cwd":"C:\\repo"}"#,
    )
    .expect("ligne valide");
    assert_eq!(line.id, "1797805893");
    assert_eq!(line.cmd, "git status");
    assert_eq!(line.cwd.as_deref(), Some(r"C:\repo"));
    assert!(line.ts.is_some());
}

#[test]
fn command_line_rejette_ids_dangereux_et_cmd_vide() {
    assert!(parse_command_line(r#"{"id":"../evil","cmd":"x"}"#).is_err());
    assert!(parse_command_line(r#"{"id":"a/b","cmd":"x"}"#).is_err());
    assert!(parse_command_line(r#"{"id":"","cmd":"x"}"#).is_err());
    assert!(parse_command_line(r#"{"id":"ok-1","cmd":"   "}"#).is_err());
    assert!(parse_command_line(r#"{"id":"ok-1"}"#).is_err());
    assert!(parse_command_line("pas json").is_err());
    assert!(valid_command_id("1797805893114291523"));
    assert!(valid_command_id("a_B-9"));
    assert!(!valid_command_id("a.b"));
    assert!(!valid_command_id(""));
}

#[test]
fn command_lines_separe_valides_et_erreurs() {
    let (valid, errors) = parse_command_lines(
        "{\"id\":\"1\",\"cmd\":\"ok\"}\nligne cassee\n{\"id\":\"2\",\"cmd\":\"ok2\"}\n",
    );
    assert_eq!(valid.len(), 2);
    assert_eq!(errors.len(), 1);
}
#[test]
fn merge_confirme_echo_en_attente() {
    let mut echo = msg("9", "2026-12-20T22:05:00+01:00", false, "salut");
    echo.pending = true;
    let confirmed = msg("9", "2026-12-20T22:05:00+01:00", false, "salut");
    let merged = merge_messages(vec![echo], vec![confirmed], 100);
    assert_eq!(merged.len(), 1);
    assert!(!merged[0].pending);
    assert!(!merged[0].failed);
}

#[test]
fn ws_envelope_msg_incomplete_rejetee() {
    assert!(parse_ws_envelope(r#"{"type":"msg","from":"agent","text":"x"}"#).is_err());
    assert!(parse_ws_envelope(r#"{"type":"msg","id":"1","from":"agent"}"#).is_err());
    assert!(parse_ws_envelope(r#"{"type":"presence","eve":true}"#).is_err());
}

#[test]
fn build_command_runs_pending_vs_running() {
    let raw = parse_commands(CMDS);
    let mut results = HashMap::new();
    results.insert("3".to_string(), (None, "en cours…".to_string()));
    let runs = build_command_runs(raw, &results, 10);
    assert_eq!(runs[0].state, CmdState::Running);
    assert_eq!(runs[1].state, CmdState::Pending);
}
