//! Rendu des sections « Sous-Agent X » et des sessions SSH (tickets 02, 06).

use std::collections::HashSet;

use egui::{Id, Label, RichText, Ui};

use crate::data::{Agent, AgentStatus, Snapshot};
use crate::theme::{
    agent_badge, badge_ssh, SECONDARY, SIZE_CARD_TITLE, SIZE_META, SIZE_SECONDARY, SP_16, SP_8,
    TEXT,
};
use crate::ui_logic::{
    actifs_header_label, agent_card_meta, agent_details_label, empty_state_label, filter_agents,
    group_agents_v5, history_header_label, ssh_chips, ssh_command_job, ssh_counter_label,
    ssh_default_open, ssh_details_label, ssh_meta_label, ssh_summary, ssh_summary_truncated,
    truncate_one_line, worker_card_blocks, worker_title, AgentFilter, AgentKey, AgentsViewState,
    FrameInfo, WorkerGroup, PROGRESS_TRUNCATE_CHARS, SSH_SUMMARY_CHARS,
};
use crate::widgets::{
    activity_bar, animated_body, badge_size, card, chip, draw_badge, focus_ring_for, inset_frame,
    section_header, FILTER_BUTTON_MIN_H,
};

/// Rôle focalisable d'une carte agent (identité logique de focus).
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) enum AgentFocusRole {
    Progress,
    Details,
    SshSummary,
    SshDetails,
}

/// Identité logique stable d'un élément focalisable agent : les ids
/// auto egui sont positionnels (compteur du parent), donc instables
/// au réordonnancement même sous `push_id` ; l'identité de focus est
/// portée par (AgentKey, rôle), ré-ancrée chaque frame sur l'id
/// auto courant.
pub(crate) type AgentFocusKey = (AgentKey, AgentFocusRole);

pub(crate) fn show(
    ui: &mut Ui,
    snapshot: Option<&Snapshot>,
    frame: &FrameInfo,
    expanded: &mut HashSet<AgentKey>,
    focus_prev: &mut Vec<(AgentFocusKey, Id)>,
    view: &mut AgentsViewState,
) {
    // Fix diag vague (S1 résiduel) : identité de focus stable par
    // AgentKey et transfert au survivant le plus proche quand
    // l'élément focalisé disparaît d'un snapshot (churn, filtre
    // T11, historique replié). `focus_prev` porte (clé logique, id
    // auto) dans l'ordre de tabulation de la frame précédente ;
    // `focusables` ne contient que les cartes effectivement
    // rendues après filtrage T11.
    let mut focusables: Vec<(AgentFocusKey, Id)> = Vec::new();
    let Some(snapshot) = snapshot else {
        ui.label(
            RichText::new("En attente du snapshot de statut…")
                .size(SIZE_SECONDARY)
                .color(SECONDARY),
        );
        *focus_prev = focusables;
        return;
    };
    if snapshot.agents.is_empty() {
        // Snapshot vide mais requête active : même état vide que la liste
        // filtrée (« Aucun résultat pour « … » » + réinitialisation) ;
        // sans requête, le message snapshot reste inchangé.
        if view.query.trim().is_empty() {
            ui.label(
                RichText::new("Aucun sous-agent dans le snapshot.")
                    .size(SIZE_SECONDARY)
                    .color(SECONDARY),
            );
        } else {
            empty_state(ui, view);
        }
        *focus_prev = focusables;
        return;
    }
    // T11 F2 : filtrage pur (statut + recherche + bascule SSH), puis
    // regroupement actifs/historique trié. Aucune donnée nouvelle.
    let filtered = filter_agents(&snapshot.agents, view.filter, view.show_ssh, &view.query);
    let v5 = group_agents_v5(filtered);
    if v5.actifs.is_empty() && v5.historique.is_empty() && v5.orphan_ssh.is_empty() {
        empty_state(ui, view);
        *focus_prev = focusables;
        return;
    }
    if view.filter == AgentFilter::All {
        // Vue Tous : actifs toujours visibles, historique replié par défaut.
        if !v5.actifs.is_empty() {
            group_header(ui, &actifs_header_label(v5.actifs.len()));
            for group in &v5.actifs {
                let key = AgentKey::new(group.agent);
                ui.push_id(("agent-card", &key), |ui| {
                    worker_card(ui, group, frame, expanded, &mut focusables);
                });
                ui.add_space(SP_16);
            }
        }
        if !v5.historique.is_empty() {
            let header = egui::CollapsingHeader::new(history_header_label(v5.historique.len()))
                .id_salt("agents-historique")
                .open(Some(view.history_open))
                .show_unindented(ui, |ui| {
                    ui.add_space(SP_8);
                    for group in &v5.historique {
                        let key = AgentKey::new(group.agent);
                        ui.push_id(("agent-card", &key), |ui| {
                            worker_card(ui, group, frame, expanded, &mut focusables);
                        });
                        ui.add_space(SP_16);
                    }
                });
            // Clic ou clavier (Entrée/Espace sur l'en-tête focalisé).
            if header.header_response.clicked() || toggle_key(ui, &header.header_response) {
                view.history_open = !view.history_open;
            }
            focus_ring_for(ui, &header.header_response);
        }
    } else {
        // Filtre ciblé : liste plate (le groupe non concerné est vide).
        for group in v5.actifs.iter().chain(v5.historique.iter()) {
            let key = AgentKey::new(group.agent);
            ui.push_id(("agent-card", &key), |ui| {
                worker_card(ui, group, frame, expanded, &mut focusables);
            });
            ui.add_space(SP_16);
        }
    }
    if !v5.orphan_ssh.is_empty() {
        section_header(ui, "Sessions SSH", &ssh_counter_label(v5.orphan_ssh.len()));
        ui.add_space(SP_8);
        for agent in &v5.orphan_ssh {
            let key = AgentKey::new(agent);
            ui.push_id(("ssh-card", &key), |ui| {
                ssh_card(ui, agent, frame, expanded, &mut focusables);
            });
            ui.add_space(SP_16);
        }
    }
    if let Some(focused) = ui.ctx().memory(|m| m.focused()) {
        if let Some((lost_key, _)) = focus_prev.iter().find(|(_, id)| *id == focused) {
            let lost_key = lost_key.clone();
            // Même élément logique encore présent : ré-ancrage sur
            // son id auto courant (il a pu changer au churn).
            let target = focusables
                .iter()
                .find(|(k, _)| *k == lost_key)
                .map(|(_, id)| *id)
                .or_else(|| {
                    let prev_keys: Vec<AgentFocusKey> =
                        focus_prev.iter().map(|(k, _)| k.clone()).collect();
                    let cur_keys: Vec<AgentFocusKey> =
                        focusables.iter().map(|(k, _)| k.clone()).collect();
                    crate::ui_logic::focus_transfer_target(&prev_keys, &cur_keys, &lost_key)
                        .and_then(|tk| focusables.iter().find(|(k, _)| *k == tk).map(|(_, id)| *id))
                });
            if let Some(target) = target {
                if target != focused {
                    ui.ctx().memory_mut(|m| m.request_focus(target));
                }
            }
        }
    }
    *focus_prev = focusables;
}

/// En-tête de groupe dans la rubrique (T11 F2) : titre gras, compteur
/// déjà libellé dans le texte.
fn group_header(ui: &mut Ui, label: &str) {
    ui.label(
        RichText::new(label)
            .size(SIZE_CARD_TITLE)
            .strong()
            .color(TEXT),
    );
    ui.add_space(SP_8);
}

