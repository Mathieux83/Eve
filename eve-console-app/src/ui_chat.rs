//! Rendu du chat : bulles alignées, avatars, saisie (spec-ui-v4, ticket 04).
//! v5 (T07) : largeur au contenu mesurée, méta visible, fondu haut,
//! police de secours DejaVu, tokens longs coupés par le layout
//! (texte copiable brut), anneau de focus.

use chrono::{DateTime, Utc};
use egui::{
    Align, Color32, FontFamily, FontId, Frame, Layout, Margin, RichText, Stroke, TextEdit, Ui, Vec2,
};

use crate::data::ChatMsg;
use crate::theme::{
    blend, focus_stroke, ACCENT, ACCENT_TEXT, BORDER, BORDER_STRONG, BUBBLE_TINT, ON_ACCENT, PANEL,
    RADIUS_BUBBLE, RADIUS_CONTROL, RADIUS_INPUT, RAISED, RED_TEXT, SECONDARY, SIZE_BODY, SIZE_META,
    SIZE_SECONDARY, SP_12, SP_4, SP_8, SURFACE, TEXT,
};
use crate::ui_logic::{bubble_meta, bubble_width, BubbleSide, ChatAuthor};
use crate::widgets::focus_ring_for;

/// Job du corps d'une bulle : texte BRUT (copiable tel quel), coupure
/// par le layout seul (S14) : frontière de mot, puis ponctuation, puis
/// caractère en dernier recours pour les tokens plus larges que la
/// ligne (`break_anywhere = false`) — aucun caractère inséré, la
/// sélection recopie le texte source exact.
fn bubble_body_job(text: &str) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat::simple(FontId::new(SIZE_BODY, FontFamily::Proportional), TEXT),
    );
    job.wrap.break_anywhere = false;
    job
}

/// Job de l'en-tête nom : même RichText (strong) que le label rendu,
/// pour que la mesure de largeur soit celle du rendu.
fn bubble_name_job(ui: &Ui, name: &str) -> egui::text::LayoutJob {
    let widget_text = egui::WidgetText::from(
        RichText::new(name)
            .size(SIZE_SECONDARY)
            .strong()
            .color(TEXT),
    );
    let job = widget_text.into_layout_job(ui.style(), egui::FontSelection::Default, Align::Min);
    (*job).clone()
}

/// Fondu haut du chat (S9) : bandes translucides peintes sur le haut de la
/// zone visible quand le contenu défile sous le bord supérieur. Peint une
/// seule fois par frame, sur une couche de premier plan.
fn paint_top_fade(ui: &Ui) {
    let clip = ui.clip_rect();
    if !clip.is_finite() || clip.height() <= 0.0 {
        return;
    }
    let frame = ui.ctx().cumulative_frame_nr();
    let id = egui::Id::new("t07-chat-top-fade");
    let already = ui.ctx().data_mut(|d| {
        if d.get_temp::<u64>(id) == Some(frame) {
            true
        } else {
            d.insert_temp(id, frame);
            false
        }
    });
    if already {
        return;
    }
    let fade_h = crate::theme::CHAT_FADE_H.min(clip.height());
    let painter = ui.ctx().layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::new("t07-chat-top-fade-layer"),
    ));
    let bands = 14;
    for i in 0..bands {
        let t = i as f32 / bands as f32;
        let alpha = ((1.0 - t) * crate::theme::CHAT_FADE_ALPHA as f32) as u8;
        let y0 = clip.top() + fade_h * t;
        let y1 = clip.top() + fade_h * (i + 1) as f32 / bands as f32 + 1.0;
        let rect =
            egui::Rect::from_min_max(egui::pos2(clip.left(), y0), egui::pos2(clip.right(), y1));
        painter.rect_filled(
            rect,
            0.0,
            Color32::from_rgba_unmultiplied(PANEL.r(), PANEL.g(), PANEL.b(), alpha),
        );
    }
}

/// Vrai si du contenu défile au-dessus du bord supérieur visible : bulle
/// tranchée par le haut, ou bulle déjà entièrement au-dessus cette frame.
fn content_above(ui: &Ui, rect: egui::Rect) -> bool {
    let clip = ui.clip_rect();
    let frame = ui.ctx().cumulative_frame_nr();
    let id = egui::Id::new("t07-chat-above");
    let mut above = 0u32;
    ui.ctx().data_mut(|d| {
        let (f, c) = d.get_temp::<(u64, u32)>(id).unwrap_or((frame, 0));
        above = if f == frame { c } else { 0 };
        if rect.bottom() <= clip.top() + 0.5 {
            above += 1;
        }
        d.insert_temp(id, (frame, above));
    });
    above > 0 || rect.top() < clip.top() - 0.5
}

