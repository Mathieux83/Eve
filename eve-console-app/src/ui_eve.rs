//! Vue Eve, panneau Eve (T12 F3a) : onglets Settings /
//! Configuration / Outils & Skills. Rend l'état produit par
//! `data::parse_eve_info` ; la machine à états éditeur et la
//! recherche vivent dans `ui_logic` (pures, testées). Les
//! actions de sauvegarde remontent à `main` (envoi WS), ce
//! module ne fait que rendre et signaler.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use chrono::{DateTime, Utc};
use egui::{Label, RichText, Ui};

use crate::data::{relative_time, EveCommandHistoryEntry, EveInfo};
use crate::theme::{
    blend, Badge, BadgeIcon, AMBER, AMBER_TEXT, BORDER, BORDER_STRONG, GREEN, GREEN_TEXT,
    ON_ACCENT, RED_SOLID, RED_TEXT, SECONDARY, SIZE_BODY, SIZE_CARD_TITLE, SIZE_META, SIZE_MONO,
    SIZE_SECONDARY, SP_4, SP_8, SURFACE, TEXT,
};
use crate::ui_logic::{
    console_badge_kind, console_badge_label, console_cmd_label, console_elapsed_secs,
    console_history_time_label, eve_text_matches, format_duration_ms, format_size_bytes,
    history_badge_kind, history_badge_label, next_occurrence, occurrence_label, prev_occurrence,
    s14_job, search_occurrences, sha_short, ConsoleBadgeKind, ConsolePhase, ConsoleState,
    EditorState, EveTab, SaveState,
};
use crate::widgets::{draw_badge, focus_ring_for};

/// Plafonds d'affichage des listes (les plafonds de parsing
/// vivent dans `data`) : au-delà, mention explicite du reste.
const MAX_SKILLS_SHOWN: usize = 200;
const MAX_TOOLS_SHOWN: usize = 100;

/// État du panneau Eve conservé en session (onglet, fichier
/// sélectionné, recherche éditeur, filtre inventaire).
pub(crate) struct EvePanelState {
    pub(crate) tab: EveTab,
    pub(crate) selected_key: String,
    pub(crate) search: String,
    pub(crate) search_cursor_byte: usize,
    pub(crate) pending_cursor_char: Option<usize>,
    pub(crate) filter: String,
    /// Console VM (T13 F3b) : saisie + machine a etats.
    pub(crate) console: ConsoleState,
    /// Historique des commandes : liste depliee et lignes
    /// depliees (par id), retour visuel du bouton Copier.
    pub(crate) history_open: bool,
    pub(crate) history_expanded: HashSet<String>,
    pub(crate) copied: Option<(String, Instant)>,
    /// Dialogue de conflit ouvert à la frame précédente (fix diag
    /// features S3) : le focus initial ne se pose qu'à l'ouverture.
    pub(crate) conflict_was_open: bool,
}

impl Default for EvePanelState {
    fn default() -> Self {
        EvePanelState {
            tab: EveTab::Settings,
            selected_key: "tools".to_string(),
            search: String::new(),
            search_cursor_byte: 0,
            pending_cursor_char: None,
            filter: String::new(),
            console: ConsoleState::default(),
            history_open: true,
            history_expanded: HashSet::new(),
            copied: None,
            conflict_was_open: false,
        }
    }
}

/// Action demandée par le panneau, appliquée par `main`
/// (envoi `eve_file_write`, rechargements).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum EvePanelAction {
    None,
    Save(String),
    Reload(String),
    ConflictReload(String),
    ConflictOverwrite(String),
    ConflictCancel(String),
    /// Executer la commande saisie dans la console VM.
    RunCommand,
    /// Arreter la commande VM en cours (bouton Arrêter).
    StopCommand,
}

/// Texte sélectionnable/copiable, coupure par le layout seul
/// (S14 : aucun caractère inséré, copie brute exacte).
fn selectable(ui: &mut Ui, text: &str, size: f32, color: egui::Color32) {
    ui.add(
        Label::new(s14_job(
            text,
            egui::FontId::new(size, egui::FontFamily::Proportional),
            color,
        ))
        .selectable(true)
        .wrap_mode(egui::TextWrapMode::Wrap),
    );
}

fn secondary(ui: &mut Ui, text: &str) {
    selectable(ui, text, SIZE_SECONDARY, SECONDARY);
}

