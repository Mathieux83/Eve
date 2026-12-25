//! Design tokens et badges de l'UI v5 (docs/ui-v5/spec.md).
//! Le thème possède les tokens, les badges et leurs mappings ;
//! le rendu générique vit dans `widgets`.
//!
//! Contrastes prouvés par tests (S15), paires énumérées depuis les
//! tokens et constructeurs réels : texte >= 4,5:1 (TEXT/SECONDARY et
//! textes colorés sur BG/PANEL/SURFACE/RAISED, badges fg/bg, bulle
//! utilisateur, sélection, fonds survol/actif, blanc sur ACCENT et
//! RED_SOLID) ; non-texte >= 3:1 SC 1.4.11 (BORDER_STRONG, contours
//! et icônes de badges, anneau focus, bordures survol/actif/ouvert,
//! trait de sélection, segment d'activité, pouce scrollbar, coche de
//! tâche) ; état désactivé >= 4,5:1 effectif tenu en interne malgré
//! l'exemption SC 1.4.3. Séparateurs décoratifs BORDER exemptés
//! (aucun état porté), mesurés et listés dans le test non textuel.

use egui::{Color32, CornerRadius, FontFamily, Stroke};

use crate::data::{AgentStatus, CmdState};
use crate::ui_logic::{ExecKind, PresenceKind};

pub(crate) const BG: Color32 = Color32::from_rgb(0x0F, 0x11, 0x15);
pub(crate) const PANEL: Color32 = Color32::from_rgb(0x14, 0x16, 0x1D);
pub(crate) const SURFACE: Color32 = Color32::from_rgb(0x17, 0x1A, 0x21);
pub(crate) const RAISED: Color32 = Color32::from_rgb(0x1F, 0x23, 0x2E);
pub(crate) const BORDER: Color32 = Color32::from_rgb(0x26, 0x2B, 0x36);
/// Contour interactif v5 (M4) : >= 3:1 sur BG/PANEL/SURFACE/RAISED.
pub(crate) const BORDER_STRONG: Color32 = Color32::from_rgb(0x6B, 0x70, 0x78);
pub(crate) const TEXT: Color32 = Color32::from_rgb(0xED, 0xEF, 0xF5);
pub(crate) const SECONDARY: Color32 = Color32::from_rgb(0xA9, 0xB3, 0xC7);
pub(crate) const ACCENT: Color32 = Color32::from_rgb(0x55, 0x63, 0xC8);
pub(crate) const ACCENT_TEXT: Color32 = Color32::from_rgb(0x9A, 0xA6, 0xFF);
pub(crate) const GREEN: Color32 = Color32::from_rgb(0x4C, 0xC3, 0x8A);
pub(crate) const GREEN_TEXT: Color32 = Color32::from_rgb(0x5B, 0xD6, 0x9B);
pub(crate) const RED: Color32 = Color32::from_rgb(0xE0, 0x5A, 0x5A);
pub(crate) const RED_TEXT: Color32 = Color32::from_rgb(0xFF, 0x9D, 0x9D);
pub(crate) const RED_SOLID: Color32 = Color32::from_rgb(0xC9, 0x3A, 0x3A);
pub(crate) const AMBER: Color32 = Color32::from_rgb(0xE8, 0xB3, 0x4C);
pub(crate) const AMBER_TEXT: Color32 = Color32::from_rgb(0xF0, 0xC0, 0x5A);
pub(crate) const VIOLET: Color32 = Color32::from_rgb(0xA3, 0x7D, 0xE8);
pub(crate) const VIOLET_TEXT: Color32 = Color32::from_rgb(0xC4, 0xA8, 0xF5);
pub(crate) const ON_ACCENT: Color32 = Color32::WHITE;
/// Liseré de survol de carte (S15) : blend(ACCENT, ACCENT_TEXT, 0,35),
/// contraste >= 3:1 sur PANEL/SURFACE/RAISED à pleine opacité (ACCENT seul
/// tombe à 2,99 sur RAISED). Le survol échec garde RED.
pub(crate) const CARD_HOVER: Color32 = Color32::from_rgb(0x6D, 0x7A, 0xDB);
/// Pouce scrollbar (S9/M4) : egui 0.32 peint le handle avec
/// `widgets.<état>.fg_stroke.color` (TEXT) atténué par
/// `gamma_multiply(handle_opacity)` sur fond transparent (track
/// invisible). Le facteur de blend au repos donne SCROLL_THUMB
/// effectif sur la piste BG ; >= 3:1 sur BG/PANEL/SURFACE/RAISED
/// (prouvé par `contraste_scrollbar`).
pub(crate) const SCROLL_THUMB_BLEND: f32 = 0.5;
/// Couleur effective de référence du pouce au repos sur piste BG
/// (egui la dérive de fg_stroke x SCROLL_THUMB_BLEND ; prouvée par test).
#[allow(dead_code)]
pub(crate) const SCROLL_THUMB: Color32 = Color32::from_rgb(0x7E, 0x80, 0x85);

pub(crate) const SIZE_TITLE: f32 = 20.0;
pub(crate) const SIZE_SECTION: f32 = 16.0;
pub(crate) const SIZE_CARD_TITLE: f32 = 14.0;
pub(crate) const SIZE_BODY: f32 = 13.0;
pub(crate) const SIZE_SECONDARY: f32 = 13.0;
pub(crate) const SIZE_META: f32 = 12.0;
pub(crate) const SIZE_MONO: f32 = 12.0;

pub(crate) const SP_4: f32 = 4.0;
pub(crate) const SP_8: f32 = 8.0;
pub(crate) const SP_12: f32 = 12.0;
pub(crate) const SP_16: f32 = 16.0;
/// Espacement des rangées de boutons (S12) : 8 px entre cibles.
pub(crate) const BTN_GAP: f32 = 8.0;
pub(crate) const CARD_PADDING: f32 = 16.0;
pub(crate) const RADIUS_CARD: f32 = 8.0;
pub(crate) const RADIUS_CONTROL: f32 = 6.0;
pub(crate) const RADIUS_INPUT: f32 = 12.0;
pub(crate) const RADIUS_BUBBLE: f32 = 12.0;
pub(crate) const RADIUS_PILL: f32 = 999.0;

/// Teinte désaturée de la bulle utilisateur (N7) : blend(SURFACE, ACCENT, 0,15).
pub(crate) const BUBBLE_TINT: f32 = 0.15;

/// Largeur de la barre de défilement (S9).
pub(crate) const SCROLL_BAR_W: f32 = 11.0;

