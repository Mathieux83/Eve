use super::*;
use std::fs;
use std::path::Path;

mod acks;
mod acks_repair;
mod write_info;

pub(super) fn temp_roots() -> (tempfile::TempDir, Roots) {
    let dir = tempfile::tempdir().unwrap();
    let roots = Roots::from_home(dir.path().to_path_buf());
    fs::create_dir_all(roots.journal_path.parent().unwrap()).unwrap();
    (dir, roots)
}

pub(super) fn write_file(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

pub(super) fn fixed_now() -> DateTime<Local> {
    // Heure murale locale fixe, indépendante du fuseau de la VM.
    use chrono::TimeZone as _;
    Local.with_ymd_and_hms(2026, 1, 15, 10, 31, 5).unwrap()
}

pub(super) fn req(path_key: &str, content: &str, base_sha256: &str) -> EveFileWriteReq {
    EveFileWriteReq {
        id: uuid::Uuid::new_v4().to_string(),
        path_key: path_key.to_string(),
        content: content.to_string(),
        base_sha256: base_sha256.to_string(),
    }
}

pub(super) fn queue_entries(roots: &Roots) -> Vec<String> {
    let mut names: Vec<String> = match fs::read_dir(&roots.write_queue_dir) {
        Ok(entries) => entries
            .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
            .collect(),
        Err(_) => Vec::new(),
    };
    names.sort();
    names
}

pub(super) fn assert_no_queue(roots: &Roots) {
    let entries = queue_entries(roots);
    assert!(
        entries.iter().all(|n| n == "wake.jsonl" || n == "results"),
        "file d'écriture non vide: {entries:?}"
    );
    let wake = roots.write_queue_dir.join("wake.jsonl");
    if wake.is_file() {
        assert!(
            fs::read_to_string(&wake).unwrap().trim().is_empty(),
            "wake non vide sans dépôt"
        );
    }
}

pub(super) fn queue_meta(roots: &Roots, id: &str) -> serde_json::Value {
    let text = fs::read_to_string(roots.write_queue_dir.join(format!("{id}.json"))).unwrap();
    serde_json::from_str(&text).unwrap()
}

pub(super) fn deposit_pending(roots: &Roots, request: &EveFileWriteReq) -> serde_json::Value {
    let (resp, info_refresh) = handle_eve_file_write(roots, request, fixed_now());
    assert_eq!(resp["status"], "pending", "resp={resp}");
    assert!(!info_refresh, "pending ne rafraîchit pas eve_info");
    resp
}

pub(super) fn write_ack(roots: &Roots, id: &str, ack: &serde_json::Value) {
    let dir = roots.write_queue_dir.join("results");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(format!("{id}.json")), ack.to_string()).unwrap();
}

pub(super) fn write_raw_ack(roots: &Roots, file_name: &str, raw: &str) {
    let dir = roots.write_queue_dir.join("results");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(file_name), raw).unwrap();
}