/// Largeur de l'éditeur bornée à la zone visible (fix 820 :
/// `INFINITY` laisserait la plus longue ligne élargir le
/// défilement puis la colonne centrale). Clip moins barre de
/// défilement et marges de la carte.
fn editor_width(ui: &Ui) -> f32 {
    (ui.clip_rect().width()
        - crate::theme::SCROLL_BAR_W
        - 2.0 * crate::theme::CARD_PADDING
        - crate::theme::INPUT_TEXT_INSET_W
        - 8.0)
        .max(80.0)
}

fn body(ui: &mut Ui, text: &str) {
    selectable(ui, text, SIZE_BODY, TEXT);
}

/// Panneau Eve complet. `info` absent = état d'attente propre
/// (démarrage sans eve-info.json, bridge pas encore à jour).
pub(crate) fn show(
    ui: &mut Ui,
    info: Option<&EveInfo>,
    error: Option<&str>,
    editors: &mut HashMap<String, EditorState>,
    panel: &mut EvePanelState,
    history: &[EveCommandHistoryEntry],
    now: DateTime<Utc>,
) -> EvePanelAction {
    let avail = ui.clip_rect().width().min(ui.available_width());
    ui.set_max_width(avail);

    // Onglets Settings / Configuration / Outils & Skills.
    egui::Frame::new()
        .fill(SURFACE)
        .stroke(egui::Stroke::new(1.0_f32, BORDER_STRONG))
        .corner_radius(crate::theme::RADIUS_CONTROL)
        .inner_margin(egui::Margin::symmetric(SP_8 as i8, 2))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = SP_8;
                ui.spacing_mut().item_spacing.y = SP_4;
                let s = ui.selectable_value(&mut panel.tab, EveTab::Settings, "Settings");
                focus_ring_for(ui, &s);
                let c = ui.selectable_value(&mut panel.tab, EveTab::Config, "Configuration");
                focus_ring_for(ui, &c);
                let t = ui.selectable_value(&mut panel.tab, EveTab::Tools, "Outils & Skills");
                focus_ring_for(ui, &t);
                let v = ui.selectable_value(&mut panel.tab, EveTab::Console, "Console VM");
                focus_ring_for(ui, &v);
            });
        });
    ui.add_space(SP_8);

    // La console VM ne depend pas d'eve-info : elle fonctionne
    // des le demarrage (WS + historique fichier).
    if panel.tab == EveTab::Console {
        return console_tab(ui, panel, history, now);
    }

    let Some(info) = info else {
        body(ui, "En attente des informations d'Eve…");
        ui.add_space(SP_4);
        secondary(
            ui,
            "Le bridge pousse eve-info.json toutes les 30 s. Dès que le fichier \
             apparaît, les réglages, la configuration et l'inventaire s'affichent \
             sans redémarrage.",
        );
        if let Some(err) = error {
            ui.add_space(SP_4);
            ui.label(RichText::new(err).size(SIZE_SECONDARY).color(AMBER_TEXT));
        }
        return EvePanelAction::None;
    };
    if let Some(err) = error {
        ui.label(RichText::new(err).size(SIZE_SECONDARY).color(AMBER_TEXT));
        ui.add_space(SP_4);
    }

    match panel.tab {
        EveTab::Settings => {
            settings_tab(ui, info, panel, now);
            EvePanelAction::None
        }
        EveTab::Config => config_tab(ui, info, editors, panel),
        EveTab::Tools => {
            tools_tab(ui, info, panel);
            EvePanelAction::None
        }
        EveTab::Console => console_tab(ui, panel, history, now),
    }
}

/// Ligne de réglage : libellé + valeur sélectionnable (+ bouton
/// Éditer vers le fichier porteur quand il existe).
fn setting_row(
    ui: &mut Ui,
    label: &str,
    value: &str,
    edit: Option<(&str, &str)>,
    panel: &mut EvePanelState,
) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = SP_8;
        ui.label(
            RichText::new(label)
                .size(SIZE_CARD_TITLE)
                .strong()
                .color(TEXT),
        );
        if let Some((key, file_name)) = edit {
            let resp = ui.button(format!("Éditer {file_name}"));
            focus_ring_for(ui, &resp);
            if resp.clicked() {
                panel.tab = EveTab::Config;
                panel.selected_key = key.to_string();
            }
        }
    });
    selectable(ui, value, SIZE_BODY, TEXT);
    ui.add_space(SP_4);
}

