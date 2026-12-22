//! Widgets génériques v5 : badges dessinés, cartes, en-têtes de section.
//! Les tokens et mappings vivent dans `theme` ; ici, uniquement le rendu.

use egui::{Color32, Frame, Id, Margin, Pos2, Rect, RichText, Stroke, StrokeKind, Ui, Vec2};

use crate::theme::{
    blend, focus_stroke, Badge, BadgeIcon, ACCENT, ACCENT_TEXT, ACTIVITY_BAR_H, ACTIVITY_SEG_FRAC,
    ACTIVITY_SPEED, BG, BORDER, BORDER_STRONG, CARD_HOVER, CARD_PADDING, GAUGE_FILL_ACCENT,
    GAUGE_FILL_AMBER, GAUGE_FILL_RED, GAUGE_RADIUS, GAUGE_TRACK, ICON_SIZE, ON_ACCENT, RADIUS_CARD,
    RADIUS_CONTROL, RADIUS_PILL, RAISED, RED, SECONDARY, SIZE_BODY, SIZE_META, SIZE_SECTION,
    SPARK_H, SPARK_PAD, SPARK_STROKE_W, SP_12, SP_4, SP_8, SURFACE, TEXT,
};
use crate::ui_logic::GaugeTone;

/// Rect focalise de la frame courante (focus-within des cartes, S1).
fn focus_within_id() -> Id {
    Id::new("eve_focus_within_rect")
}

/// Anneau de focus v5 : 2 px ACCENT_TEXT peints hors du rect (distinct
/// du survol 1 px sur le rect). Enregistre le rect focalise dans les
/// donnees temporaires du contexte pour le surlignage focus-within
/// de `card`.
pub(crate) fn focus_ring(ui: &Ui, rect: Rect, radius: f32) {
    let time = ui.ctx().input(|i| i.time);
    ui.ctx()
        .data_mut(|d| d.insert_temp(focus_within_id(), (time, rect)));
    ui.painter().rect_stroke(
        rect.expand(1.0),
        radius + 1.0,
        focus_stroke(),
        StrokeKind::Outside,
    );
}

/// Variante reponse : dessine l'anneau si le widget a le focus clavier.
/// Adoption sur les boutons existants : T03/T06/T07/T08.
pub(crate) fn focus_ring_for(ui: &Ui, resp: &egui::Response) {
    if resp.has_focus() {
        focus_ring(ui, resp.rect, RADIUS_CONTROL);
    }
}

/// Hauteur minimale d'une cible de filtre (T11 F2, a11y : >= 24 px).
pub(crate) const FILTER_BUTTON_MIN_H: f32 = 24.0;

/// Bouton bascule de filtre (T11 F2) : cible >= 24 px, anneau de focus
/// clavier toujours dessiné. L'état sélectionné est porté par le
/// remplissage ACCENT + texte ON_ACCENT gras (paire auditée AA par
/// `contraste_bouton_accent`), l'état neutre par RAISED + TEXT +
/// contour BORDER_STRONG (paires auditées T09) : aucune couleur
/// nouvelle, et l'état ne repose pas sur la seule couleur (gras).
pub(crate) fn filter_toggle_button(ui: &mut Ui, label: &str, selected: bool) -> egui::Response {
    let (fill, text_color, stroke) = if selected {
        (ACCENT, ON_ACCENT, Stroke::new(1.0_f32, ACCENT))
    } else {
        (RAISED, TEXT, Stroke::new(1.0_f32, BORDER_STRONG))
    };
    let mut text = RichText::new(label).size(SIZE_BODY).color(text_color);
    if selected {
        text = text.strong();
    }
    let resp = ui.add(
        egui::Button::new(text)
            .fill(fill)
            .stroke(stroke)
            .min_size(Vec2::new(0.0, FILTER_BUTTON_MIN_H)),
    );
    focus_ring_for(ui, &resp);
    resp
}

/// Rect focalise enregistre pendant la frame courante, s'il existe.
fn focused_rect(ui: &Ui) -> Option<Rect> {
    let time = ui.ctx().input(|i| i.time);
    ui.ctx()
        .data(|d| d.get_temp::<(f64, Rect)>(focus_within_id()))
        .and_then(|(t, rect)| if t == time { Some(rect) } else { None })
}

/// Cadre pilule (badges, pastille compteur).
pub(crate) fn pill_frame(bg: Color32, stroke: Color32, width: f32) -> Frame {
    Frame::new()
        .fill(bg)
        .stroke(Stroke::new(width, stroke))
        .corner_radius(RADIUS_PILL)
        .inner_margin(Margin::symmetric(SP_8 as i8, SP_4 as i8))
}

