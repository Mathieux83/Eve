//! Rendu du panneau des commandes Eve Run (spec-ui-v4, ticket 03).

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use chrono::{DateTime, Utc};
use egui::{FontFamily, FontId, Id, Label, RichText, Ui};

use crate::data::{relative_time, CmdState, CommandRun};
use crate::executor::{ExecStatus, LaneStatus, LanesSnapshot};
use crate::theme::{
    badge_deferred, cmd_badge, lane_badge, AMBER_TEXT, SECONDARY, SIZE_CARD_TITLE, SIZE_META,
    SIZE_SECONDARY, SP_16, SP_8, TEXT,
};
use crate::ui_logic::{
    can_copy_output, cmd_age_secs, command_duration_label, deferred_label, hhmm,
    history_lane_prefix, history_stop_lane, lane_card_label, lane_duration_label, lane_stop_target,
    lane_worker_label, lanes_active_count, lanes_active_label, lanes_summary_label,
    meta_latency_label, needs_cmd_expand, output_default_open, s14_job, truncate_one_line, CmdKey,
    FrameInfo, CMD_TRUNCATE_CHARS,
};

/// Durée du retour visuel « Copié » après une copie.
const COPIED_FEEDBACK_MS: u128 = 1500;
use crate::widgets::{
    activity_bar, animated_body, card, chip, draw_badge, focus_ring_for, inset_frame,
};

/// État d'interface du panneau commandes (repli, retour « Copié »).
#[derive(Default)]
pub(crate) struct CmdUiState {
    pub(crate) collapsed: HashSet<CmdKey>,
    pub(crate) copied: Option<(CmdKey, Instant)>,
    /// Commandes dont le texte complet est déplié (S11).
    pub(crate) cmd_expanded: HashSet<CmdKey>,
    /// Sorties déjà vues : le repli par défaut (S6) ne s'applique qu'à
    /// la première apparition, jamais contre un choix de l'utilisateur.
    pub(crate) output_seen: HashSet<CmdKey>,
}

/// Actions remontées à `main` : arrêt ciblé d'une voie
/// (`ExecControl::StopLane`) ou arrêt global (`StopAll`).
#[derive(Default)]
pub(crate) struct CmdActions {
    pub(crate) stop_lane: Option<usize>,
    pub(crate) stop_all: bool,
}

pub(crate) fn show(
    ui: &mut Ui,
    commands: &[CommandRun],
    lanes: Option<&LanesSnapshot>,
    exec_status: &ExecStatus,
    frame: &FrameInfo,
    mtimes: &HashMap<String, DateTime<Utc>>,
    state: &mut CmdUiState,
) -> CmdActions {
    let mut actions = CmdActions::default();
    // T15 15c : cartes de voies en tête de rubrique, avant
    // l'historique — ce qui tourne maintenant d'abord.
    // Snapshot périmé jamais affiché si l'exécuteur n'est plus
    // actif (détenu, désactivé, pause) : cartes masquées.
    if let Some(snapshot) = lanes.filter(|_| exec_status.is_active()) {
        lanes_block(ui, snapshot, exec_status, frame, state, &mut actions);
        ui.add_space(SP_16);
    }
    if commands.is_empty() {
        ui.label(
            RichText::new("Aucune commande Eve Run pour le moment.")
                .size(SIZE_SECONDARY)
                .color(SECONDARY),
        );
        return actions;
    }
    for run in commands {
        let failed = matches!(run.state, CmdState::Failed(_));
        card(ui, Id::new(("cmd-card", &run.id)), failed, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = SP_8;
                draw_badge(
                    ui,
                    &cmd_badge(&run.state, cmd_age_secs(run, frame.now)),
                    frame.pulse,
                );
                let meta = header_meta(run, mtimes.get(&run.id).copied(), frame.now);
                if !meta.is_empty() {
                    ui.label(RichText::new(meta).size(SIZE_META).color(SECONDARY));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    // M-EXEC-1 : is_active() = Ready|Running — pendant
                    // Running (publié avant l'exécution), Arrêter doit
                    // rester visible ; Paused/Held/Disabled l'excluent.
                    if matches!(run.state, CmdState::Running) && exec_status.is_active() {
                        // Voie mappée depuis le snapshot
                        // (running_id -> voie) : arrêt ciblé.
                        // Voie inconnue : bouton explicitement
                        // global, jamais un « Arrêter » déguisé.
                        let target = history_stop_lane(run, lanes);
                        let (label, hover) = match target {
                            Some(lane) => (
                                "Arrêter cette voie",
                                format!("Arrêter la voie {lane} (autres voies intactes)"),
                            ),
                            None => (
                                "Tout arrêter",
                                "Voie inconnue : arrêter toutes les voies".to_string(),
                            ),
                        };
                        let resp = ui.button(label).on_hover_text(hover);
                        focus_ring_for(ui, &resp);
                        if resp.clicked() {
                            match target {
                                Some(lane) => actions.stop_lane = Some(lane),
                                None => actions.stop_all = true,
                            }
                        }
                    }
                });
            });
            // T05 S3 : emplacement d'activité toujours réservé.
            ui.add_space(SP_8);
            activity_bar(
                ui,
                frame.time,
                frame.reduced_motion,
                matches!(run.state, CmdState::Running),
            );
            ui.add_space(SP_8);
            command_block(ui, &run.cmd, CmdKey::new(run), state);
            if !run.excerpt.trim().is_empty() {
                ui.add_space(SP_8);
                output_block(ui, run, state);
            }
        });
        ui.add_space(SP_16);
    }
    actions
}

