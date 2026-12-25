//! Lecture des payloads JSON du registre (erreurs typees, listes, skills bruts).

use super::*;

pub(super) fn err(code: &str, msg: &str) -> ApiError {
    ApiError::new(code, msg)
}
pub(super) fn s(payload: &Value, key: &str) -> String {
    payload
        .get(key)
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string()
}
pub(super) fn str_list(payload: &Value, key: &str) -> Vec<String> {
    payload
        .get(key)
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str())
                .map(|x| x.trim().to_string())
                .filter(|x| !x.is_empty())
                .collect()
        })
        .unwrap_or_default()
}
/// Skills 61 : objet conservé tel quel (model_invoked/manual_named/
/// user_invoked_on_mathieux_demand + core_socle/transversal Eve) ;
/// tableau plat accepté en compat (= model_invoked).
pub(super) fn skills_of(payload: &Value) -> Value {
    match payload.get("skills") {
        Some(Value::Object(o)) if !o.is_empty() => Value::Object(o.clone()),
        Some(Value::Array(_)) => json!({"model_invoked": str_list(payload, "skills")}),
        _ => empty_skills(),
    }
}
pub(super) fn skills_nonempty(v: &Value) -> bool {
    v.as_object()
        .map(|o| {
            o.values().any(|x| match x {
                Value::Array(a) => !a.is_empty(),
                Value::String(s) => !s.trim().is_empty(),
                _ => false,
            })
        })
        .unwrap_or(false)
}