/// État vide par filtre (T11 F2) : message du filtre/recherche +
/// bouton de réinitialisation (cible >= 24 px, anneau de focus).
fn empty_state(ui: &mut Ui, view: &mut AgentsViewState) {
    ui.label(
        RichText::new(empty_state_label(view.filter, &view.query, view.show_ssh))
            .size(SIZE_SECONDARY)
            .color(SECONDARY),
    );
    ui.add_space(SP_8);
    let resp = ui.add(
        egui::Button::new(
            RichText::new("Réinitialiser les filtres")
                .size(SIZE_SECONDARY)
                .color(TEXT),
        )
        .min_size(egui::Vec2::new(0.0, FILTER_BUTTON_MIN_H)),
    );
    focus_ring_for(ui, &resp);
    if resp.clicked() {
        view.reset();
    }
}

/// Bascule l'état déplié d'une carte (clé stable, jamais le rang).
fn toggle_expanded(expanded: &mut HashSet<AgentKey>, key: &AgentKey) {
    if expanded.contains(key) {
        expanded.remove(key);
    } else {
        expanded.insert(key.clone());
    }
}

/// Équivalent clavier du clic sur un résumé focalisé (Entrée/Espace).
fn toggle_key(ui: &Ui, resp: &egui::Response) -> bool {
    resp.has_focus()
        && ui.input(|i| i.key_pressed(egui::Key::Enter) || i.key_pressed(egui::Key::Space))
}

/// Taille d'un bouton texte (texte mesuré au style Button + padding
/// du style), pour réserver sa place dans la rangée SSH (S7).
fn button_size(ui: &Ui, text: &str) -> egui::Vec2 {
    let wt = egui::WidgetText::from(text);
    let job = wt.into_layout_job(
        ui.style(),
        egui::FontSelection::Style(egui::TextStyle::Button),
        egui::Align::Min,
    );
    let text_size = ui.fonts(|f| f.layout_job((*job).clone()).size());
    let pad = ui.style().spacing.button_padding;
    egui::Vec2::new(
        text_size.x + 2.0 * pad.x + 2.0,
        text_size.y + 2.0 * pad.y + 2.0,
    )
}

fn worker_card(
    ui: &mut Ui,
    group: &WorkerGroup,
    frame: &FrameInfo,
    expanded: &mut HashSet<AgentKey>,
    focusables: &mut Vec<(AgentFocusKey, Id)>,
) {
    let agent = group.agent;
    let key = AgentKey::new(agent);
    let failed = matches!(agent.status, AgentStatus::Failed);
    let blocks = worker_card_blocks(agent);
    card(ui, Id::new(("agent-card", &key)), failed, |ui| {
        // S5 : nom du worker en titre (gras, tronqué borné) ; la largeur
        // du badge est réservée avant de tronquer le titre, donc le
        // badge statut reste toujours visible même avec un nom long.
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = SP_8;
            let badge = agent_badge(&agent.status);
            let bsize = badge_size(ui, &badge);
            let title_w = (ui.available_width() - bsize.x - SP_8).max(0.0);
            ui.allocate_ui_with_layout(
                egui::Vec2::new(title_w, bsize.y),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.add(
                        Label::new(
                            RichText::new(worker_title(&agent.name))
                                .size(SIZE_CARD_TITLE)
                                .strong()
                                .color(TEXT),
                        )
                        .truncate(),
                    );
                },
            );
            draw_badge(ui, &badge, frame.pulse);
        });
        // Sous-titre méta riche (T11 F2) : « Sous-Agent N · démarré
        // HH:MM · depuis … · parent … · N sessions SSH ».
        ui.add_space(SP_8);
        ui.label(
            RichText::new(agent_card_meta(
                group.number,
                agent,
                group.ssh.len(),
                frame.now,
            ))
            .size(SIZE_META)
            .color(SECONDARY),
        );
        if blocks.task {
            ui.add_space(SP_8);
            ui.label(
                RichText::new(&agent.task)
                    .size(SIZE_CARD_TITLE)
                    .strong()
                    .color(TEXT),
            );
        }
        if blocks.progress {
            ui.add_space(SP_8);
            let mut label = Label::new(
                RichText::new(truncate_one_line(&agent.progress, PROGRESS_TRUNCATE_CHARS))
                    .size(SIZE_SECONDARY)
                    .color(SECONDARY),
            )
            .truncate();
            if blocks.details {
                label = label.sense(egui::Sense::click());
            }
            let resp = ui
                .push_id(("agent-progress", &key), |ui| ui.add(label))
                .inner;
            if blocks.details {
                focusables.push(((key.clone(), AgentFocusRole::Progress), resp.id));
                // S11 : expansion aussi au clic sur le résumé tronqué.
                let resp = resp.on_hover_text("Afficher l'avancement complet");
                focus_ring_for(ui, &resp);
                if resp.clicked() || toggle_key(ui, &resp) {
                    toggle_expanded(expanded, &key);
                }
            }
        }
        // T05 S3 : emplacement toujours réservé, hauteur constante.
        ui.add_space(SP_8);
        activity_bar(
            ui,
            frame.time,
            frame.reduced_motion,
            matches!(agent.status, AgentStatus::Running),
        );
        if blocks.details {
            ui.add_space(SP_8);
            let open = expanded.contains(&key);
            let hover = if open {
                "Masquer l'avancement complet"
            } else {
                "Afficher l'avancement complet"
            };
            let resp = ui
                .push_id(("agent-details-btn", &key), |ui| {
                    ui.button(agent_details_label(open))
                })
                .inner
                .on_hover_text(hover);
            focusables.push(((key.clone(), AgentFocusRole::Details), resp.id));
            focus_ring_for(ui, &resp);
            if resp.clicked() {
                toggle_expanded(expanded, &key);
            }
            animated_body(ui, Id::new(("agent-details", &key)), open, |ui| {
                ui.add_space(SP_8);
                inset_frame().show(ui, |ui| {
                    if blocks.task {
                        ui.label(
                            RichText::new(&agent.task)
                                .size(SIZE_CARD_TITLE)
                                .strong()
                                .color(TEXT),
                        );
                        ui.add_space(SP_8);
                    }
                    ui.label(
                        RichText::new(&agent.progress)
                            .size(SIZE_SECONDARY)
                            .color(SECONDARY),
                    );
                });
            });
        }
        for ssh in &group.ssh {
            ui.add_space(SP_8);
            let ssh_key = AgentKey::new(ssh);
            ui.push_id(("ssh-body", &ssh_key), |ui| {
                inset_frame().show(ui, |ui| {
                    ssh_body(ui, ssh, frame, expanded, focusables);
                });
            });
        }
    });
}

/// Carte d'une session SSH orpheline (sans Sous-Agent parent).
fn ssh_card(
    ui: &mut Ui,
    agent: &Agent,
    frame: &FrameInfo,
    expanded: &mut HashSet<AgentKey>,
    focusables: &mut Vec<(AgentFocusKey, Id)>,
) {
    let key = AgentKey::new(agent);
    let failed = matches!(agent.status, AgentStatus::Failed);
    card(ui, Id::new(("ssh-card", &key)), failed, |ui| {
        ssh_body(ui, agent, frame, expanded, focusables);
    });
}

