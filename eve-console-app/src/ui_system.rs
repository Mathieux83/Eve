//! Vue Eve, section Système (T10 F1) : jauges CPU/RAM/disques,
//! sparklines, load, uptime, GPU honnête. Rend l'état produit par
//! `data::parse_eve_system` ; toute la logique pure vit dans `ui_logic`.

use chrono::{DateTime, Utc};
use egui::{RichText, Ui};

use crate::data::EveSystem;
use crate::theme::{
    BadgeIcon, AMBER_TEXT, GAUGE_H, GAUGE_MINI_H, ICON_SIZE, RED_TEXT, SECONDARY, SIZE_BODY,
    SIZE_CARD_TITLE, SIZE_SECONDARY, SIZE_TITLE, SP_12, SP_4, SP_8, TEXT,
};
use crate::ui_logic::{
    format_bytes, format_kb, format_load, format_pct, format_pct1, format_uptime, gauge_tone,
    ram_tone, system_age_secs, system_freshness, SystemFreshness,
};
use crate::widgets::{draw_icon, gauge_bar, sparkline};

/// Plafonds de rendu (fix 820, remarque review) : le bridge réel
/// publie 2 cœurs et 1 disque ; ces bornes empêchent un snapshot
/// adverse de faire exploser le rendu de la carte.
const MAX_CORES_RENDER: usize = 256;
const MAX_DISKS_RENDER: usize = 64;

/// Libellé de fraîcheur pour la pastille de l'en-tête de section.
pub(crate) fn freshness_counter(system: Option<&EveSystem>, now: DateTime<Utc>) -> String {
    match system {
        None => "en attente du bridge".to_string(),
        Some(sys) => match system_freshness(sys.generated_at, now) {
            SystemFreshness::Fresh => match system_age_secs(sys.generated_at, now) {
                Some(age) => format!("mis à jour il y a {age} s"),
                None => "à jour".to_string(),
            },
            SystemFreshness::Old => "données anciennes".to_string(),
            SystemFreshness::Silent => "bridge silencieux".to_string(),
            SystemFreshness::Unknown => "fraîcheur inconnue".to_string(),
        },
    }
}

fn title_row(ui: &mut Ui, title: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = SP_8;
        // Fix 820 : titre tronqué à la largeur restante une fois la
        // valeur réservée (montage long), texte complet au survol —
        // la rangée ne dépasse jamais la carte.
        let job =
            egui::WidgetText::from(RichText::new(value).size(SIZE_TITLE).strong().color(TEXT))
                .into_layout_job(ui.style(), egui::FontSelection::Default, egui::Align::Min);
        let value_w = ui.fonts(|f| f.layout_job((*job).clone()).size().x);
        let title_max = (ui.available_width() - value_w - SP_8).max(0.0);
        ui.scope(|ui| {
            ui.set_max_width(title_max);
            ui.add(
                egui::Label::new(
                    RichText::new(title)
                        .size(SIZE_CARD_TITLE)
                        .strong()
                        .color(TEXT),
                )
                .truncate(),
            )
            .on_hover_text(title);
        });
        ui.label(RichText::new(value).size(SIZE_TITLE).strong().color(TEXT));
    });
}

fn secondary(ui: &mut Ui, text: &str) {
    // Fix 820 : retour à la ligne explicite — le contenu Système
    // ne doit jamais dépasser la largeur visible de la carte.
    ui.add(
        egui::Label::new(RichText::new(text).size(SIZE_SECONDARY).color(SECONDARY))
            .wrap_mode(egui::TextWrapMode::Wrap),
    );
}

fn body(ui: &mut Ui, text: &str) {
    ui.add(
        egui::Label::new(RichText::new(text).size(SIZE_BODY).color(TEXT))
            .wrap_mode(egui::TextWrapMode::Wrap),
    );
}

