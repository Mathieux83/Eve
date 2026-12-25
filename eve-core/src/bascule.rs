//! Porte de bascule points 5.2/5.3, 6.3, 7.3, 8.1/8.2 (Dave ID 4, 25/12/2026).
//!
//! Domaine pur, aucun effet de bord : decide si une bascule prod est
//! prete ou si elle reste un manifeste pret a executer. Regle Mathieux :
//! rollback prouve AVANT chaque bascule irreversible, prod v5 jamais
//! cassee, prudence max sur 7.3 (Eve Run est le canal PC unique).
//! `apply` est refuse par le binaire : la bascule prod est un geste
//! operationnel supervise (verrou, observation, rollback), pas un flag.

use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Point {
    Chat52,
    Clients53,
    WriteQueue63,
    Run73,
    PtyVm81,
    PtyPc82,
}

impl Point {
    pub fn id(self) -> &'static str {
        match self {
            Point::Chat52 => "5.2",
            Point::Clients53 => "5.3",
            Point::WriteQueue63 => "6.3",
            Point::Run73 => "7.3",
            Point::PtyVm81 => "8.1",
            Point::PtyPc82 => "8.2",
        }
    }
    pub fn rollback(self) -> &'static str {
        match self {
            Point::Chat52 => "arret double ecriture, retour chat v5 source unique, messages Core exportes dedupliques par id",
            Point::Clients53 => "clients rebascule v5/relay, iPhone lecture seule revoque cote Core sans toucher v5",
            Point::WriteQueue63 => "restaurer write-queue depuis copie datee, bridge relance, panel Core reste en lecture",
            Point::Run73 => "verrou retire, send-command repointe file v5 commands.jsonl, executor v5 reprend seul",
            Point::PtyVm81 => "relancer eve-pty-relay 8767/8768, dashboard onglet relay, sessions Core fermees proprement",
            Point::PtyPc82 => "fermer sessions ConPTY Core, aucun shell PC orphelin, PTY VM et relay inchanges",
        }
    }
    pub const ALL: [Point; 6] = [
        Point::Chat52,
        Point::Clients53,
        Point::WriteQueue63,
        Point::Run73,
        Point::PtyVm81,
        Point::PtyPc82,
    ];
}

/// Preuves exigees, toutes fausses par defaut (fail-closed).
#[derive(Debug, Clone, Copy, Default)]
pub struct Preuves {
    pub go_mathieux: bool,
    pub rollback_rehearsed: bool,
    pub prod_safe: bool,
    /// Fallback prouve en conditions reelles : send-command client Core
    /// + retour v5 (7.3), panel API + rollback fichier (6.3),
    /// relance relay (8.1).
    pub fallback_proven: bool,
    /// Appairage iPhone fait par Mathieux sur son appareil (5.3).
    pub iphone_pairing_done: bool,
    /// PTY PC ConPTY branche dans le pont session (8.2).
    pub conpty_branched: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    pub point: &'static str,
    pub ready: bool,
    pub blockers: Vec<&'static str>,
    pub rollback: &'static str,
}

pub fn evaluate(point: Point, preuves: &Preuves) -> Decision {
    let mut blockers = Vec::new();
    if !preuves.go_mathieux {
        blockers.push("go_mathieux_absent");
    }
    if !preuves.rollback_rehearsed {
        blockers.push("rollback_non_rejoue");
    }
    if !preuves.prod_safe {
        blockers.push("prod_v5_non_verifiee_saine");
    }
    match point {
        Point::Chat52 => {}
        Point::Clients53 => {
            if !preuves.iphone_pairing_done {
                blockers.push("appairage_iphone_mathieux_requis");
            }
        }
        Point::WriteQueue63 | Point::Run73 | Point::PtyVm81 => {
            if !preuves.fallback_proven {
                blockers.push("fallback_non_prouve_en_conditions_reelles");
            }
        }
        Point::PtyPc82 => {
            if !preuves.conpty_branched {
                blockers.push("conpty_non_branche_pont_session_fichiers");
            }
        }
    }
    Decision {
        point: point.id(),
        ready: blockers.is_empty(),
        blockers,
        rollback: point.rollback(),
    }
}