/// Bloc voies (T15 15c) : badge d'activité, résumé honnête
/// (file unique visible, profondeur, CPU mesuré ou inconnu),
/// différés, puis une carte par voie. Aucune animation nouvelle :
/// les durées suivent le tick 1 s existant (reduced-motion).
fn lanes_block(
    ui: &mut Ui,
    snapshot: &LanesSnapshot,
    exec_status: &ExecStatus,
    frame: &FrameInfo,
    state: &mut CmdUiState,
    actions: &mut CmdActions,
) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = SP_8;
        ui.label(
            RichText::new("Voies Eve Run")
                .size(SIZE_CARD_TITLE)
                .strong()
                .color(TEXT),
        );
        chip(ui, &lanes_active_label(snapshot));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if lanes_active_count(snapshot) > 0 && exec_status.is_active() {
                let resp = ui
                    .button("Tout arrêter")
                    .on_hover_text("Arrêter toutes les voies (code 130 chacune)");
                focus_ring_for(ui, &resp);
                if resp.clicked() {
                    actions.stop_all = true;
                }
            }
        });
    });
    ui.add_space(SP_8);
    // Rollback visible : le résumé passe en ambre en file unique,
    // le texte porte l'information (jamais la seule couleur).
    let summary_color = if snapshot.single_queue || snapshot.effective_lanes == 1 {
        AMBER_TEXT
    } else {
        SECONDARY
    };
    ui.add(
        Label::new(
            RichText::new(lanes_summary_label(snapshot))
                .size(SIZE_META)
                .color(summary_color),
        )
        .wrap_mode(egui::TextWrapMode::Wrap),
    );
    for deferred in &snapshot.deferred {
        ui.add_space(SP_8);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = SP_8;
            draw_badge(ui, &badge_deferred(), frame.pulse);
            let resp = ui.add(
                Label::new(
                    RichText::new(deferred_label(deferred, snapshot.cpu_pct))
                        .size(SIZE_META)
                        .color(AMBER_TEXT),
                )
                // Panneau étroit : wrap plutôt que troncature,
                // sélectionnable donc accessible au clavier.
                .wrap_mode(egui::TextWrapMode::Wrap)
                .selectable(true),
            );
            resp.on_hover_text(format!(
                "{} · {} · {}",
                deferred.id, deferred.reason, deferred.cmd
            ));
        });
    }
    for lane in &snapshot.lanes {
        ui.add_space(SP_8);
        lane_card(ui, lane, exec_status, frame, state, actions);
    }
}