fn settings_tab(ui: &mut Ui, info: &EveInfo, panel: &mut EvePanelState, now: DateTime<Utc>) {
    let s = &info.settings;
    let agent = if s.agent_name.is_empty() {
        "Eve"
    } else {
        &s.agent_name
    };
    setting_row(ui, "Agent", agent, Some(("identity", "IDENTITY.md")), panel);
    setting_row(
        ui,
        "Modèle",
        s.model.as_deref().unwrap_or("non renseigné"),
        None,
        panel,
    );
    setting_row(ui, "Fuseau horaire", &s.timezone, None, panel);
    setting_row(
        ui,
        "Proactivité",
        &s.proactivity,
        Some(("proactive", "PROACTIVE_PREFERENCES.md")),
        panel,
    );
    setting_row(ui, "Hôte", &s.hostname, None, panel);
    setting_row(ui, "Système", &s.os, None, panel);
    match info.generated_at {
        Some(gen) => secondary(
            ui,
            &format!("Informations mises à jour {}.", relative_time(gen, now)),
        ),
        None => secondary(ui, "Fraîcheur des informations inconnue."),
    }
    ui.add_space(SP_4);
    secondary(
        ui,
        "Le modèle est un fait d'exécution, pas un fichier d'Eve : il n'est pas \
         éditable ici. Les autres réglages vivent dans les fichiers porteurs.",
    );
    ui.add_space(SP_4);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = SP_8;
        for (key, file_name) in [("soul", "SOUL.md"), ("user", "USER.md")] {
            let resp = ui.button(format!("Éditer {file_name}"));
            focus_ring_for(ui, &resp);
            if resp.clicked() {
                panel.tab = EveTab::Config;
                panel.selected_key = key.to_string();
            }
        }
    });
}