/// Cadre inset relevé (commande, sortie, détails d'agent).
pub(crate) fn inset_frame() -> Frame {
    Frame::new()
        .fill(RAISED)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(RADIUS_CONTROL)
        .inner_margin(Margin::same(SP_12 as i8))
}

/// Largeur du contour du Frame pilule selon le badge (source unique
/// pour `draw_badge` et `badge_size`).
fn badge_stroke_width(badge: &Badge) -> f32 {
    if badge.solid {
        1.5_f32
    } else {
        1.0_f32
    }
}

/// Taille exacte d'un badge pilule (icone 11 + espacement + texte
/// mesure + marges + contour du Frame inclus, hauteur de rangee
/// horizontale egui incluse), pour reserver sa place dans une
/// rangee avant de tronquer le texte voisin (S5/S7).
pub(crate) fn badge_size(ui: &Ui, badge: &Badge) -> Vec2 {
    let wt = egui::WidgetText::from(
        RichText::new(&badge.text)
            .size(SIZE_META)
            .strong()
            .color(badge.fg),
    );
    let job = wt.into_layout_job(ui.style(), egui::FontSelection::Default, egui::Align::Min);
    let text = ui.fonts(|f| f.layout_job((*job).clone()).size());
    // Hauteur de contenu = hauteur de la rangee horizontale egui :
    // max(icone, texte, interact_size.y), plancher de rangee inclus.
    let content_h = text.y.max(ICON_SIZE).max(ui.spacing().interact_size.y);
    let stroke = 2.0 * badge_stroke_width(badge);
    Vec2::new(
        ICON_SIZE + SP_4 + text.x + 2.0 * SP_8 + stroke,
        content_h + 2.0 * SP_4 + stroke,
    )
}

/// Badge pilule : fond teinté, icône dessinée, libellé SIZE_META gras.
pub(crate) fn draw_badge(ui: &mut Ui, badge: &Badge, pulse: f32) {
    let width = badge_stroke_width(badge);
    pill_frame(badge.bg, badge.stroke, width).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = SP_4;
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(ICON_SIZE), egui::Sense::hover());
            draw_icon(ui, rect, badge.icon, badge.fg, pulse);
            ui.label(
                RichText::new(&badge.text)
                    .size(SIZE_META)
                    .strong()
                    .color(badge.fg),
            );
        });
    });
}

