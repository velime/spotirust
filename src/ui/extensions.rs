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

pub(crate) fn cache_limit(
    settings: &crate::settings::Settings,
    hidden: bool,
    minimized: bool,
    focused: bool,
) -> usize {
    let background = if hidden {
        settings.memory_hidden
    } else if minimized {
        settings.memory_minimized
    } else {
        !focused && settings.memory_on_blur
    };
    if settings.memory_sentry == 3 {
        let normal = settings.memory_custom_mb.clamp(8, 64);
        let mb = if background {
            settings.memory_custom_bg_mb.clamp(4, normal)
        } else {
            normal
        };
        return usize::from(mb) * 1024 * 1024;
    }
    art_budget(settings.memory_sentry, background)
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

fn tab_key() -> egui::Id {
    egui::Id::unique("extensions-tab")
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let p = app.palette;
    ui.add_space(12.);
    theme::text(ui, "Расширения", theme::bold(30.), p.text);
    let mut tab = ui
        .ctx()
        .data(|d| d.get_temp::<usize>(tab_key()))
        .unwrap_or(0);
    ui.add_space(12.);
    ui.horizontal_wrapped(|ui| {
        for (index, title) in [
            "Все",
            "SHY Media",
            "Listening Stats",
            "Memory Sentry",
            "Lyrics Plus",
            "AntiCensor",
            "Эквалайзер",
            "Темы",
        ]
        .iter()
        .enumerate()
        {
            if theme::pill_button(ui, &p, title, tab == index).clicked() {
                tab = index;
                ui.ctx().data_mut(|d| d.insert_temp(tab_key(), tab));
            }
        }
    });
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
    if tab == 0 || tab == 1 {
        heading(
            ui,
            "SHY Media",
            "Выбери свой аудиофайл для экспорта в MP3 или M4A. Можно добавить обложку и данные текущего трека.",
        );
        super::shy_media::quality(app, ui);
        if theme::pill_button(ui, &p, "Экспорт файла", false).clicked() {
            super::shy_media::open(app, None);
        }
    }
    if tab == 0 || tab == 2 {
        heading(
            ui,
            "Listening Stats",
            "Топ треков, альбомов и исполнителей за выбранный период.",
        );
        if theme::pill_button(ui, &p, "Открыть статистику", false).clicked() {
            app.actions.push(Action::Open(Page::Stats));
        }
    }
    if tab == 0 || tab == 3 {
        heading(
            ui,
            "Memory Sentry",
            "Лимит кэша обложек в памяти. В фоновом режиме лимит уменьшается, файлы на диске сохраняются.",
        );
        ui.horizontal_wrapped(|ui| {
            for (i, label) in [
                "Обычный · 64 МБ",
                "В фоне · 16 МБ",
                "Экономный · 32 / 8 МБ",
                "Свой лимит",
            ]
            .into_iter()
            .enumerate()
            {
                if theme::pill_button(ui, &p, label, app.settings.memory_sentry == i as u8)
                    .clicked()
                {
                    app.settings.memory_sentry = i as u8;
                    app.actions.push(Action::SettingsChanged);
                }
            }
        });
        let mut changed = false;
        if app.settings.memory_sentry == 3 {
            changed |= ui
                .add(
                    egui::Slider::new(&mut app.settings.memory_custom_mb, 8..=64)
                        .suffix(" МБ")
                        .text("Активное окно"),
                )
                .changed();
            let max = app.settings.memory_custom_mb.clamp(8, 64);
            changed |= ui
                .add(
                    egui::Slider::new(&mut app.settings.memory_custom_bg_mb, 4..=max)
                        .suffix(" МБ")
                        .text("В фоне"),
                )
                .changed();
        }
        if app.settings.memory_sentry != 0 {
            ui.label("Когда уменьшать кэш");
            ui.horizontal_wrapped(|ui| {
                changed |= ui
                    .checkbox(&mut app.settings.memory_on_blur, "Окно неактивно")
                    .changed();
                changed |= ui
                    .checkbox(&mut app.settings.memory_minimized, "Свёрнуто")
                    .changed();
                changed |= ui
                    .checkbox(&mut app.settings.memory_hidden, "В трее")
                    .changed();
            });
        }
        ui.add_space(8.);
        changed |= ui
            .add(
                egui::Slider::new(&mut app.settings.memory_interval, 1..=30)
                    .suffix(" с")
                    .text("Интервал измерений"),
            )
            .changed();
        changed |= ui
            .add(
                egui::Slider::new(&mut app.settings.memory_history, 15..=240)
                    .text("Измерений на графике"),
            )
            .changed();
        changed |= ui
            .add(
                egui::Slider::new(&mut app.settings.memory_warning_mb, 64..=4096)
                    .suffix(" МБ")
                    .text("Порог предупреждения"),
            )
            .changed();
        if changed {
            app.actions.push(Action::SettingsChanged);
        }
        if theme::pill_button(ui, &p, "Освободить кэш обложек", false).clicked()
        {
            app.backend.art().trim(ui.ctx(), 0);
        }
        if tab == 3 {
            graph(app, ui);
        }
    }
    if tab == 0 || tab == 4 {
        heading(
            ui,
            "Lyrics Plus",
            "Положительное значение задерживает подсветку строки. Отрицательное сдвигает её вперёд.",
        );
        super::lyrics::plus_options(app, ui);
        if theme::pill_button(ui, &p, "Открыть текст", false).clicked() {
            app.actions.push(Action::Open(Page::Lyrics));
        }
    }
    if tab == 0 || tab == 5 {
        heading(
            ui,
            "AntiCensor",
            "Для встроенного плеера. Можно назначить свою версию трека с разницей в длительности до трёх секунд.",
        );
        anticensor(app, ui);
    }
    if tab == 0 || tab == 6 {
        heading(ui, "Эквалайзер", "Настройка частот и усиления звука.");
        #[cfg(all(windows, feature = "soloist-native-audio"))]
        if app.settings.soloist_enabled {
            super::equalizer::windows_route(app, ui);
        }
        if theme::pill_button(ui, &p, "Открыть эквалайзер", false).clicked() {
            app.actions.push(Action::ToggleEqualizerPopup);
        }
    }
    if tab == 0 || tab == 7 {
        heading(ui, "Главная и темы", "Локальные темы Spotirust");
        if ui
            .checkbox(
                &mut app.settings.show_spotlight,
                "Показывать баннер новинок",
            )
            .changed()
        {
            app.actions.push(Action::SettingsChanged);
        }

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
}
#[cfg(test)]
mod tests {
    #[test]
    fn custom_cache_limit_respects_each_window_state() {
        let s = crate::settings::Settings {
            memory_sentry: 3,
            memory_on_blur: false,
            memory_hidden: false,
            memory_custom_mb: 32,
            memory_custom_bg_mb: 9,
            ..Default::default()
        };
        assert_eq!(super::cache_limit(&s, false, false, false), 32 << 20);
        assert_eq!(super::cache_limit(&s, false, true, false), 9 << 20);
        assert_eq!(super::cache_limit(&s, true, true, false), 32 << 20);
    }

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
    graph(app, ui);
    if theme::pill_button(ui, &app.palette, "Управление кэшем", false).clicked() {
        ui.ctx().data_mut(|d| d.insert_temp(tab_key(), 3usize));
        ui.close();
        app.actions.push(Action::Open(Page::Extensions));
    }
}
fn graph(app: &App, ui: &mut Ui) {
    use std::time::{Duration, Instant};
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
    let id = egui::Id::unique("working-set");
    let interval = Duration::from_secs(u64::from(app.settings.memory_interval.clamp(1, 30)));
    let history = usize::from(app.settings.memory_history.clamp(15, 240));
    let (at, mut samples) = ui
        .ctx()
        .data(|d| d.get_temp::<(Instant, Vec<u64>)>(id))
        .unwrap_or_else(|| (Instant::now(), Vec::new()));
    if samples.is_empty() || at.elapsed() >= interval {
        let pid = Pid::from_u32(std::process::id());
        let mut system = System::new();
        system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[pid]),
            true,
            ProcessRefreshKind::nothing().with_memory(),
        );
        if let Some(proc) = system.process(pid) {
            samples.push(proc.memory());
            while samples.len() > history {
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
        let step = r.width() / history as f32;
        theme::text(
            ui,
            format!(
                "Пик {:.1} МБ · PID {}",
                high as f64 / 1048576.,
                std::process::id()
            ),
            theme::regular(13.),
            p.secondary,
        );
        if v > u64::from(app.settings.memory_warning_mb) * 1048576 {
            ui.colored_label(
                egui::Color32::from_rgb(240, 175, 66),
                "Превышен порог памяти",
            );
        }
        for (i, &n) in samples.iter().rev().take(history).enumerate() {
            let b = r.right_bottom() - egui::vec2((i as f32 + 0.5) * step, 0.);
            ui.painter().line_segment(
                [
                    b,
                    b - egui::vec2(0., r.height() * n as f32 / high.max(1) as f32),
                ],
                egui::Stroke::new((step * 0.8).max(1.), p.accent),
            );
        }
    } else {
        ui.label("Измерение недоступно");
    }
    ui.ctx().request_repaint_after(interval);
    ui.add_space(6.);
}

#[derive(Clone)]
enum FileCheck {
    Checking,
    Selected(String, std::path::PathBuf),
    Failed(&'static str),
    Cancelled,
}

fn anticensor(app: &mut App, ui: &mut Ui) {
    let p = app.palette;
    let key = egui::Id::unique("anticensor-local");
    let pending = ui.ctx().data(|d| d.get_temp::<FileCheck>(key));
    let mut changed = ui
        .checkbox(&mut app.settings.anticensor, "Включить AntiCensor")
        .changed();
    if app.settings.soloist_enabled {
        theme::paragraph(
            ui,
            "Soloist воспроизводит оригинал. Для замены включи встроенный плеер в настройках.",
            p.secondary,
        );
    }
    if let Some(now) = app
        .now_playing()
        .filter(|n| n.uri.starts_with("spotify:track:"))
    {
        theme::text(
            ui,
            format!("{} · {}", now.title, now.subtitle),
            theme::medium(15.),
            p.text,
        );
        if app.is_uncensored(&now) {
            ui.label("Сейчас играет замена");
        }
        if let Some(path) = app.settings.anticensor_files.get(&now.uri) {
            ui.label(
                path.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string(),
            );
            if theme::pill_button(ui, &p, "Отвязать файл", false).clicked() {
                app.settings.anticensor_files.remove(&now.uri);
                changed = true;
            }
        }
        if !matches!(pending, Some(FileCheck::Checking))
            && theme::pill_button(ui, &p, "Выбрать версию трека", false).clicked()
        {
            let ctx = ui.ctx().clone();
            ctx.data_mut(|d| d.insert_temp(key, FileCheck::Checking));
            std::thread::spawn(move || {
                let result = if let Some(path) = rfd::FileDialog::new()
                    .add_filter("Аудио", &["mp3", "ogg", "m4a", "flac", "wav"])
                    .pick_file()
                {
                    match crate::anticensor::check_local(&path, now.duration_ms) {
                        Ok(()) => FileCheck::Selected(now.uri, path),
                        Err(e) => FileCheck::Failed(e),
                    }
                } else {
                    FileCheck::Cancelled
                };
                ctx.data_mut(|d| d.insert_temp(key, result));
                ctx.request_repaint();
            });
        }
    } else {
        ui.label("Запусти трек, чтобы выбрать свою версию.");
    }
    match pending {
        Some(FileCheck::Selected(uri, path)) => {
            app.settings.anticensor_files.insert(uri, path);
            changed = true;
            ui.ctx().data_mut(|d| d.remove::<FileCheck>(key));
        }
        Some(FileCheck::Checking) => {
            ui.label("Выбор и проверка файла…");
        }
        Some(FileCheck::Failed(e)) => {
            ui.label(e);
        }
        _ => {}
    }
    if changed {
        app.actions.push(Action::SettingsChanged);
    }
    theme::paragraph(
        ui,
        "Изменения вступят в силу при перезапуске встроенного плеера.",
        p.secondary,
    );
    if theme::pill_button(ui, &p, "Перезапустить встроенный плеер", false).clicked()
    {
        app.actions.push(Action::RestartEngine);
    }
}
