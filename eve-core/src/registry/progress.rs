//! Progression officielle ponderee agregee (plafond 99 avant validation).

use super::*;

impl Registry {
    /// Officielle d'une affectation seule (points propres), plafond 99 avant validation.
    pub(super) fn own_official(a: &Assignment) -> Option<u64> {
        let total: u128 = a.points.iter().map(|p| p.weight as u128).sum();
        if total == 0 {
            return None;
        }
        if a.status == "blocked" || a.status == "failed" {
            if let Some(f) = a.frozen_official_pct {
                return Some(f);
            }
        }
        let proven: u128 = a
            .points
            .iter()
            .filter(|p| p.proven)
            .map(|p| p.weight as u128)
            .sum();
        let pct = pct_of(proven, total);
        Some(if pct >= 100 && !(a.validated && proven == total) {
            99
        } else {
            pct
        })
    }
    /// Agrégat officiel du sous-arbre : somme des poids prouvés/totaux des
    /// affectations actives descendantes (estimation jamais incluse, §10.4).
    /// 100 seulement si tout est prouvé ET validé à chaque étage porteur de points.
    pub fn aggregate(&self, id: i64) -> (Option<u64>, u64, u64) {
        let (mut proven, mut total, mut all_validated) = (0u128, 0u128, true);
        for node in self.subtree(id) {
            if let Some(a) = self.active(node) {
                let t: u128 = a.points.iter().map(|p| p.weight as u128).sum();
                if t > 0 {
                    total += t;
                    proven += a
                        .points
                        .iter()
                        .filter(|p| p.proven)
                        .map(|p| p.weight as u128)
                        .sum::<u128>();
                    if !a.validated {
                        all_validated = false;
                    }
                }
            }
        }
        if total == 0 {
            return (None, 0, 0);
        }
        let pct = pct_of(proven, total);
        let pct = if pct >= 100 && !(all_validated && proven == total) {
            99
        } else {
            pct
        };
        // Poids exposés saturés à u64::MAX : jamais de wrap.
        (
            Some(pct),
            proven.min(u64::MAX as u128) as u64,
            total.min(u64::MAX as u128) as u64,
        )
    }
}