pub(crate) fn draw_icon(ui: &Ui, rect: Rect, icon: BadgeIcon, color: Color32, pulse: f32) {
    let p = ui.painter();
    let c = rect.center();
    match icon {
        BadgeIcon::Pulse => {
            let r = 3.0 + 1.1 * pulse;
            p.circle_filled(c, r, color);
            p.circle_stroke(
                c,
                r + 2.2,
                Stroke::new(1.0_f32, color.linear_multiply(0.35)),
            );
        }
        BadgeIcon::Dot => {
            p.circle_filled(c, 3.0, color);
        }
        BadgeIcon::Check => {
            let s = Stroke::new(1.6_f32, color);
            p.line_segment([c + Vec2::new(-3.4, 0.2), c + Vec2::new(-1.1, 2.6)], s);
            p.line_segment([c + Vec2::new(-1.1, 2.6), c + Vec2::new(3.6, -2.8)], s);
        }
        BadgeIcon::Cross => {
            let s = Stroke::new(1.6_f32, color);
            p.line_segment([c + Vec2::new(-2.8, -2.8), c + Vec2::new(2.8, 2.8)], s);
            p.line_segment([c + Vec2::new(-2.8, 2.8), c + Vec2::new(2.8, -2.8)], s);
        }
        BadgeIcon::Clock => {
            p.circle_stroke(c, 4.0, Stroke::new(1.3_f32, color));
            let s = Stroke::new(1.3_f32, color);
            p.line_segment([c, c + Vec2::new(0.0, -2.4)], s);
            p.line_segment([c, c + Vec2::new(1.8, 0.6)], s);
        }
        BadgeIcon::Pause => {
            let s = Stroke::new(1.8_f32, color);
            p.line_segment([c + Vec2::new(-1.8, -3.0), c + Vec2::new(-1.8, 3.0)], s);
            p.line_segment([c + Vec2::new(1.8, -3.0), c + Vec2::new(1.8, 3.0)], s);
        }
        BadgeIcon::Info => {
            p.circle_stroke(c, 4.0, Stroke::new(1.3_f32, color));
            p.circle_filled(c + Vec2::new(0.0, -1.8), 0.9, color);
            p.line_segment(
                [c + Vec2::new(0.0, -0.2), c + Vec2::new(0.0, 2.2)],
                Stroke::new(1.3_f32, color),
            );
        }
        BadgeIcon::Terminal => {
            let s = Stroke::new(1.5_f32, color);
            p.line_segment([c + Vec2::new(-3.6, -2.6), c + Vec2::new(-0.6, 0.0)], s);
            p.line_segment([c + Vec2::new(-0.6, 0.0), c + Vec2::new(-3.6, 2.6)], s);
            p.line_segment([c + Vec2::new(0.6, 2.6), c + Vec2::new(3.6, 2.6)], s);
        }
    }
}
/// Carte : remplissage fondu au survol (SURFACE -> RAISED, 180 ms),
/// liseré accent animé, liseré rouge 1,5 si échec.
pub(crate) fn card<R>(
    ui: &mut Ui,
    id: Id,
    failed: bool,
    add: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<R> {
    let hovered_prev = ui.ctx().data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    // Durée lue dans le style : 0 en reduced-motion (T05), 180 ms sinon.
    let anim_time = ui.ctx().style().animation_time;
    let t = ui
        .ctx()
        .animate_bool_with_time(id.with("hover"), hovered_prev, anim_time);
    let stroke = if failed {
        Stroke::new(1.5_f32, RED)
    } else {
        Stroke::new(1.0_f32, BORDER)
    };
    let resp = Frame::new()
        .fill(blend(SURFACE, RAISED, t))
        .stroke(stroke)
        .corner_radius(crate::theme::RADIUS_CARD)
        .inner_margin(Margin::same(CARD_PADDING as i8))
        .show(ui, add);
    let hovered = resp.response.contains_pointer();
    ui.ctx().data_mut(|d| d.insert_temp(id, hovered));
    if t > 0.0 {
        // En échec, le survol renforce le rouge au lieu de le concurrencer.
        let outer = if failed { RED } else { CARD_HOVER };
        ui.painter().rect_stroke(
            resp.response.rect,
            crate::theme::RADIUS_CARD,
            Stroke::new(1.0_f32, outer.linear_multiply(t)),
            StrokeKind::Outside,
        );
    }
    // Focus-within (S1) : un enfant focalise surligne la carte.
    if let Some(focused) = focused_rect(ui) {
        if resp.response.rect.contains(focused.center()) {
            let color = if failed { RED } else { ACCENT_TEXT };
            ui.painter().rect_stroke(
                resp.response.rect,
                RADIUS_CARD,
                Stroke::new(1.5_f32, color),
                StrokeKind::Outside,
            );
        }
    }
    resp
}

/// Puce discrète (worktree, branche, machine cible).
pub(crate) fn chip(ui: &mut Ui, text: &str) {
    pill_frame(RAISED, BORDER_STRONG, 1.0_f32).show(ui, |ui| {
        ui.label(RichText::new(text).size(SIZE_META).color(SECONDARY));
    });
}

/// Taille d'un texte mesuré au job du rendu (réserves d'en-tête).
fn header_text_size(ui: &Ui, text: &str, size: f32, strong: bool) -> Vec2 {
    let mut rich = RichText::new(text).size(size).color(TEXT);
    if strong {
        rich = rich.strong();
    }
    let wt = egui::WidgetText::from(rich);
    let job = wt.into_layout_job(ui.style(), egui::FontSelection::Default, egui::Align::Min);
    ui.fonts(|f| f.layout_job((*job).clone()).size())
}

/// En-tête de section : titre 16 gras + pastille compteur libellée (S4).
/// Le compteur est un texte (« 1 en cours · 20 au total ») ; les sections
/// pas encore libellées passent leur nombre en texte simple (T08).
/// Fix diag vague : la pilule compteur est réservée en entier (le
/// nombre d'échecs ne doit jamais être coupé à 820 px) ; le titre
/// prend la largeur restante, tronqué avec ellipse et texte complet
/// au survol quand la place manque. Quand tout tient, la largeur
/// rendue est la largeur naturelle (slots T04 inchangés).
pub(crate) fn section_header(ui: &mut Ui, title: &str, counter: &str) {
    let counter_size = header_text_size(ui, counter, SIZE_META, false);
    // Pilule : texte + marges SP_8/SP_4 + contour 1.0 (+1 px arrondi).
    let pill_w = counter_size.x + 2.0 * SP_8 + 2.0 + 1.0;
    // Hauteur pilule reelle (label seul dans le Frame, sans plancher
    // interact) : la hauteur d'en-tete T04 ne doit pas changer.
    let pill_h = counter_size.y + 2.0 * SP_4 + 2.0;
    let title_size = header_text_size(ui, title, SIZE_SECTION, true);
    let avail = ui.available_width();
    let title_w = title_size.x.min((avail - pill_w - SP_8).max(0.0));
    let truncated = title_size.x > title_w + 0.5;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = SP_8;
        ui.allocate_ui_with_layout(
            Vec2::new(title_w, pill_h),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                let resp = ui.add(
                    egui::Label::new(RichText::new(title).size(SIZE_SECTION).strong().color(TEXT))
                        .truncate(),
                );
                if truncated {
                    resp.on_hover_text(title);
                }
            },
        );
        pill_frame(RAISED, BORDER_STRONG, 1.0_f32).show(ui, |ui| {
            ui.label(RichText::new(counter).size(SIZE_META).color(SECONDARY));
        });
    });
}