/// Tokens de géométrie (N6) : toute dimension de layout vit ici.
/// Les littéraux restants hors theme.rs sont structurels (0.0/1.0/2.0,
/// compteurs/multiplicateurs) ou internes aux glyphes dessinés
/// (coordonnées de `draw_icon` et de la coche de tâche, traits <= 2).
/// Fenêtre : taille par défaut et minimale (preuves 1240x760/820x520).
pub(crate) const WIN_W: f32 = 1240.0;
pub(crate) const WIN_H: f32 = 760.0;
pub(crate) const WIN_MIN_W: f32 = 820.0;
pub(crate) const WIN_MIN_H: f32 = 520.0;
/// Icône de badge (carré de dessin et réserve de `badge_size`).
pub(crate) const ICON_SIZE: f32 = 11.0;
/// Coche de tâche (carré d'allocation ; rayons dérivés).
pub(crate) const CHECK_SIZE: f32 = 16.0;
/// Chrome horizontal d'un badge pilule, mesuré : marges 2xSP_8 +
/// icône + espacement SP_4 + contour 2x1 (slots S3).
pub(crate) const BADGE_CHROME_W: f32 = 2.0 * SP_8 + ICON_SIZE + SP_4 + 2.0;
/// Diamètre de l'avatar d'une bulle de chat.
pub(crate) const AVATAR_SIZE: f32 = 28.0;
/// Teinte du fond avatar Eve : blend(SURFACE, ACCENT, 0,25).
pub(crate) const AVATAR_TINT: f32 = 0.25;
/// Contour du Frame d'une bulle et teinte de son trait.
pub(crate) const BUBBLE_STROKE_W: f32 = 1.0;
pub(crate) const BUBBLE_STROKE_BLEND: f32 = 0.45;
/// Emprise horizontale du Frame hors contenu : marges 2xSP_12 +
/// contour 2xBUBBLE_STROKE_W.
pub(crate) const BUBBLE_PAD_X: f32 = 2.0 * SP_12 + 2.0 * BUBBLE_STROKE_W;
/// Chrome horizontal d'une rangée de bulle hors Frame : marge SP_4,
/// avatar, espacement SP_8 (le plafond vaut pour la rangée entière).
pub(crate) const BUBBLE_CHROME_W: f32 = SP_4 + AVATAR_SIZE + SP_8;
/// Plafond de largeur d'une rangée de bulle (S8) et largeur de
/// contenu minimale d'une bulle.
pub(crate) const BUBBLE_MAX_FRAC: f32 = 0.75;
pub(crate) const BUBBLE_CONTENT_MIN_W: f32 = 24.0;
/// Rangée de saisie (round 2) : la réserve du bouton Envoyer est
/// mesurée au rendu (`ui_chat::send_button_width`), plus le chrome
/// du cadre hors largeur demandée au TextEdit : marges internes du
/// TextEdit (Margin::symmetric(4, 2) egui, somme 8) + contour du
/// cadre au focus (2 x focus_stroke 2 px). Retrait interne du
/// TextEdit : marges du cadre (2xSP_12).
pub(crate) const INPUT_FRAME_EXTRA_W: f32 = 8.0 + 4.0;
pub(crate) const INPUT_TEXT_INSET_W: f32 = 2.0 * SP_12;
/// Fondu haut du chat (S9) : hauteur de la bande et alpha maximal.
pub(crate) const CHAT_FADE_H: f32 = 28.0;
pub(crate) const CHAT_FADE_ALPHA: u8 = 235;
/// Pulsation des badges « en cours » : base + amplitude * sin(freq*t),
/// bornée [0,1, 1,0] (figée en reduced-motion).
pub(crate) const PULSE_BASE: f32 = 0.55;
pub(crate) const PULSE_AMP: f32 = 0.45;
pub(crate) const PULSE_FREQ: f32 = 4.0;

/// Bornes de layout T04 (M3/S3, spec ui-v5) : panneau latéral borné,
/// chat garanti, slots anti-décalage de la barre supérieure.
pub(crate) const PANEL_MIN_W: f32 = 320.0;
pub(crate) const PANEL_MAX_W: f32 = 560.0;
pub(crate) const PANEL_DEFAULT_W: f32 = 450.0;
/// Hauteur minimale du défilement chat (au moins 2 bulles à 820x520).
pub(crate) const CHAT_MIN_H: f32 = 160.0;
/// Hauteur réservée au chat dans le budget des deux défilements
/// centraux (commandes + chat) : voir `ui_logic::layout_heights`.
pub(crate) const CHAT_RESERVE_H: f32 = CHAT_MIN_H;
/// Chrome entre le défilement commandes et le défilement chat :
/// espacements + SP_8 + en-tête (mesuré, item_spacing inclus).
pub(crate) const CHAT_HEADER_RESERVE_H: f32 = 56.0;
/// Chrome sous le défilement chat : espacements + SP_8 + rangée de
/// saisie (TextEdit 3 lignes + marges, cf. `ui_chat::input_row`).
pub(crate) const CHAT_INPUT_RESERVE_H: f32 = 104.0;
/// Ligne d'erreur chat éventuelle entre en-tête et défilement :
/// chrome mesuré 23 px (label 15 + espacement 8), réserve 25.
pub(crate) const CHAT_ERROR_RESERVE_H: f32 = 25.0;
/// Plancher nominal des commandes (tenu dès que le budget le permet).
pub(crate) const CMDS_MIN_H: f32 = 120.0;
/// Plancher absolu des commandes quand le chat doit gagner (budget serré).
pub(crate) const CMDS_FLOOR_H: f32 = 48.0;
/// Hauteur minimale garantie aux tâches sous les agents.
pub(crate) const TASKS_MIN_H: f32 = 120.0;
/// Chrome entre agents et tâches : espacements + SP_16 + en-tête.
pub(crate) const TASKS_CHROME_H: f32 = 56.0;
/// Plancher absolu des agents quand les tâches doivent gagner.
pub(crate) const AGENTS_FLOOR_H: f32 = 64.0;
/// Slots barre supérieure (S3) : largeur réservée par badge,
/// dimensionnée sur le libellé réel le plus long de chaque famille,
/// mesuré en strong SIZE_META (job de `widgets::draw_badge`) +
/// chrome pilule mesuré 33 px (marges 16 + icône 11 + espacement 4
/// plus contour 2), arrondi au supérieur + marge 4 px. Mesures :
/// présence « Données anciennes · il y a 59 min » 172,59 -> 210 ;
/// chat « Chat · reconnexion… » 109,56 -> 148 ;
/// exécuteur « Exécuteur détenu par une autre instance » 210,34
/// -> 248. Test : `ui_logic::tests::slots_badges_couvre_les_bascules`.
pub(crate) const SLOT_PRESENCE_W: f32 = 210.0;
pub(crate) const SLOT_CHAT_W: f32 = 148.0;
pub(crate) const SLOT_EXEC_W: f32 = 248.0;
/// Bouton exécuteur (S11) : « Désactiver l'exécuteur » mesuré 154 + 4.
pub(crate) const SLOT_TOGGLE_W: f32 = 158.0;
/// En-tête Chat (titre + compteur libellé « 999 messages » mesuré
/// 133,19 + 4) et indicateur « Eve écrit… » (62,31 + 4).
pub(crate) const SLOT_CHAT_HEADER_W: f32 = 138.0;
pub(crate) const SLOT_TYPING_W: f32 = 67.0;

/// Jauges système (T10 F1) : piste BG cernée BORDER_STRONG (>= 3:1
/// sur SURFACE, prouvé par `contraste_non_textuel_complet`), remplissages
/// ACCENT_TEXT/AMBER/RED (>= 3:1 vs piste et carte — ACCENT brut tombe
/// sous 3:1 sur RAISED, d'où ACCENT_TEXT). Sparkline : hauteur 28 px
/// (spec F1), trait 1,5 px ACCENT_TEXT, échelle fixe 0..100.
pub(crate) const GAUGE_H: f32 = 10.0;
pub(crate) const GAUGE_MINI_H: f32 = 6.0;
pub(crate) const GAUGE_RADIUS: f32 = 3.0;
pub(crate) const GAUGE_TRACK: Color32 = BG;
pub(crate) const GAUGE_FILL_ACCENT: Color32 = ACCENT_TEXT;
pub(crate) const GAUGE_FILL_AMBER: Color32 = AMBER;
pub(crate) const GAUGE_FILL_RED: Color32 = RED;
pub(crate) const SPARK_H: f32 = 28.0;
pub(crate) const SPARK_STROKE_W: f32 = 1.5;
pub(crate) const SPARK_PAD: f32 = 2.0;