/// Section Système Eve complète. `system` absent = état d'attente
/// propre (démarrage sans eve-system.json) ; les valeurs périmées
/// restent affichées, jamais remplacées par des zéros.
pub(crate) fn show(
    ui: &mut Ui,
    system: Option<&EveSystem>,
    cpu_history: &[f64],
    ram_history: &[f64],
    now: DateTime<Utc>,
    error: Option<&str>,
) {
    let Some(sys) = system else {
        ui.add_space(SP_8);
        body(ui, "En attente des données système du bridge…");
        ui.add_space(SP_4);
        secondary(
            ui,
            "Le bridge (eve-bridge daemon) pousse eve-system.json toutes les 3 s. \
             Dès que le fichier apparaît, les jauges s'affichent sans redémarrage.",
        );
        if let Some(err) = error {
            ui.add_space(SP_4);
            ui.label(RichText::new(err).size(SIZE_SECONDARY).color(AMBER_TEXT));
        }
        return;
    };

    // --- Fraîcheur + identité de la machine ---
    let freshness = system_freshness(sys.generated_at, now);
    let age = system_age_secs(sys.generated_at, now);
    match freshness {
        SystemFreshness::Fresh => {
            secondary(ui, &format!("mis à jour il y a {} s", age.unwrap_or(0)));
        }
        SystemFreshness::Old => {
            ui.label(
                RichText::new(format!("Données anciennes (il y a {} s)", age.unwrap_or(0)))
                    .size(SIZE_SECONDARY)
                    .strong()
                    .color(AMBER_TEXT),
            );
        }
        SystemFreshness::Silent => {
            ui.label(
                RichText::new("Le bridge ne pousse plus — vérifier eve-bridge daemon")
                    .size(SIZE_SECONDARY)
                    .strong()
                    .color(AMBER_TEXT),
            );
            secondary(
                ui,
                &format!(
                    "Dernières valeurs conservées (il y a {} s).",
                    age.unwrap_or(0)
                ),
            );
        }
        SystemFreshness::Unknown => {
            secondary(ui, "Fraîcheur inconnue (generated_at absent).");
        }
    }
    let host_bits: Vec<String> = [
        (!sys.host.hostname.is_empty()).then(|| sys.host.hostname.clone()),
        (!sys.host.os.is_empty()).then(|| sys.host.os.clone()),
        sys.host
            .uptime_s
            .map(|s| format!("uptime {}", format_uptime(s))),
        sys.host.processes.map(|n| format!("{n} processus")),
    ]
    .into_iter()
    .flatten()
    .collect();
    if !host_bits.is_empty() {
        secondary(ui, &host_bits.join(" · "));
    }
    if sys.host.uptime_s.is_none() {
        secondary(ui, "Uptime : inconnu");
    }
    if let Some(err) = error {
        ui.label(RichText::new(err).size(SIZE_SECONDARY).color(RED_TEXT));
    }

    // --- CPU ---
    ui.add_space(SP_12);
    match sys.cpu.global_pct {
        Some(pct) => {
            title_row(ui, "CPU", &format_pct(pct));
            gauge_bar(ui, Some(pct), gauge_tone(pct), GAUGE_H);
        }
        None => {
            title_row(ui, "CPU", "—");
            gauge_bar(ui, None, gauge_tone(0.0), GAUGE_H);
            secondary(ui, "En attente du premier échantillon CPU…");
        }
    }
    ui.add_space(SP_4);
    sparkline(
        ui,
        cpu_history,
        gauge_tone(sys.cpu.global_pct.unwrap_or(0.0)),
    );
    secondary(
        ui,
        &format!(
            "Historique CPU ({} échantillons, ~2 min max)",
            cpu_history.len()
        ),
    );
    if sys.cpu.per_core_pct.is_empty() {
        if sys.cpu.global_pct.is_some() {
            secondary(ui, "Détail par cœur indisponible.");
        }
    } else {
        ui.add_space(SP_4);
        for (i, core) in sys
            .cpu
            .per_core_pct
            .iter()
            .take(MAX_CORES_RENDER)
            .enumerate()
        {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = SP_8;
                ui.label(
                    RichText::new(format!("Cœur {}", i + 1))
                        .size(SIZE_SECONDARY)
                        .color(SECONDARY),
                );
                match core {
                    Some(pct) => {
                        ui.label(
                            RichText::new(format_pct(*pct))
                                .size(SIZE_SECONDARY)
                                .color(TEXT),
                        );
                    }
                    None => {
                        ui.label(RichText::new("—").size(SIZE_SECONDARY).color(SECONDARY));
                    }
                }
            });
            gauge_bar(ui, *core, gauge_tone(core.unwrap_or(0.0)), GAUGE_MINI_H);
            ui.add_space(SP_4);
        }
        if sys.cpu.per_core_pct.len() > MAX_CORES_RENDER {
            secondary(
                ui,
                &format!(
                    "… et {} cœur(s) non affiché(s)",
                    sys.cpu.per_core_pct.len() - MAX_CORES_RENDER
                ),
            );
        }
    }
    match (sys.cpu.load1, sys.cpu.load5, sys.cpu.load15) {
        (None, None, None) => secondary(ui, "Load : inconnu"),
        (l1, l5, l15) => {
            let fmt = |v: Option<f64>| v.map(format_load).unwrap_or_else(|| "—".to_string());
            body(
                ui,
                &format!(
                    "Load : {} · {} · {} (1/5/15 min)",
                    fmt(l1),
                    fmt(l5),
                    fmt(l15)
                ),
            );
        }
    }

    // --- RAM (effective, balloon-aware) ---
    ui.add_space(SP_12);
    let mem = &sys.memory;
    match mem.ram_pct_effective() {
        Some(pct) => {
            title_row(ui, "RAM", &format_pct(pct));
            gauge_bar(ui, Some(pct), ram_tone(mem.ram_pressure_alert), GAUGE_H);
            ui.add_space(SP_4);
            sparkline(ui, ram_history, ram_tone(mem.ram_pressure_alert));
            match (mem.ram_used_effective_kb(), mem.ram_total_effective_kb()) {
                (Some(used), Some(total)) => body(
                    ui,
                    &format!(
                        "{} / {} · {}",
                        format_kb(used),
                        format_kb(total),
                        format_pct1(pct)
                    ),
                ),
                _ => body(ui, &format_pct1(pct)),
            }
        }
        None => {
            title_row(ui, "RAM", "—");
            gauge_bar(ui, None, ram_tone(false), GAUGE_H);
            secondary(ui, "Utilisation mémoire inconnue.");
        }
    }
    if let Some(available) = mem.ram_available_kb() {
        secondary(ui, &format!("Disponible : {}", format_kb(available)));
    }
    if let Some(balloon) = mem.balloon_kb.filter(|b| *b > 0) {
        secondary(
            ui,
            &format!("Réservée par l'hôte (balloon) : {}", format_kb(balloon)),
        );
    }
    if mem.ram_pressure_alert {
        // Icône + texte (jamais la couleur seule) : icône Info des
        // badges existants, même ambre que le texte.
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = SP_4;
            let (rect, _) =
                ui.allocate_exact_size(egui::Vec2::splat(ICON_SIZE), egui::Sense::hover());
            draw_icon(ui, rect, BadgeIcon::Info, AMBER_TEXT, 0.0);
            ui.add(
                egui::Label::new(
                    RichText::new("Pression mémoire : disponible faible et PSI élevé")
                        .size(SIZE_SECONDARY)
                        .strong()
                        .color(AMBER_TEXT),
                )
                .wrap_mode(egui::TextWrapMode::Wrap),
            );
        });
    }
    match (mem.psi_memory_some_avg60, mem.psi_cpu_some_avg60) {
        (None, None) => {}
        (psi_mem, psi_cpu) => {
            let fmt = |v: Option<f64>| v.map(format_pct1).unwrap_or_else(|| "—".to_string());
            secondary(
                ui,
                &format!(
                    "PSI (60 s) : mémoire {} · CPU {}",
                    fmt(psi_mem),
                    fmt(psi_cpu)
                ),
            );
        }
    }

    // --- Swap ---
    ui.add_space(SP_12);
    match (mem.swap_total_kb, mem.swap_used_pct) {
        (Some(total), Some(pct)) if total > 0 => {
            title_row(ui, "Swap", &format_pct(pct));
            gauge_bar(ui, Some(pct), gauge_tone(pct), GAUGE_H);
            let used = mem
                .swap_used_kb()
                .map(format_kb)
                .unwrap_or_else(|| "—".to_string());
            body(ui, &format!("{used} / {}", format_kb(total)));
            if let Some(zswapped) = mem.zswapped_kb {
                secondary(
                    ui,
                    &format!("dont {} compressés (zswap)", format_kb(zswapped)),
                );
            }
        }
        (Some(0), _) => {
            title_row(ui, "Swap", "aucun");
        }
        (Some(total), None) if total > 0 => {
            // swap_used_pct null : jauge masquée, total seul affiché.
            title_row(ui, "Swap", "—");
            secondary(
                ui,
                &format!("Total {} (utilisation inconnue)", format_kb(total)),
            );
        }
        _ => {}
    }

    // --- Disques ---
    if !sys.disks.is_empty() {
        ui.add_space(SP_12);
        for disk in sys.disks.iter().take(MAX_DISKS_RENDER) {
            let pct = disk.pct();
            title_row(
                ui,
                &format!("Disque {}", disk.mount),
                &pct.map(format_pct).unwrap_or_else(|| "—".to_string()),
            );
            gauge_bar(ui, pct, gauge_tone(pct.unwrap_or(0.0)), GAUGE_H);
            body(
                ui,
                &format!(
                    "{} / {} · libre {}",
                    format_bytes(disk.used_bytes),
                    format_bytes(disk.total_bytes),
                    format_bytes(disk.free_bytes)
                ),
            );
            ui.add_space(SP_4);
        }
        if sys.disks.len() > MAX_DISKS_RENDER {
            secondary(
                ui,
                &format!(
                    "… et {} disque(s) non affiché(s)",
                    sys.disks.len() - MAX_DISKS_RENDER
                ),
            );
        }
    }

    // --- GPU honnête ---
    ui.add_space(SP_12);
    match &sys.gpu {
        None => {
            body(ui, "GPU : aucun sur cette machine (VM)");
        }
        Some(gpu) => {
            title_row(
                ui,
                "GPU",
                &gpu.usage_pct
                    .map(format_pct)
                    .unwrap_or_else(|| "—".to_string()),
            );
            if let Some(pct) = gpu.usage_pct {
                gauge_bar(ui, Some(pct), gauge_tone(pct), GAUGE_H);
            }
            let mut bits = vec![gpu.name.clone()];
            if let (Some(used), Some(total)) = (gpu.vram_used_mb, gpu.vram_total_mb) {
                bits.push(format!("VRAM {used} / {total} Mio"));
            }
            if let Some(temp) = gpu.temp_c {
                bits.push(format!("{temp:.0} °C"));
            }
            secondary(ui, &bits.join(" · "));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::parse_eve_system;

    fn rendered_texts(build: impl Fn(&mut Ui)) -> Vec<String> {
        let ctx = egui::Context::default();
        crate::theme::apply_style(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::Vec2::new(820.0, 1400.0),
            )),
            ..Default::default()
        };
        let mut texts = Vec::new();
        for _ in 0..2 {
            let out = ctx.run(input.clone(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| build(ui));
            });
            texts = out
                .shapes
                .iter()
                .filter_map(|cs| match &cs.shape {
                    egui::Shape::Text(txt) => Some(txt.galley.text().to_string()),
                    _ => None,
                })
                .collect();
        }
        texts
    }

    fn min_width_at(max_w: f32, build: impl Fn(&mut Ui)) -> f32 {
        let ctx = egui::Context::default();
        crate::theme::apply_style(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::Vec2::new(820.0, 1400.0),
            )),
            ..Default::default()
        };
        let mut w = 0.0;
        for _ in 0..3 {
            let _ = ctx.run(input.clone(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    w = ui
                        .scope(|ui| {
                            ui.set_max_width(max_w);
                            build(ui);
                            ui.min_rect().width()
                        })
                        .inner;
                });
            });
        }
        w
    }

    #[test]
    fn largeur_systeme_bornee() {
        // Fix 820 : le contenu Système ne dépasse jamais la
        // largeur visible de la carte (304 px à panneau 450,
        // 196 px à panneau 560), fixture adverse incluse.
        let sys = parse_eve_system(
            r#"{"schema":1,"generated_at":"2026-12-21T09:39:34+00:00","host":{"hostname":"htch-runtime","os":"Linux 6.8.0-101-generic","uptime_s":5097,"processes":214},"cpu":{"cores":2,"global_pct":42.0,"per_core_pct":[50.0,null],"load1":0.78,"load5":0.78,"load15":0.55},"memory":{"mem_total_kb":8189768,"balloon_kb":5688380,"mem_available_kb":781972,"mem_used_effective_pct":68.7385,"total_effective_kb":2501388,"used_effective_kb":1719416,"swap_total_kb":1048572,"swap_free_kb":566468,"swap_used_pct":45.98,"zswapped_kb":383484,"psi_memory_some_avg60":12.5,"psi_cpu_some_avg60":3.2,"ram_pressure_alert":true},"disks":[{"mount":"/","total_bytes":8053063680,"used_bytes":650268672,"free_bytes":7402795008},{"mount":"/mnt/donnees-tres-long-chemin-de-montage","total_bytes":21474836480,"used_bytes":10737418240,"free_bytes":10737418240}],"gpu":null}"#,
        )
        .expect("fixture");
        let now = sys.generated_at.unwrap().with_timezone(&Utc) + chrono::Duration::seconds(5);
        for max_w in [304.0, 196.0] {
            let w = min_width_at(max_w, |ui| {
                show(ui, Some(&sys), &[10.0, 42.0], &[60.0, 68.7], now, None);
            });
            assert!(w <= max_w + 0.5, "largeur systeme {w} > {max_w}");
        }
    }

    #[test]
    fn pression_ram_icone_et_texte() {
        // Spec : icône + texte, jamais la couleur seule. Sans
        // historique sparkline, le seul cercle rendu est l'icône.
        let base = r#"{"generated_at":"2026-12-21T09:39:34+00:00","memory":{"mem_total_kb":8189768,"mem_available_kb":781972,"mem_used_effective_pct":68.7385,"ram_pressure_alert":PRESSURE}}"#;
        let circles = |pressure: bool| -> usize {
            let sys = parse_eve_system(
                &base.replace("PRESSURE", if pressure { "true" } else { "false" }),
            )
            .expect("fixture");
            let now = sys.generated_at.unwrap().with_timezone(&Utc) + chrono::Duration::seconds(5);
            let ctx = egui::Context::default();
            crate::theme::apply_style(&ctx);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::Vec2::new(820.0, 1400.0),
                )),
                ..Default::default()
            };
            let mut n = 0;
            for _ in 0..2 {
                let out = ctx.run(input.clone(), |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        show(ui, Some(&sys), &[], &[], now, None);
                    });
                });
                n = out
                    .shapes
                    .iter()
                    .filter(|cs| matches!(cs.shape, egui::Shape::Circle(_)))
                    .count();
            }
            n
        };
        assert!(circles(true) >= 1, "icone pression absente");
        assert_eq!(circles(false), 0, "cercle inattendu sans pression");
        let texts = rendered_texts(|ui| {
            let sys = parse_eve_system(&base.replace("PRESSURE", "true")).expect("fixture");
            let now = sys.generated_at.unwrap().with_timezone(&Utc) + chrono::Duration::seconds(5);
            show(ui, Some(&sys), &[], &[], now, None);
        });
        assert!(
            texts.join(" | ").contains("Pression mémoire"),
            "texte pression absent"
        );
    }

    #[test]
    fn plafonds_rendu_coeurs_disques() {
        // Snapshot adverse : 300 cœurs, 70 disques -> rendu borné
        // à 256/64 avec note des éléments non affichés.
        let mut sys = parse_eve_system(
            r#"{"generated_at":"2026-12-21T09:39:34+00:00","cpu":{"cores":300,"global_pct":42.0},"gpu":null}"#,
        )
        .expect("fixture");
        sys.cpu.per_core_pct = (0..300).map(|_| Some(50.0)).collect();
        sys.disks = (0..70)
            .map(|i| crate::data::EveDisk {
                mount: format!("/d{i}"),
                total_bytes: 1000,
                used_bytes: 500,
                free_bytes: 500,
            })
            .collect();
        let now = sys.generated_at.unwrap().with_timezone(&Utc) + chrono::Duration::seconds(5);
        let ctx = egui::Context::default();
        crate::theme::apply_style(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::Vec2::new(820.0, 30000.0),
            )),
            ..Default::default()
        };
        let mut texts = Vec::new();
        for _ in 0..2 {
            let out = ctx.run(input.clone(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    show(ui, Some(&sys), &[], &[], now, None);
                });
            });
            texts = out
                .shapes
                .iter()
                .filter_map(|cs| match &cs.shape {
                    egui::Shape::Text(txt) => Some(txt.galley.text().to_string()),
                    _ => None,
                })
                .collect();
        }
        let cores = texts.iter().filter(|t| t.starts_with("Cœur")).count();
        let disks = texts.iter().filter(|t| t.starts_with("Disque")).count();
        assert_eq!(cores, MAX_CORES_RENDER, "coeurs rendus");
        assert_eq!(disks, MAX_DISKS_RENDER, "disques rendus");
        let joined = texts.join(" | ");
        assert!(joined.contains("44 cœur(s) non affiché(s)"), "{joined}");
        assert!(joined.contains("6 disque(s) non affiché(s)"), "{joined}");
    }

    #[test]
    fn rendu_systeme_complet() {
        let sys = parse_eve_system(
            r#"{"schema":1,"generated_at":"2026-12-21T09:39:34+00:00","host":{"hostname":"htch-runtime","os":"Linux","uptime_s":5097,"processes":12},"cpu":{"cores":2,"global_pct":42.0,"per_core_pct":[50.0,null],"load1":0.78,"load5":0.78,"load15":0.55},"memory":{"mem_total_kb":8189768,"balloon_kb":5688380,"mem_available_kb":781972,"mem_used_effective_pct":68.7385,"total_effective_kb":2501388,"used_effective_kb":1719416,"swap_total_kb":1048572,"swap_free_kb":566468,"swap_used_pct":45.98,"zswapped_kb":383484,"ram_pressure_alert":false},"disks":[{"mount":"/","total_bytes":8053063680,"used_bytes":650268672,"free_bytes":7402795008}],"gpu":null}"#,
        )
        .expect("fixture");
        let now = sys.generated_at.unwrap().with_timezone(&Utc) + chrono::Duration::seconds(5);
        let texts = rendered_texts(|ui| {
            show(ui, Some(&sys), &[10.0, 42.0], &[60.0, 68.7], now, None);
        });
        let joined = texts.join(" | ");
        assert!(
            joined.contains("GPU : aucun sur cette machine (VM)"),
            "{joined}"
        );
        assert!(
            joined.contains("68,7 %"),
            "RAM effective chiffrée : {joined}"
        );
        assert!(
            joined.contains("Réservée par l'hôte (balloon) : 5,4 Gio"),
            "{joined}"
        );
        assert!(
            joined.contains("dont 374 Mio compressés (zswap)"),
            "{joined}"
        );
        assert!(joined.contains("Load : 0,78"), "{joined}");
        assert!(joined.contains("uptime 1 h 24 min"), "{joined}");
        assert!(joined.contains("7,5 Gio"), "{joined}");
    }

    #[test]
    fn rendu_systeme_en_attente() {
        let now = Utc::now();
        let texts = rendered_texts(|ui| {
            show(ui, None, &[], &[], now, None);
        });
        let joined = texts.join(" | ");
        assert!(
            joined.contains("En attente des données système du bridge"),
            "{joined}"
        );
        assert_eq!(freshness_counter(None, now), "en attente du bridge");
    }

    #[test]
    fn rendu_systeme_perime_conserve_valeurs() {
        let sys = parse_eve_system(
            r#"{"generated_at":"2026-12-21T09:39:34+00:00","cpu":{"cores":1,"global_pct":42.0,"per_core_pct":[42.0]},"gpu":null}"#,
        )
        .expect("fixture");
        // +30 s : badge ambre ; +120 s : mention bridge, valeurs conservées.
        let gen = sys.generated_at.unwrap().with_timezone(&Utc);
        let texts = rendered_texts(|ui| {
            show(
                ui,
                Some(&sys),
                &[42.0],
                &[],
                gen + chrono::Duration::seconds(30),
                None,
            );
        });
        assert!(texts.join(" | ").contains("Données anciennes"), "{texts:?}");
        let texts = rendered_texts(|ui| {
            show(
                ui,
                Some(&sys),
                &[42.0],
                &[],
                gen + chrono::Duration::seconds(120),
                None,
            );
        });
        let joined = texts.join(" | ");
        assert!(joined.contains("Le bridge ne pousse plus"), "{joined}");
        assert!(joined.contains("42 %"), "valeurs conservées : {joined}");
    }
}