fn config_tab(
    ui: &mut Ui,
    info: &EveInfo,
    editors: &mut HashMap<String, EditorState>,
    panel: &mut EvePanelState,
) -> EvePanelAction {
    if info.config_files.is_empty() {
        body(ui, "Aucun fichier de configuration dans eve-info.");
        return EvePanelAction::None;
    }
    if !info
        .config_files
        .iter()
        .any(|f| f.key == panel.selected_key)
    {
        panel.selected_key = info.config_files[0].key.clone();
    }

    // Sélecteur des 7 fichiers : nom, taille, mtime, sha court,
    // badge texte « modifié » (jamais la couleur seule).
    for file in &info.config_files {
        let modified = editors
            .get(&file.key)
            .map(EditorState::is_modified)
            .unwrap_or(false);
        let mtime = file
            .mtime
            .map(crate::ui_logic::hhmm)
            .unwrap_or_else(|| "—".to_string());
        // Nom seul sur la ligne sélectionnable (borné : une ligne
        // longue élargirait le défilement, cf. fix 820 T10) ;
        // métadonnées en dessous, texte enroulé.
        let mut label = file.name.clone();
        if modified {
            label.push_str(" · modifié");
        }
        if file.truncated {
            label.push_str(" · tronqué");
        }
        let resp = ui.selectable_label(panel.selected_key == file.key, label);
        focus_ring_for(ui, &resp);
        if resp.clicked() {
            panel.selected_key = file.key.clone();
            panel.search_cursor_byte = 0;
        }
        secondary(
            ui,
            &format!(
                "{} · {} · sha {}",
                format_size_bytes(file.size_bytes),
                mtime,
                sha_short(&file.sha256)
            ),
        );
    }
    ui.add_space(SP_8);

    let key = panel.selected_key.clone();
    let Some(file) = info.config_files.iter().find(|f| f.key == key) else {
        return EvePanelAction::None;
    };
    let editor = editors.entry(key.clone()).or_insert_with(|| {
        EditorState::new(file.content.clone(), file.sha256.clone(), file.truncated)
    });

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = SP_8;
        ui.label(
            RichText::new(format!("Éditeur {}", file.name))
                .size(SIZE_CARD_TITLE)
                .strong()
                .color(TEXT),
        );
        if editor.is_modified() {
            ui.label(
                RichText::new("● modifié")
                    .size(SIZE_META)
                    .strong()
                    .color(AMBER_TEXT),
            );
        }
    });
    secondary(
        ui,
        &format!(
            "{} · {} · sha {}",
            file.path,
            format_size_bytes(file.size_bytes),
            sha_short(&editor.base_sha256)
        ),
    );
    ui.add_space(SP_4);

    // Recherche dans l'éditeur : champ + compteur + navigation.
    let positions = search_occurrences(&editor.buffer, &panel.search);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = SP_8;
        ui.spacing_mut().item_spacing.y = SP_4;
        let resp = ui.add(
            egui::TextEdit::singleline(&mut panel.search)
                .hint_text("Rechercher dans le fichier…")
                .desired_width(180.0),
        );
        focus_ring_for(ui, &resp);
        ui.label(
            RichText::new(occurrence_label(positions.len()))
                .size(SIZE_SECONDARY)
                .color(SECONDARY),
        );
        let prev = ui.add_enabled(!positions.is_empty(), egui::Button::new("Précédente"));
        focus_ring_for(ui, &prev);
        if prev.clicked() {
            if let Some(byte) = prev_occurrence(&positions, panel.search_cursor_byte) {
                panel.search_cursor_byte = byte;
                panel.pending_cursor_char = Some(editor.buffer[..byte].chars().count());
            }
        }
        let next = ui.add_enabled(!positions.is_empty(), egui::Button::new("Suivante"));
        focus_ring_for(ui, &next);
        if next.clicked() {
            if let Some(byte) = next_occurrence(&positions, panel.search_cursor_byte) {
                panel.search_cursor_byte = byte;
                panel.pending_cursor_char = Some(editor.buffer[..byte].chars().count());
            }
        }
    });
    ui.add_space(SP_4);

    // Éditeur monospace sélectionnable/copiable. Fichier tronqué
    // (> 512 Kio) : édition désactivée avec mention explicite.
    let editor_id = egui::Id::new(("eve-editor", key.as_str()));
    if editor.truncated {
        ui.label(
            RichText::new("Fichier tronqué (> 512 Kio) : édition désactivée pour ce fichier.")
                .size(SIZE_SECONDARY)
                .strong()
                .color(AMBER_TEXT),
        );
        ui.add_space(SP_4);
        egui::ScrollArea::vertical()
            .id_salt(("eve-editor-scroll", key.as_str()))
            .max_height(240.0)
            .show(ui, |ui| {
                ui.add_enabled(
                    false,
                    egui::TextEdit::multiline(&mut editor.buffer)
                        .id(editor_id)
                        .font(egui::FontId::new(SIZE_MONO, egui::FontFamily::Monospace))
                        .desired_rows(10)
                        .desired_width(editor_width(ui)),
                );
            });
    } else {
        // Hauteur bornée : sans ScrollArea interne, le TextEdit
        // grandit à la hauteur du fichier entier dans la zone
        // défilante et repousse les boutons hors de vue.
        // Pendant un envoi ou une attente d'application
        // (Saving/WaitingApplication), le TextEdit reste
        // editable : le snapshot de `begin_save` garantit que
        // seules les donnees envoyees seront marquees
        // enregistrees (voir ui_logic::EditorState).
        let resp = egui::ScrollArea::vertical()
            .id_salt(("eve-editor-scroll", key.as_str()))
            .max_height(240.0)
            .show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut editor.buffer)
                        .id(editor_id)
                        .font(egui::FontId::new(SIZE_MONO, egui::FontFamily::Monospace))
                        .desired_rows(12)
                        .desired_width(editor_width(ui)),
                )
            })
            .inner;
        focus_ring_for(ui, &resp);
        if let Some(char_idx) = panel.pending_cursor_char.take() {
            let mut state = egui::TextEdit::load_state(ui.ctx(), editor_id).unwrap_or_default();
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::one(
                    egui::text::CCursor::new(char_idx),
                )));
            state.store(ui.ctx(), editor_id);
            resp.request_focus();
        }
    }
    ui.add_space(SP_4);

    // État de sauvegarde (texte, jamais la couleur seule).
    match &editor.save {
        SaveState::Idle => {}
        SaveState::Saving => {
            ui.label(
                RichText::new("Envoi en cours…")
                    .size(SIZE_SECONDARY)
                    .color(SECONDARY),
            );
        }
        SaveState::WaitingApplication => {
            ui.label(
                RichText::new("En attente d'application par Eve…")
                    .size(SIZE_SECONDARY)
                    .color(SECONDARY),
            );
        }
        SaveState::Saved { backup } => {
            let text = match backup {
                Some(name) => format!("Enregistré · sauvegarde {name}"),
                None => "Enregistré".to_string(),
            };
            ui.label(
                RichText::new(text)
                    .size(SIZE_SECONDARY)
                    .strong()
                    .color(GREEN_TEXT),
            );
        }
        SaveState::Conflict { .. } => {
            ui.label(
                RichText::new("Conflit : le fichier a changé sur la VM.")
                    .size(SIZE_SECONDARY)
                    .strong()
                    .color(AMBER_TEXT),
            );
        }
        SaveState::Error(msg) => {
            selectable(ui, msg, SIZE_SECONDARY, RED_TEXT);
        }
    }
    if let Some(backup) = &editor.last_backup {
        if !matches!(editor.save, SaveState::Saved { .. }) {
            secondary(ui, &format!("Dernier backup : {backup}"));
        }
    }
    ui.add_space(SP_4);

    let mut action = EvePanelAction::None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = SP_8;
        let save = ui.add_enabled(editor.can_save(), egui::Button::new("Enregistrer"));
        focus_ring_for(ui, &save);
        if save.clicked() {
            action = EvePanelAction::Save(key.clone());
        }
        let reload_label = if editor.is_modified() {
            "Recharger (perd les modifications)"
        } else {
            "Recharger"
        };
        // Recharger est inactif pendant un envoi en vol et
        // pendant le dialogue de conflit (la machine a etats
        // refuse aussi : `force_reload` retourne `false`).
        let reload = ui.add_enabled(
            !matches!(
                editor.save,
                SaveState::Saving | SaveState::WaitingApplication | SaveState::Conflict { .. }
            ),
            egui::Button::new(reload_label),
        );
        focus_ring_for(ui, &reload);
        if reload.clicked() {
            action = EvePanelAction::Reload(key.clone());
        }
    });
    ui.add_space(SP_4);
    secondary(ui, "Pris en compte au prochain échange avec Eve.");

    // Dialogue de conflit : aucun écrasement silencieux.
    let conflict_open = matches!(editor.save, SaveState::Conflict { .. });
    if conflict_open {
        // Fix diag features (S3) : focus initial sur le choix sûr
        // (Recharger) à l'ouverture seulement — sans cela le focus
        // partait via le secours générique quand Enregistrer se
        // désactivait. Échap vaut Annuler (ci-dessous).
        let focus_reload = !panel.conflict_was_open;
        egui::Window::new("Conflit de sauvegarde")
            .id(egui::Id::new("eve-conflict"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ui.ctx(), |ui| {
                ui.set_max_width(420.0);
                body(
                    ui,
                    "Le fichier a changé sur la VM depuis le chargement. \
                     Choisis la version à garder :",
                );
                ui.add_space(SP_8);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = SP_8;
                    let reload = ui.button("Recharger la version VM");
                    if focus_reload {
                        reload.request_focus();
                    }
                    focus_ring_for(ui, &reload);
                    if reload.clicked() {
                        action = EvePanelAction::ConflictReload(key.clone());
                    }
                    let overwrite = ui.button("Écraser avec ma version");
                    focus_ring_for(ui, &overwrite);
                    if overwrite.clicked() {
                        action = EvePanelAction::ConflictOverwrite(key.clone());
                    }
                    let cancel = ui.button("Annuler");
                    focus_ring_for(ui, &cancel);
                    if cancel.clicked() {
                        action = EvePanelAction::ConflictCancel(key.clone());
                    }
                });
                // Fix diag features (S3) : Échap vaut Annuler — le
                // conflit n'est pas résolu (ni rechargement ni
                // écrasement), le dialogue se ferme via l'action.
                if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    action = EvePanelAction::ConflictCancel(key.clone());
                }
            });
    }
    panel.conflict_was_open = conflict_open;
    action
}

