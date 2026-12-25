use super::*;
use chrono::TimeZone;

mod command_git;
mod core_parsers;
mod eve_payloads;

pub(super) fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 20, 22, 0, 0).unwrap()
}

pub(super) fn ts(s: &str) -> DateTime<FixedOffset> {
    DateTime::parse_from_rfc3339(s).unwrap()
}

pub(super) fn msg(id: &str, ts_str: &str, from_eve: bool, text: &str) -> ChatMsg {
    ChatMsg {
        id: id.to_string(),
        from_eve,
        ts: Some(ts(ts_str)),
        text: text.to_string(),
        pending: false,
        failed: false,
    }
}