/// Carte d'une voie : numéro + état (badge texte), worker, commande
/// tronquée dépliable, durée écoulée, puces tags, arrêt ciblé.
/// Voie libre atténuée (texte secondaire), sans bouton d'arrêt.
fn lane_card(
    ui: &mut Ui,
    lane: &LaneStatus,
    exec_status: &ExecStatus,
    frame: &FrameInfo,
    state: &mut CmdUiState,
    actions: &mut CmdActions,
) {
    let occupied = lane.running_id.is_some();
    card(ui, Id::new(("lane-card", lane.index)), false, |ui| {
        // En-tête tronqué : aucun débordement en panneau étroit.
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = SP_8;
            ui.add(
                Label::new(
                    RichText::new(lane_card_label(lane))
                        .size(SIZE_CARD_TITLE)
                        .strong()
                        .color(if occupied { TEXT } else { SECONDARY }),
                )
                .truncate(),
            );
            draw_badge(ui, &lane_badge(occupied), frame.pulse);
            if let Some(duration) = lane_duration_label(lane.started_ts.as_deref(), frame.now) {
                ui.add(
                    Label::new(
                        RichText::new(format!("depuis {duration}"))
                            .size(SIZE_META)
                            .color(SECONDARY),
                    )
                    .truncate(),
                );
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(target) = lane_stop_target(lane) {
                    if exec_status.is_active() {
                        let resp = ui.button("Arrêter cette voie").on_hover_text(format!(
                            "Arrêter la voie {target} (code 130, autres voies intactes)"
                        ));
                        focus_ring_for(ui, &resp);
                        if resp.clicked() {
                            actions.stop_lane = Some(target);
                        }
                    }
                }
            });
        });
        ui.add_space(SP_8);
        let worker = lane_worker_label(lane);
        let resp = ui.add(
            Label::new(
                RichText::new(worker.as_str())
                    .size(SIZE_SECONDARY)
                    .color(SECONDARY),
            )
            .truncate(),
        );
        resp.on_hover_text(worker.as_str());
        if let Some(latency) = meta_latency_label(lane.latency_ms, lane.queue_depth) {
            ui.add_space(SP_8);
            ui.add(Label::new(RichText::new(latency).size(SIZE_META).color(SECONDARY)).truncate());
        }
        if let (Some(cmd), Some(id)) = (&lane.cmd, &lane.running_id) {
            ui.add_space(SP_8);
            command_block(ui, cmd, CmdKey::from_id(id), state);
        }
        if !lane.tags.is_empty() {
            ui.add_space(SP_8);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = SP_8;
                for tag in &lane.tags {
                    chip(ui, tag);
                }
            });
        }
    });
}

/// En-tête : en cours = durée seule (pas de doublon avec l'ancienneté) ;
/// sinon ancienneté relative + durée si dérivable.
fn header_meta(run: &CommandRun, mtime: Option<DateTime<Utc>>, now: DateTime<Utc>) -> String {
    let duration = command_duration_label(run, mtime, now);
    // T15 15c (spec §5) : « voie 2 · code 0 · 14:03 » ; sans voie
    // (ancienne entrée), résumé inchangé.
    let prefix = history_lane_prefix(run.meta.and_then(|m| m.lane), &run.state);
    // Latence de prise en charge + profondeur (.meta) ; absentes
    // des anciennes entrées, résumé alors inchangé.
    let latency = run
        .meta
        .and_then(|m| meta_latency_label(m.latency_ms, m.queue_depth));
    match run.state {
        CmdState::Running => [prefix, latency, duration]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · "),
        _ => {
            let mut parts: Vec<String> = Vec::new();
            if let Some(prefix) = prefix {
                parts.push(prefix);
            }
            if let Some(ts) = run.ts {
                // M2 : heure locale HH:MM dans la ligne de résumé,
                // à côté du badge d'état ; l'id reste en détail.
                parts.push(hhmm(ts));
                parts.push(relative_time(ts, now));
            }
            if let Some(d) = duration {
                parts.push(format!("durée {d}"));
            }
            if let Some(latency) = latency {
                parts.push(latency);
            }
            parts.join(" · ")
        }
    }
}
/// Bloc commande partagé carte de voie / historique (S11/S14) :
/// texte tronqué une ligne, clic ou Entrée/Espace au clavier =
/// expansion du texte complet (sélectionnable, coupure par layout
/// S14) ; bouton Déplier/Replier équivalent clavier. Même clé
/// d'expansion des deux côtés (même id = même état).
fn command_block(ui: &mut Ui, cmd: &str, key: CmdKey, state: &mut CmdUiState) {
    let expandable = needs_cmd_expand(cmd);
    let expanded = expandable && state.cmd_expanded.contains(&key);
    inset_frame().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        if expanded {
            let resp = ui
                .add(
                    Label::new(s14_job(
                        cmd,
                        FontId::new(SIZE_SECONDARY, FontFamily::Monospace),
                        TEXT,
                    ))
                    .selectable(true)
                    .wrap_mode(egui::TextWrapMode::Wrap),
                )
                .on_hover_text("Cliquer pour replier · glisser pour sélectionner");
            focus_ring_for(ui, &resp);
            if resp.clicked() || toggle_key(ui, &resp) {
                state.cmd_expanded.remove(&key);
            }
        } else {
            let mut label = Label::new(
                RichText::new(truncate_one_line(cmd, CMD_TRUNCATE_CHARS))
                    .monospace()
                    .size(SIZE_SECONDARY)
                    .color(TEXT),
            )
            .truncate();
            if expandable {
                label = label.sense(egui::Sense::click());
            }
            let resp = ui.add(label);
            if expandable {
                let resp = resp.on_hover_text("Afficher la commande complète");
                focus_ring_for(ui, &resp);
                if resp.clicked() || toggle_key(ui, &resp) {
                    state.cmd_expanded.insert(key.clone());
                }
            }
        }
        if expandable {
            ui.add_space(SP_8);
            let (toggle, hover) = if expanded {
                ("Replier", "Replier la commande")
            } else {
                ("Déplier", "Afficher la commande complète")
            };
            let resp = ui.button(toggle).on_hover_text(hover);
            focus_ring_for(ui, &resp);
            if resp.clicked() {
                if expanded {
                    state.cmd_expanded.remove(&key);
                } else {
                    state.cmd_expanded.insert(key.clone());
                }
            }
        }
    });
}