fn tools_tab(ui: &mut Ui, info: &EveInfo, panel: &mut EvePanelState) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = SP_8;
        let resp = ui.add(
            egui::TextEdit::singleline(&mut panel.filter)
                .hint_text("Filtrer outils et skills…")
                .desired_width(220.0),
        );
        focus_ring_for(ui, &resp);
    });
    ui.add_space(SP_8);

    ui.label(
        RichText::new("Outils")
            .size(SIZE_CARD_TITLE)
            .strong()
            .color(TEXT),
    );
    let tools: Vec<_> = info
        .tools
        .iter()
        .filter(|t| {
            eve_text_matches(&t.name, &panel.filter) || eve_text_matches(&t.version, &panel.filter)
        })
        .collect();
    if tools.is_empty() {
        secondary(ui, "Aucun outil ne correspond au filtre.");
    }
    for tool in tools.iter().take(MAX_TOOLS_SHOWN) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = SP_8;
            ui.label(
                RichText::new(&tool.name)
                    .size(SIZE_BODY)
                    .strong()
                    .color(TEXT),
            );
            selectable(ui, &tool.version, SIZE_SECONDARY, SECONDARY);
        });
    }
    if tools.len() > MAX_TOOLS_SHOWN {
        secondary(
            ui,
            &format!(
                "… et {} outil(s) de plus (affine le filtre).",
                tools.len() - MAX_TOOLS_SHOWN
            ),
        );
    }
    ui.add_space(SP_8);

    ui.label(
        RichText::new("Skills")
            .size(SIZE_CARD_TITLE)
            .strong()
            .color(TEXT),
    );
    let skills: Vec<_> = info
        .skills
        .iter()
        .filter(|s| {
            eve_text_matches(&s.name, &panel.filter)
                || eve_text_matches(&s.description, &panel.filter)
                || eve_text_matches(&s.dir, &panel.filter)
        })
        .collect();
    if skills.is_empty() {
        secondary(ui, "Aucune skill ne correspond au filtre.");
    }
    for skill in skills.iter().take(MAX_SKILLS_SHOWN) {
        ui.label(
            RichText::new(&skill.name)
                .size(SIZE_BODY)
                .strong()
                .color(TEXT),
        );
        if !skill.description.is_empty() {
            selectable(ui, &skill.description, SIZE_SECONDARY, SECONDARY);
        }
        ui.add_space(SP_4);
    }
    if skills.len() > MAX_SKILLS_SHOWN {
        secondary(
            ui,
            &format!(
                "… et {} skill(s) de plus (affine le filtre).",
                skills.len() - MAX_SKILLS_SHOWN
            ),
        );
    }
}