/// Corps d'une session SSH (S7) : une ligne repliée par défaut —
/// [SSH][statut][résumé tronqué][Détails SSH] — puis, dépliée,
/// méta, puces, slot d'activité et détails.
fn ssh_body(
    ui: &mut Ui,
    agent: &Agent,
    frame: &FrameInfo,
    expanded: &mut HashSet<AgentKey>,
    focusables: &mut Vec<(AgentFocusKey, Id)>,
) {
    let key = AgentKey::new(agent);
    let open = expanded.contains(&key) || ssh_default_open();
    let truncated = ssh_summary_truncated(agent);
    let summary = ssh_summary(agent);
    let display = if summary.is_empty() {
        truncate_one_line(&agent.name, SSH_SUMMARY_CHARS)
    } else {
        summary
    };
    let mut toggle = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = SP_8;
        let ssh_badge = badge_ssh();
        let status_badge = agent_badge(&agent.status);
        let ssh_size = badge_size(ui, &ssh_badge);
        let status_size = badge_size(ui, &status_badge);
        let btn_size = button_size(ui, ssh_details_label(open));
        let row_h = ssh_size.y.max(status_size.y).max(btn_size.y);
        let summary_w =
            (ui.available_width() - ssh_size.x - status_size.x - btn_size.x - 3.0 * SP_8).max(0.0);
        draw_badge(ui, &ssh_badge, frame.pulse);
        draw_badge(ui, &status_badge, frame.pulse);
        ui.allocate_ui_with_layout(
            egui::Vec2::new(summary_w, row_h),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                let mut label = Label::new(
                    RichText::new(&display)
                        .monospace()
                        .size(SIZE_SECONDARY)
                        .color(TEXT),
                )
                .truncate();
                if truncated {
                    label = label.sense(egui::Sense::click());
                }
                let resp = ui.push_id(("ssh-summary", &key), |ui| ui.add(label)).inner;
                if truncated {
                    focusables.push(((key.clone(), AgentFocusRole::SshSummary), resp.id));
                    // S11 : expansion aussi au clic sur le résumé tronqué.
                    let resp = resp.on_hover_text("Afficher le détail de la session");
                    focus_ring_for(ui, &resp);
                    if resp.clicked() || toggle_key(ui, &resp) {
                        toggle = true;
                    }
                }
            },
        );
        let hover = if open {
            "Masquer le détail de la session"
        } else {
            "Afficher le détail de la session"
        };
        let resp = ui
            .push_id(("ssh-details-btn", &key), |ui| {
                ui.button(ssh_details_label(open))
            })
            .inner
            .on_hover_text(hover);
        focusables.push(((key.clone(), AgentFocusRole::SshDetails), resp.id));
        focus_ring_for(ui, &resp);
        if resp.clicked() {
            toggle = true;
        }
    });
    if toggle {
        toggle_expanded(expanded, &key);
    }
    animated_body(ui, Id::new(("ssh-details", &key)), open, |ui| {
        let meta = ssh_meta_label(agent, frame.now);
        if !meta.is_empty() {
            ui.add_space(SP_8);
            ui.label(RichText::new(meta).size(SIZE_META).color(SECONDARY));
        }
        let chips = ssh_chips(agent);
        if !chips.is_empty() {
            ui.add_space(SP_8);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = SP_8;
                for text in &chips {
                    chip(ui, text);
                }
            });
        }
        // T05 S3 : emplacement toujours réservé, hauteur constante.
        ui.add_space(SP_8);
        activity_bar(
            ui,
            frame.time,
            frame.reduced_motion,
            matches!(agent.status, AgentStatus::Running),
        );
        ui.add_space(SP_8);
        inset_frame().show(ui, |ui| {
            ssh_details(ui, agent, frame);
        });
    });
}

