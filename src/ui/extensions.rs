use crate::{
    app::App,
    model::{Action, Page},
    settings::ThemeChoice,
    theme,
};
use egui::Ui;

pub fn art_budget(mode: u8, background: bool) -> usize {
    let mib = match (mode, background) {
        (1, true) => 16,
        (2, true) => 8,
        (2, false) => 32,
        _ => 64,
    };
    mib * 1024 * 1024
}

pub fn lyrics_options(app: &mut App, ui: &mut Ui) {
    let size = &mut app.settings.lyrics_size;
    ui.label("Размер текста");
    let mut changed = ui
        .add(egui::Slider::new(size, 16..=34).suffix(" пт"))
        .changed();
    ui.label("Задержка подсветки");
    changed |= ui
        .add(
            egui::Slider::new(&mut app.settings.lyrics_delay, -5000..=5000)
                .step_by(50.)
                .suffix(" мс"),
        )
        .changed();
    changed |= ui
        .checkbox(&mut app.settings.lyrics_plain, "Текст без синхронизации")
        .changed();
    if theme::pill_button(ui, &app.palette, "Сбросить", false).clicked() {
        app.settings.lyrics_plain = false;
        app.settings.lyrics_size = 24;
        app.settings.lyrics_delay = 0;
        changed = true;
    }
    if changed {
        app.lyrics_line_shown = None;
        app.actions.push(Action::SettingsChanged);
    }
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let p = app.palette;
    ui.add_space(12.);
    theme::text(ui, "Расширения", theme::bold(30.), p.text);
    let heading = |ui: &mut Ui, title: &str, summary: &str| {
        ui.add_space(15.);
        theme::text(ui, title, theme::bold(19.), p.text);
        ui.add(
            egui::Label::new(
                egui::RichText::new(summary)
                    .font(theme::regular(14.))
                    .color(p.secondary),
            )
            .wrap(),
        );
        ui.add_space(3.);
    };
    heading(
        ui,
        "SHY Media",
        "Выбери свой аудиофайл для экспорта в MP3 или M4A. Можно добавить обложку и данные текущего трека.",
    );
    if theme::pill_button(ui, &p, "Экспорт файла", false).clicked() {
        super::shy_media::open(app, None);
    }
    heading(
        ui,
        "Listening Stats",
        "Топ треков, альбомов и исполнителей за выбранный период.",
    );
    if theme::pill_button(ui, &p, "Открыть статистику", false).clicked() {
        app.actions.push(Action::Open(Page::Stats));
    }
    heading(
        ui,
        "Memory Sentry",
        "Лимит кэша обложек в памяти. В фоновом режиме лимит уменьшается, файлы на диске сохраняются.",
    );
    ui.horizontal_wrapped(|ui| {
        for (i, label) in ["Обычный · 64 МБ", "В фоне · 16 МБ", "Экономный · 32 / 8 МБ"]
            .into_iter()
            .enumerate()
        {
            if theme::pill_button(ui, &p, label, app.settings.memory_sentry == i as u8).clicked() {
                app.settings.memory_sentry = i as u8;
                app.actions.push(Action::SettingsChanged);
            }
        }
    });
    heading(
        ui,
        "Тексты песен",
        "Положительное значение задерживает подсветку строки. Отрицательное сдвигает её вперёд.",
    );
    lyrics_options(app, ui);
    let spotlight = egui::Id::unique("show-spotlight");
    let mut enabled = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(spotlight))
        .unwrap_or_default();
    if ui
        .checkbox(
            &mut enabled,
            "Показывать баннер новинок до закрытия клиента",
        )
        .changed()
    {
        ui.ctx().data_mut(|d| d.insert_temp(spotlight, enabled));
    }
    heading(ui, "Темы", "Темы Spotifast из локальной папки.");
    ui.horizontal_wrapped(|ui| {
        for (label, choice) in [
            ("Blackout", ThemeChoice::Dark),
            ("Светлая", ThemeChoice::Light),
            ("Системная", ThemeChoice::System),
        ] {
            if theme::pill_button(
                ui,
                &p,
                label,
                app.settings.custom_theme.is_none() && app.settings.theme == choice,
            )
            .clicked()
            {
                app.actions.push(Action::SetTheme(choice));
            }
        }
        for item in app.custom_themes.picker_themes() {
            if theme::pill_button(
                ui,
                &p,
                &fastframe_theme::display_name(&item.filename),
                app.settings.custom_theme.as_ref() == Some(&item.filename),
            )
            .clicked()
            {
                app.actions
                    .push(Action::SetCustomTheme(item.filename.clone()));
            }
        }
        if theme::pill_button(ui, &p, "Папка тем", false).clicked() {
            app.actions.push(Action::OpenThemesFolder);
        }
    });
}
#[cfg(test)]
mod tests {
    #[test]
    fn background_budget_is_bounded() {
        for mode in 0..=3 {
            let fg = super::art_budget(mode, false);
            let bg = super::art_budget(mode, true);
            assert!(bg <= fg && fg <= 64 * 1024 * 1024);
        }
        assert_eq!(super::art_budget(1, true), 16 * 1024 * 1024);
    }
}

pub fn memory(app: &mut App, ui: &mut Ui) {
    use std::time::{Duration, Instant};
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
    let id = ui.make_persistent_id("working-set");
    let (at, mut samples) = ui
        .ctx()
        .data(|d| d.get_temp::<(Instant, Vec<u64>)>(id))
        .unwrap_or_else(|| (Instant::now(), Vec::new()));
    if samples.is_empty() || at.elapsed() >= Duration::from_secs(1) {
        let pid = Pid::from_u32(std::process::id());
        let mut system = System::new();
        system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[pid]),
            true,
            ProcessRefreshKind::nothing().with_memory(),
        );
        if let Some(proc) = system.process(pid) {
            samples.push(proc.memory());
            if samples.len() > 60 {
                samples.remove(0);
            }
            ui.ctx()
                .data_mut(|d| d.insert_temp(id, (Instant::now(), samples.clone())));
        }
    }
    let p = app.palette;
    ui.add_space(6.);
    theme::text(ui, "Memory Sentry", theme::bold(17.), p.text);
    theme::text(
        ui,
        "Оперативная память Spotirust",
        theme::regular(13.),
        p.secondary,
    );
    if let Some(&v) = samples.last() {
        theme::text(
            ui,
            format!("{:.1} МБ", v as f64 / 1048576.),
            theme::bold(28.),
            p.text,
        );
        let (r, _) = ui.allocate_exact_size(egui::vec2(235., 48.), egui::Sense::hover());
        let high = *samples.iter().max().unwrap_or(&1);
        for (i, &n) in samples.iter().rev().enumerate() {
            let b = r.right_bottom() - egui::vec2(i as f32 * 3.9 + 2., 0.);
            ui.painter().line_segment(
                [
                    b,
                    b - egui::vec2(0., r.height() * n as f32 / high.max(1) as f32),
                ],
                egui::Stroke::new(2.5, p.accent),
            );
        }
    } else {
        ui.label("Измерение недоступно");
    }
    ui.ctx().request_repaint_after(Duration::from_secs(1));
    ui.add_space(6.);
    if theme::pill_button(ui, &p, "Управление кэшем", false).clicked() {
        ui.close();
        app.actions.push(Action::Open(Page::Extensions));
    }
}