// ---------------------------------------------------------------------------
// Console VM (T13 F3b)
// ---------------------------------------------------------------------------

/// Badge pilule d'un resultat console (construction locale :
/// les mappings statut de `theme` restent ceux des agents et
/// commandes Eve Run).
fn console_badge(kind: ConsoleBadgeKind, label: String) -> Badge {
    match kind {
        ConsoleBadgeKind::Success => Badge {
            text: label,
            fg: GREEN_TEXT,
            bg: blend(SURFACE, GREEN, 0.16),
            stroke: blend(BORDER, GREEN_TEXT, 0.55),
            icon: BadgeIcon::Check,
            solid: false,
        },
        ConsoleBadgeKind::Failure | ConsoleBadgeKind::Error => Badge {
            text: label,
            fg: ON_ACCENT,
            bg: RED_SOLID,
            stroke: RED_SOLID,
            icon: BadgeIcon::Cross,
            solid: true,
        },
        ConsoleBadgeKind::Timeout => Badge {
            text: label,
            fg: AMBER_TEXT,
            bg: blend(SURFACE, AMBER, 0.16),
            stroke: blend(BORDER, AMBER_TEXT, 0.55),
            icon: BadgeIcon::Clock,
            solid: false,
        },
        // Arret volontaire : ambre comme Timeout, icone croix
        // pour rester distinct (ni succes ni erreur).
        ConsoleBadgeKind::Stopped => Badge {
            text: label,
            fg: AMBER_TEXT,
            bg: blend(SURFACE, AMBER, 0.16),
            stroke: blend(BORDER, AMBER_TEXT, 0.55),
            icon: BadgeIcon::Cross,
            solid: false,
        },
    }
}

/// Texte monospace selectionnable/copiable (S14 : copie brute
/// exacte, aucun caractere insere).
fn mono_selectable(ui: &mut Ui, text: &str, color: egui::Color32) -> egui::Response {
    ui.add(
        Label::new(s14_job(
            text,
            egui::FontId::new(SIZE_MONO, egui::FontFamily::Monospace),
            color,
        ))
        .selectable(true)
        .wrap_mode(egui::TextWrapMode::Wrap),
    )
}

/// Bloc de sortie (stdout/stderr) : en-tete + bouton Copier,
/// corps monospace selectionnable dans une zone bornee. La
/// copie prend le texte brut exact (jamais le rendu).
fn output_block(ui: &mut Ui, panel: &mut EvePanelState, scope: &str, title: &str, text: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = SP_8;
        ui.label(
            RichText::new(title)
                .size(SIZE_CARD_TITLE)
                .strong()
                .color(TEXT),
        );
        let key = format!("{scope}:{title}");
        let copied_recent = panel
            .copied
            .as_ref()
            .map(|(k, at)| k == &key && at.elapsed().as_millis() < 1500)
            .unwrap_or(false);
        let label = if copied_recent {
            format!("Copié {title}")
        } else {
            format!("Copier {title}")
        };
        let resp = ui.add_enabled(!text.is_empty(), egui::Button::new(label));
        focus_ring_for(ui, &resp);
        if resp.clicked() {
            ui.ctx().copy_text(text.to_string());
            panel.copied = Some((key, Instant::now()));
        }
    });
    ui.add_space(SP_4);
    if text.is_empty() {
        secondary(ui, "(vide)");
    } else {
        // Largeur bornee a l'espace reel de la carte (marges du
        // cadre deduites) : une largeur basee sur le clip
        // elargirait la colonne centrale a 820 px.
        let content_w = (ui.available_width() - 2.0 * SP_8 - 2.0).max(80.0);
        egui::Frame::new()
            .fill(SURFACE)
            .stroke(egui::Stroke::new(1.0_f32, BORDER_STRONG))
            .corner_radius(crate::theme::RADIUS_CONTROL)
            .inner_margin(egui::Margin::symmetric(SP_8 as i8, SP_4 as i8))
            .show(ui, |ui| {
                ui.set_max_width(content_w);
                egui::ScrollArea::vertical()
                    .id_salt(("eve-console-out", scope, title))
                    .max_height(180.0)
                    .show(ui, |ui| {
                        let resp = mono_selectable(ui, text, TEXT);
                        resp.widget_info(|| {
                            egui::WidgetInfo::labeled(
                                egui::WidgetType::Label,
                                true,
                                format!("Sortie {title}"),
                            )
                        });
                    });
            });
    }
    ui.add_space(SP_8);
}