/// Détails dépliés : commande complète (sans secret), départ, durée, code.
fn ssh_details(ui: &mut Ui, agent: &Agent, frame: &FrameInfo) {
    let command = agent
        .command
        .as_deref()
        .filter(|c| !c.trim().is_empty())
        .unwrap_or(&agent.task);
    if !command.trim().is_empty() {
        // S14 : coupure par le layout seul (break_anywhere = false),
        // aucun caractère inséré, sélection = copie brute exacte.
        ui.add(
            Label::new(ssh_command_job(command))
                .selectable(true)
                .wrap_mode(egui::TextWrapMode::Wrap),
        );
    }
    let mut lines: Vec<String> = Vec::new();
    if let Some(started) = agent.started_at {
        lines.push(format!("Départ : {}", crate::ui_logic::hhmm(started)));
    }
    if let Some(duration) = crate::ui_logic::ssh_duration_label(agent, frame.now) {
        let label = if matches!(agent.status, AgentStatus::Running) {
            duration
        } else {
            format!("Durée : {duration}")
        };
        lines.push(label);
    }
    if let Some(code) = agent.exit_code {
        lines.push(format!("Code de sortie : {code}"));
    }
    if let Some(worktree) = &agent.worktree {
        let worktree = worktree.trim();
        if !worktree.is_empty() {
            lines.push(format!("Worktree : {worktree}"));
        }
    }
    if let Some(branch) = &agent.branch {
        let branch = branch.trim();
        if !branch.is_empty() {
            lines.push(format!("Branche : {branch}"));
        }
    }
    for line in lines {
        ui.add_space(SP_8);
        ui.label(RichText::new(line).size(SIZE_SECONDARY).color(SECONDARY));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::AgentKind;
    use chrono::{TimeZone, Utc};

    fn agent(status: AgentStatus) -> Agent {
        Agent {
            name: "Worker test".into(),
            task: "Tache de test".into(),
            status,
            started_at: Some(
                Utc.with_ymd_and_hms(2026, 12, 21, 6, 0, 0)
                    .unwrap()
                    .fixed_offset(),
            ),
            progress: String::new(),
            kind: AgentKind::Agent,
            parent: None,
            command: None,
            worktree: None,
            branch: None,
            exit_code: None,
            duration_s: Some(120),
            ssh_id: None,
            machine: None,
        }
    }

    fn card_height(status: AgentStatus) -> f32 {
        let ctx = egui::Context::default();
        crate::theme::apply_style(&ctx);
        let a = agent(status);
        let group = WorkerGroup {
            number: 1,
            agent: &a,
            ssh: Vec::new(),
        };
        let frame = FrameInfo {
            now: Utc.with_ymd_and_hms(2026, 12, 21, 6, 2, 0).unwrap(),
            pulse: 0.85,
            time: 1.0,
            reduced_motion: false,
        };
        let mut expanded = HashSet::new();
        let mut h = 0.0_f32;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::Vec2::new(600.0, 600.0),
            )),
            ..Default::default()
        };
        for _ in 0..2 {
            let _ = ctx.run(input.clone(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let resp = ui.scope(|ui| {
                        worker_card(ui, &group, &frame, &mut expanded, &mut Vec::new())
                    });
                    h = resp.response.rect.height();
                });
            });
        }
        h
    }

    #[test]
    fn carte_agent_hauteur_stable_activite() {
        let running = card_height(AgentStatus::Running);
        let done = card_height(AgentStatus::Done);
        assert!(
            (running - done).abs() <= 0.5,
            "hauteur carte running={running} done={done} : l activite ne doit pas decaler"
        );
    }

    /// Rendu d'une carte worker : (hauteur, rect carte, textes peints).
    fn render_worker(a: &Agent, width: f32) -> (f32, egui::Rect, Vec<(String, egui::Rect)>) {
        let ctx = egui::Context::default();
        crate::theme::apply_style(&ctx);
        ctx.style_mut(|s| s.animation_time = 0.0);
        let group = WorkerGroup {
            number: 1,
            agent: a,
            ssh: Vec::new(),
        };
        let frame = FrameInfo {
            now: Utc.with_ymd_and_hms(2026, 12, 21, 6, 2, 0).unwrap(),
            pulse: 0.85,
            time: 1.0,
            reduced_motion: false,
        };
        let mut expanded = HashSet::new();
        let mut rect = egui::Rect::NOTHING;
        let mut texts: PaintedTexts = Vec::new();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::Vec2::new(width, 600.0),
            )),
            ..Default::default()
        };
        for _ in 0..2 {
            let out = ctx.run(input.clone(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let resp = ui.scope(|ui| {
                        worker_card(ui, &group, &frame, &mut expanded, &mut Vec::new())
                    });
                    rect = resp.response.rect;
                });
            });
            texts = out
                .shapes
                .iter()
                .filter_map(|cs| match &cs.shape {
                    egui::Shape::Text(ts) => Some((
                        ts.galley.text().to_owned(),
                        egui::Rect::from_min_size(ts.pos, ts.galley.size()),
                    )),
                    _ => None,
                })
                .collect();
        }
        (rect.height(), rect, texts)
    }

    #[test]
    fn titre_worker_badge_visible_nom_long() {
        // S5 : nom long de fixture — titre tronqué borné, badge statut
        // toujours visible à droite, sans recouvrement, à 320 px.
        let mut a = agent(AgentStatus::Running);
        a.name = "Worker T06 Agents avec un nom de fixture beaucoup trop long".into();
        let (_h, card, texts) = render_worker(&a, 320.0);
        let badge = texts
            .iter()
            .find(|(t, _)| t == "en cours")
            .expect("badge statut absent des formes peintes");
        assert!(
            badge.1.right() <= card.right() + 0.5,
            "badge hors carte : badge={:?} carte={card:?}",
            badge.1
        );
        assert!(
            badge.1.left() >= card.left(),
            "badge hors carte à gauche : {:?}",
            badge.1
        );
        let expected_title: String = a.name.chars().take(27).collect::<String>() + "\u{2026}";
        let title = texts
            .iter()
            .find(|(t, _)| t == &expected_title)
            .expect("titre = nom tronqué borné absent");
        assert!(
            title.1.right() <= badge.1.left() + 0.5,
            "le titre recouvre le badge : titre={:?} badge={:?}",
            title.1,
            badge.1
        );
        // « Sous-Agent N » relégué en sous-titre méta.
        assert!(
            texts.iter().any(|(t, _)| t.starts_with("Sous-Agent 1")),
            "sous-titre Sous-Agent absent : {texts:?}"
        );
    }

    type PaintedTexts = Vec<(String, egui::Rect)>;
    type PaintedRects = Vec<(egui::Rect, egui::Color32)>;
    type RenderedCard = (egui::Rect, PaintedTexts, PaintedRects);

    /// Rendu complet d'une carte worker : (rect carte, textes, rects peints).
    fn render_worker_full(a: &Agent, width: f32) -> RenderedCard {
        let ctx = egui::Context::default();
        crate::theme::apply_style(&ctx);
        ctx.style_mut(|s| s.animation_time = 0.0);
        let group = WorkerGroup {
            number: 1,
            agent: a,
            ssh: Vec::new(),
        };
        let frame = FrameInfo {
            now: Utc.with_ymd_and_hms(2026, 12, 21, 6, 2, 0).unwrap(),
            pulse: 0.85,
            time: 1.0,
            reduced_motion: false,
        };
        let mut expanded = HashSet::new();
        let mut rect = egui::Rect::NOTHING;
        let mut texts: PaintedTexts = Vec::new();
        let mut rects: PaintedRects = Vec::new();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::Vec2::new(width, 600.0),
            )),
            ..Default::default()
        };
        for _ in 0..2 {
            let out = ctx.run(input.clone(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let resp = ui.scope(|ui| {
                        worker_card(ui, &group, &frame, &mut expanded, &mut Vec::new())
                    });
                    rect = resp.response.rect;
                });
            });
            texts = out
                .shapes
                .iter()
                .filter_map(|cs| match &cs.shape {
                    egui::Shape::Text(ts) => Some((
                        ts.galley.text().to_owned(),
                        egui::Rect::from_min_size(ts.pos, ts.galley.size()),
                    )),
                    _ => None,
                })
                .collect();
            rects = out
                .shapes
                .iter()
                .filter_map(|cs| match &cs.shape {
                    egui::Shape::Rect(rs) => Some((rs.rect, rs.fill)),
                    _ => None,
                })
                .collect();
        }
        (rect, texts, rects)
    }

    /// Rendu complet d'une carte SSH repliee : (rect carte, textes, rects).
    fn render_ssh_full(width: f32) -> RenderedCard {
        let ctx = egui::Context::default();
        crate::theme::apply_style(&ctx);
        ctx.style_mut(|s| s.animation_time = 0.0);
        let a = ssh_agent();
        let frame = FrameInfo {
            now: Utc.with_ymd_and_hms(2026, 12, 21, 6, 2, 0).unwrap(),
            pulse: 0.85,
            time: 1.0,
            reduced_motion: false,
        };
        let mut expanded = HashSet::new();
        let mut rect = egui::Rect::NOTHING;
        let mut texts: PaintedTexts = Vec::new();
        let mut rects: PaintedRects = Vec::new();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::Vec2::new(width, 600.0),
            )),
            ..Default::default()
        };
        for _ in 0..2 {
            let out = ctx.run(input.clone(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let resp =
                        ui.scope(|ui| ssh_card(ui, &a, &frame, &mut expanded, &mut Vec::new()));
                    rect = resp.response.rect;
                });
            });
            texts = out
                .shapes
                .iter()
                .filter_map(|cs| match &cs.shape {
                    egui::Shape::Text(ts) => Some((
                        ts.galley.text().to_owned(),
                        egui::Rect::from_min_size(ts.pos, ts.galley.size()),
                    )),
                    _ => None,
                })
                .collect();
            rects = out
                .shapes
                .iter()
                .filter_map(|cs| match &cs.shape {
                    egui::Shape::Rect(rs) => Some((rs.rect, rs.fill)),
                    _ => None,
                })
                .collect();
        }
        (rect, texts, rects)
    }

    /// Rect externe peint autour d'un texte (pilule badge ou bouton) : plus
    /// petit rect peint contenant le centre du texte (le Frame complet,
    /// contour inclus, pas le seul texte).
    fn painted_rect_around(
        rects: &PaintedRects,
        text_rect: egui::Rect,
        card: egui::Rect,
    ) -> egui::Rect {
        rects
            .iter()
            .map(|(r, _)| *r)
            .filter(|r| {
                r.contains(text_rect.center()) && r.width() < card.width() && r.height() < 60.0
            })
            .min_by(|a, b| a.area().partial_cmp(&b.area()).unwrap())
            .expect("pilule badge absente des formes peintes")
    }

    fn text_rect(texts: &PaintedTexts, text: &str) -> egui::Rect {
        texts
            .iter()
            .find(|(t, _)| t == text)
            .map(|(_, r)| *r)
            .unwrap_or_else(|| panic!("texte absent des formes peintes : {text}"))
    }

    fn measure_badge_size(badge: &crate::theme::Badge) -> egui::Vec2 {
        let ctx = egui::Context::default();
        crate::theme::apply_style(&ctx);
        let mut size = egui::Vec2::ZERO;
        for _ in 0..2 {
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    size = badge_size(ui, badge);
                });
            });
        }
        size
    }

    #[test]
    fn pilule_worker_tient_dans_reserve_et_carte_320() {
        // S5/S7 : la reserve badge_size couvre la pilule entiere, contour
        // du Frame inclus ; a 320 px la pilule reste dans le contenu de
        // la carte (Running contour 1.0, Failed solid contour 1.5).
        let mut ecarts: Vec<String> = Vec::new();
        for status in [AgentStatus::Running, AgentStatus::Failed] {
            let mut a = agent(status.clone());
            a.name = "Worker T06 Agents avec un nom de fixture beaucoup trop long".into();
            let (card, texts, rects) = render_worker_full(&a, 320.0);
            let badge = agent_badge(&status);
            let pill = painted_rect_around(&rects, text_rect(&texts, &badge.text), card);
            let reserve = measure_badge_size(&badge);
            let card_stroke = if matches!(status, AgentStatus::Failed) {
                1.5
            } else {
                1.0
            };
            // Contenu ancre au panneau (320 px), pas au bord droit de la
            // carte : une carte qui grandit ne masque pas un depassement.
            let content_right = 320.0 - card.left() - crate::theme::CARD_PADDING - card_stroke;
            let content_left = card.left() + crate::theme::CARD_PADDING + card_stroke;
            let panel_content_w = 320.0 - 2.0 * card.left();
            if card.width() > panel_content_w + 0.5 {
                ecarts.push(format!(
                    "{status:?} carte plus large que le panneau : {} > {} (depassement {})",
                    card.width(),
                    panel_content_w,
                    card.width() - panel_content_w
                ));
            }
            if pill.width() > reserve.x + 0.5 {
                ecarts.push(format!(
                    "{status:?} largeur pilule {} > reserve {} (depassement {})",
                    pill.width(),
                    reserve.x,
                    pill.width() - reserve.x
                ));
            }
            if pill.height() > reserve.y + 0.5 {
                ecarts.push(format!(
                    "{status:?} hauteur pilule {} > reserve {} (depassement {})",
                    pill.height(),
                    reserve.y,
                    pill.height() - reserve.y
                ));
            }
            if pill.right() > content_right + 0.5 {
                ecarts.push(format!(
                    "{status:?} pilule hors contenu carte : droite {} > {} (depassement {})",
                    pill.right(),
                    content_right,
                    pill.right() - content_right
                ));
            }
            if pill.left() < content_left - 0.5 {
                ecarts.push(format!(
                    "{status:?} pilule hors contenu carte a gauche : {} < {}",
                    pill.left(),
                    content_left
                ));
            }
        }
        assert!(ecarts.is_empty(), "{}", ecarts.join("\n"));
    }

    #[test]
    fn rangee_ssh_tient_dans_carte_320() {
        // S7 : a 320 px, pilules SSH + statut et bouton tiennent dans le
        // contenu de la carte, reserves badge_size contour inclus.
        let (card, texts, rects) = render_ssh_full(320.0);
        // Contenu ancre au panneau (320 px), pas au bord droit de la carte.
        let content_right = 320.0 - card.left() - crate::theme::CARD_PADDING - 1.0;
        let content_left = card.left() + crate::theme::CARD_PADDING + 1.0;
        let mut ecarts: Vec<String> = Vec::new();
        let panel_content_w = 320.0 - 2.0 * card.left();
        if card.width() > panel_content_w + 0.5 {
            ecarts.push(format!(
                "carte SSH plus large que le panneau : {} > {} (depassement {})",
                card.width(),
                panel_content_w,
                card.width() - panel_content_w
            ));
        }
        for badge in [badge_ssh(), agent_badge(&AgentStatus::Done)] {
            let pill = painted_rect_around(&rects, text_rect(&texts, &badge.text), card);
            let reserve = measure_badge_size(&badge);
            if pill.width() > reserve.x + 0.5 {
                ecarts.push(format!(
                    "pilule {} largeur {} > reserve {} (depassement {})",
                    badge.text,
                    pill.width(),
                    reserve.x,
                    pill.width() - reserve.x
                ));
            }
            if pill.height() > reserve.y + 0.5 {
                ecarts.push(format!(
                    "pilule {} hauteur {} > reserve {} (depassement {})",
                    badge.text,
                    pill.height(),
                    reserve.y,
                    pill.height() - reserve.y
                ));
            }
            if pill.right() > content_right + 0.5 {
                ecarts.push(format!(
                    "pilule {} hors contenu carte : droite {} > {} (depassement {})",
                    badge.text,
                    pill.right(),
                    content_right,
                    pill.right() - content_right
                ));
            }
            if pill.left() < content_left - 0.5 {
                ecarts.push(format!(
                    "pilule {} hors contenu carte a gauche : {} < {}",
                    badge.text,
                    pill.left(),
                    content_left
                ));
            }
        }
        let btn_rect =
            painted_rect_around(&rects, text_rect(&texts, ssh_details_label(false)), card);
        if btn_rect.right() > content_right + 0.5 {
            ecarts.push(format!(
                "rangee SSH hors contenu carte : bouton droite {} > {} (depassement {})",
                btn_rect.right(),
                content_right,
                btn_rect.right() - content_right
            ));
        }
        assert!(ecarts.is_empty(), "{}", ecarts.join("\n"));
    }

    fn ssh_agent() -> Agent {
        let mut a = agent(AgentStatus::Done);
        a.kind = AgentKind::Ssh;
        a.name = "SSH — cargo test".into();
        a.command = Some("cargo test --release".into());
        a.worktree = Some("eve-console-app-t06".into());
        a.branch = Some("ticket/t06-agents".into());
        a.machine = Some("PC-EXEMPLE".into());
        a.exit_code = Some(0);
        a.ssh_id = Some("ssh-test-1".into());
        a
    }

    fn ssh_card_height(expanded_open: bool) -> f32 {
        let ctx = egui::Context::default();
        crate::theme::apply_style(&ctx);
        ctx.style_mut(|s| s.animation_time = 0.0);
        let a = ssh_agent();
        let frame = FrameInfo {
            now: Utc.with_ymd_and_hms(2026, 12, 21, 6, 2, 0).unwrap(),
            pulse: 0.85,
            time: 1.0,
            reduced_motion: false,
        };
        let mut expanded = HashSet::new();
        if expanded_open {
            expanded.insert(AgentKey::new(&a));
        }
        let mut h = 0.0_f32;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::Vec2::new(450.0, 600.0),
            )),
            ..Default::default()
        };
        for _ in 0..2 {
            let _ = ctx.run(input.clone(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let resp =
                        ui.scope(|ui| ssh_card(ui, &a, &frame, &mut expanded, &mut Vec::new()));
                    h = resp.response.rect.height();
                });
            });
        }
        h
    }

    #[test]
    fn ssh_replie_une_ligne() {
        // S7 : repliée par défaut = une ligne — padding de carte plus
        // la hauteur du contrôle le plus haut de la rangée (le bouton,
        // padding (12,8) du thème) ; dépliée = puces + détails.
        let replie = ssh_card_height(false);
        let deplie = ssh_card_height(true);
        let ctx = egui::Context::default();
        crate::theme::apply_style(&ctx);
        let mut row_h = 0.0_f32;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                row_h = button_size(ui, "Détails SSH")
                    .y
                    .max(badge_size(ui, &badge_ssh()).y);
            });
        });
        let une_ligne = 2.0 * crate::theme::CARD_PADDING + row_h + 2.0;
        assert!(
            replie <= une_ligne,
            "carte SSH repliée trop haute : {replie} > une ligne {une_ligne}"
        );
        assert!(
            deplie >= replie + 60.0,
            "dépliage sans puces/détails : replié={replie} déplié={deplie}"
        );
        // 3 sessions repliées laissent la place aux agents suivants.
        let trois = 3.0 * replie + 2.0 * SP_16;
        assert!(trois < 260.0, "3 SSH repliées trop hautes : {trois}");
    }

    #[test]
    fn clic_details_ssh_deplie() {
        // S11 : le clic pointeur sur « Détails SSH » déplie la session.
        let ctx = egui::Context::default();
        crate::theme::apply_style(&ctx);
        ctx.style_mut(|s| s.animation_time = 0.0);
        let a = ssh_agent();
        let frame = FrameInfo {
            now: Utc.with_ymd_and_hms(2026, 12, 21, 6, 2, 0).unwrap(),
            pulse: 0.85,
            time: 1.0,
            reduced_motion: false,
        };
        let mut expanded = HashSet::new();
        let base = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::Vec2::new(450.0, 600.0),
            )),
            ..Default::default()
        };
        let mut btn_center = egui::Pos2::ZERO;
        let mut h0 = 0.0_f32;
        let out = ctx.run(base.clone(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let resp = ui.scope(|ui| ssh_card(ui, &a, &frame, &mut expanded, &mut Vec::new()));
                h0 = resp.response.rect.height();
            });
        });
        for cs in &out.shapes {
            if let egui::Shape::Text(ts) = &cs.shape {
                if ts.galley.text() == "Détails SSH" {
                    btn_center = egui::Rect::from_min_size(ts.pos, ts.galley.size()).center();
                }
            }
        }
        assert_ne!(
            btn_center,
            egui::Pos2::ZERO,
            "bouton Détails SSH introuvable"
        );
        let mut press = base.clone();
        press.events = vec![
            egui::Event::PointerMoved(btn_center),
            egui::Event::PointerButton {
                pos: btn_center,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Default::default(),
            },
        ];
        let _ = ctx.run(press, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.scope(|ui| ssh_card(ui, &a, &frame, &mut expanded, &mut Vec::new()));
            });
        });
        let mut release = base.clone();
        release.events = vec![egui::Event::PointerButton {
            pos: btn_center,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        }];
        let _ = ctx.run(release, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.scope(|ui| ssh_card(ui, &a, &frame, &mut expanded, &mut Vec::new()));
            });
        });
        // Frame suivante : le toggle de la frame release prend effet.
        let mut h1 = 0.0_f32;
        let _ = ctx.run(base.clone(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let resp = ui.scope(|ui| ssh_card(ui, &a, &frame, &mut expanded, &mut Vec::new()));
                h1 = resp.response.rect.height();
            });
        });
        assert!(
            expanded.contains(&AgentKey::new(&a)),
            "le clic doit déplier la session SSH"
        );
        assert!(h1 > h0 + 40.0, "hauteur après clic : {h0} -> {h1}");
    }

    fn agent_churn(name: &str, minute: u32, lettre: char) -> Agent {
        let mut a = agent(AgentStatus::Running);
        a.name = name.to_string();
        a.started_at = Some(
            Utc.with_ymd_and_hms(2026, 12, 21, 6, minute, 0)
                .unwrap()
                .fixed_offset(),
        );
        a.progress = lettre.to_string().repeat(200);
        a
    }

    fn snap_churn(agents: Vec<Agent>) -> Snapshot {
        Snapshot {
            generated_at: None,
            agents,
            tasks: Vec::new(),
        }
    }

    /// Une frame agents headless : (focus egui, rect anneau peint,
    /// textes peints). `tab` injecte un Tab clavier.
    fn frame_agents(
        ctx: &egui::Context,
        snap: &Snapshot,
        expanded: &mut HashSet<AgentKey>,
        focus_prev: &mut Vec<(AgentFocusKey, Id)>,
        time: f64,
        tab: bool,
    ) -> (
        Option<egui::Id>,
        Option<egui::Rect>,
        Vec<(String, egui::Rect)>,
    ) {
        let frame = FrameInfo {
            now: Utc.with_ymd_and_hms(2026, 12, 21, 6, 2, 0).unwrap(),
            pulse: 0.85,
            time,
            reduced_motion: false,
        };
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::Vec2::new(450.0, 900.0),
            )),
            time: Some(time),
            ..Default::default()
        };
        if tab {
            input.events = vec![egui::Event::Key {
                key: egui::Key::Tab,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }];
        }
        let out = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("agents")
                    .show(ui, |ui| {
                        show(
                            ui,
                            Some(snap),
                            &frame,
                            expanded,
                            focus_prev,
                            &mut AgentsViewState::default(),
                        );
                    });
            });
        });
        let focused = ctx.memory(|m| m.focused());
        let ring = ctx
            .data(|d| d.get_temp::<(f64, egui::Rect)>(egui::Id::new("eve_focus_within_rect")))
            .and_then(|(t, r)| if t == time { Some(r) } else { None });
        let texts = out
            .shapes
            .iter()
            .filter_map(|cs| match &cs.shape {
                egui::Shape::Text(ts) => Some((
                    ts.galley.text().to_owned(),
                    egui::Rect::from_min_size(ts.pos, ts.galley.size()),
                )),
                _ => None,
            })
            .collect();
        (focused, ring, texts)
    }

    fn rect_texte(texts: &[(String, egui::Rect)], prefixe: &str) -> egui::Rect {
        texts
            .iter()
            .find(|(t, _)| t.starts_with(prefixe))
            .map(|(_, r)| *r)
            .unwrap_or_else(|| panic!("texte {prefixe:?} introuvable dans {texts:?}"))
    }

    #[test]
    fn focus_stable_au_churn_agents() {
        // Fix diag vague (S1 residuel) : reordonnancement puis retrait
        // de l'agent focalise — l'anneau reste sur le bon agent, puis
        // passe au survivant le plus proche, jamais perdu.
        let a = agent_churn("Worker A", 0, 'A');
        let b = agent_churn("Worker B", 1, 'B');
        let c = agent_churn("Worker C", 2, 'C');
        let ctx = egui::Context::default();
        crate::theme::apply_style(&ctx);
        ctx.style_mut(|s| s.animation_time = 0.0);
        let mut expanded = HashSet::new();
        let mut focus_prev: Vec<(AgentFocusKey, Id)> = Vec::new();
        let snap_abc = snap_churn(vec![a.clone(), b.clone(), c.clone()]);
        let _ = frame_agents(&ctx, &snap_abc, &mut expanded, &mut focus_prev, 1.0, false);
        let _ = frame_agents(&ctx, &snap_abc, &mut expanded, &mut focus_prev, 2.0, true);
        let _ = frame_agents(&ctx, &snap_abc, &mut expanded, &mut focus_prev, 3.0, true);
        let (focused_b, ring_b, texts_b) =
            frame_agents(&ctx, &snap_abc, &mut expanded, &mut focus_prev, 4.0, true);
        let focused_b = focused_b.expect("focus apres 3 Tab");
        let ring_b = ring_b.expect("anneau apres 3 Tab");
        let prog_b = rect_texte(&texts_b, "BBBB");
        assert!(
            prog_b.expand(6.0).contains(ring_b.center()),
            "3 Tab doit focaliser le resume de B : anneau {ring_b:?} vs B {prog_b:?}"
        );
        // Reordonnancement [B, C, A] : le focus suit B (identite
        // logique re-ancree ; anneau rendu a la frame stabilisee).
        let snap_bca = snap_churn(vec![b.clone(), c.clone(), a.clone()]);
        let _ = frame_agents(&ctx, &snap_bca, &mut expanded, &mut focus_prev, 5.0, false);
        let (focused2, ring2, texts2) =
            frame_agents(&ctx, &snap_bca, &mut expanded, &mut focus_prev, 6.0, false);
        let id_b_progress = focus_prev
            .iter()
            .find(|(k, _)| k.0 == AgentKey::new(&b) && k.1 == AgentFocusRole::Progress)
            .map(|(_, id)| *id)
            .expect("cle focus B progress");
        assert_eq!(
            focused2,
            Some(id_b_progress),
            "focus re-ancre sur B apres reordonnancement"
        );
        let _ = focused_b;
        let ring2 = ring2.expect("anneau apres reordonnancement");
        let prog_b2 = rect_texte(&texts2, "BBBB");
        assert!(
            prog_b2.expand(6.0).contains(ring2.center()),
            "apres reordonnancement l'anneau doit suivre B : {ring2:?} vs B {prog_b2:?}"
        );
        // Retrait de B : transfert au survivant suivant dans l'ordre
        // rendu. T11 trie les actifs par demarrage decroissant :
        // ordre rendu [C, B, A] quel que soit l'ordre du snapshot,
        // donc apres B le suivant est A (resume de A).
        let snap_ca = snap_churn(vec![c.clone(), a.clone()]);
        let _ = frame_agents(&ctx, &snap_ca, &mut expanded, &mut focus_prev, 7.0, false);
        let (focused3, ring3, texts3) =
            frame_agents(&ctx, &snap_ca, &mut expanded, &mut focus_prev, 8.0, false);
        assert!(focused3.is_some(), "focus perdu apres retrait de B");
        let ring3 = ring3.expect("anneau apres retrait de B");
        let prog_a = rect_texte(&texts3, "AAAA");
        assert!(
            prog_a.expand(6.0).contains(ring3.center()),
            "apres retrait de B l'anneau doit etre sur A : {ring3:?} vs A {prog_a:?}"
        );
        // Retrait du dernier focalisable (A, dernier dans l'ordre
        // rendu [C, B, A] apres 6 Tab) : transfert au precedent.
        let ctx2 = egui::Context::default();
        crate::theme::apply_style(&ctx2);
        ctx2.style_mut(|s| s.animation_time = 0.0);
        let mut expanded2 = HashSet::new();
        let mut focus_prev2: Vec<(AgentFocusKey, Id)> = Vec::new();
        let _ = frame_agents(
            &ctx2,
            &snap_abc,
            &mut expanded2,
            &mut focus_prev2,
            1.0,
            false,
        );
        for t in 2..=7 {
            let _ = frame_agents(
                &ctx2,
                &snap_abc,
                &mut expanded2,
                &mut focus_prev2,
                t as f64,
                true,
            );
        }
        let snap_ab = snap_churn(vec![c.clone(), b.clone()]);
        let _ = frame_agents(
            &ctx2,
            &snap_ab,
            &mut expanded2,
            &mut focus_prev2,
            8.0,
            false,
        );
        let (focused4, ring4, texts4) = frame_agents(
            &ctx2,
            &snap_ab,
            &mut expanded2,
            &mut focus_prev2,
            9.0,
            false,
        );
        assert!(focused4.is_some(), "focus perdu apres retrait du dernier");
        let ring4 = ring4.expect("anneau apres retrait du dernier");
        let boutons: Vec<egui::Rect> = texts4
            .iter()
            .filter(|(t, _)| t.starts_with("D\u{00e9}tails de l'agent"))
            .map(|(_, r)| *r)
            .collect();
        assert_eq!(boutons.len(), 2, "deux boutons details attendus");
        let bouton_b = boutons[1];
        assert!(
            bouton_b.expand(8.0).contains(ring4.center()),
            "apres retrait de A l'anneau doit etre sur le bouton de B : {ring4:?} vs {bouton_b:?}"
        );
    }

    #[test]
    fn carte_terminee_compacte_hauteur() {
        // S6 : terminé sans détails = carte compacte (aucun bloc vide,
        // aucun bouton) ; avec détails tronqués, le bouton ajoute sa rangée.
        let mut sans = agent(AgentStatus::Done);
        sans.task = String::new();
        sans.progress = String::new();
        let (h_sans, _, _) = render_worker(&sans, 450.0);
        let mut avec = agent(AgentStatus::Done);
        avec.task = String::new();
        avec.progress = "x".repeat(PROGRESS_TRUNCATE_CHARS + 40);
        let (h_avec, _, _) = render_worker(&avec, 450.0);
        assert!(
            h_avec >= h_sans + 24.0,
            "le bouton Détails doit ajouter sa rangée : sans={h_sans} avec={h_avec}"
        );
        // Le slot d'activité T05 reste réservé : même hauteur en cours.
        let mut running = agent(AgentStatus::Running);
        running.task = String::new();
        running.progress = String::new();
        let (h_running, _, _) = render_worker(&running, 450.0);
        assert!(
            (h_running - h_sans).abs() <= 0.5,
            "slot activité non réservé : running={h_running} done={h_sans}"
        );
    }

    /// Rendu de la rubrique complète : textes peints (T11 F2).
    fn render_show(agents: Vec<Agent>, view: &mut AgentsViewState) -> Vec<String> {
        let ctx = egui::Context::default();
        crate::theme::apply_style(&ctx);
        ctx.style_mut(|s| s.animation_time = 0.0);
        let snapshot = Snapshot {
            generated_at: None,
            agents,
            tasks: Vec::new(),
        };
        let frame = FrameInfo {
            now: Utc.with_ymd_and_hms(2026, 12, 21, 6, 2, 0).unwrap(),
            pulse: 0.85,
            time: 1.0,
            reduced_motion: false,
        };
        let mut expanded = HashSet::new();
        let mut texts: Vec<String> = Vec::new();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::Vec2::new(450.0, 900.0),
            )),
            ..Default::default()
        };
        for _ in 0..2 {
            let out = ctx.run(input.clone(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    show(
                        ui,
                        Some(&snapshot),
                        &frame,
                        &mut expanded,
                        &mut Vec::new(),
                        view,
                    );
                });
            });
            texts = out
                .shapes
                .iter()
                .filter_map(|cs| match &cs.shape {
                    egui::Shape::Text(ts) => Some(ts.galley.text().to_owned()),
                    _ => None,
                })
                .collect();
        }
        texts
    }

    fn worker_nomme(name: &str, status: AgentStatus) -> Agent {
        let mut a = agent(status);
        a.name = name.into();
        a
    }

    #[test]
    fn historique_replie_par_defaut_rendu() {
        // T11 F2 : en vue Tous, le terminé est sous « Historique »
        // replié (titre absent), l'actif et l'échec restent visibles.
        let agents = vec![
            worker_nomme("Worker Actif", AgentStatus::Running),
            worker_nomme("Worker Fini", AgentStatus::Done),
            worker_nomme("Worker Rate", AgentStatus::Failed),
        ];
        let mut view = AgentsViewState::default();
        let texts = render_show(agents.clone(), &mut view);
        assert!(
            texts.iter().any(|t| t.contains("Actifs et échecs (2)")),
            "en-tête actifs absent : {texts:?}"
        );
        assert!(
            texts.iter().any(|t| t.contains("Historique (1 terminé)")),
            "en-tête historique absent : {texts:?}"
        );
        assert!(
            texts.iter().any(|t| t == "Worker Actif"),
            "actif absent : {texts:?}"
        );
        assert!(
            texts.iter().any(|t| t == "Worker Rate"),
            "échec absent : {texts:?}"
        );
        assert!(
            !texts.iter().any(|t| t == "Worker Fini"),
            "le terminé doit rester replié : {texts:?}"
        );
        // Historique déplié : le terminé apparaît.
        view.history_open = true;
        let texts = render_show(agents, &mut view);
        assert!(
            texts.iter().any(|t| t == "Worker Fini"),
            "historique déplié sans le terminé : {texts:?}"
        );
    }

    #[test]
    fn etat_vide_filtre_et_carte_riche_rendu() {
        // État vide par filtre + bouton de réinitialisation.
        let agents = vec![worker_nomme("Worker Actif", AgentStatus::Running)];
        let mut view = AgentsViewState {
            filter: AgentFilter::Failed,
            ..AgentsViewState::default()
        };
        let texts = render_show(agents.clone(), &mut view);
        assert!(
            texts.iter().any(|t| t == "Aucun agent en échec."),
            "état vide absent : {texts:?}"
        );
        assert!(
            texts.iter().any(|t| t == "Réinitialiser les filtres"),
            "bouton reset absent : {texts:?}"
        );
        // Carte riche : la méta peinte annonce les sessions SSH rattachées.
        let mut ssh1 = ssh_agent();
        ssh1.parent = Some("Worker Actif".into());
        let mut ssh2 = ssh_agent();
        ssh2.parent = Some("Worker Actif".into());
        ssh2.ssh_id = Some("ssh-2".into());
        let mut view = AgentsViewState::default();
        let texts = render_show(vec![agents[0].clone(), ssh1, ssh2], &mut view);
        assert!(
            texts.iter().any(|t| t.contains("2 sessions SSH")),
            "méta riche sans compteur SSH : {texts:?}"
        );
    }

    #[test]
    fn etats_filtres_recherche_ssh_sans_souris() {
        // Preuves headless par état (aucune fenêtre, aucun clic) :
        // chaque filtre, la recherche et la bascule SSH peignent
        // exactement les cartes attendues.
        let mut run = worker_nomme("Worker Run", AgentStatus::Running);
        run.task = "Compiler T09".into();
        let fail = worker_nomme("Worker Fail", AgentStatus::Failed);
        let block = worker_nomme("Worker Block", AgentStatus::Blocked);
        let done = worker_nomme("Worker Done", AgentStatus::Done);
        let mut ssh1 = ssh_agent();
        ssh1.parent = Some("Worker Run".into());
        let agents = vec![run, fail, block, done, ssh1];
        let present = |texts: &[String], name: &str| texts.iter().any(|t| t == name);

        // En cours : seul le worker en cours (+ sa SSH repliée).
        let mut view = AgentsViewState {
            filter: AgentFilter::Running,
            ..AgentsViewState::default()
        };
        let texts = render_show(agents.clone(), &mut view);
        assert!(present(&texts, "Worker Run"), "en cours : {texts:?}");
        assert!(!present(&texts, "Worker Fail"), "en cours : {texts:?}");
        assert!(
            texts.iter().any(|t| t.contains("cargo test")),
            "SSH visible : {texts:?}"
        );

        // Échecs : seul l'échec, jamais relégué en historique.
        let mut view = AgentsViewState {
            filter: AgentFilter::Failed,
            ..AgentsViewState::default()
        };
        let texts = render_show(agents.clone(), &mut view);
        assert!(present(&texts, "Worker Fail"), "échecs : {texts:?}");
        assert!(!present(&texts, "Worker Run"), "échecs : {texts:?}");
        assert!(!present(&texts, "Worker Done"), "échecs : {texts:?}");

        // Bloqués : seul le bloqué.
        let mut view = AgentsViewState {
            filter: AgentFilter::Blocked,
            ..AgentsViewState::default()
        };
        let texts = render_show(agents.clone(), &mut view);
        assert!(present(&texts, "Worker Block"), "bloqués : {texts:?}");
        assert!(!present(&texts, "Worker Fail"), "bloqués : {texts:?}");

        // Terminés : seul le terminé, liste plate (pas d'en-tête historique).
        let mut view = AgentsViewState {
            filter: AgentFilter::Done,
            ..AgentsViewState::default()
        };
        let texts = render_show(agents.clone(), &mut view);
        assert!(present(&texts, "Worker Done"), "terminés : {texts:?}");
        assert!(!present(&texts, "Worker Run"), "terminés : {texts:?}");

        // Recherche active : « t09 » (casse libre) ne garde que la tâche visée.
        let mut view = AgentsViewState {
            query: "t09".into(),
            ..AgentsViewState::default()
        };
        let texts = render_show(agents.clone(), &mut view);
        assert!(present(&texts, "Worker Run"), "recherche : {texts:?}");
        assert!(!present(&texts, "Worker Fail"), "recherche : {texts:?}");
        assert!(
            texts.iter().any(|t| t.contains("Actifs et échecs (1)")),
            "compteur groupe recherche : {texts:?}"
        );

        // Recherche sans résultat : état vide + reset peints.
        let mut view = AgentsViewState {
            query: "zzzqqq".into(),
            ..AgentsViewState::default()
        };
        let texts = render_show(agents.clone(), &mut view);
        assert!(
            texts.iter().any(|t| t == "Aucun résultat pour « zzzqqq »."),
            "vide recherche : {texts:?}"
        );
        assert!(
            texts.iter().any(|t| t == "Réinitialiser les filtres"),
            "reset recherche : {texts:?}"
        );

        // Bascule SSH masquée : aucune ligne SSH, worker intact.
        let mut view = AgentsViewState {
            show_ssh: false,
            ..AgentsViewState::default()
        };
        let texts = render_show(agents.clone(), &mut view);
        assert!(present(&texts, "Worker Run"), "ssh masquées : {texts:?}");
        assert!(
            !texts.iter().any(|t| t.contains("cargo test")),
            "SSH doit être masquée : {texts:?}"
        );
        assert!(
            !texts.iter().any(|t| t.contains("session SSH")),
            "méta sans compteur SSH masqué : {texts:?}"
        );
    }
}