struct AuthorStyle {
    avatar_fill: Color32,
    avatar_fg: Color32,
    bubble_fill: Color32,
    bubble_stroke: Color32,
}

fn author_style(author: ChatAuthor) -> AuthorStyle {
    match author {
        // Agent : identité accent (le vert reste réservé aux statuts).
        ChatAuthor::Agent => AuthorStyle {
            avatar_fill: blend(SURFACE, ACCENT, crate::theme::AVATAR_TINT),
            avatar_fg: ACCENT_TEXT,
            bubble_fill: RAISED,
            bubble_stroke: BORDER,
        },
        ChatAuthor::User => AuthorStyle {
            avatar_fill: RAISED,
            avatar_fg: TEXT,
            bubble_fill: blend(SURFACE, ACCENT, BUBBLE_TINT),
            bubble_stroke: blend(BORDER, ACCENT, crate::theme::BUBBLE_STROKE_BLEND),
        },
    }
}

fn avatar(ui: &mut Ui, initial: char, style: &AuthorStyle) {
    let (rect, _) =
        ui.allocate_exact_size(Vec2::splat(crate::theme::AVATAR_SIZE), egui::Sense::hover());
    let p = ui.painter();
    p.circle_filled(
        rect.center(),
        crate::theme::AVATAR_SIZE / 2.0,
        style.avatar_fill,
    );
    p.circle_stroke(
        rect.center(),
        crate::theme::AVATAR_SIZE / 2.0,
        Stroke::new(1.0_f32, BORDER),
    );
    p.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        initial.to_string(),
        FontId::new(SIZE_SECONDARY, FontFamily::Proportional),
        style.avatar_fg,
    );
}

/// Une bulle de chat. Retourne true si « Renvoyer » est cliqué.
pub(crate) fn bubble(ui: &mut Ui, msg: &ChatMsg, now: DateTime<Utc>) -> bool {
    let author = ChatAuthor::of(msg.from_eve);
    let style = author_style(author);
    let panel_w = ui.available_width();
    let meta = msg.ts.map(|ts| bubble_meta(ts, now));
    let name_job = bubble_name_job(ui, &author.name());
    // Largeur au contenu (S8) : galley du texte brut (plus longue ligne),
    // en-tête nom + méta, et rangée d'échec le cas échéant.
    let measured = ui.fonts(|f| {
        let text_w = f.layout_job(bubble_body_job(&msg.text)).rect.width();
        let name_w = f.layout_job(name_job.clone()).rect.width();
        let meta_w = meta
            .as_ref()
            .map(|m| {
                f.layout_no_wrap(
                    m.clone(),
                    FontId::new(SIZE_META, FontFamily::Proportional),
                    TEXT,
                )
                .rect
                .width()
                    + SP_8
            })
            .unwrap_or(0.0);
        let failed_w = if msg.failed {
            f.layout_no_wrap(
                "Échec d'envoi".to_string(),
                FontId::new(SIZE_META, FontFamily::Proportional),
                TEXT,
            )
            .rect
            .width()
                + SP_8
                + f.layout_no_wrap(
                    "Renvoyer".to_string(),
                    FontId::new(SIZE_BODY, FontFamily::Proportional),
                    TEXT,
                )
                .rect
                .width()
                + 2.0 * SP_12
        } else {
            0.0
        };
        text_w.max(name_w + meta_w).max(failed_w)
    });
    let frame_w = bubble_width(measured, panel_w);
    let content_w = (frame_w - crate::theme::BUBBLE_PAD_X).max(crate::theme::BUBBLE_CONTENT_MIN_W);
    let mut resend = false;
    let layout = match author.side() {
        BubbleSide::Left => Layout::left_to_right(Align::Min),
        BubbleSide::Right => Layout::right_to_left(Align::Min),
    };
    ui.with_layout(layout, |ui| {
        ui.spacing_mut().item_spacing.x = SP_8;
        // Avatar décollé du bord du panneau (N7).
        ui.add_space(SP_4);
        avatar(ui, author.initial(), &style);
        let frame_resp = Frame::new()
            .fill(style.bubble_fill)
            .stroke(Stroke::new(
                crate::theme::BUBBLE_STROKE_W,
                style.bubble_stroke,
            ))
            .corner_radius(RADIUS_BUBBLE)
            .inner_margin(Margin::symmetric(SP_12 as i8, SP_8 as i8))
            .show(ui, |ui| {
                // Largeur fixée au contenu mesuré : le Frame ne doit plus
                // hériter de la pleine largeur du layout (S8).
                ui.set_width(content_w);
                ui.set_max_width(content_w);
                // Le Frame hérite du layout horizontal de with_layout :
                // sans vertical(), l'en-tête et le texte coulent sur une
                // seule ligne et débordent (constaté sur la capture v4).
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = SP_8;
                        ui.add(egui::Label::new(name_job.clone()));
                        // Méta toujours visible (S2) : heure + ancienneté.
                        if let Some(meta) = &meta {
                            ui.label(RichText::new(meta).size(SIZE_META).color(SECONDARY));
                        }
                    });
                    ui.add_space(SP_4);
                    // Corps : texte brut sélectionnable, coupure par le layout (S14).
                    ui.add(
                        egui::Label::new(bubble_body_job(&msg.text))
                            .selectable(true)
                            .wrap_mode(egui::TextWrapMode::Wrap),
                    );
                    if msg.pending {
                        ui.add_space(SP_4);
                        ui.label(RichText::new("envoi…").size(SIZE_META).color(SECONDARY));
                    }
                    if msg.failed {
                        ui.add_space(SP_4);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = SP_8;
                            ui.label(
                                RichText::new("Échec d'envoi")
                                    .size(SIZE_META)
                                    .color(RED_TEXT),
                            );
                            let resp = ui.button("Renvoyer").on_hover_text("Renvoyer ce message");
                            focus_ring_for(ui, &resp);
                            if resp.clicked() {
                                resend = true;
                            }
                        });
                    }
                });
            });
        if content_above(ui, frame_resp.response.rect) {
            paint_top_fade(ui);
        }
    });
    resend
}