pub fn manifest(preuves: &Preuves) -> Vec<Decision> {
    Point::ALL.iter().map(|p| evaluate(*p, preuves)).collect()
}

pub fn manifest_json(preuves: &Preuves) -> Value {
    json!({
        "bascule": "points 5.2/5.3 6.3 7.3 8.1/8.2",
        "prod": "v5",
        "core": "shadow",
        "apply": "refuse_par_binaire_geste_operationnel_supervise",
        "decisions": manifest(preuves).iter().map(|d| json!({
            "point": d.point,
            "ready": d.ready,
            "blockers": d.blockers,
            "rollback": d.rollback,
        })).collect::<Vec<_>>(),
    })
}

/// Parse les flags de preuve de `eve-core bascule check`.
pub fn preuves_from_flags(args: &[String]) -> Preuves {
    let has = |flag: &str| args.iter().any(|a| a == flag);
    Preuves {
        go_mathieux: has("--go"),
        rollback_rehearsed: has("--rollback-rehearsed"),
        prod_safe: has("--prod-safe"),
        fallback_proven: has("--fallback-proven"),
        iphone_pairing_done: has("--iphone-pairing"),
        conpty_branched: has("--conpty"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn communes() -> Preuves {
        Preuves {
            go_mathieux: true,
            rollback_rehearsed: true,
            prod_safe: true,
            ..Default::default()
        }
    }

    #[test]
    fn defaut_fail_closed_aucun_point_pret() {
        let m = manifest(&Preuves::default());
        assert_eq!(m.len(), 6);
        assert!(m.iter().all(|d| !d.ready));
        assert!(m.iter().all(|d| d.blockers.contains(&"go_mathieux_absent")));
    }

    #[test]
    fn chat_52_pret_avec_preuves_communes() {
        assert!(evaluate(Point::Chat52, &communes()).ready);
    }

    #[test]
    fn run_73_bloque_sans_fallback_prouve_meme_avec_go() {
        let d = evaluate(Point::Run73, &communes());
        assert!(!d.ready);
        assert_eq!(
            d.blockers,
            vec!["fallback_non_prouve_en_conditions_reelles"]
        );
    }

    #[test]
    fn clients_53_bloque_sans_appairage_iphone() {
        let d = evaluate(Point::Clients53, &communes());
        assert!(!d.ready);
        assert!(d.blockers.contains(&"appairage_iphone_mathieux_requis"));
    }

    #[test]
    fn pty_pc_82_bloque_sans_conpty_branche() {
        let d = evaluate(Point::PtyPc82, &communes());
        assert!(!d.ready);
        assert!(d
            .blockers
            .contains(&"conpty_non_branche_pont_session_fichiers"));
    }

    #[test]
    fn tout_prouve_tout_pret_et_rollback_renseigne() {
        let p = Preuves {
            go_mathieux: true,
            rollback_rehearsed: true,
            prod_safe: true,
            fallback_proven: true,
            iphone_pairing_done: true,
            conpty_branched: true,
        };
        let m = manifest(&p);
        assert!(m.iter().all(|d| d.ready && d.blockers.is_empty()));
        assert!(m.iter().all(|d| !d.rollback.is_empty()));
        let v = manifest_json(&p);
        assert_eq!(v["prod"], "v5");
        assert_eq!(v["decisions"].as_array().unwrap().len(), 6);
    }

    #[test]
    fn flags_parse_sans_secret() {
        let args = vec!["check".to_string(), "--go".to_string()];
        let p = preuves_from_flags(&args);
        assert!(p.go_mathieux);
        assert!(!p.fallback_proven);
    }
}
