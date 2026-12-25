//! Application des commandes du registre (assign, progression, fin de run).

use super::*;

impl Registry {
    pub(super) fn parse_points(payload: &Value) -> Result<Vec<Point>, ApiError> {
        let mut out = Vec::new();
        if let Some(list) = payload.get("points").and_then(|v| v.as_array()) {
            let mut seen = HashSet::new();
            for p in list {
                let point_id = s(p, "point_id");
                let weight = p.get("weight").and_then(|v| v.as_u64()).unwrap_or(0);
                if point_id.is_empty()
                    || weight == 0
                    || weight > MAX_POINT_WEIGHT
                    || !seen.insert(point_id.clone())
                {
                    return Err(err(
                        "validation_failed",
                        "Point vérifiable invalide (point_id unique, 1 <= poids <= 1000000)",
                    ));
                }
                out.push(Point {
                    title: {
                        let t = s(p, "title");
                        if t.is_empty() {
                            point_id.clone()
                        } else {
                            t
                        }
                    },
                    point_id,
                    weight,
                    proven: false,
                    evidence: None,
                    proven_at: None,
                });
            }
        }
        Ok(out)
    }

    pub(super) fn push_memory(
        &mut self,
        id: i64,
        kind: &str,
        text: String,
        project: &str,
        repo: &str,
    ) {
        if text.trim().is_empty() {
            return;
        }
        self.memory
            .entry(id.to_string())
            .or_default()
            .push(MemoryEntry {
                kind: kind.into(),
                text,
                project_id: project.into(),
                repo_id: repo.into(),
                ts: now_iso(),
            });
    }