/// Position pure du segment d'activité : `(x relatif, largeur)`.
/// Sans reduced-motion, le segment traverse toute la largeur (il entre
/// par la gauche et sort par la droite) ; en reduced-motion, il est
/// centré et fixe. Dans les deux cas il ne représente AUCUNE progression :
/// ni pourcentage, ni avancement — l'état « en cours » est porté par le
/// badge texte, seule source de vérité.
pub(crate) fn activity_segment(time: f64, width: f32, reduced_motion: bool) -> (f32, f32) {
    // Fonction totale : largeur non positive ou non finie -> rien.
    if !width.is_finite() || width <= 0.0 {
        return (0.0, 0.0);
    }
    let seg = width * ACTIVITY_SEG_FRAC;
    if reduced_motion {
        ((width - seg) / 2.0, seg)
    } else {
        let travel = width + seg;
        let t = if time.is_finite() { time } else { 0.0 };
        let x = ((t * ACTIVITY_SPEED as f64).rem_euclid(travel as f64)) as f32 - seg;
        (x, seg)
    }
}

/// Hauteur totale réservée à la zone d'activité (espace + barre),
/// constante que l'activité soit en cours ou non (T05 S3) : l'apparition
/// ou la disparition du segment ne décale jamais le contenu de la carte.
/// Couture de test du contrat (en production, `activity_bar` alloue
/// toujours `ACTIVITY_BAR_H` et les sites d'appel toujours `SP_8`).
#[cfg(test)]
pub(crate) fn activity_reserved_h(_running: bool) -> f32 {
    SP_8 + ACTIVITY_BAR_H
}

/// Barre d'activité indéterminée (agent ou commande en cours).
/// L'emplacement est TOUJOURS réservé à hauteur fixe : quand rien ne
/// tourne, rien n'est dessiné mais la hauteur est occupée. Le segment
/// traversant (ou statique en reduced-motion) ne représente aucune
/// progression ; il signale seulement « en cours », comme le badge.
pub(crate) fn activity_bar(ui: &mut Ui, time: f64, reduced_motion: bool, running: bool) -> Rect {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, ACTIVITY_BAR_H), egui::Sense::hover());
    if running {
        let p = ui.painter();
        p.rect_filled(rect, 2.0, BG);
        let (x, seg) = activity_segment(time, width, reduced_motion);
        let seg_rect = Rect::from_min_size(
            Pos2::new(rect.left() + x, rect.top()),
            Vec2::new(seg, ACTIVITY_BAR_H),
        );
        p.rect_filled(seg_rect.intersect(rect), 2.0, ACCENT_TEXT);
    }
    rect
}

/// Dépliage animé (hauteur, ~180 ms via le style) piloté par `open`.
pub(crate) fn animated_body(ui: &mut Ui, id: Id, open: bool, body: impl FnOnce(&mut Ui)) {
    let mut state = egui::containers::collapsing_header::CollapsingState::load_with_default_open(
        ui.ctx(),
        id,
        false,
    );
    state.set_open(open);
    state.show_body_unindented(ui, body);
}

/// Couleur de remplissage d'une jauge selon sa teinte (tokens T10,
/// contrastes >= 3:1 prouvés dans `theme`).
pub(crate) fn gauge_color(tone: GaugeTone) -> Color32 {
    match tone {
        GaugeTone::Accent => GAUGE_FILL_ACCENT,
        GaugeTone::Amber => GAUGE_FILL_AMBER,
        GaugeTone::Red => GAUGE_FILL_RED,
    }
}

/// Largeur de remplissage d'une jauge : pourcentage borné 0..100,
/// absent/non fini -> 0 (piste vide, jamais de faux remplissage).
pub(crate) fn gauge_fill_width(pct: Option<f64>, width: f32) -> f32 {
    if !width.is_finite() || width <= 0.0 {
        return 0.0;
    }
    match pct.filter(|v| v.is_finite()) {
        Some(pct) => (pct.clamp(0.0, 100.0) as f32 / 100.0) * width,
        None => 0.0,
    }
}

