use super::*;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SourceKind {
    Status,
    Commands,
    Chat,
    Results,
    EveSystem,
    EveInfo,
    EveCommands,
    Other,
}

/// À quelle source appartient un chemin modifié ? Sert au watcher pour ne
/// relire que ce qui a changé.
pub fn classify_path(path: &Path) -> SourceKind {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if name == "status.json" {
        return SourceKind::Status;
    }
    if name == "commands.jsonl" {
        return SourceKind::Commands;
    }
    if name == "chat.jsonl" {
        return SourceKind::Chat;
    }
    if name == "eve-system.json" {
        return SourceKind::EveSystem;
    }
    if name == "eve-info.json" {
        return SourceKind::EveInfo;
    }
    if name == "eve-commands.jsonl" {
        return SourceKind::EveCommands;
    }
    let in_results = path
        .parent()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().to_lowercase() == "results")
        .unwrap_or(false);
    if in_results && (name.ends_with(".exit") || name.ends_with(".txt")) {
        return SourceKind::Results;
    }
    SourceKind::Other
}