/// Résultat de la rangée de saisie : envoi demandé, texte modifié,
/// réponse du champ (focus, clavier gérés par l'appelant), rect du
/// bouton Envoyer (couture de test 820 px).
pub(crate) struct InputOutcome {
    pub(crate) want_send: bool,
    pub(crate) changed: bool,
    pub(crate) response: egui::Response,
    /// Lu par les tests layout 820 px (couture de test).
    #[allow(dead_code)]
    pub(crate) button_rect: egui::Rect,
}

/// Largeur mesurée du bouton Envoyer au job du rendu (texte strong
/// + padding bouton du style), comme `widgets::badge_size`.
fn send_button_width(ui: &Ui) -> f32 {
    let wt = egui::WidgetText::from(RichText::new("Envoyer").strong());
    let job = wt.into_layout_job(ui.style(), egui::FontSelection::Default, Align::Min);
    let text_w = ui.fonts(|f| f.layout_job((*job).clone()).size().x);
    text_w + 2.0 * ui.spacing().button_padding.x
}

/// Placeholder du champ de chat (UTF-8, non-régression mojibake T15).
const CHAT_PLACEHOLDER: &str = "Écris à Eve… Entrée pour envoyer, Alt+Entrée nouvelle ligne";

/// Champ de saisie arrondi + bouton Envoyer (actif si texte non vide).
/// Round 2 (review Spec) : la rangée est bornée à la zone visible
/// (clip) et la réserve du bouton est mesurée. `available_width`
/// peut être gonflé par un contenu ScrollArea plus large que le
/// viewport (le max_rect parent s'élargit à l'allocation), ce qui
/// poussait le bouton hors fenêtre à 820 px ; le clip reste la
/// vérité visible, le TextEdit prend la largeur restante.
pub(crate) fn input_row(
    ui: &mut Ui,
    input: &mut String,
    input_id: egui::Id,
    focused: bool,
    send_enabled: bool,
) -> InputOutcome {
    let mut want_send = false;
    let mut outcome = None;
    let mut button_rect = egui::Rect::NOTHING;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = SP_8;
        let clip_w = (ui.clip_rect().right() - ui.cursor().min.x).max(0.0);
        let row_w = ui.available_width().min(clip_w);
        // Réserve mesurée : bouton + espacement + chrome du cadre
        // hors largeur demandée + marge 4 (convention slots T04).
        let reserve = send_button_width(ui) + SP_8 + crate::theme::INPUT_FRAME_EXTRA_W + 4.0;
        let input_w = (row_w - reserve).max(0.0);
        // Plancher 24 = largeur minimale interne du TextEdit (egui).
        let desired_w = (input_w - crate::theme::INPUT_TEXT_INSET_W).max(24.0);
        let frame = Frame::new()
            .fill(SURFACE)
            // Contour interactif au repos (M4) ; focus = anneau 2 px (S1).
            .stroke(if focused {
                focus_stroke()
            } else {
                Stroke::new(1.0_f32, BORDER_STRONG)
            })
            .corner_radius(RADIUS_INPUT)
            .inner_margin(Margin::symmetric(SP_12 as i8, SP_8 as i8));
        let response = frame
            .show(ui, |ui| {
                ui.add(
                    TextEdit::multiline(input)
                        .id(input_id)
                        .desired_width(desired_w)
                        .desired_rows(3)
                        .frame(false)
                        .hint_text(CHAT_PLACEHOLDER),
                )
            })
            .inner;
        let (fill, fg) = if send_enabled {
            (ACCENT, ON_ACCENT)
        } else {
            (RAISED, SECONDARY)
        };
        let button = egui::Button::new(RichText::new("Envoyer").strong().color(fg))
            .fill(fill)
            .corner_radius(RADIUS_CONTROL);
        let resp = ui
            .add_enabled(send_enabled, button)
            .on_hover_text("Envoyer le message (Entrée)");
        focus_ring_for(ui, &resp);
        button_rect = resp.rect;
        if resp.clicked() {
            want_send = true;
        }
        outcome = Some(response);
    });
    let response = outcome.expect("réponse du champ");
    InputOutcome {
        want_send,
        changed: response.changed(),
        response,
        button_rect,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholder_chat_utf8_sans_mojibake() {
        assert_eq!(
            CHAT_PLACEHOLDER,
            "Écris à Eve… Entrée pour envoyer, Alt+Entrée nouvelle ligne"
        );
        // Autres chaînes visibles : littéraux inline egui, sans const
        // ni fonction d'accès, donc contrôle source-level. Échappements
        // Unicode : ni auto-correspondance ni motifs mojibake dans le test.
        let source = include_str!("ui_chat.rs");
        assert!(source.contains("\u{c9}chec d'envoi"));
        assert!(source.contains("Envoyer le message (Entr\u{e9}e)"));
        assert!(source.contains("envoi\u{2026}"));
        // Double-encodage (UTF-8 relu en Windows-1252) : motifs composés
        // seulement, jamais un caractère isolé — un « Âge » légitime ne
        // doit pas casser ce test. Ã/Â (U+00C3/U+00C2) suivi du caractère
        // issu du 2e octet UTF-8 : U+00A0..=U+00BF, plus, après Ã, les
        // contrôles U+0080..=U+009F et la ponctuation CP1252 des octets
        // 0x80..=0x9F ; et U+00E2+U+20AC, tête des ponctuations
        // double-encodées (apostrophe typographique, suspension).
        let suite_cp1252 = concat!(
            "\u{20ac}\u{201a}\u{192}\u{201e}\u{2026}\u{2020}\u{2021}\u{2c6}",
            "\u{2030}\u{160}\u{2039}\u{152}\u{17d}\u{2018}\u{2019}\u{201c}",
            "\u{201d}\u{2022}\u{2013}\u{2014}\u{2dc}\u{2122}\u{161}\u{203a}",
            "\u{153}\u{17e}\u{178}"
        );
        let chars: Vec<char> = source.chars().collect();
        for paire in chars.windows(2) {
            let (a, b) = (paire[0], paire[1]);
            let mojibake = ((a == '\u{c3}' || a == '\u{c2}') && ('\u{a0}'..='\u{bf}').contains(&b))
                || (a == '\u{c3}'
                    && (('\u{80}'..='\u{9f}').contains(&b) || suite_cp1252.contains(b)))
                || (a == '\u{e2}' && b == '\u{20ac}');
            assert!(!mojibake, "double-encodage {a:?}{b:?} dans ui_chat.rs");
        }
    }

    #[test]
    fn bulle_texte_copiable_brut() {
        // Contrat copie (review Standards) : le job du label sélectionnable
        // porte le texte source EXACT (aucun U+200B) ; un token de 80+
        // caractères tient dans la largeur imposée par le layout seul.
        // Cas mixte : coupure à la frontière de mot (première ligne
        // « mot » seul), puis token cassé dans la largeur imposée.
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fallback_font_definitions());
        let b64 = "QUJDREVGR0hJSktM".repeat(7); // 112 caractères, sans espaces
        let path = "C:\\Users\\Alice\\Documents\\DEV\\eve-console-app-t07\\src\\ui_chat.rs";
        let mixed = format!("mot {b64}");
        let mut galley_text = String::new();
        let mut widths: Vec<f32> = Vec::new();
        let mut mixed_text = String::new();
        let mut mixed_widths: Vec<f32> = Vec::new();
        let mut mixed_first = String::new();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            ctx.fonts(|f| {
                let mut job = bubble_body_job(&b64);
                job.wrap.max_width = 120.0;
                let galley = f.layout_job(job);
                galley_text = galley.text().to_owned();
                widths = galley.rows.iter().map(|r| r.rect().width()).collect();
                // Cas mixte « mot » + token : coupure à la frontière
                // de mot (première ligne = « mot » seul), puis le
                // token est cassé en caractères dans la largeur.
                let mut mixed_job = bubble_body_job(&mixed);
                mixed_job.wrap.max_width = 120.0;
                let mixed_galley = f.layout_job(mixed_job);
                mixed_text = mixed_galley.text().to_owned();
                mixed_widths = mixed_galley.rows.iter().map(|r| r.rect().width()).collect();
                mixed_first = mixed_galley.rows[0].glyphs.iter().map(|g| g.chr).collect();
            });
        });
        assert_eq!(
            galley_text, b64,
            "la galley doit porter le texte source exact"
        );
        assert!(!galley_text.contains('\u{200B}'));
        assert!(widths.len() > 1, "le token doit passer à la ligne");
        for w in &widths {
            assert!(*w <= 120.5, "ligne trop large: {w}");
        }
        assert_eq!(
            mixed_text, mixed,
            "le cas mixte garde le texte source exact"
        );
        assert!(!mixed_text.contains('\u{200B}'));
        assert_eq!(
            mixed_first.trim(),
            "mot",
            "coupure à la frontière de mot: {mixed_first:?}"
        );
        assert!(
            mixed_widths.len() > 1,
            "le token mixte doit passer à la ligne"
        );
        for w in &mixed_widths {
            assert!(*w <= 120.5, "ligne mixte trop large: {w}");
        }
        // Chemin long : même contrat (texte intact dans le job copiable).
        assert_eq!(bubble_body_job(path).text, path);
    }

    #[test]
    fn bulle_prose_frontieres_mots() {
        // S14 : la prose ordinaire se coupe aux frontières de mots ;
        // seul un token plus large que la ligne est cassé en
        // caractères, sans débordement, copie brute exacte.
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fallback_font_definitions());
        let prose = "Le chat affiche les messages dans des bulles avec un retour propre aux frontières des mots ordinaires de la phrase";
        let token = "fixture-fausse-0000".repeat(7); // 112 caractères, sans espaces
        let mut prose_rows: Vec<String> = Vec::new();
        let mut prose_widths: Vec<f32> = Vec::new();
        let mut token_widths: Vec<f32> = Vec::new();
        let mut token_text = String::new();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            ctx.fonts(|f| {
                let mut job = bubble_body_job(prose);
                job.wrap.max_width = 120.0;
                let galley = f.layout_job(job);
                prose_rows = galley
                    .rows
                    .iter()
                    .map(|r| r.glyphs.iter().map(|g| g.chr).collect())
                    .collect();
                prose_widths = galley.rows.iter().map(|r| r.rect().width()).collect();
                let mut job = bubble_body_job(&token);
                job.wrap.max_width = 120.0;
                let galley = f.layout_job(job);
                token_text = galley.text().to_owned();
                token_widths = galley.rows.iter().map(|r| r.rect().width()).collect();
            });
        });
        assert!(
            prose_rows.len() > 2,
            "la prose doit passer à la ligne: {prose_rows:?}"
        );
        for w in &prose_widths {
            assert!(*w <= 120.5, "ligne de prose trop large: {w}");
        }
        // Aucun mot ordinaire coupé : chaque ligne est une suite de
        // mots entiers de la source, dans l'ordre.
        let words: Vec<&str> = prose.split(' ').collect();
        let mut idx = 0usize;
        for row in &prose_rows {
            let row = row.trim();
            assert!(!row.is_empty(), "ligne vide inattendue: {prose_rows:?}");
            let mut rebuilt = String::new();
            while idx < words.len() {
                if !rebuilt.is_empty() {
                    rebuilt.push(' ');
                }
                rebuilt.push_str(words[idx]);
                idx += 1;
                if rebuilt == row {
                    break;
                }
                assert!(
                    row.starts_with(&rebuilt),
                    "mot coupé en fin de ligne: ligne={row:?} préfixe attendu={rebuilt:?} lignes={prose_rows:?}"
                );
            }
            assert_eq!(
                rebuilt, row,
                "ligne non terminée à une frontière de mot: {prose_rows:?}"
            );
        }
        assert_eq!(
            idx,
            words.len(),
            "tous les mots doivent apparaître: {prose_rows:?}"
        );
        // Token unique sans espace : cassé dans la largeur imposée,
        // copie brute exacte (aucun caractère inséré).
        assert_eq!(
            token_text, token,
            "la galley doit porter le texte source exact"
        );
        assert!(!token_text.contains('\u{200B}'));
        assert!(token_widths.len() > 1, "le token doit passer à la ligne");
        for w in &token_widths {
            assert!(*w <= 120.5, "ligne de token trop large: {w}");
        }
    }

    #[test]
    fn bulle_rangee_reelle_75_pourcent() {
        // Preuve layout réel : la rangée rendue (marge + avatar + Frame)
        // tient dans 75 % de la largeur disponible, des deux côtés.
        let ctx = egui::Context::default();
        crate::theme::apply_style(&ctx);
        let now = Utc::now();
        let long = "QUJDREVGR0hJSktM".repeat(20);
        for from_eve in [true, false] {
            let msg = ChatMsg {
                id: "t".into(),
                from_eve,
                ts: None,
                text: long.clone(),
                pending: false,
                failed: false,
            };
            let mut row_w = 0.0_f32;
            let mut panel_w = 0.0_f32;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 600.0),
                )),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        panel_w = ui.available_width();
                        // Mesure dans un with_layout du même côté que la bulle :
                        // son min_rect est l'emprise réelle de la rangée (marge +
                        // avatar + Frame). Un scope LTR fausserait le côté droit
                        // (son min_rect inclut l'origine du panneau).
                        let layout = if from_eve {
                            Layout::left_to_right(Align::Min)
                        } else {
                            Layout::right_to_left(Align::Min)
                        };
                        ui.with_layout(layout, |ui| {
                            bubble(ui, &msg, now);
                            row_w = ui.min_rect().width();
                        });
                    });
            });
            assert!(
                row_w <= panel_w * 0.75 + 1.0,
                "from_eve={from_eve} rangée {row_w} / panneau {panel_w}"
            );
        }
    }

    #[test]
    fn bulle_nom_mesure_format_rendu() {
        // La mesure du nom utilise le même job (strong) que le label rendu.
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fallback_font_definitions());
        let mut job_text = String::new();
        let mut job_size = 0.0_f32;
        let mut widths = (0.0_f32, 0.0_f32);
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let job = bubble_name_job(ui, "User");
                job_text = job.text.clone();
                job_size = job.sections[0].format.font_id.size;
                let job_w = ui.fonts(|f| f.layout_job(job).rect.width());
                let plain_w = ui.fonts(|f| {
                    f.layout_no_wrap(
                        "User".to_string(),
                        FontId::new(SIZE_SECONDARY, FontFamily::Proportional),
                        TEXT,
                    )
                    .rect
                    .width()
                });
                widths = (job_w, plain_w);
            });
        });
        assert_eq!(job_text, "User");
        assert_eq!(job_size, SIZE_SECONDARY);
        assert!(
            (widths.0 - widths.1).abs() < 0.01,
            "mesure du job rendu: {widths:?}"
        );
    }
}
