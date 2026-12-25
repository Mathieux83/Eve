//! Point 8.2 : PTY PC ConPTY via pont session (flux fichiers shadow
//! isole), resize + scrollback + fermeture sans orphelin. Windows
//! uniquement (ConPTY) ; aucun acces prod v5 / shadow 2027.
#![cfg(windows)]

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn temp_dir(tag: &str) -> PathBuf {
    static FIXTURE_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "eve-pty-pc-{tag}-{}-{}-{}",
        std::process::id(),
        FIXTURE_COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(dir.join("pty-pc/requests")).unwrap();
    dir
}

fn request(dir: &Path, seq: u64, payload: Value) {
    let path = dir.join("pty-pc/requests").join(format!(
        "{seq:020}-{}.json",
        payload["session_id"].as_str().unwrap()
    ));
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, payload.to_string()).unwrap();
    std::fs::rename(&tmp, &path).unwrap();
}

fn state(dir: &Path, id: &str) -> Option<Value> {
    std::fs::read_to_string(dir.join(format!("pty-pc/sessions/{id}.json")))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
}

fn output(dir: &Path, id: &str) -> String {
    let bytes = std::fs::read(dir.join(format!("pty-pc/output/{id}.bin"))).unwrap_or_default();
    String::from_utf8_lossy(&bytes).to_string()
}

#[test]
fn conpty_via_pont_resize_scrollback_close_sans_orphelin() {
    let dir = temp_dir("flux");
    let id = "session-pc-test-1";
    let mut sessions = std::collections::HashMap::new();
    request(
        &dir,
        1,
        json!({"op":"open","session_id":id,"cols":100,"rows":30}),
    );
    eve_core::session_bridge::pty_pc_tick(&dir, &mut sessions);
    let st = state(&dir, id).expect("etat session PC");
    assert_eq!(st["state"], "open", "{st}");
    assert_eq!(st["target"], "pc");
    let pid = st["pid"].as_u64().expect("pid ConPTY");
    assert!(pid > 0);

    // Frappe reelle dans le shell PC + scrollback fichier.
    request(
        &dir,
        2,
        json!({"op":"input","session_id":id,
        "data_b64": eve_core::chat::base64_encode(b"echo MARQUEUR-8-2-OK\r\n")}),
    );
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        eve_core::session_bridge::pty_pc_tick(&dir, &mut sessions);
        if output(&dir, id).contains("MARQUEUR-8-2-OK") {
            break;
        }
        assert!(Instant::now() < deadline, "sortie: {:?}", output(&dir, id));
        std::thread::sleep(Duration::from_millis(50));
    }
    let st = state(&dir, id).unwrap();
    assert!(st["scrollback_bytes"].as_u64().unwrap() > 0, "{st}");

    // Resize ConPTY reel, etat reflete.
    request(
        &dir,
        3,
        json!({"op":"resize","session_id":id,"cols":132,"rows":43}),
    );
    eve_core::session_bridge::pty_pc_tick(&dir, &mut sessions);
    let st = state(&dir, id).unwrap();
    assert_eq!(st["cols"], 132, "{st}");
    assert_eq!(st["rows"], 43, "{st}");

    // Fermeture : exited, processus shell disparu (zero orphelin).
    request(&dir, 4, json!({"op":"close","session_id":id}));
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        eve_core::session_bridge::pty_pc_tick(&dir, &mut sessions);
        if state(&dir, id)
            .map(|s| s["state"] == "exited")
            .unwrap_or(false)
        {
            break;
        }
        assert!(Instant::now() < deadline, "etat: {:?}", state(&dir, id));
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        sessions.is_empty(),
        "session ConPTY encore vivante cote pont"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