/// Jauge horizontale (T10 F1) : piste BG cernée BORDER_STRONG,
/// remplissage selon `pct` et `tone`. Le pourcentage chiffré est
/// toujours affiché par l'appelant (jamais la couleur seule).
pub(crate) fn gauge_bar(ui: &mut Ui, pct: Option<f64>, tone: GaugeTone, height: f32) -> Rect {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, GAUGE_RADIUS, GAUGE_TRACK);
    let fill_w = gauge_fill_width(pct, rect.width());
    if fill_w > 0.0 {
        let fill = Rect::from_min_size(rect.min, Vec2::new(fill_w, rect.height()));
        p.rect_filled(fill, GAUGE_RADIUS, gauge_color(tone));
    }
    p.rect_stroke(
        rect,
        GAUGE_RADIUS,
        Stroke::new(1.0_f32, BORDER_STRONG),
        StrokeKind::Inside,
    );
    rect
}

/// Points d'une sparkline : échelle fixe 0..100, x réparti sur toute
/// la largeur (un seul échantillon -> point centré), y inversé
/// (100 % en haut), marge SPARK_PAD dans le rect.
pub(crate) fn sparkline_points(samples: &[f64], rect: Rect) -> Vec<Pos2> {
    if samples.is_empty() || rect.width() <= 0.0 || rect.height() <= 0.0 {
        return Vec::new();
    }
    // x sur toute la largeur du rect ; y avec marge verticale SPARK_PAD.
    let inner = rect.shrink2(Vec2::new(0.0, SPARK_PAD));
    let y_of = |v: f64| {
        let frac = (v.clamp(0.0, 100.0) / 100.0) as f32;
        inner.bottom() - frac * inner.height()
    };
    if samples.len() == 1 {
        return vec![Pos2::new(rect.center().x, y_of(samples[0]))];
    }
    let step = rect.width() / (samples.len() - 1) as f32;
    samples
        .iter()
        .enumerate()
        .map(|(i, v)| Pos2::new(rect.left() + step * i as f32, y_of(*v)))
        .collect()
}