/// Meta d'un resultat : badge + duree + mention de troncature.
fn result_meta(
    ui: &mut Ui,
    kind: ConsoleBadgeKind,
    label: String,
    duration_ms: u64,
    truncated: bool,
) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = SP_8;
        ui.spacing_mut().item_spacing.y = SP_4;
        draw_badge(ui, &console_badge(kind, label), 1.0);
        ui.label(
            RichText::new(format_duration_ms(duration_ms))
                .size(SIZE_SECONDARY)
                .color(SECONDARY),
        );
        if truncated {
            ui.label(
                RichText::new("Sortie tronquée (plafonds 16 Kio / 4 Kio)")
                    .size(SIZE_SECONDARY)
                    .strong()
                    .color(AMBER_TEXT),
            );
        }
    });
    ui.add_space(SP_4);
}

/// Onglet Console VM : saisie + Executer (Entree = executer),
/// execution sans timeout (temps ecoule, bouton Arrêter),
/// resultat (badge, duree, stdout/stderr copiables), erreur
/// d'envoi avec reessai, historique 20.
fn console_tab(
    ui: &mut Ui,
    panel: &mut EvePanelState,
    history: &[EveCommandHistoryEntry],
    now: DateTime<Utc>,
) -> EvePanelAction {
    let mut action = EvePanelAction::None;
    body(
        ui,
        "Commandes bash non interactives sur la VM d'Eve, sans timeout : bouton Arrêter pour couper une commande en cours.",
    );
    ui.add_space(SP_4);

    // Saisie + Executer (desactive si vide ou execution en cours).
    let input_id = egui::Id::new("eve-console-input");
    let mut enter_run = false;
    let input_resp = ui
        .horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = SP_8;
            let width = (editor_width(ui) - 118.0).max(140.0);
            let resp = ui.add(
                egui::TextEdit::singleline(&mut panel.console.input)
                    .id(input_id)
                    .hint_text("echo ok")
                    .font(egui::FontId::new(SIZE_MONO, egui::FontFamily::Monospace))
                    .desired_width(width),
            );
            resp.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Commande VM")
            });
            focus_ring_for(ui, &resp);
            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                enter_run = true;
            }
            let run = ui.add_enabled(panel.console.can_execute(), egui::Button::new("Exécuter"));
            focus_ring_for(ui, &run);
            if run.clicked() {
                action = EvePanelAction::RunCommand;
            }
            resp
        })
        .inner;
    if enter_run && panel.console.can_execute() {
        action = EvePanelAction::RunCommand;
    }
    if action == EvePanelAction::RunCommand {
        input_resp.request_focus();
    }
    ui.add_space(SP_8);

    match &panel.console.phase.clone() {
        ConsolePhase::Idle => {
            secondary(ui, "Aucune commande exécutée dans cette session.");
        }
        ConsolePhase::Running {
            cmd,
            started_at,
            stopping,
            notice,
            ..
        } => {
            let elapsed =
                format_duration_ms((console_elapsed_secs(*started_at, now) as u64) * 1000);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = SP_8;
                ui.spinner();
                ui.label(
                    RichText::new(if *stopping {
                        format!("Arrêt en cours… depuis {elapsed}")
                    } else {
                        format!("Exécution… depuis {elapsed}")
                    })
                    .size(SIZE_BODY)
                    .color(TEXT),
                );
                // Visible uniquement en Running, desactive pendant
                // l'arret jusqu'au resultat.
                let can_stop = panel.console.can_stop();
                let stop_label = if *stopping {
                    "Arrêt en cours…"
                } else {
                    "Arrêter"
                };
                let stop = ui
                    .add_enabled(can_stop, egui::Button::new(stop_label))
                    .on_hover_text("Arrêter la commande VM en cours");
                stop.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::WidgetType::Button,
                        can_stop,
                        "Arrêter la commande VM",
                    )
                });
                focus_ring_for(ui, &stop);
                if stop.clicked() {
                    action = EvePanelAction::StopCommand;
                    input_resp.request_focus();
                }
            });
            if let Some(notice) = notice {
                ui.add_space(SP_4);
                ui.label(
                    RichText::new(notice.clone())
                        .size(SIZE_BODY)
                        .strong()
                        .color(RED_TEXT),
                );
            }
            ui.add_space(SP_4);
            mono_selectable(ui, cmd, SECONDARY);
        }
        ConsolePhase::Done { result } => {
            mono_selectable(ui, &result.cmd, SECONDARY);
            ui.add_space(SP_4);
            result_meta(
                ui,
                console_badge_kind(result.exit, result.error.as_deref()),
                console_badge_label(result.exit, result.error.as_deref()),
                result.duration_ms,
                result.truncated,
            );
            // « Arrêtée » est porte par le badge, pas une erreur.
            if let Some(err) = &result.error {
                if console_badge_kind(result.exit, Some(err)) != ConsoleBadgeKind::Stopped {
                    ui.label(
                        RichText::new(format!("Erreur du bridge : {err}"))
                            .size(SIZE_SECONDARY)
                            .strong()
                            .color(RED_TEXT),
                    );
                    ui.add_space(SP_4);
                }
            }
            output_block(ui, panel, "live", "stdout", &result.stdout.clone());
            output_block(ui, panel, "live", "stderr", &result.stderr.clone());
        }
        ConsolePhase::Error { message, cmd, .. } => {
            mono_selectable(ui, cmd, SECONDARY);
            ui.add_space(SP_4);
            ui.label(
                RichText::new(message.clone())
                    .size(SIZE_BODY)
                    .strong()
                    .color(RED_TEXT),
            );
            ui.add_space(SP_4);
            let retry = ui.add_enabled(panel.console.can_execute(), egui::Button::new("Réessayer"));
            focus_ring_for(ui, &retry);
            if retry.clicked() {
                action = EvePanelAction::RunCommand;
                input_resp.request_focus();
            }
        }
    }

    // Historique persistant (eve-commands.jsonl, 20 max).
    ui.add_space(SP_8);
    let hist_label = if panel.history_open {
        format!("Historique ({} commandes) — masquer", history.len())
    } else {
        format!("Historique ({} commandes) — afficher", history.len())
    };
    let toggle = ui.button(hist_label);
    focus_ring_for(ui, &toggle);
    if toggle.clicked() {
        panel.history_open = !panel.history_open;
    }
    if panel.history_open {
        ui.add_space(SP_4);
        if history.is_empty() {
            secondary(ui, "Aucune commande historisée.");
        }
        for entry in history.iter().rev() {
            let time = console_history_time_label(entry.ts);
            let expanded = panel.history_expanded.contains(&entry.id);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = SP_8;
                ui.spacing_mut().item_spacing.y = SP_4;
                let det_label = if expanded {
                    format!("Masquer {time}")
                } else {
                    format!("Détails {time}")
                };
                let det = ui.button(det_label);
                focus_ring_for(ui, &det);
                if det.clicked() {
                    if expanded {
                        panel.history_expanded.remove(&entry.id);
                    } else {
                        panel.history_expanded.insert(entry.id.clone());
                    }
                }
                draw_badge(
                    ui,
                    &console_badge(
                        history_badge_kind(entry.exit, entry.error.as_deref()),
                        history_badge_label(entry.exit, entry.error.as_deref()),
                    ),
                    1.0,
                );
                ui.label(
                    RichText::new(format_duration_ms(entry.duration_ms))
                        .size(SIZE_SECONDARY)
                        .color(SECONDARY),
                );
                mono_selectable(ui, &console_cmd_label(&entry.cmd, 60), TEXT);
            });
            if expanded {
                ui.add_space(SP_4);
                mono_selectable(ui, &entry.cmd, SECONDARY);
                ui.add_space(SP_4);
                if entry.truncated {
                    ui.label(
                        RichText::new("Sortie tronquée (plafonds 16 Kio / 4 Kio)")
                            .size(SIZE_SECONDARY)
                            .strong()
                            .color(AMBER_TEXT),
                    );
                    ui.add_space(SP_4);
                }
                output_block(
                    ui,
                    panel,
                    &entry.id.clone(),
                    "stdout",
                    &entry.stdout.clone(),
                );
                output_block(
                    ui,
                    panel,
                    &entry.id.clone(),
                    "stderr",
                    &entry.stderr.clone(),
                );
            }
            ui.add_space(SP_4);
        }
    }
    action
}
