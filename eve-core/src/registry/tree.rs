//! Arbre des affectations : ancetres, enfants, sous-arbre, chaine figee.

use super::*;

impl Registry {
    pub(super) fn ancestors(&self, id: i64) -> Vec<i64> {
        let mut out = Vec::new();
        let mut seen = HashSet::from([id]);
        let mut cur = id;
        while let Some(parent) = self.active(cur).and_then(|a| a.parent_agent_id) {
            if !seen.insert(parent) {
                break;
            }
            out.push(parent);
            cur = parent;
        }
        out
    }
    pub(super) fn children(&self, id: i64) -> Vec<i64> {
        self.assignments
            .iter()
            .filter(|a| a.ended_at.is_none() && a.parent_agent_id == Some(id))
            .map(|a| a.agent_id)
            .collect()
    }
    pub(super) fn subtree(&self, id: i64) -> Vec<i64> {
        let mut out = vec![id];
        let mut seen = HashSet::from([id]);
        let mut stack = vec![id];
        while let Some(cur) = stack.pop() {
            for c in self.children(cur) {
                if seen.insert(c) {
                    out.push(c);
                    stack.push(c);
                }
            }
        }
        out
    }
    pub(super) fn frozen_chain(&self, id: i64) -> bool {
        let mut chain = vec![id];
        chain.extend(self.ancestors(id));
        chain.iter().any(|a| {
            self.active(*a)
                .map(|x| x.status == "blocked" || x.status == "failed")
                .unwrap_or(false)
        })
    }
}