/// Sparkline (T10 F1) : polyligne peinte sur piste BG cernée
/// BORDER_STRONG, hauteur SPARK_H, dernier point marqué. Aucune
/// repeinture propre : l'appelant repeint sur watcher + tick 1 s.
pub(crate) fn sparkline(ui: &mut Ui, samples: &[f64], tone: GaugeTone) -> Rect {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, SPARK_H), egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, GAUGE_RADIUS, GAUGE_TRACK);
    p.rect_stroke(
        rect,
        GAUGE_RADIUS,
        Stroke::new(1.0_f32, BORDER_STRONG),
        StrokeKind::Inside,
    );
    let points = sparkline_points(samples, rect);
    let color = gauge_color(tone);
    if points.len() >= 2 {
        p.add(egui::Shape::line(
            points.clone(),
            Stroke::new(SPARK_STROKE_W, color),
        ));
    }
    if let Some(last) = points.last() {
        p.circle_filled(*last, 2.0, color);
    }
    rect
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segment_activite_statique_si_reduced() {
        let width = 400.0_f32;
        let (x0, seg_w) = activity_segment(0.0, width, true);
        for t in [0.5, 2.0, 9.0, 123.0] {
            let (x, w) = activity_segment(t, width, true);
            assert_eq!(x, x0, "segment reduced doit etre fixe (t={t})");
            assert_eq!(w, seg_w);
        }
        // Centre : jamais un pourcentage de progression.
        assert!((x0 - (width - seg_w) / 2.0).abs() < 0.01, "x0={x0}");
        assert!((seg_w - width * crate::theme::ACTIVITY_SEG_FRAC).abs() < 0.01);
        // Sans reduced-motion, le segment traverse toute la largeur.
        let mut min_x = f32::MAX;
        let mut max_x = f32::MIN;
        for i in 0..400 {
            let (x, _) = activity_segment(i as f64 * 0.05, width, false);
            min_x = min_x.min(x);
            max_x = max_x.max(x);
        }
        assert!(
            min_x < 0.0,
            "le segment doit entrer par la gauche : {min_x}"
        );
        assert!(
            max_x > width - seg_w,
            "le segment doit atteindre la droite : {max_x}"
        );
    }

    fn activity_slot(running: bool) -> (f32, f32) {
        let ctx = egui::Context::default();
        crate::theme::apply_style(&ctx);
        let mut bar_h = 0.0_f32;
        let mut next_y = 0.0_f32;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::Vec2::new(600.0, 400.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.add_space(SP_8);
                let rect = activity_bar(ui, 1.0, false, running);
                bar_h = rect.height();
                let (r, _) = ui.allocate_exact_size(Vec2::new(10.0, 10.0), egui::Sense::hover());
                next_y = r.top();
            });
        });
        (bar_h, next_y)
    }

    #[test]
    fn reserve_barre_activite() {
        assert_eq!(activity_reserved_h(true), activity_reserved_h(false));
        assert_eq!(
            activity_reserved_h(false),
            SP_8 + crate::theme::ACTIVITY_BAR_H
        );
        let (h_on, y_on) = activity_slot(true);
        let (h_off, y_off) = activity_slot(false);
        assert_eq!(h_on, crate::theme::ACTIVITY_BAR_H);
        assert_eq!(h_off, h_on, "hauteur reservee constante");
        assert_eq!(y_off, y_on, "l element suivant ne doit pas bouger");
    }

    #[test]
    fn segment_activite_total() {
        // Fonction totale : largeur nulle/négative et temps négatif
        // ou immense ne produisent ni NaN ni segment hors piste.
        assert_eq!(activity_segment(1.0, 0.0, false), (0.0, 0.0));
        assert_eq!(activity_segment(1.0, 0.0, true), (0.0, 0.0));
        assert_eq!(activity_segment(1.0, -50.0, false), (0.0, 0.0));
        for t in [-5.0, -0.001, 0.0, 1e9] {
            let (x, seg) = activity_segment(t, 400.0, false);
            assert!(x.is_finite() && seg.is_finite(), "t={t} -> ({x}, {seg})");
            assert!(x >= -seg && x <= 400.0, "t={t} x={x} hors piste");
        }
    }

    #[test]
    fn badge_icone_a_gauche_du_texte() {
        // Convention N1 : l'icône est toujours à gauche du libellé.
        let badge = crate::theme::agent_badge(&crate::data::AgentStatus::Running);
        let ctx = egui::Context::default();
        crate::theme::apply_style(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(600.0, 400.0))),
            ..Default::default()
        };
        let mut icone_x = f32::MAX;
        let mut texte_x = f32::MAX;
        for _ in 0..2 {
            let out = ctx.run(input.clone(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    draw_badge(ui, &badge, 0.85);
                });
            });
            for cs in &out.shapes {
                match &cs.shape {
                    egui::Shape::Circle(c) => icone_x = icone_x.min(c.center.x),
                    egui::Shape::Text(t) => texte_x = texte_x.min(t.pos.x),
                    _ => {}
                }
            }
        }
        assert!(
            icone_x < texte_x,
            "icône x={icone_x} doit précéder texte x={texte_x}"
        );
    }

    #[test]
    fn en_tete_section_820_compteur_entier() {
        // Fix diag vague : aux largeurs reelles de 820 px (panneau
        // central 820-450-32=338, et 286 si le panneau gauche est
        // elargi), l'en-tete tient dans la largeur disponible et le
        // compteur S4 est peint en entier (jamais « 1 eche » coupe).
        for (title, counter, width) in [
            (
                "Commandes Eve Run",
                "10 commandes \u{00b7} 1 \u{00e9}chec",
                338.0_f32,
            ),
            (
                "Commandes Eve Run",
                "10 commandes \u{00b7} 1 \u{00e9}chec",
                286.0,
            ),
            ("Sous-agents", "6 en cours \u{00b7} 72 au total", 288.0),
            (
                "T\u{00e2}ches",
                "2 \u{00e0} faire \u{00b7} 5 au total",
                288.0,
            ),
            ("Chat", "100 messages", 338.0),
        ] {
            let ctx = egui::Context::default();
            crate::theme::apply_style(&ctx);
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    Pos2::ZERO,
                    Vec2::new(width + 32.0, 200.0),
                )),
                ..Default::default()
            };
            let mut header_rect = Rect::NOTHING;
            let mut counter_natural = 0.0_f32;
            let mut texts: Vec<(String, Rect)> = Vec::new();
            for _ in 0..2 {
                let out = ctx.run(input.clone(), |ctx| {
                    egui::CentralPanel::default()
                        .frame(
                            egui::Frame::new()
                                .inner_margin(egui::Margin::same(crate::theme::CARD_PADDING as i8)),
                        )
                        .show(ctx, |ui| {
                            let wt = egui::WidgetText::from(
                                RichText::new(counter).size(SIZE_META).color(SECONDARY),
                            );
                            let job = wt.into_layout_job(
                                ui.style(),
                                egui::FontSelection::Default,
                                egui::Align::Min,
                            );
                            counter_natural = ui.fonts(|f| f.layout_job((*job).clone()).size().x);
                            let resp = ui.scope(|ui| section_header(ui, title, counter));
                            header_rect = resp.response.rect;
                        });
                });
                texts = out
                    .shapes
                    .iter()
                    .filter_map(|cs| match &cs.shape {
                        egui::Shape::Text(ts) => Some((
                            ts.galley.text().to_owned(),
                            Rect::from_min_size(ts.pos, ts.galley.size()),
                        )),
                        _ => None,
                    })
                    .collect();
            }
            let right = width + 16.0;
            assert!(
                header_rect.width() <= width + 0.5,
                "{title} largeur {width} : en-tete {} > dispo",
                header_rect.width()
            );
            assert!(
                header_rect.max.x <= right + 0.5,
                "{title} largeur {width} : en-tete deborde a droite {:?}",
                header_rect
            );
            let counter_rect = texts
                .iter()
                .find(|(t, _)| t == counter)
                .map(|(_, r)| *r)
                .unwrap_or_else(|| panic!("{title} : compteur peint introuvable ({texts:?})"));
            assert!(
                counter_rect.max.x <= right + 0.5,
                "{title} largeur {width} : compteur coupe {:?}",
                counter_rect
            );
            assert!(
                counter_rect.width() >= counter_natural - 0.5,
                "{title} largeur {width} : compteur tronque {} < naturel {}",
                counter_rect.width(),
                counter_natural
            );
            for (t, r) in &texts {
                assert!(
                    r.max.x <= right + 0.5,
                    "{title} largeur {width} : texte {t:?} deborde {:?}",
                    r
                );
            }
        }
    }

    #[test]
    fn en_tete_section_accesskit_titre_complet() {
        // Round 2 (remarque Spec b) : a 286 px le titre peint est
        // ellipsé (« Commandes … »), mais le nom AccessKit doit
        // exposer le titre complet au lecteur d'ecran.
        let ctx = egui::Context::default();
        crate::theme::apply_style(&ctx);
        ctx.enable_accesskit();
        let mut nodes: std::collections::HashMap<egui::accesskit::NodeId, egui::accesskit::Node> =
            std::collections::HashMap::new();
        let mut root: Option<egui::accesskit::NodeId> = None;
        let mut painted: Vec<String> = Vec::new();
        for frame in 0..5 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(318.0, 200.0))),
                time: Some(frame as f64 * 0.25),
                ..Default::default()
            };
            let out = ctx.run(input, |ctx| {
                egui::CentralPanel::default()
                    .frame(
                        egui::Frame::new()
                            .inner_margin(egui::Margin::same(crate::theme::CARD_PADDING as i8)),
                    )
                    .show(ctx, |ui| {
                        section_header(
                            ui,
                            "Commandes Eve Run",
                            "10 commandes \u{00b7} 1 \u{00e9}chec",
                        );
                    });
            });
            painted = out
                .shapes
                .iter()
                .filter_map(|cs| match &cs.shape {
                    egui::Shape::Text(ts) => Some(
                        ts.galley
                            .rows
                            .iter()
                            .flat_map(|r| r.glyphs.iter().map(|g| g.chr))
                            .collect::<String>(),
                    ),
                    _ => None,
                })
                .collect();
            if let Some(update) = out.platform_output.accesskit_update {
                if let Some(tree) = &update.tree {
                    root = Some(tree.root);
                }
                for (id, node) in update.nodes {
                    nodes.insert(id, node);
                }
            }
        }
        assert!(
            painted.iter().any(|t| t.contains('\u{2026}')),
            "precondition : titre peint ellipsé attendu, peint={painted:?}"
        );
        fn walk(
            id: egui::accesskit::NodeId,
            nodes: &std::collections::HashMap<egui::accesskit::NodeId, egui::accesskit::Node>,
            out: &mut Vec<String>,
        ) {
            if let Some(node) = nodes.get(&id) {
                if let Some(label) = node.label().or_else(|| node.value()) {
                    out.push(label.to_string());
                }
                for child in node.children() {
                    walk(*child, nodes, out);
                }
            }
        }
        let mut labels = Vec::new();
        if let Some(root) = root {
            walk(root, &nodes, &mut labels);
        }
        assert!(
            labels.iter().any(|l| l == "Commandes Eve Run"),
            "titre complet absent de l'arbre AccessKit : {labels:?}"
        );
    }

    #[test]
    fn badge_size_couvre_pilule_rendue() {
        // La reserve badge_size egale la pilule rendue, contour du Frame
        // inclus (1.0 normal, 1.5 solid) : ni depassement ni marge cachee.
        let mut ecarts: Vec<String> = Vec::new();
        for status in [
            crate::data::AgentStatus::Running,
            crate::data::AgentStatus::Failed,
        ] {
            let badge = crate::theme::agent_badge(&status);
            let ctx = egui::Context::default();
            crate::theme::apply_style(&ctx);
            let mut reserve = Vec2::ZERO;
            let mut pill = Rect::NOTHING;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(600.0, 400.0))),
                ..Default::default()
            };
            for _ in 0..2 {
                let out = ctx.run(input.clone(), |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        reserve = badge_size(ui, &badge);
                        draw_badge(ui, &badge, 0.85);
                    });
                });
                pill = out
                    .shapes
                    .iter()
                    .filter_map(|cs| match &cs.shape {
                        egui::Shape::Rect(rs) if rs.fill == badge.bg => Some(rs.rect),
                        _ => None,
                    })
                    .min_by(|a, b| a.area().partial_cmp(&b.area()).unwrap())
                    .expect("pilule badge absente des formes peintes");
            }
            if (pill.width() - reserve.x).abs() > 0.5 {
                ecarts.push(format!(
                    "{status:?} largeur pilule {} != reserve {} (ecart {})",
                    pill.width(),
                    reserve.x,
                    pill.width() - reserve.x
                ));
            }
            if (pill.height() - reserve.y).abs() > 0.5 {
                ecarts.push(format!(
                    "{status:?} hauteur pilule {} != reserve {} (ecart {})",
                    pill.height(),
                    reserve.y,
                    pill.height() - reserve.y
                ));
            }
        }
        assert!(ecarts.is_empty(), "{}", ecarts.join("\n"));
    }
    #[test]
    fn jauge_remplissage_borne() {
        assert_eq!(gauge_fill_width(Some(0.0), 200.0), 0.0);
        assert_eq!(gauge_fill_width(Some(50.0), 200.0), 100.0);
        assert_eq!(gauge_fill_width(Some(100.0), 200.0), 200.0);
        assert_eq!(gauge_fill_width(Some(150.0), 200.0), 200.0);
        assert_eq!(gauge_fill_width(Some(-5.0), 200.0), 0.0);
        assert_eq!(gauge_fill_width(None, 200.0), 0.0);
        assert_eq!(gauge_fill_width(Some(50.0), 0.0), 0.0);
    }

    #[test]
    fn sparkline_points_echelle() {
        let rect = Rect::from_min_size(Pos2::new(10.0, 20.0), Vec2::new(100.0, 28.0));
        let pts = sparkline_points(&[0.0, 50.0, 100.0], rect);
        assert_eq!(pts.len(), 3);
        assert_eq!(pts[0].x, rect.left());
        assert_eq!(pts[2].x, rect.right());
        // 0 % en bas, 100 % en haut (échelle fixe 0..100).
        assert!(pts[0].y > pts[1].y && pts[1].y > pts[2].y, "{pts:?}");
        assert!(pts.iter().all(|p| rect.contains(*p)), "points dans le rect");
        assert!(sparkline_points(&[], rect).is_empty());
        let un = sparkline_points(&[42.0], rect);
        assert_eq!(un.len(), 1);
    }

    #[test]
    fn bouton_filtre_cible_24px_et_contrastes() {
        // T11 F2 a11y : cible >= 24 px dans les deux états (hauteurs
        // rendues mesurées ci-dessous), paires de contraste du bouton
        // aux seuils T09 (texte 4,5 ; non-texte 3).
        let ctx = egui::Context::default();
        crate::theme::apply_style(&ctx);
        let mut hauteurs: Vec<f32> = Vec::new();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(600.0, 400.0))),
            ..Default::default()
        };
        for _ in 0..2 {
            hauteurs.clear();
            let _ = ctx.run(input.clone(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    hauteurs.push(filter_toggle_button(ui, "Échecs · 2", true).rect.height());
                    hauteurs.push(filter_toggle_button(ui, "Tous · 7", false).rect.height());
                });
            });
        }
        assert_eq!(hauteurs.len(), 2);
        for h in &hauteurs {
            assert!(*h >= 24.0, "cible filtre trop basse : {h}");
        }
        // Paires exactes du bouton (déjà auditées dans theme, revérifiées ici).
        let sel = crate::theme::contrast_ratio(ON_ACCENT, ACCENT);
        assert!(sel >= 4.5, "ON_ACCENT sur ACCENT = {sel:.2} (< 4,5)");
        let neutre = crate::theme::contrast_ratio(TEXT, RAISED);
        assert!(neutre >= 4.5, "TEXT sur RAISED = {neutre:.2} (< 4,5)");
        let contour = crate::theme::contrast_ratio(BORDER_STRONG, BG);
        assert!(contour >= 3.0, "BORDER_STRONG sur BG = {contour:.2} (< 3)");
        let contour_sel = crate::theme::contrast_ratio(ACCENT, BG);
        assert!(contour_sel >= 3.0, "ACCENT sur BG = {contour_sel:.2} (< 3)");
    }
}