    /// Applique une commande agents.* (§6.2 + define_points/validate/record_memory
    /// exigés par §10 et la mémoire de rôle). Refus = aucun événement (§7).
    pub fn apply(&mut self, typ: &str, payload: &Value) -> Result<Vec<RegEvent>, ApiError> {
        let ev = |typ: &str, agent_id: i64, coalesce: bool| RegEvent {
            typ: typ.into(),
            agent_id,
            coalesce,
        };
        match typ {
            "agents.create" => {
                let id = payload
                    .get("agent_id")
                    .and_then(|v| v.as_i64())
                    .ok_or_else(|| err("validation_failed", "agent_id requis"))?;
                let name = s(payload, "name");
                let role = s(payload, "role");
                let (min, max, category) =
                    role_range(&role).ok_or_else(|| err("validation_failed", "Rôle inconnu"))?;
                if id < min || id > max {
                    return Err(ApiError::new(
                        "id_out_of_range",
                        "ID hors de la plage du rôle (D5)",
                    )
                    .with_details(json!({"agent_id": id, "role": role})));
                }
                if name.is_empty() {
                    return Err(err("validation_failed", "Nom requis"));
                }
                if self.identity(id).is_some() {
                    return Err(err(
                        "name_taken",
                        "ID déjà pris, jamais réutilisé (même archivé)",
                    ));
                }
                if self
                    .identities
                    .iter()
                    .any(|i| i.name.eq_ignore_ascii_case(&name))
                {
                    return Err(err("name_taken", "Nom déjà porté, jamais réutilisé"));
                }
                let meta = meta_of(payload, category);
                self.identities.push(Identity {
                    agent_id: id,
                    name,
                    role,
                    category: meta.family.clone(),
                    directory: meta.directory,
                    family: meta.family,
                    subcategory: meta.subcategory,
                    specialty: meta.specialty,
                    tags: meta.tags,
                    skills: meta.skills,
                    archived: false,
                    created_at: now_iso(),
                });
                self.identities.sort_by_key(|i| i.agent_id);
                Ok(vec![ev("agents.created", id, false)])
            }
            "agents.rename" => {
                let id = self.resolve(payload)?;
                let name = s(payload, "name");
                if name.is_empty()
                    || self
                        .identities
                        .iter()
                        .any(|i| i.agent_id != id && i.name.eq_ignore_ascii_case(&name))
                {
                    return Err(err(
                        "name_taken",
                        "Nom vide ou déjà porté, jamais réutilisé",
                    ));
                }
                self.identity_mut(id).unwrap().name = name;
                Ok(vec![ev("agents.updated", id, false)])
            }
            "agents.set_role" => {
                let id = self.resolve(payload)?;
                let role = s(payload, "role");
                let (min, max, category) =
                    role_range(&role).ok_or_else(|| err("validation_failed", "Rôle inconnu"))?;
                if id < min || id > max {
                    return Err(ApiError::new(
                        "id_out_of_range",
                        "ID hors de la plage du nouveau rôle (D5)",
                    ));
                }
                let meta = meta_of(payload, category);
                let ident = self.identity_mut(id).unwrap();
                ident.role = role;
                refresh_meta(ident, meta);
                Ok(vec![ev("agents.updated", id, false)])
            }
            "agents.archive" => {
                let id = self.resolve(payload)?;
                if self.active(id).is_some() {
                    return Err(err(
                        "invalid_transition",
                        "Archivage refusé : affectation active",
                    ));
                }
                self.identity_mut(id).unwrap().archived = true;
                Ok(vec![ev("agents.archived", id, false)])
            }
            "agents.reactivate" => {
                let id = self.resolve(payload)?;
                self.identity_mut(id).unwrap().archived = false;
                Ok(vec![ev("agents.updated", id, false)])
            }
            "agents.assign" => {
                // 3bis.4 : selection libre atomique (meme verrou Core que
                // l'affectation) ou identite explicite, jamais les deux.
                let select = payload.get("select").filter(|v| v.is_object());
                let explicit = payload.get("agent_id").is_some()
                    || payload.get("identity_id").is_some()
                    || !s(payload, "name").is_empty();
                let id = match (select, explicit) {
                    (Some(_), true) => {
                        return Err(err(
                            "validation_failed",
                            "select et agent_id/identity_id/name sont exclusifs",
                        ))
                    }
                    (Some(criteria), false) => self.select_free_id(criteria)?,
                    _ => self.resolve(payload)?,
                };
                if self.identity(id).unwrap().archived {
                    return Err(err(
                        "invalid_transition",
                        "Agent archivé : affectation refusée",
                    ));
                }
                if self.active(id).is_some() {
                    return Err(ApiError::new(
                        "already_assigned",
                        "Une seule affectation active par identité",
                    )
                    .with_details(json!({"agent_id": id})));
                }
                let parent = self.resolve_parent(payload)?;
                if parent == Some(id) {
                    return Err(err(
                        "validation_failed",
                        "Un agent ne peut pas être son propre parent",
                    ));
                }
                if let Some(p) = parent {
                    if self.ancestors(p).contains(&id) {
                        return Err(err("validation_failed", "Cycle parent/sous-worker refusé"));
                    }
                }
                let points = Self::parse_points(payload)?;
                let job = {
                    let j = s(payload, "job");
                    if j.is_empty() {
                        s(payload, "task")
                    } else {
                        j
                    }
                };
                if job.is_empty() {
                    return Err(err("validation_failed", "job/task requis pour affecter"));
                }
                let started_at = {
                    let st = s(payload, "started_at");
                    if st.is_empty() {
                        now_iso()
                    } else {
                        st
                    }
                };
                let task_id = {
                    let t = s(payload, "task_id");
                    if t.is_empty() {
                        crate::protocol::new_ulid()
                    } else {
                        t
                    }
                };
                let project_id = s(payload, "project_id");
                let repo_id = s(payload, "repo_id");
                // 3bis.3/3bis.5 : preuve spawn et skills valides avant
                // toute mutation (un refus laisse l'identite libre).
                let stage = {
                    let st = s(payload, "stage");
                    if st.is_empty() {
                        s(payload, "etape")
                    } else {
                        st
                    }
                };
                let (spawn, injected) = {
                    let ident = self.identity(id).unwrap();
                    let spawn = match payload.get("spawn") {
                        Some(v) if !v.is_null() => Some(validate_spawn(ident, v)?),
                        _ => None,
                    };
                    (spawn, injected_skills(ident, payload)?)
                };
                self.assignments.push(Assignment {
                    assignment_id: crate::protocol::new_ulid(),
                    agent_id: id,
                    task_id,
                    task: s(payload, "task"),
                    job: job.clone(),
                    parent_agent_id: parent,
                    project_id: project_id.clone(),
                    repo_id: repo_id.clone(),
                    status: "running".into(),
                    status_reason: String::new(),
                    started_at,
                    ended_at: None,
                    outcome: None,
                    summary: String::new(),
                    points,
                    estimate_pct: None,
                    estimate_label: String::new(),
                    validated: false,
                    validation_evidence: None,
                    frozen_official_pct: None,
                    spawn,
                    injected_skills: injected,
                    stage,
                });
                if let Some(p) = parent {
                    let child_name = self.identity(id).unwrap().name.clone();
                    self.push_memory(
                        p,
                        "delegation",
                        format!("Délégué à {child_name} (ID {id}) : {job}"),
                        &project_id,
                        &repo_id,
                    );
                }
                let mut events = vec![ev("agents.assigned", id, false)];
                events.extend(
                    self.ancestors(id)
                        .iter()
                        .map(|a| ev("agents.updated", *a, false)),
                );
                Ok(events)
            }
            "agents.set_job" => {
                let id = self.resolve(payload)?;
                let job = s(payload, "job");
                if job.is_empty() {
                    return Err(err("validation_failed", "job requis"));
                }
                let a = self
                    .active_mut(id)
                    .ok_or_else(|| err("invalid_transition", "Aucune affectation active"))?;
                a.job = job;
                Ok(vec![ev("agents.updated", id, true)])
            }
            "agents.define_points" => {
                let id = self.resolve(payload)?;
                let points = Self::parse_points(payload)?;
                if points.is_empty() {
                    return Err(err("validation_failed", "points requis (poids > 0)"));
                }
                let a = self
                    .active_mut(id)
                    .ok_or_else(|| err("invalid_transition", "Aucune affectation active"))?;
                if !a.points.is_empty() {
                    return Err(err(
                        "validation_failed",
                        "Poids figés pendant le run : révision de plan explicite requise",
                    ));
                }
                a.points = points;
                let mut events = vec![ev("agents.progress_changed", id, true)];
                events.extend(
                    self.ancestors(id)
                        .iter()
                        .map(|x| ev("agents.progress_changed", *x, true)),
                );
                Ok(events)
            }
            "agents.declare_estimate" => {
                let id = self.resolve(payload)?;
                let pct = payload
                    .get("estimate_pct")
                    .or_else(|| payload.get("estimate"))
                    .and_then(|v| v.as_u64());
                let pct = match pct {
                    Some(p) if p <= 99 => p,
                    _ => {
                        return Err(err(
                            "validation_failed",
                            "Estimation déclarée : entier 0-99, jamais 100",
                        ))
                    }
                };
                if self.frozen_chain(id) {
                    return Err(err(
                        "invalid_transition",
                        "blocked/failed : progression figée",
                    ));
                }
                let a = self
                    .active_mut(id)
                    .ok_or_else(|| err("invalid_transition", "Aucune affectation active"))?;
                a.estimate_pct = Some(pct);
                let label = s(payload, "label");
                if !label.is_empty() {
                    a.estimate_label = label;
                }
                Ok(vec![ev("agents.progress_changed", id, true)])
            }
            "agents.prove_point" => {
                let id = self.resolve(payload)?;
                let point_id = s(payload, "point_id");
                if !evidence_ok(payload.get("evidence")) {
                    return Err(ApiError::new(
                        "proof_missing",
                        "Point sans preuve vérifiable : progression inchangée",
                    )
                    .with_details(json!({"point_id": point_id})));
                }
                if self.frozen_chain(id) {
                    return Err(err(
                        "invalid_transition",
                        "blocked/failed : progression figée, preuve refusée",
                    ));
                }
                let evidence = payload.get("evidence").cloned();
                let a = self
                    .active_mut(id)
                    .ok_or_else(|| err("invalid_transition", "Aucune affectation active"))?;
                let point = a
                    .points
                    .iter_mut()
                    .find(|p| p.point_id == point_id)
                    .ok_or_else(|| err("not_found", "Point vérifiable inconnu"))?;
                if point.proven {
                    return Err(err("validation_failed", "Point déjà prouvé"));
                }
                point.proven = true;
                point.evidence = evidence;
                point.proven_at = Some(now_iso());
                let mut events = vec![ev("agents.progress_changed", id, true)];
                events.extend(
                    self.ancestors(id)
                        .iter()
                        .map(|x| ev("agents.progress_changed", *x, true)),
                );
                Ok(events)
            }
            "agents.validate" => {
                let id = self.resolve(payload)?;
                if !evidence_ok(payload.get("evidence")) {
                    return Err(err("proof_missing", "Validation sans preuve du validateur"));
                }
                let evidence = payload.get("evidence").cloned();
                let a = self
                    .active_mut(id)
                    .ok_or_else(|| err("invalid_transition", "Aucune affectation active"))?;
                if a.points.is_empty() || !a.points.iter().all(|p| p.proven) {
                    return Err(err(
                        "proof_missing",
                        "Validation refusée : points non prouvés restants",
                    ));
                }
                a.validated = true;
                a.validation_evidence = evidence;
                // État final jamais coalescé perdu : émission immédiate.
                let mut events = vec![ev("agents.progress_changed", id, false)];
                events.extend(
                    self.ancestors(id)
                        .iter()
                        .map(|x| ev("agents.progress_changed", *x, false)),
                );
                Ok(events)
            }
            "agents.set_status" => {
                let id = self.resolve(payload)?;
                let status = s(payload, "status");
                if !matches!(status.as_str(), "running" | "blocked" | "failed" | "done") {
                    return Err(err(
                        "validation_failed",
                        "Statut running|blocked|failed|done",
                    ));
                }
                let current = self
                    .active(id)
                    .map(|a| a.status.clone())
                    .ok_or_else(|| err("invalid_transition", "Aucune affectation active"))?;
                let legal = match (current.as_str(), status.as_str()) {
                    (a, b) if a == b => true,
                    ("running", "blocked" | "failed" | "done") => true,
                    ("blocked", "running" | "failed" | "done") => true,
                    ("failed", "running") => true, // reprise explicite, dégel
                    _ => false,
                };
                if !legal {
                    return Err(ApiError::new(
                        "invalid_transition",
                        "Transition de statut illégale",
                    )
                    .with_details(json!({"from": current, "to": status})));
                }
                let frozen = if status == "blocked" || status == "failed" {
                    self.active(id).and_then(Self::own_official)
                } else {
                    None
                };
                let reason = s(payload, "reason");
                let a = self.active_mut(id).unwrap();
                a.status = status;
                a.status_reason = reason;
                a.frozen_official_pct = frozen;
                // Statut : émission immédiate, hors coalescing, jamais perdue (§10.4).
                let mut events = vec![ev("agents.status_changed", id, false)];
                events.extend(
                    self.ancestors(id)
                        .iter()
                        .map(|x| ev("agents.updated", *x, false)),
                );
                Ok(events)
            }
            "agents.unassign" => {
                let id = self.resolve(payload)?;
                let idx = self
                    .assignments
                    .iter()
                    .position(|a| a.agent_id == id && a.ended_at.is_none())
                    .ok_or_else(|| {
                        err("invalid_transition", "Aucune affectation active à clôturer")
                    })?;
                let outcome = {
                    let o = s(payload, "outcome");
                    if o.is_empty() {
                        self.assignments[idx].status.clone()
                    } else {
                        o
                    }
                };
                let summary = s(payload, "summary");
                let ancestors = self.ancestors(id);
                let orphans = self.children(id);
                {
                    let a = &mut self.assignments[idx];
                    a.ended_at = Some(now_iso());
                    a.outcome = Some(outcome.clone());
                    a.summary = summary.clone();
                    if outcome == "done" || outcome == "failed" || outcome == "blocked" {
                        a.status = outcome.clone();
                    }
                }
                let (job, project, repo) = {
                    let a = &self.assignments[idx];
                    (a.job.clone(), a.project_id.clone(), a.repo_id.clone())
                };
                self.push_memory(
                    id,
                    "run",
                    format!("{job} — issue {outcome}. {summary}"),
                    &project,
                    &repo,
                );
                self.push_memory(id, "task", format!("{job} ({outcome})"), &project, &repo);
                // 3bis.7 : lecon et delegations de fin de run (historique
                // separe par projet/repo via memory_export).
                let lesson = s(payload, "lesson");
                if !lesson.is_empty() {
                    self.push_memory(id, "lesson", lesson, &project, &repo);
                }
                for delegated in str_list(payload, "delegations") {
                    self.push_memory(id, "delegation", delegated, &project, &repo);
                }
                let mut events = vec![ev("agents.unassigned", id, false)];
                events.extend(ancestors.iter().map(|x| ev("agents.updated", *x, false)));
                events.extend(
                    orphans
                        .iter()
                        .map(|x| ev("agents.orphan_detected", *x, false)),
                );
                Ok(events)
            }
            "agents.record_memory" => {
                let id = self.resolve(payload)?;
                let kind = s(payload, "kind");
                if !matches!(kind.as_str(), "run" | "task" | "delegation" | "lesson") {
                    return Err(err("validation_failed", "kind run|task|delegation|lesson"));
                }
                let text = s(payload, "text");
                if text.is_empty() {
                    return Err(err("validation_failed", "text requis"));
                }
                let (project, repo) = if s(payload, "project_id").is_empty() {
                    self.active(id)
                        .map(|a| (a.project_id.clone(), a.repo_id.clone()))
                        .unwrap_or_default()
                } else {
                    (s(payload, "project_id"), s(payload, "repo_id"))
                };
                self.push_memory(id, &kind, text, &project, &repo);
                Ok(vec![ev("agents.updated", id, true)])
            }
            _ => Err(err("validation_failed", "Commande agents.* inconnue")),
        }
    }
}