/// Horizon d'expiration d'une commande en attente, aligné sur
/// `COMMAND_EXPIRY` de l'exécuteur (600 s).
pub(crate) const CMD_EXPIRY_SECS: i64 = 600;

/// Durée des transitions d'interface (survols, dépliages) : 180 ms.
pub(crate) const ANIM_TIME: f32 = 0.18;

/// Barre d'activité indéterminée (T05 M5) : hauteur de la piste,
/// fraction de largeur du segment traversant (jamais un pourcentage
/// de progression) et pulsation figée en reduced-motion (spec ui-v5).
pub(crate) const ACTIVITY_BAR_H: f32 = 3.0;
pub(crate) const ACTIVITY_SEG_FRAC: f32 = 0.28;
/// Vitesse de traversée du segment d'activité (px/s).
pub(crate) const ACTIVITY_SPEED: f32 = 90.0;
pub(crate) const PULSE_STATIC: f32 = 0.85;

pub(crate) fn blend(base: Color32, over: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
    Color32::from_rgb(
        mix(base.r(), over.r()),
        mix(base.g(), over.g()),
        mix(base.b(), over.b()),
    )
}

/// Ratio de contraste WCAG entre deux couleurs (couture de test AA).
#[cfg(test)]
pub(crate) fn contrast_ratio(a: Color32, b: Color32) -> f64 {
    fn luminance(c: Color32) -> f64 {
        let lin = |v: u8| {
            let s = v as f64 / 255.0;
            if s <= 0.04045 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
    }
    let (la, lb) = (luminance(a), luminance(b));
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BadgeIcon {
    Pulse,
    Check,
    Cross,
    Clock,
    Pause,
    Dot,
    Terminal,
    Info,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Badge {
    pub(crate) text: String,
    pub(crate) fg: Color32,
    pub(crate) bg: Color32,
    pub(crate) stroke: Color32,
    pub(crate) icon: BadgeIcon,
    pub(crate) solid: bool,
}

fn tinted(text: &str, base: Color32, fg: Color32, icon: BadgeIcon) -> Badge {
    Badge {
        text: text.to_string(),
        fg,
        bg: blend(SURFACE, base, 0.16),
        stroke: blend(BORDER, fg, 0.55),
        icon,
        solid: false,
    }
}

fn badge_accent(text: &str) -> Badge {
    tinted(text, ACCENT, ACCENT_TEXT, BadgeIcon::Pulse)
}
fn badge_green(text: &str) -> Badge {
    tinted(text, GREEN, GREEN_TEXT, BadgeIcon::Check)
}
fn badge_green_pulse(text: &str) -> Badge {
    tinted(text, GREEN, GREEN_TEXT, BadgeIcon::Pulse)
}
fn badge_info(text: &str) -> Badge {
    tinted(text, ACCENT, ACCENT_TEXT, BadgeIcon::Dot)
}

fn badge_red_solid(text: &str) -> Badge {
    Badge {
        text: text.to_string(),
        fg: ON_ACCENT,
        bg: RED_SOLID,
        stroke: RED_SOLID,
        icon: BadgeIcon::Cross,
        solid: true,
    }
}
fn badge_amber(text: &str, icon: BadgeIcon) -> Badge {
    tinted(text, AMBER, AMBER_TEXT, icon)
}
fn badge_violet(text: &str) -> Badge {
    tinted(text, VIOLET, VIOLET_TEXT, BadgeIcon::Pause)
}
fn badge_neutral(text: &str) -> Badge {
    Badge {
        text: text.to_string(),
        fg: SECONDARY,
        bg: RAISED,
        stroke: BORDER_STRONG,
        icon: BadgeIcon::Dot,
        solid: false,
    }
}
/// En attente : neutre, icône horloge (distincte de l'inconnu).
fn badge_pending(text: &str) -> Badge {
    Badge {
        icon: BadgeIcon::Clock,
        ..badge_neutral(text)
    }
}
/// Badge « info » des notes d'exécution : neutre, icône info
/// (l'horloge reste réservée à l'attente et à l'expiration).
pub(crate) fn badge_exec_info() -> Badge {
    Badge {
        text: "info".to_string(),
        icon: BadgeIcon::Info,
        ..badge_neutral("info")
    }
}
/// Badge « SSH » : identité d'une session SSH (icône terminal).
pub(crate) fn badge_ssh() -> Badge {
    Badge {
        text: "SSH".to_string(),
        fg: ACCENT_TEXT,
        bg: RAISED,
        stroke: BORDER_STRONG,
        icon: BadgeIcon::Terminal,
        solid: false,
    }
}

/// Mapping statut d'agent -> badge (testé).
pub(crate) fn agent_badge(status: &AgentStatus) -> Badge {
    match status {
        AgentStatus::Running => badge_accent(status.label()),
        AgentStatus::Done => badge_green(status.label()),
        AgentStatus::Failed => badge_red_solid(status.label()),
        AgentStatus::Blocked => badge_violet(status.label()),
        AgentStatus::Unknown(_) => badge_neutral(status.label()),
    }
}

/// Mapping état de commande -> badge (testé). `age_secs` = ancienneté
/// depuis `ts` ; une commande en attente de plus de CMD_EXPIRY_SECS
/// est expirée (ambre, horloge), alignée sur l'exécuteur.
pub(crate) fn cmd_badge(state: &CmdState, age_secs: Option<i64>) -> Badge {
    match state {
        CmdState::Success => badge_green(&state.label()),
        CmdState::Failed(_) => badge_red_solid(&state.label()),
        CmdState::Running => badge_accent(&state.label()),
        CmdState::Pending => match age_secs {
            Some(age) if age > CMD_EXPIRY_SECS => badge_amber("expirée", BadgeIcon::Clock),
            _ => badge_pending(&state.label()),
        },
    }
}

/// Badge de présence : mapping pur depuis la décision `PresenceKind`
/// (logique dans ui_logic). Le rouge plein reste réservé aux échecs.
pub(crate) fn presence_badge(kind: &PresenceKind) -> Badge {
    match kind {
        PresenceKind::Online => badge_green_pulse("Eve en ligne"),
        PresenceKind::Offline => badge_amber("Eve hors ligne", BadgeIcon::Clock),
        PresenceKind::Pending => badge_info("Présence…"),
        PresenceKind::NoData => badge_neutral("Aucune donnée de statut"),
        PresenceKind::Stale(age) => {
            badge_amber(&format!("Données anciennes · {age}"), BadgeIcon::Clock)
        }
        PresenceKind::Unknown => badge_neutral("Présence inconnue"),
    }
}
/// Badge d'état d'une carte de voie (T15 15c) : occupée = accent
/// pulsé (même paire auditée que « en cours »), libre = neutre.
/// L'état reste porté par le texte, jamais la seule couleur.
pub(crate) fn lane_badge(occupied: bool) -> Badge {
    if occupied {
        badge_accent("en cours")
    } else {
        badge_neutral("libre")
    }
}

/// Badge d'une commande différée (CPU/mutex) : ambre horloge, même
/// paire auditée que l'expiration.
pub(crate) fn badge_deferred() -> Badge {
    badge_amber("différé", BadgeIcon::Clock)
}

/// Badge d'état de la connexion chat (barre supérieure).
pub(crate) fn chat_badge(connected: bool) -> Badge {
    if connected {
        badge_green("Chat connecté")
    } else {
        badge_amber("Chat · reconnexion…", BadgeIcon::Clock)
    }
}

/// Badge d'état de l'exécuteur intégré : mapping pur depuis `ExecKind`
/// (logique dans ui_logic). Un état choisi par l'utilisateur reste neutre.
pub(crate) fn executor_badge(kind: ExecKind, label: &str) -> Badge {
    match kind {
        ExecKind::Ready => badge_green(label),
        ExecKind::Running => badge_accent(label),
        ExecKind::Paused => badge_violet(label),
        ExecKind::Neutral => badge_neutral(label),
    }
}
/// Anneau de focus v5 (S1) : 2 px ACCENT_TEXT, distinct du survol 1 px.
pub(crate) fn focus_stroke() -> Stroke {
    Stroke::new(2.0_f32, ACCENT_TEXT)
}

/// Définitions de polices avec DejaVu Sans en secours (S10) : les glyphes
/// absents des polices par défaut (☐, →, ✓…) sont rendus sans altérer le
/// texte. Fonction pure (testable) ; l'enregistrement vit dans apply_style.
pub(crate) fn fallback_font_definitions() -> egui::FontDefinitions {
    let mut defs = egui::FontDefinitions::default();
    defs.font_data.insert(
        "DejaVuSans".to_owned(),
        egui::FontData::from_static(include_bytes!("../assets/fonts/DejaVuSans.ttf")).into(),
    );
    for family in [FontFamily::Proportional, FontFamily::Monospace] {
        defs.families
            .entry(family)
            .or_default()
            .push("DejaVuSans".to_owned());
    }
    defs
}

/// Style global egui v5 : visuels, espacements 4/8, transitions 180 ms.
pub(crate) fn apply_style(ctx: &egui::Context) {
    // Police de secours dès le démarrage (S10) : aucun tofu de première frame.
    ctx.set_fonts(fallback_font_definitions());
    let mut style = (*ctx.style()).clone();
    style.animation_time = ANIM_TIME;
    style.spacing.item_spacing = egui::vec2(SP_8, SP_8);
    style.spacing.button_padding = egui::vec2(SP_12, SP_8);
    style.spacing.scroll.bar_width = SCROLL_BAR_W;
    // Pouce visible au repos (S9/M4) : même largeur qu'au survol,
    // opacité = facteur de blend SCROLL_THUMB_BLEND, piste
    // transparente (le pouce se lit sur la surface adjacente).
    // egui 0.32.3 containers/scroll_area.rs : handle =
    // widgets.<état>.fg_stroke.color (foreground_color) x opacité.
    style.spacing.scroll.floating_width = SCROLL_BAR_W;
    style.spacing.scroll.foreground_color = true;
    style.spacing.scroll.dormant_handle_opacity = SCROLL_THUMB_BLEND;
    style.spacing.scroll.active_handle_opacity = 0.75;
    style.spacing.scroll.interact_handle_opacity = 1.0;
    style.spacing.scroll.dormant_background_opacity = 0.0;
    style.spacing.scroll.active_background_opacity = 0.0;
    style.spacing.scroll.interact_background_opacity = 0.0;
    let v = &mut style.visuals;
    v.dark_mode = true;
    v.override_text_color = Some(TEXT);
    v.panel_fill = PANEL;
    v.window_fill = PANEL;
    v.extreme_bg_color = BG;
    v.faint_bg_color = SURFACE;
    v.window_stroke = Stroke::new(1.0_f32, BORDER);
    v.window_corner_radius = CornerRadius::same(RADIUS_CARD as u8);
    v.menu_corner_radius = CornerRadius::same(RADIUS_CARD as u8);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = SURFACE;
    w.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    w.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    w.noninteractive.corner_radius = CornerRadius::same(RADIUS_CONTROL as u8);
    w.inactive.bg_fill = RAISED;
    w.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    w.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER_STRONG);
    w.inactive.corner_radius = CornerRadius::same(RADIUS_CONTROL as u8);
    w.hovered.bg_fill = blend(RAISED, TEXT, 0.06);
    w.hovered.fg_stroke = Stroke::new(1.0_f32, TEXT);
    w.hovered.bg_stroke = Stroke::new(1.0_f32, ACCENT_TEXT);
    w.hovered.corner_radius = CornerRadius::same(RADIUS_CONTROL as u8);
    w.active.bg_fill = blend(RAISED, ACCENT, 0.22);
    w.active.fg_stroke = Stroke::new(1.0_f32, TEXT);
    w.active.bg_stroke = Stroke::new(1.0_f32, ACCENT_TEXT);
    w.active.corner_radius = CornerRadius::same(RADIUS_CONTROL as u8);
    w.open.bg_fill = RAISED;
    w.open.fg_stroke = Stroke::new(1.0_f32, TEXT);
    w.open.bg_stroke = Stroke::new(1.0_f32, BORDER_STRONG);
    w.open.corner_radius = CornerRadius::same(RADIUS_CONTROL as u8);
    v.selection.bg_fill = blend(SURFACE, ACCENT, 0.45);
    v.selection.stroke = Stroke::new(1.0_f32, TEXT);
    // État désactivé stylé explicitement (SECONDARY sur RAISED pour
    // Envoyer) : aucune atténuation egui, la paire effective tient
    // 4,5:1 en interne malgré l'exemption SC 1.4.3 (S15).
    v.disabled_alpha = 1.0;
    v.hyperlink_color = ACCENT_TEXT;
    v.warn_fg_color = AMBER_TEXT;
    v.error_fg_color = RED_TEXT;
    style.text_styles.insert(
        egui::TextStyle::Heading,
        egui::FontId::new(SIZE_TITLE, egui::FontFamily::Proportional),
    );
    style.text_styles.insert(
        egui::TextStyle::Body,
        egui::FontId::new(SIZE_BODY, egui::FontFamily::Proportional),
    );
    style.text_styles.insert(
        egui::TextStyle::Button,
        egui::FontId::new(SIZE_BODY, egui::FontFamily::Proportional),
    );
    style.text_styles.insert(
        egui::TextStyle::Monospace,
        egui::FontId::new(SIZE_MONO, egui::FontFamily::Monospace),
    );
    style.text_styles.insert(
        egui::TextStyle::Small,
        egui::FontId::new(SIZE_META, egui::FontFamily::Proportional),
    );
    ctx.set_style(style);
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contraste_noir_blanc_vaut_21() {
        let r = contrast_ratio(Color32::BLACK, Color32::WHITE);
        assert!((r - 21.0).abs() < 0.1, "ratio noir/blanc = {r}");
        assert!((contrast_ratio(ACCENT, ACCENT) - 1.0).abs() < 0.001);
    }

    #[test]
    fn contraste_texte_principal_aa_sur_chaque_fond() {
        for fond in [BG, PANEL, SURFACE, RAISED] {
            let t = contrast_ratio(TEXT, fond);
            assert!(t >= 4.5, "TEXT sur {fond:?} = {t:.2}");
            let s = contrast_ratio(SECONDARY, fond);
            assert!(s >= 4.5, "SECONDARY sur {fond:?} = {s:.2}");
        }
    }

    #[test]
    fn contraste_audit_complet_aa() {
        // Paires texte/fond énumérées depuis les constructeurs et le
        // style réels (S15) : badges, états de widgets, surfaces.
        let ctx = egui::Context::default();
        apply_style(&ctx);
        let style = ctx.style();
        let w = &style.visuals.widgets;
        let bulle = blend(SURFACE, ACCENT, BUBBLE_TINT);
        let avatar_eve = blend(SURFACE, ACCENT, AVATAR_TINT);
        let mut paires: Vec<(String, Color32, Color32)> = Vec::new();
        for b in toutes_badges() {
            paires.push((format!("badge {:?}", b.text), b.fg, b.bg));
        }
        for (nom, etat) in [
            ("non interactif", &w.noninteractive),
            ("inactif", &w.inactive),
            ("survol", &w.hovered),
            ("actif", &w.active),
            ("ouvert", &w.open),
        ] {
            paires.push((
                format!("texte widget {nom}"),
                etat.fg_stroke.color,
                etat.bg_fill,
            ));
        }
        for fond in [BG, PANEL, SURFACE, RAISED] {
            for (nom, fg) in [
                ("texte", TEXT),
                ("secondaire", SECONDARY),
                ("accent", ACCENT_TEXT),
                ("rouge", RED_TEXT),
                ("vert", GREEN_TEXT),
                ("ambre", AMBER_TEXT),
                ("violet", VIOLET_TEXT),
            ] {
                paires.push((format!("{nom} sur {fond:?}"), fg, fond));
            }
        }
        paires.push(("texte sur bulle utilisateur".into(), TEXT, bulle));
        paires.push(("secondaire sur bulle utilisateur".into(), SECONDARY, bulle));
        paires.push(("rouge sur bulle utilisateur".into(), RED_TEXT, bulle));
        paires.push(("accent sur avatar Eve".into(), ACCENT_TEXT, avatar_eve));
        paires.push(("blanc sur accent".into(), ON_ACCENT, ACCENT));
        paires.push(("blanc sur rouge plein".into(), ON_ACCENT, RED_SOLID));
        paires.push((
            "texte sur sélection".into(),
            TEXT,
            style.visuals.selection.bg_fill,
        ));
        paires.push((
            "lien sur PANEL".into(),
            style.visuals.hyperlink_color,
            PANEL,
        ));
        paires.push((
            "alerte sur PANEL".into(),
            style.visuals.warn_fg_color,
            PANEL,
        ));
        paires.push((
            "erreur sur PANEL".into(),
            style.visuals.error_fg_color,
            PANEL,
        ));
        // Indice du champ de chat (« Écris à Eve… », ui_chat) : egui rend
        // le hint en `visuals.weak_text_color()` (TextEdit), composé sur
        // le fond SURFACE du Frame (TextEdit sans cadre). Paire EFFECTIVE
        // dérivée du style réel, comme le code la produit : composition
        // prémultipliée de la couleur faible sur SURFACE.
        let faible = style.visuals.weak_text_color();
        let a = faible.a() as f32 / 255.0;
        let compose = |fg: u8, fond: u8| (fg as f32 + fond as f32 * (1.0 - a)).round() as u8;
        let hint = Color32::from_rgb(
            compose(faible.r(), SURFACE.r()),
            compose(faible.g(), SURFACE.g()),
            compose(faible.b(), SURFACE.b()),
        );
        paires.push(("indice champ de chat sur SURFACE".into(), hint, SURFACE));
        for (nom, fg, bg) in &paires {
            let r = contrast_ratio(*fg, *bg);
            assert!(r >= 4.5, "{nom} = {r:.2} (< 4,5)");
        }
    }

    #[test]
    fn tokens_geometrie_valeurs() {
        // N6 : valeurs des tokens (rendu constant prouvé par la suite
        // et les captures ; aucun littéral remplacé ne change de valeur).
        assert_eq!(AVATAR_SIZE, 28.0);
        assert_eq!(ICON_SIZE, 11.0);
        assert_eq!(CHECK_SIZE, 16.0);
        assert_eq!(INPUT_FRAME_EXTRA_W, 12.0);
        assert_eq!(INPUT_TEXT_INSET_W, 24.0);
        assert_eq!(BUBBLE_CHROME_W, SP_4 + AVATAR_SIZE + SP_8);
        assert_eq!(BUBBLE_PAD_X, 2.0 * SP_12 + 2.0 * BUBBLE_STROKE_W);
        assert_eq!(BADGE_CHROME_W, 33.0);
        assert_eq!(ACTIVITY_SEG_FRAC, 0.28);
        assert_eq!(SCROLL_THUMB, blend(BG, TEXT, SCROLL_THUMB_BLEND));
        let r = contrast_ratio(SCROLL_THUMB, BG);
        assert!(r >= 3.0, "SCROLL_THUMB sur BG = {r:.2}");
        assert_eq!(CARD_HOVER, blend(ACCENT, ACCENT_TEXT, 0.35));
    }

    #[test]
    fn contraste_segment_activite_non_texte() {
        // Segment ACCENT_TEXT sur piste BG, posé sur carte SURFACE/RAISED.
        for fond in [BG, SURFACE, RAISED] {
            let r = contrast_ratio(ACCENT_TEXT, fond);
            assert!(r >= 3.0, "segment sur {fond:?} = {r:.2} (< 3:1)");
        }
    }

    #[test]
    fn badges_agents_mapping() {
        let b = agent_badge(&AgentStatus::Running);
        assert_eq!(b.icon, BadgeIcon::Pulse);
        assert_eq!(b.fg, ACCENT_TEXT);
        let b = agent_badge(&AgentStatus::Done);
        assert_eq!(b.icon, BadgeIcon::Check);
        assert_eq!(b.fg, GREEN_TEXT);
        let b = agent_badge(&AgentStatus::Failed);
        assert_eq!(b.icon, BadgeIcon::Cross);
        assert!(b.solid);
        assert_eq!(b.bg, RED_SOLID);
        assert_eq!(b.fg, ON_ACCENT);
        let b = agent_badge(&AgentStatus::Blocked);
        assert_eq!(b.icon, BadgeIcon::Pause);
        assert_eq!(b.fg, VIOLET_TEXT);
        let b = agent_badge(&AgentStatus::Unknown("bizarre".into()));
        assert_eq!(b.icon, BadgeIcon::Dot);
        assert_eq!(b.fg, SECONDARY);
        assert_eq!(b.text, "bizarre");
    }

    #[test]
    fn badges_commandes_mapping_et_expiration() {
        assert_eq!(cmd_badge(&CmdState::Success, None).icon, BadgeIcon::Check);
        let b = cmd_badge(&CmdState::Failed(3), None);
        assert_eq!(b.icon, BadgeIcon::Cross);
        assert!(b.solid);
        assert_eq!(b.text, "Échec · code 3");
        assert_eq!(
            cmd_badge(&CmdState::Running, Some(5)).icon,
            BadgeIcon::Pulse
        );
        // En attente non expirée : neutre horloge (spec), pas un point.
        let b = cmd_badge(&CmdState::Pending, Some(30));
        assert_eq!(b.icon, BadgeIcon::Clock);
        assert_eq!(b.fg, SECONDARY);
        assert_eq!(b.text, "en attente");
        // À exactement 600 s : pas encore expirée (l'exécuteur expire > 600).
        assert_eq!(cmd_badge(&CmdState::Pending, Some(600)).text, "en attente");
        let b = cmd_badge(&CmdState::Pending, Some(601));
        assert_eq!(b.icon, BadgeIcon::Clock);
        assert_eq!(b.fg, AMBER_TEXT);
        assert_eq!(b.text, "expirée");
        assert_eq!(cmd_badge(&CmdState::Pending, None).text, "en attente");
    }
    #[test]
    fn libelle_echec_code() {
        assert_eq!(CmdState::Failed(1).label(), "Échec · code 1");
        assert_eq!(CmdState::Failed(3).label(), "Échec · code 3");
        let b = cmd_badge(&CmdState::Failed(1), None);
        assert_eq!(b.text, "Échec · code 1");
        assert_eq!(b.icon, BadgeIcon::Cross);
        assert!(b.solid);
        assert_eq!(b.bg, RED_SOLID);
    }
    #[test]
    fn badge_echec_timeout_124() {
        // 124 est le code du timeout dur de l'exécuteur : le badge
        // dit « timeout (124) » (la note d'exécution le dit déjà),
        // les autres codes restent « code N ».
        assert_eq!(CmdState::Failed(124).label(), "Échec · timeout (124)");
        let b = cmd_badge(&CmdState::Failed(124), None);
        assert_eq!(b.text, "Échec · timeout (124)");
        assert_eq!(b.icon, BadgeIcon::Cross);
        assert!(b.solid);
        assert_eq!(
            cmd_badge(&CmdState::Failed(123), None).text,
            "Échec · code 123"
        );
        assert_eq!(
            cmd_badge(&CmdState::Failed(125), None).text,
            "Échec · code 125"
        );
    }
    #[test]
    fn badges_presence_chat_executeur() {
        // Mapping pur : la décision vit dans ui_logic (presence_kind).
        let b = presence_badge(&PresenceKind::Online);
        assert_eq!(b.text, "Eve en ligne");
        assert_eq!(b.icon, BadgeIcon::Pulse);
        assert_eq!(
            presence_badge(&PresenceKind::Offline).text,
            "Eve hors ligne"
        );
        assert_eq!(presence_badge(&PresenceKind::Pending).text, "Présence…");
        // Sans données : neutre, jamais rouge plein (réservé aux échecs).
        let b = presence_badge(&PresenceKind::NoData);
        assert_eq!(b.text, "Aucune donnée de statut");
        assert!(!b.solid);
        assert_eq!(b.fg, SECONDARY);
        let b = presence_badge(&PresenceKind::Stale("il y a 3 min".to_string()));
        assert_eq!(b.text, "Données anciennes · il y a 3 min");
        assert_eq!(b.icon, BadgeIcon::Clock);
        assert_eq!(
            presence_badge(&PresenceKind::Unknown).text,
            "Présence inconnue"
        );
        assert_eq!(chat_badge(true).text, "Chat connecté");
        let b = chat_badge(false);
        assert_eq!(b.text, "Chat · reconnexion…");
        assert_eq!(b.icon, BadgeIcon::Clock);
        // Exécuteur désactivé = choix utilisateur : neutre, pas un échec.
        let b = executor_badge(ExecKind::Neutral, "Exécuteur désactivé");
        assert_eq!(b.fg, SECONDARY);
        assert!(!b.solid);
        assert_eq!(
            executor_badge(ExecKind::Ready, "Exécuteur actif").icon,
            BadgeIcon::Check
        );
        assert_eq!(
            executor_badge(ExecKind::Running, "Exécuteur en cours").icon,
            BadgeIcon::Pulse
        );
        assert_eq!(
            executor_badge(ExecKind::Paused, "Exécuteur pause").icon,
            BadgeIcon::Pause
        );
    }
    #[test]
    fn badge_ssh_terminal() {
        let b = badge_ssh();
        assert_eq!(b.text, "SSH");
        assert_eq!(b.icon, BadgeIcon::Terminal);
        assert_eq!(b.fg, ACCENT_TEXT);
        assert_eq!(b.bg, RAISED);
        // Le statut d'une session SSH réutilise le mapping agent :
        // un échec SSH est rouge plein, repérable immédiatement.
        let echec = agent_badge(&AgentStatus::Failed);
        assert!(echec.solid);
        assert_eq!(echec.icon, BadgeIcon::Cross);
    }

    #[test]
    fn contraste_bordure_forte_non_textuelle_aa() {
        for fond in [BG, PANEL, SURFACE, RAISED] {
            let r = contrast_ratio(BORDER_STRONG, fond);
            assert!(r >= 3.0, "BORDER_STRONG sur {fond:?} = {r:.2} (< 3)");
        }
    }

    #[test]
    fn contraste_bordures_badges_aa() {
        let badges = [
            agent_badge(&AgentStatus::Running),
            agent_badge(&AgentStatus::Done),
            agent_badge(&AgentStatus::Failed),
            cmd_badge(&CmdState::Pending, Some(601)),
            agent_badge(&AgentStatus::Blocked),
            agent_badge(&AgentStatus::Unknown("x".into())),
            badge_ssh(),
        ];
        for b in &badges {
            for fond in [SURFACE, RAISED] {
                let r = contrast_ratio(b.stroke, fond);
                assert!(
                    r >= 3.0,
                    "stroke badge {:?} sur {fond:?} = {r:.2} (< 3)",
                    b.text
                );
            }
        }
    }

    #[test]
    fn blanc_sur_accent_5563c8() {
        assert_eq!(ACCENT, Color32::from_rgb(0x55, 0x63, 0xC8));
        let r = contrast_ratio(ON_ACCENT, ACCENT);
        assert!(r >= 5.2, "blanc sur ACCENT = {r:.2} (< 5,2)");
    }

    #[test]
    fn echelle_typographique_entiere_meta_12() {
        assert_eq!(SIZE_META, 12.0);
        assert_eq!(SIZE_SECONDARY, 13.0);
        assert_eq!(SIZE_MONO, 12.0);
        for s in [
            SIZE_TITLE,
            SIZE_SECTION,
            SIZE_CARD_TITLE,
            SIZE_BODY,
            SIZE_SECONDARY,
            SIZE_META,
            SIZE_MONO,
        ] {
            assert_eq!(s.fract(), 0.0, "taille non entiere : {s}");
        }
    }

    #[test]
    fn focus_anneau_2px_accent() {
        let s = focus_stroke();
        assert_eq!(s.width, 2.0);
        assert_eq!(s.color, ACCENT_TEXT);
        for fond in [SURFACE, PANEL] {
            let r = contrast_ratio(ACCENT_TEXT, fond);
            assert!(r >= 3.0, "ACCENT_TEXT sur {fond:?} = {r:.2} (< 3)");
        }
    }

    #[test]
    fn badge_neutral_bordure_forte() {
        assert_eq!(badge_neutral("x").stroke, BORDER_STRONG);
        assert_eq!(badge_ssh().stroke, BORDER_STRONG);
    }

    #[test]
    fn scrollbar_largeur_11() {
        // S9 : barre de défilement de 11 px (token SCROLL_BAR_W).
        assert_eq!(SCROLL_BAR_W, 11.0);
        let ctx = egui::Context::default();
        apply_style(&ctx);
        let w = ctx.style().spacing.scroll.bar_width;
        assert_eq!(w, SCROLL_BAR_W, "bar_width = {w}");
    }

    #[test]
    fn police_secours_enregistree() {
        let defs = fallback_font_definitions();
        let dejavu = defs
            .font_data
            .get("DejaVuSans")
            .expect("DejaVuSans enregistree");
        assert!(!dejavu.font.is_empty(), "octets DejaVu vides");
        assert_eq!(&dejavu.font[0..4], &[0, 1, 0, 0], "magic TTF attendu");
        for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            let list = defs.families.get(&family).expect("famille presente");
            assert!(
                list.iter().any(|n| n == "DejaVuSans"),
                "fallback absent de {family:?}"
            );
            assert_eq!(
                list.last().map(String::as_str),
                Some("DejaVuSans"),
                "DejaVu doit etre le dernier recours de {family:?}"
            );
        }
    }

    #[test]
    fn contraste_bulle_utilisateur_desaturee() {
        assert_eq!(BUBBLE_TINT, 0.15);
        let bulle = blend(SURFACE, ACCENT, BUBBLE_TINT);
        let t = contrast_ratio(TEXT, bulle);
        assert!(t >= 4.5, "TEXT sur bulle utilisateur = {t:.2}");
        let s = contrast_ratio(SECONDARY, bulle);
        assert!(s >= 4.5, "SECONDARY sur bulle utilisateur = {s:.2}");
        let r = contrast_ratio(RED_TEXT, bulle);
        assert!(r >= 4.5, "RED_TEXT sur bulle utilisateur = {r:.2}");
    }

    #[test]
    fn btn_gap_8px() {
        // S12 : espacement des rangees de boutons (token BTN_GAP).
        assert_eq!(BTN_GAP, 8.0);
    }

    /// Toutes les badges constructibles par les mappings publics :
    /// source unique des paires de contraste (aucun tableau copié) ;
    /// constructeurs directs (badge_ssh, badge_exec_info) inclus.
    fn toutes_badges() -> Vec<Badge> {
        vec![
            agent_badge(&AgentStatus::Running),
            agent_badge(&AgentStatus::Done),
            agent_badge(&AgentStatus::Failed),
            agent_badge(&AgentStatus::Blocked),
            agent_badge(&AgentStatus::Unknown("inconnu".into())),
            cmd_badge(&CmdState::Success, None),
            cmd_badge(&CmdState::Failed(3), None),
            cmd_badge(&CmdState::Running, Some(5)),
            cmd_badge(&CmdState::Pending, Some(30)),
            cmd_badge(&CmdState::Pending, Some(601)),
            presence_badge(&PresenceKind::Online),
            presence_badge(&PresenceKind::Offline),
            presence_badge(&PresenceKind::Pending),
            presence_badge(&PresenceKind::NoData),
            presence_badge(&PresenceKind::Stale("il y a 3 min".into())),
            presence_badge(&PresenceKind::Unknown),
            chat_badge(true),
            chat_badge(false),
            executor_badge(ExecKind::Ready, "Exécuteur actif"),
            executor_badge(ExecKind::Running, "Exécuteur en cours"),
            executor_badge(ExecKind::Paused, "Exécuteur pause"),
            executor_badge(ExecKind::Neutral, "Exécuteur désactivé"),
            badge_ssh(),
            badge_exec_info(),
        ]
    }

    #[test]
    fn toutes_badges_couvre_les_constructeurs_directs() {
        // Garde d'énumération S15 : chaque constructeur direct
        // pub(crate) de badge doit figurer dans toutes_badges(),
        // sinon les audits de contraste le sautent en silence.
        let badges = toutes_badges();
        for attendu in [badge_exec_info(), badge_ssh()] {
            assert!(
                badges.iter().any(|b| b.text == attendu.text
                    && b.icon == attendu.icon
                    && b.fg == attendu.fg
                    && b.bg == attendu.bg
                    && b.stroke == attendu.stroke
                    && b.solid == attendu.solid),
                "badge {:?} absent de toutes_badges()",
                attendu.text
            );
        }
    }

    #[test]
    fn contraste_non_textuel_complet() {
        // SC 1.4.11 (>= 3:1) : tout élément requis pour identifier un
        // composant ou son état. Les séparateurs purement décoratifs
        // (BORDER : fenêtre, cartes au repos, insets, anneau avatar —
        // mesurés 1,04–1,33:1) ne portent ni état ni identification de
        // contrôle : exemptés par SC 1.4.11, listés ici pour audit.
        let ctx = egui::Context::default();
        apply_style(&ctx);
        let style = ctx.style();
        let w = &style.visuals.widgets;
        // Contours interactifs au repos / survol / actif / ouvert.
        let paires: &[(&str, Color32, Color32)] = &[
            (
                "bordure inactive vs remplissage",
                w.inactive.bg_stroke.color,
                w.inactive.bg_fill,
            ),
            (
                "bordure inactive vs carte",
                w.inactive.bg_stroke.color,
                SURFACE,
            ),
            (
                "bordure survol vs remplissage survol",
                w.hovered.bg_stroke.color,
                w.hovered.bg_fill,
            ),
            (
                "bordure actif vs remplissage actif",
                w.active.bg_stroke.color,
                w.active.bg_fill,
            ),
            (
                "bordure ouvert vs remplissage",
                w.open.bg_stroke.color,
                w.open.bg_fill,
            ),
            ("anneau focus vs BG", ACCENT_TEXT, BG),
            ("anneau focus vs RAISED", ACCENT_TEXT, RAISED),
            ("focus-within carte vs SURFACE", ACCENT_TEXT, SURFACE),
            ("focus-within échec vs RAISED", RED, RAISED),
            (
                "trait sélection vs fond sélection",
                style.visuals.selection.stroke.color,
                style.visuals.selection.bg_fill,
            ),
            ("segment activité vs piste", ACCENT_TEXT, BG),
            ("jauge accent vs piste", GAUGE_FILL_ACCENT, GAUGE_TRACK),
            ("jauge accent vs carte", GAUGE_FILL_ACCENT, SURFACE),
            ("jauge ambre vs piste", GAUGE_FILL_AMBER, GAUGE_TRACK),
            ("jauge ambre vs carte", GAUGE_FILL_AMBER, SURFACE),
            ("jauge rouge vs piste", GAUGE_FILL_RED, GAUGE_TRACK),
            ("jauge rouge vs carte", GAUGE_FILL_RED, SURFACE),
            ("contour piste jauge vs carte", BORDER_STRONG, SURFACE),
            ("sparkline vs piste", GAUGE_FILL_ACCENT, GAUGE_TRACK),
            ("coche tâche cercle vs SURFACE", GREEN, SURFACE),
            ("coche tâche cercle vs PANEL", GREEN, PANEL),
            ("glyphe coche vs cercle", BG, GREEN),
            ("cercle tâche à faire vs SURFACE", SECONDARY, SURFACE),
            ("cercle tâche à faire vs PANEL", SECONDARY, PANEL),
        ];
        for (nom, fg, bg) in paires {
            let r = contrast_ratio(*fg, *bg);
            assert!(r >= 3.0, "{nom} = {r:.2} (< 3:1)");
        }
        // Liseré de survol de carte (widgets::card) à pleine opacité :
        // identifie l'état survolé, >= 3:1 sur chaque fond adjacent
        // (BG inclus : les cartes reposent sur des panneaux BG).
        for fond in [BG, PANEL, SURFACE, RAISED] {
            let r = contrast_ratio(CARD_HOVER, fond);
            assert!(r >= 3.0, "liseré survol carte vs {fond:?} = {r:.2} (< 3:1)");
        }
        // Badges : contour et icône contre chaque fond réel + fond propre.
        for b in toutes_badges() {
            // Badge plein : contour == fond par design, la frontière
            // d'identification est le fond contre les surfaces (couvert
            // par contour vs fonds, contour == fond).
            let mut fonds = vec![BG, PANEL, SURFACE, RAISED];
            if !b.solid {
                fonds.push(b.bg);
            }
            for fond in fonds {
                let r = contrast_ratio(b.stroke, fond);
                assert!(
                    r >= 3.0,
                    "contour badge {:?} vs {fond:?} = {r:.2} (< 3:1)",
                    b.text
                );
            }
            let r = contrast_ratio(b.fg, b.bg);
            assert!(
                r >= 3.0,
                "icône badge {:?} vs fond = {r:.2} (< 3:1)",
                b.text
            );
        }
    }

    #[test]
    fn contraste_etat_desactive() {
        // SC 1.4.3 exempte le texte désactivé du 4,5:1 ; la barre
        // interne v5 le tient quand même (spec S15) : le bouton
        // Envoyer désactivé rend SECONDARY sur RAISED, atténué par
        // `disabled_alpha` d'egui (painter multiply_opacity). La paire
        // EFFECTIVE (après atténuation) doit tenir les seuils.
        let ctx = egui::Context::default();
        apply_style(&ctx);
        let alpha = ctx.style().visuals.disabled_alpha();
        let texte = blend(RAISED, SECONDARY, alpha);
        let r = contrast_ratio(texte, RAISED);
        assert!(
            r >= 4.5,
            "texte désactivé effectif (alpha {alpha}) = {r:.2} (< 4,5)"
        );
        let bordure = blend(RAISED, BORDER_STRONG, alpha);
        let r = contrast_ratio(bordure, RAISED);
        assert!(r >= 3.0, "bordure désactivée effective = {r:.2} (< 3:1)");
        let nominal = contrast_ratio(SECONDARY, RAISED);
        assert!(
            nominal >= 4.5,
            "SECONDARY sur RAISED nominal = {nominal:.2}"
        );
    }

    #[test]
    fn contraste_scrollbar() {
        // Paire réelle egui 0.32.3 (containers/scroll_area.rs, peinture
        // du handle) : handle = widgets.<état>.fg_stroke.color quand
        // ScrollStyle.foreground_color (défaut floating), atténué par
        // gamma_multiply(handle_opacity) ; piste = extreme_bg_color
        // atténué par background_opacity. Au repos : opacités
        // « dormant ». Le pouce au repos doit être visible (>= 3:1)
        // et aussi large qu'au survol (SCROLL_BAR_W).
        let ctx = egui::Context::default();
        apply_style(&ctx);
        let style = ctx.style();
        let scroll = &style.spacing.scroll;
        assert_eq!(
            scroll.floating_width, SCROLL_BAR_W,
            "largeur pouce au repos"
        );
        assert_eq!(scroll.bar_width, SCROLL_BAR_W);
        let piste = style.visuals.extreme_bg_color;
        let pouce = style.visuals.widgets.inactive.fg_stroke.color;
        for (nom, op) in [
            ("repos", scroll.dormant_handle_opacity),
            ("survol zone", scroll.active_handle_opacity),
            ("interaction", scroll.interact_handle_opacity),
        ] {
            let eff = blend(piste, pouce, op);
            let r = contrast_ratio(eff, piste);
            assert!(
                r >= 3.0,
                "pouce {nom} (opacité {op}) vs piste = {r:.2} (< 3:1)"
            );
            for fond in [PANEL, SURFACE, RAISED] {
                let eff = blend(fond, pouce, op);
                let r = contrast_ratio(eff, fond);
                assert!(r >= 3.0, "pouce {nom} vs {fond:?} = {r:.2} (< 3:1)");
            }
        }
    }

    #[test]
    fn conventions_badges_table() {
        // Table N1 (spec ui-v5) : textes exacts, rouge plein réservé
        // aux échecs, icône sémantique par état.
        assert_eq!(agent_badge(&AgentStatus::Running).text, "en cours");
        assert_eq!(agent_badge(&AgentStatus::Done).text, "terminé");
        assert_eq!(agent_badge(&AgentStatus::Failed).text, "échoué");
        assert_eq!(agent_badge(&AgentStatus::Blocked).text, "bloqué");
        assert_eq!(cmd_badge(&CmdState::Running, None).text, "en cours");
        assert_eq!(cmd_badge(&CmdState::Success, None).text, "succès");
        assert_eq!(cmd_badge(&CmdState::Failed(7), None).text, "Échec · code 7");
        assert_eq!(cmd_badge(&CmdState::Pending, Some(30)).text, "en attente");
        assert_eq!(cmd_badge(&CmdState::Pending, Some(601)).text, "expirée");
        assert_eq!(presence_badge(&PresenceKind::Online).text, "Eve en ligne");
        assert_eq!(
            presence_badge(&PresenceKind::Offline).text,
            "Eve hors ligne"
        );
        assert_eq!(chat_badge(true).text, "Chat connecté");
        assert_eq!(chat_badge(false).text, "Chat · reconnexion…");
        for b in toutes_badges() {
            if b.solid {
                assert!(
                    b.text == "échoué" || b.text.starts_with("Échec"),
                    "rouge plein hors échec : {:?}",
                    b.text
                );
                assert_eq!(b.icon, BadgeIcon::Cross);
            }
        }
        assert_eq!(agent_badge(&AgentStatus::Running).icon, BadgeIcon::Pulse);
        assert_eq!(agent_badge(&AgentStatus::Done).icon, BadgeIcon::Check);
        assert_eq!(agent_badge(&AgentStatus::Blocked).icon, BadgeIcon::Pause);
        assert_eq!(
            cmd_badge(&CmdState::Pending, Some(30)).icon,
            BadgeIcon::Clock
        );
        assert_eq!(badge_ssh().icon, BadgeIcon::Terminal);
    }

    #[test]
    fn badge_info_note_execution() {
        // Note d'exécution « info » : icône info neutre, pas l'horloge
        // (réservée à l'attente/expiration).
        let b = badge_exec_info();
        assert_eq!(b.text, "info");
        assert_eq!(b.icon, BadgeIcon::Info);
        assert_eq!(b.fg, SECONDARY);
        assert!(!b.solid);
    }

    #[test]
    fn blend_bornes() {
        assert_eq!(blend(SURFACE, ACCENT, 0.0), SURFACE);
        assert_eq!(blend(SURFACE, ACCENT, 1.0), ACCENT);
        assert_eq!(blend(SURFACE, ACCENT, 2.0), ACCENT);
    }
}