/// Activation clavier d'un texte cliquable focalisé : Entrée ou Espace.
fn toggle_key(ui: &Ui, resp: &egui::Response) -> bool {
    resp.has_focus()
        && ui.input(|i| i.key_pressed(egui::Key::Enter) || i.key_pressed(egui::Key::Space))
}

/// Bloc « Sortie » (S2/S6/S14) : pleine largeur de la carte, replié par
/// défaut si plus de 4 lignes, copie toujours active (même replié),
/// texte sélectionnable coupé par le layout (copie brute exacte).
fn output_block(ui: &mut Ui, run: &CommandRun, state: &mut CmdUiState) {
    let key = CmdKey::new(run);
    if !state.output_seen.contains(&key) {
        state.output_seen.insert(key.clone());
        if !output_default_open(&run.excerpt) {
            state.collapsed.insert(key.clone());
        }
    }
    let collapsed = state.collapsed.contains(&key);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = SP_8;
        ui.label(
            RichText::new("Sortie")
                .size(SIZE_SECONDARY)
                .strong()
                .color(TEXT),
        );
        let toggle = if collapsed { "Déplier" } else { "Replier" };
        let hover = if collapsed {
            "Afficher la sortie"
        } else {
            "Masquer la sortie"
        };
        let resp = ui.button(toggle).on_hover_text(hover);
        focus_ring_for(ui, &resp);
        if resp.clicked() {
            if collapsed {
                state.collapsed.remove(&key);
            } else {
                state.collapsed.insert(key.clone());
            }
        }
        let copied_recent = state
            .copied
            .as_ref()
            .map(|(id, at)| id == &key && at.elapsed().as_millis() < COPIED_FEEDBACK_MS)
            .unwrap_or(false);
        let label = if copied_recent { "Copié" } else { "Copier" };
        let resp = ui.button(label).on_hover_text("Copier la sortie affichée");
        focus_ring_for(ui, &resp);
        if resp.clicked() && can_copy_output(collapsed) {
            ui.ctx().copy_text(run.excerpt.clone());
            state.copied = Some((key.clone(), Instant::now()));
        }
    });
    animated_body(ui, Id::new(("cmd-output", &run.id)), !collapsed, |ui| {
        ui.add_space(SP_8);
        inset_frame().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.add(
                Label::new(s14_job(
                    &run.excerpt,
                    FontId::new(SIZE_SECONDARY, FontFamily::Monospace),
                    SECONDARY,
                ))
                .selectable(true)
                .wrap_mode(egui::TextWrapMode::Wrap),
            );
        });
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn resume_carte_sans_id_brut() {
        use super::{header_meta, CmdState, CommandRun};
        use chrono::Utc;

        use crate::ui_logic::hhmm;
        // T03 / fix diag features S5 : le résumé de carte (heure +
        // ancienneté + durée, à côté du badge) ne contient jamais
        // l'id brut de la commande.
        let at = chrono::Local::now().fixed_offset();
        let run = CommandRun {
            id: "179846753026198330-5145-24563".into(),
            ts: Some(at),
            cmd: "cargo test".into(),
            state: CmdState::Success,
            excerpt: String::new(),
            meta: None,
        };
        let meta = header_meta(&run, None, Utc::now());
        assert!(!meta.contains(&run.id), "id brut dans le résumé : {meta}");
        assert!(meta.contains(&hhmm(at)), "heure absente du résumé : {meta}");
    }

    #[test]
    fn carte_focus_within_bouton_clavier() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fallback_font_definitions());
        crate::theme::apply_style(&ctx);
        let mut btn_id = egui::Id::NULL;
        let mut card_rect = egui::Rect::NOTHING;
        let mut has_focus = false;
        for frame in 0..2 {
            let input = egui::RawInput {
                time: Some(1.0 + frame as f64),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::Vec2::new(800.0, 600.0),
                )),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let resp =
                        crate::widgets::card(ui, egui::Id::new("t03-focus-card"), false, |ui| {
                            let b = ui.button("Copier");
                            crate::widgets::focus_ring_for(ui, &b);
                            btn_id = b.id;
                            has_focus = b.has_focus();
                        });
                    card_rect = resp.response.rect;
                });
            });
            if frame == 0 {
                ctx.memory_mut(|m| m.request_focus(btn_id));
            }
        }
        assert!(has_focus, "le bouton doit avoir le focus clavier");
        let recorded = ctx
            .data(|d| d.get_temp::<(f64, egui::Rect)>(egui::Id::new("eve_focus_within_rect")))
            .map(|(_, r)| r)
            .expect("focus_ring doit enregistrer le rect focalisé");
        assert!(
            card_rect.contains(recorded.center()),
            "le rect focalisé doit être dans la carte (focus-within)"
        );
    }

    #[test]
    fn bouton_arreter_visible_en_running_et_cliquable() {
        use super::{show, CmdState, CmdUiState, CommandRun};
        use crate::executor::ExecStatus;
        use crate::ui_logic::FrameInfo;
        use std::collections::HashMap;

        // M-EXEC-1 : l'exécuteur publie Running AVANT l'exécution
        // (executor.rs : publish Running puis run_command), donc le
        // bouton Arrêter doit être visible pendant Running, pas
        // seulement Ready. is_active() = Ready|Running : PausedEveRun
        // (terminal eve-run propriétaire), HeldByOther (verrou d'une
        // autre instance) et Disabled (exécuteur éteint) excluent le
        // bouton — notre exécuteur ne peut pas arrêter une commande
        // qu'il ne détient pas.
        fn commande_en_cours() -> CommandRun {
            CommandRun {
                id: "fix-stop-1".into(),
                ts: Some(chrono::Local::now().fixed_offset()),
                cmd: "ping -n 60 127.0.0.1".into(),
                state: CmdState::Running,
                excerpt: String::new(),
                meta: None,
            }
        }

        fn rendre(
            ctx: &egui::Context,
            status: &ExecStatus,
            state: &mut CmdUiState,
            time: f64,
            events: Vec<egui::Event>,
        ) -> (egui::FullOutput, bool) {
            let frame = FrameInfo {
                now: chrono::Utc::now(),
                pulse: 0.85,
                time,
                reduced_motion: true,
            };
            let commands = vec![commande_en_cours()];
            let mtimes = HashMap::new();
            let mut stop = false;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::Vec2::new(800.0, 600.0),
                )),
                time: Some(time),
                events,
                ..Default::default()
            };
            let out = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let actions = show(ui, &commands, None, status, &frame, &mtimes, state);
                    stop = actions.stop_all;
                });
            });
            (out, stop)
        }

        fn textes_peints(out: &egui::FullOutput) -> Vec<(String, egui::Rect)> {
            out.shapes
                .iter()
                .filter_map(|cs| match &cs.shape {
                    egui::Shape::Text(ts) => Some((
                        ts.galley.text().to_owned(),
                        egui::Rect::from_min_size(ts.pos, ts.galley.size()),
                    )),
                    _ => None,
                })
                .collect()
        }

        let cas: Vec<(ExecStatus, bool, &str)> = vec![
            (ExecStatus::Ready, true, "Ready"),
            (
                ExecStatus::Running {
                    id: "fix-stop-1".into(),
                    cmd: "ping -n 60 127.0.0.1".into(),
                },
                true,
                "Running",
            ),
            (ExecStatus::PausedEveRun, false, "PausedEveRun"),
            (ExecStatus::HeldByOther, false, "HeldByOther"),
            (ExecStatus::Disabled, false, "Disabled"),
        ];
        for (status, visible, nom) in &cas {
            let ctx = egui::Context::default();
            ctx.set_fonts(crate::theme::fallback_font_definitions());
            crate::theme::apply_style(&ctx);
            ctx.enable_accesskit();
            let mut state = CmdUiState::default();
            let mut labels: Vec<String> = Vec::new();
            let mut peints: Vec<String> = Vec::new();
            for f in 0..4 {
                let (out, stop) = rendre(&ctx, status, &mut state, 1.0 + f as f64, Vec::new());
                assert!(!stop, "{nom} : stop sans clic");
                peints = textes_peints(&out).into_iter().map(|(t, _)| t).collect();
                if let Some(update) = out.platform_output.accesskit_update {
                    for (_, node) in update.nodes {
                        if let Some(l) = node.label().or_else(|| node.value()) {
                            labels.push(l.to_string());
                        }
                    }
                }
            }
            assert_eq!(
                peints.iter().any(|t| t == "Tout arrêter"),
                *visible,
                "{nom} : bouton Arrêter peint attendu={visible}, peints={peints:?}"
            );
            assert_eq!(
                labels.iter().any(|l| l == "Tout arrêter"),
                *visible,
                "{nom} : bouton Arrêter AccessKit attendu={visible}, labels={labels:?}"
            );
        }

        // Clic simulé en processus (événements egui injectés, aucune
        // souris réelle) pendant Running -> actions.stop_all vrai.
        // Sans snapshot, la voie est inconnue : le bouton est
        // explicitement « Tout arrêter », jamais un arrêt ciblé
        // déguisé (revue 15c MUST 2).
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fallback_font_definitions());
        crate::theme::apply_style(&ctx);
        let status = ExecStatus::Running {
            id: "fix-stop-1".into(),
            cmd: "ping -n 60 127.0.0.1".into(),
        };
        let mut state = CmdUiState::default();
        let mut rect_arreter = egui::Rect::NOTHING;
        for f in 0..4 {
            let (out, stop) = rendre(&ctx, &status, &mut state, 1.0 + f as f64, Vec::new());
            assert!(!stop, "stop avant clic");
            for (t, r) in textes_peints(&out) {
                if t == "Tout arrêter" {
                    rect_arreter = r;
                }
            }
        }
        assert!(
            rect_arreter != egui::Rect::NOTHING,
            "bouton Tout arrêter introuvable en Running (M-EXEC-1)"
        );
        let pos = rect_arreter.center();
        let (_, stop_presse) = rendre(
            &ctx,
            &status,
            &mut state,
            5.0,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        assert!(!stop_presse, "stop dès l'appui, avant relâchement");
        let (_, stop_relache) = rendre(
            &ctx,
            &status,
            &mut state,
            5.2,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert!(
            stop_relache,
            "clic sur Tout arrêter en Running doit poser actions.stop_all"
        );
    }
    #[test]
    fn cartes_voies_rendues_et_arret_cible() {
        use super::{show, CmdActions, CmdUiState};
        use crate::executor::{DeferredInfo, ExecStatus, LaneStatus, LanesSnapshot};
        use crate::ui_logic::FrameInfo;
        use std::collections::HashMap;

        // T15 15c : une voie occupée (worker, tags, commande longue),
        // une libre, un différé CPU — tout doit être peint en texte,
        // et « Arrêter cette voie » ne cible que la voie 0.
        let snapshot = LanesSnapshot {
            lanes: vec![
                LaneStatus {
                    index: 0,
                    worker: Some("T15 - worker alpha".into()),
                    affinity: Some("T15 - affinité périmée".into()),
                    running_id: Some("cmd-alpha-1".into()),
                    cmd: Some(format!("cargo test {}", "x".repeat(220))),
                    tags: vec!["git:Eve".into(), "heavy".into()],
                    started_ts: Some(chrono::Utc::now().to_rfc3339()),
                    latency_ms: Some(2500),
                    queue_depth: Some(2),
                },
                LaneStatus {
                    index: 1,
                    worker: None,
                    affinity: Some("T15 - worker beta".into()),
                    running_id: None,
                    cmd: None,
                    tags: Vec::new(),
                    started_ts: None,
                    latency_ms: None,
                    queue_depth: None,
                },
            ],
            single_queue: false,
            effective_lanes: 2,
            pending_count: 1,
            cpu_pct: Some(90),
            deferred: vec![DeferredInfo {
                id: "cmd-heavy-9".into(),
                reason: "cpu >= 85% (heavy différée)".into(),
                cmd: "cargo test --release".into(),
                worker: Some("T15 - worker gamma".into()),
            }],
        };
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fallback_font_definitions());
        crate::theme::apply_style(&ctx);
        let mut state = CmdUiState::default();
        let rendre = |state: &mut CmdUiState,
                      time: f64,
                      events: Vec<egui::Event>|
         -> (Vec<(String, egui::Rect)>, CmdActions) {
            let frame = FrameInfo {
                now: chrono::Utc::now(),
                pulse: 0.85,
                time,
                reduced_motion: true,
            };
            let mtimes = HashMap::new();
            let mut actions = CmdActions::default();
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::Vec2::new(800.0, 900.0),
                )),
                time: Some(time),
                events,
                ..Default::default()
            };
            let out = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    actions = show(
                        ui,
                        &[],
                        Some(&snapshot),
                        &ExecStatus::Ready,
                        &frame,
                        &mtimes,
                        state,
                    );
                });
            });
            let peints = out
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
            (peints, actions)
        };
        let mut peints = Vec::new();
        for f in 0..4 {
            let (p, actions) = rendre(&mut state, 1.0 + f as f64, Vec::new());
            assert_eq!(actions.stop_lane, None);
            assert!(!actions.stop_all);
            peints = p;
        }
        let textes: Vec<&str> = peints.iter().map(|(t, _)| t.as_str()).collect();
        for attendu in [
            "Voies Eve Run",
            "1 voie active",
            "Voie 0 · en cours",
            "Voie 1 · libre",
            "libre",
            "T15 - worker alpha",
            "git:Eve",
            "heavy",
            "Arrêter cette voie",
            "Tout arrêter",
            "différé",
        ] {
            assert!(
                textes.iter().any(|t| t.contains(attendu)),
                "texte absent des cartes : {attendu} ; peints={textes:?}"
            );
        }
        assert!(
            textes.iter().any(|t| t.contains("différé (CPU ~90 %)")),
            "différé CPU ~% absent ; peints={textes:?}"
        );
        assert!(
            textes.iter().any(|t| t.contains("CPU ~90 %")),
            "résumé CPU absent ; peints={textes:?}"
        );
        // Worker carte = commande en cours, pas l'affinité ;
        // voie libre = affinité « assignée à » ; latence/file
        // du .meta peintes ; différé identifiable worker+commande.
        assert!(
            !textes.iter().any(|t| t.contains("affinité périmée")),
            "affinité périmée peinte sur voie occupée ; peints={textes:?}"
        );
        for attendu in [
            "assignée à T15 - worker beta",
            "latence 2,5 s",
            "file 2",
            "T15 - worker gamma",
            "cargo test --release",
        ] {
            assert!(
                textes.iter().any(|t| t.contains(attendu)),
                "texte absent : {attendu} ; peints={textes:?}"
            );
        }
        // Clic simulé sur « Arrêter cette voie » -> StopLane(0) seul.
        let rect = peints
            .iter()
            .find(|(t, _)| t == "Arrêter cette voie")
            .map(|(_, r)| *r)
            .expect("bouton Arrêter cette voie introuvable");
        let pos = rect.center();
        let (_, presse) = rendre(
            &mut state,
            5.0,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        assert_eq!(presse.stop_lane, None, "arrêt dès l'appui");
        let (_, relache) = rendre(
            &mut state,
            5.2,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert_eq!(relache.stop_lane, Some(0), "arrêt ciblé voie 0");
        assert!(!relache.stop_all, "pas d'arrêt global");
    }

    #[test]
    fn historique_arret_cible_snapshot_et_snapshot_perime() {
        use super::{show, CmdActions, CmdState, CmdUiState, CommandRun};
        use crate::executor::{ExecStatus, LaneStatus, LanesSnapshot};
        use crate::ui_logic::FrameInfo;
        use std::collections::HashMap;

        // Revue 15c MUST 2 : l'historique mappe running_id -> voie
        // depuis le snapshot (le .meta n'existe pas encore en cours)
        // et arrête cette voie seule ; snapshot périmé (exécuteur
        // détenu) = cartes masquées. Panneau étroit 320 : aucun
        // texte peint ne déborde.
        let lane = |index: usize, id: Option<&str>| LaneStatus {
            index,
            worker: Some(format!("T15 - worker très long {}", "w".repeat(80))),
            affinity: None,
            running_id: id.map(str::to_string),
            cmd: id.map(|_| "cargo test".to_string()),
            tags: Vec::new(),
            started_ts: None,
            latency_ms: None,
            queue_depth: None,
        };
        let snapshot = LanesSnapshot {
            lanes: vec![lane(0, Some("autre-cmd")), lane(1, Some("hist-1"))],
            single_queue: false,
            effective_lanes: 2,
            pending_count: 0,
            cpu_pct: Some(40),
            deferred: Vec::new(),
        };
        let commands = vec![CommandRun {
            id: "hist-1".into(),
            ts: Some(chrono::Local::now().fixed_offset()),
            cmd: "cargo test".into(),
            state: CmdState::Running,
            excerpt: String::new(),
            meta: None,
        }];
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fallback_font_definitions());
        crate::theme::apply_style(&ctx);
        let mut state = CmdUiState::default();
        let rendre = |state: &mut CmdUiState,
                      status: &ExecStatus,
                      time: f64,
                      events: Vec<egui::Event>|
         -> (Vec<(String, egui::Rect)>, CmdActions) {
            let frame = FrameInfo {
                now: chrono::Utc::now(),
                pulse: 0.85,
                time,
                reduced_motion: true,
            };
            let mtimes = HashMap::new();
            let mut actions = CmdActions::default();
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::Vec2::new(320.0, 900.0),
                )),
                time: Some(time),
                events,
                ..Default::default()
            };
            let out = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    actions = show(
                        ui,
                        &commands,
                        Some(&snapshot),
                        status,
                        &frame,
                        &mtimes,
                        state,
                    );
                });
            });
            let peints = out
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
            (peints, actions)
        };
        let mut peints = Vec::new();
        for f in 0..4 {
            let (p, actions) = rendre(&mut state, &ExecStatus::Ready, 1.0 + f as f64, Vec::new());
            assert_eq!(actions.stop_lane, None);
            assert!(!actions.stop_all);
            peints = p;
        }
        for (texte, rect) in &peints {
            assert!(
                rect.right() <= 321.0,
                "débordement panneau étroit : {texte:?} right={}",
                rect.right()
            );
        }
        // Bouton historique = dernier « Arrêter cette voie » peint
        // (après les cartes) ; clic -> StopLane(1) seul.
        let rect = peints
            .iter()
            .rfind(|(t, _)| t == "Arrêter cette voie")
            .map(|(_, r)| *r)
            .expect("bouton historique Arrêter cette voie introuvable");
        let pos = rect.center();
        let _ = rendre(
            &mut state,
            &ExecStatus::Ready,
            5.0,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        let (_, relache) = rendre(
            &mut state,
            &ExecStatus::Ready,
            5.2,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert_eq!(relache.stop_lane, Some(1), "arrêt historique ciblé voie 1");
        assert!(!relache.stop_all, "jamais d'arrêt global déguisé");
        // Snapshot périmé : exécuteur détenu -> cartes masquées.
        let mut peints = Vec::new();
        for f in 0..3 {
            let (p, _) = rendre(
                &mut state,
                &ExecStatus::HeldByOther,
                6.0 + f as f64,
                Vec::new(),
            );
            peints = p;
        }
        assert!(
            !peints.iter().any(|(t, _)| t.contains("Voies Eve Run")),
            "cartes peintes malgré exécuteur détenu : {peints:?}"
        );
    }
}
