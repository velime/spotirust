//! Lyrics Plus layout for the central pane. Fullscreen has independent controls.
use super::*;
use crate::lyrics::Lyrics;
use egui::{Id, Key, Ui, Vec2};
use std::sync::Arc;

fn local_key(uri: &str) -> Id {
    Id::unique(("lyrics-plus-local", uri))
}
pub(super) fn local(ui: &Ui, uri: &str) -> Option<Arc<Lyrics>> {
    ui.data(|d| d.get_temp::<Arc<Lyrics>>(local_key(uri)))
}

fn pasted(text: &str) -> Option<Lyrics> {
    if text.trim().is_empty() || text.len() > 128 * 1024 || text.lines().count() > 3000 {
        return None;
    }
    // Bound repeated LRC timestamps before expanding them into separate lines.
    if text.lines().any(|line| line.matches('[').count() > 32) {
        return None;
    }
    let mut lines = crate::lyrics::parse_lrc(text);
    let synced = !lines.is_empty();
    if !synced {
        lines = text
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| crate::lyrics::Line {
                text: s.to_owned(),
                ..Default::default()
            })
            .collect();
    }
    if lines.len() > 3000 || !lines.iter().any(|line| !line.text.is_empty()) {
        return None;
    }
    Some(Lyrics {
        lines,
        synced,
        ..Default::default()
    })
}

fn override_menu(app: &mut App, ui: &mut Ui) {
    let Some(now) = app.now_playing() else { return };
    let key = local_key(&now.uri);
    let draft = key.with("draft");
    ui.collapsing("Свой текст или LRC", |ui| {
        ui.label("Только для этой песни, до закрытия клиента.");
        let mut text = ui.data(|d| d.get_temp::<String>(draft)).unwrap_or_default();
        let pending = key.with("reading");
        if ui.data(|d| d.get_temp::<bool>(pending)).unwrap_or(false) {
            ui.label("Чтение файла…");
        } else if theme::pill_button(ui, &app.palette, "Открыть LRC или TXT", false).clicked()
        {
            let ctx = ui.ctx().clone();
            ctx.data_mut(|d| d.insert_temp(pending, true));
            std::thread::spawn(move || {
                use std::io::Read;
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("Текст UTF-8", &["lrc", "txt"])
                    .pick_file()
                {
                    let mut raw = String::new();
                    let ok = std::fs::File::open(path)
                        .and_then(|f| f.take(128 * 1024 + 1).read_to_string(&mut raw))
                        .is_ok();
                    let raw = raw.trim_start_matches('\u{feff}');
                    ctx.data_mut(|d| {
                        if ok && pasted(raw).is_some() {
                            d.insert_temp(draft, raw.to_owned());
                            d.remove::<bool>(key.with("error"));
                        } else {
                            d.insert_temp(key.with("error"), true);
                        }
                    });
                }
                ctx.data_mut(|d| d.remove::<bool>(pending));
                ctx.request_repaint();
            });
        }
        let response = ui.add(
            egui::TextEdit::multiline(&mut text)
                .char_limit(64000)
                .desired_width(ui.available_width())
                .desired_rows(5)
                .hint_text("Вставь текст или строки с метками [00:01.00]"),
        );
        if response.changed() {
            ui.data_mut(|d| {
                d.insert_temp(draft, text.clone());
                d.remove::<bool>(key.with("error"));
            });
        }
        let custom = local(ui, &now.uri).is_some();
        if theme::pill_button(ui, &app.palette, "Применить текст", false).clicked() {
            if let Some(value) = pasted(&text) {
                ui.data_mut(|d| {
                    d.insert_temp(key, Arc::new(value));
                    d.remove::<bool>(key.with("error"));
                });
                app.actions.push(Action::FollowLyrics);
            } else {
                ui.data_mut(|d| d.insert_temp(key.with("error"), true));
            }
        }
        if ui
            .data(|d| d.get_temp::<bool>(key.with("error")))
            .unwrap_or_default()
        {
            ui.label("Проверь текст. Максимум 3000 строк и 128 КБ.");
        }
        if custom && theme::pill_button(ui, &app.palette, "Вернуть исходный текст", false).clicked()
        {
            ui.data_mut(|d| {
                d.remove::<Arc<Lyrics>>(key);
                d.remove::<String>(draft);
                d.remove::<bool>(key.with("error"));
            });
            app.actions.push(Action::FollowLyrics);
        }
    });
}

#[derive(Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PlusSettings {
    cover: bool,
    #[serde(rename = "word_sync")]
    pub(crate) karaoke: bool,
    pub(crate) source: crate::lyrics::KaraokeSource,
    align: u8,
    fade: bool,
    hover: bool,
    tinted: bool,
    background: [u8; 3],
    active: [u8; 3],
    inactive: [u8; 3],
    highlight: [u8; 3],
    before: u8,
    after: u8,
    compact: bool,
}

impl Default for PlusSettings {
    fn default() -> Self {
        Self {
            cover: true,
            karaoke: true,
            source: crate::lyrics::KaraokeSource::Auto,
            align: 0,
            fade: true,
            hover: true,
            tinted: false,
            background: [0; 3],
            active: [255; 3],
            inactive: [74; 3],
            highlight: [28; 3],
            compact: false,
            before: 2,
            after: 4,
        }
    }
}

fn color([r, g, b]: [u8; 3]) -> Color32 {
    Color32::from_rgb(r, g, b)
}

pub(crate) fn plus_options(app: &mut App, ui: &mut Ui) {
    override_menu(app, ui);
    super::super::extensions::lyrics_options(app, ui);
    let local_text = app.now_playing().and_then(|now| local(ui, &now.uri));
    let s = &mut app.settings.lyrics_plus;
    let old = *s;
    ui.checkbox(&mut s.cover, "Показывать обложку");
    ui.checkbox(&mut s.karaoke, "Караоке по словам");
    let mut refresh = false;
    if s.karaoke {
        use crate::lyrics::KaraokeSource::*;
        ui.label("Где искать разметку слов");
        ui.horizontal_wrapped(|ui| {
            for (provider, label) in [(Auto, "Авто"), (LrcRed, "lrc.red"), (Netease, "NetEase")]
            {
                ui.selectable_value(&mut s.source, provider, label);
            }
        });
        if local_text.is_none()
            && !app.word_searching
            && theme::pill_button(ui, &app.palette, "Искать заново", false).clicked()
        {
            refresh = true;
        }
    }
    ui.label("Выравнивание");
    ui.horizontal_wrapped(|ui| {
        for (i, label) in ["Слева", "По центру", "Справа"].into_iter().enumerate()
        {
            ui.selectable_value(&mut s.align, i as u8, label);
        }
    });
    ui.checkbox(&mut s.compact, "Компактный режим");
    if s.compact {
        ui.add(egui::Slider::new(&mut s.before, 0..=8).text("Строк до"));
        ui.add(egui::Slider::new(&mut s.after, 0..=12).text("Строк после"));
    }
    ui.checkbox(&mut s.fade, "Затухание у краёв");
    ui.checkbox(&mut s.hover, "Подсвечивать строку под курсором");
    ui.checkbox(&mut s.tinted, "Фон в цвет обложки");
    for (name, value) in [
        ("Фон", &mut s.background),
        ("Активная строка", &mut s.active),
        ("Остальной текст", &mut s.inactive),
        ("Выделение", &mut s.highlight),
    ] {
        ui.push_id(name, |ui| {
            ui.horizontal(|ui| {
                ui.color_edit_button_srgb(value);
                ui.label(name);
            })
        });
    }
    if theme::pill_button(ui, &app.palette, "Сбросить оформление", false).clicked()
    {
        *s = PlusSettings::default();
    }
    if s.karaoke && (refresh || old.source != s.source || !old.karaoke) {
        app.settings.lyrics_plain = false;
        if local_text.is_none() {
            app.actions.push(Action::RefreshKaraoke);
        }
    }
    if old != *s {
        app.lyrics_line_shown = None;
        app.actions.push(Action::SettingsChanged);
    }
}

#[derive(Clone, Default)]
struct Find {
    visible: bool,
    query: String,
    index: usize,
    jump: bool,
}

fn toolbar(app: &mut App, ui: &mut Ui, area: Rect, find: &mut Find, now: &NowPlaying) {
    let p = theme::Palette::dark();
    let pitch = (area.width() / 7.).clamp(20., 52.);
    let height = pitch.min(44.);
    let bar = Rect::from_center_size(area.center(), vec2(pitch * 7., height + 10.));
    ui.painter().rect_filled(bar, 30., Color32::from_gray(17));
    let mut focus = false;
    if ui.input(|i| i.modifiers.command && i.modifiers.shift && i.key_pressed(Key::F)) {
        find.visible = true;
        focus = true;
    }
    let was_searching = find.visible;
    let pref = app.settings.lyrics_plus;
    let custom = local(ui, &now.uri);
    let words = custom
        .as_deref()
        .or_else(|| app.lyrics.get().and_then(Option::as_ref))
        .is_some_and(Lyrics::has_words);
    let plain = app.settings.lyrics_plain;
    let hint = if app.word_searching {
        "Ищу разметку по словам…"
    } else if words {
        "Караоке по словам"
    } else if custom.is_some() {
        "В своём тексте нет времени слов"
    } else if app.word_unavailable {
        "Источник недоступен · повторить поиск"
    } else {
        "Найти караоке по словам"
    };
    for (i, (icon, description, active)) in [
        (Icon::PictureInPicture, "Обложка", !pref.cover),
        (Icon::AudioLines, hint, words && pref.karaoke && !plain),
        (
            Icon::ListMusic,
            "Синхронизация",
            !plain && !(words && pref.karaoke),
        ),
        (Icon::LayoutList, "Обычный текст", plain),
        (Icon::Search, "Найти в тексте (Ctrl+Shift+F)", find.visible),
        (Icon::Settings, "Настройки Lyrics Plus", false),
        (Icon::X, "Закрыть Lyrics Plus", false),
    ]
    .into_iter()
    .enumerate()
    {
        let r = Rect::from_center_size(
            pos2(bar.left() + pitch * (i as f32 + 0.5), bar.center().y),
            Vec2::splat(height),
        );
        let b = ui.interact(r, ui.scope_id().with(("lyrics-tool", i)), Sense::click());
        b.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, description));
        if active || b.hovered() {
            ui.painter().circle_filled(
                r.center(),
                height * 0.5,
                if active {
                    Color32::from_gray(133)
                } else {
                    Color32::from_gray(48)
                },
            );
        }
        let ink = if active {
            Color32::BLACK
        } else if b.hovered() {
            Color32::WHITE
        } else {
            Color32::from_gray(165)
        };
        theme::paint_icon(ui, icon, r, 18., ink);
        let b = b
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(description);
        if i == 5 {
            egui::Popup::menu(&b).show(|ui| {
                ui.set_width(326.);
                egui::ScrollArea::vertical()
                    .max_height((ui.ctx().content_rect().height() - 190.).clamp(135., 615.))
                    .show(ui, |ui| {
                        theme::text(ui, "Lyrics Plus", theme::bold(18.), app.palette.text);
                        if custom.is_some() {
                            ui.label("Источник · Свой текст");
                        } else if let Loadable::Loaded(Some(l)) = &app.lyrics
                            && let Some(src) = l.source
                        {
                            ui.label(format!("Источник · {}", src.name()));
                        }
                        if timed_song(app).is_some() {
                            ui.label("Сдвиг для этой записи");
                            ui.horizontal(|ui| timing_controls(app, ui, &p));
                        }
                        plus_options(app, ui);
                    });
            });
        }
        if b.clicked() {
            match i {
                0 => app.settings.lyrics_plus.cover = !pref.cover,
                1..=3 => {
                    app.settings.lyrics_plain = i == 3;
                    app.settings.lyrics_plus.karaoke = i == 1;
                    if i == 1 && !words && !app.word_searching && custom.is_none() {
                        app.actions.push(Action::RefreshKaraoke);
                    }
                }
                4 => {
                    find.visible = !find.visible;
                    focus = find.visible;
                }
                6 => toggle(app),
                _ => {}
            }
            if i < 4 {
                app.lyrics_line_shown = None;
                app.actions.push(Action::SettingsChanged);
                app.actions.push(Action::FollowLyrics);
            }
        }
    }
    if area.width() > bar.width() + 86.
        && theme::icon_button_in_cell(
            ui,
            ui.scope_id().with("lyrics-full"),
            Rect::from_center_size(area.right_center() - vec2(16., 0.), Vec2::splat(32.)),
            Icon::Expand,
            16.,
            p.secondary,
            p.text,
            false,
            &gettext(app.locale, "Full screen lyrics"),
        )
        .clicked()
    {
        app.actions.push(Action::SetLyricsFullscreen(true));
    }
    if find.visible {
        let r = Rect::from_center_size(
            bar.center() + vec2(0., 54.),
            vec2(area.width().min(355.), 36.),
        );
        let mut row = ui.new_child(
            UiBuilder::new()
                .max_rect(r)
                .layout(Layout::left_to_right(Align::Center)),
        );
        let field = row.add(
            egui::TextEdit::singleline(&mut find.query)
                .desired_width((r.width() - 110.).max(40.))
                .hint_text("Найти в тексте"),
        );
        if focus {
            field.request_focus();
        }
        let enter = field.lost_focus() && row.input(|i| i.key_pressed(Key::Enter));
        let prev = theme::icon_button(
            &mut row,
            Icon::ChevronUp,
            15.,
            p.text,
            p.secondary,
            "Предыдущее",
        )
        .clicked();
        let next = theme::icon_button(
            &mut row,
            Icon::ChevronDown,
            15.,
            p.text,
            p.secondary,
            "Следующее",
        )
        .clicked();
        let matches = custom
            .as_deref()
            .or_else(|| app.lyrics.get().and_then(Option::as_ref))
            .map_or(0, |l| {
                let q = find.query.trim().to_lowercase();
                l.lines
                    .iter()
                    .filter(|l| !q.is_empty() && l.text.to_lowercase().contains(&q))
                    .count()
            });
        if field.changed() {
            find.index = 0;
        }
        if matches > 0 {
            if prev || (enter && row.input(|i| i.modifiers.shift)) {
                find.index = (find.index + matches - 1) % matches;
            } else if next || enter {
                find.index = (find.index + 1) % matches;
            }
            if field.changed() || prev || next || enter {
                find.jump = true;
                app.actions.push(Action::PauseLyricsFollow);
            }
            if enter {
                field.request_focus();
            }
            row.label(format!("{}/{}", find.index + 1, matches));
        } else {
            row.label("0");
        }
        if row.input(|i| i.key_pressed(Key::Escape)) {
            find.visible = false;
            field.surrender_focus();
        }
    }
    if was_searching && !find.visible && !find.query.trim().is_empty() {
        find.jump = false;
        app.actions.push(Action::FollowLyrics);
    }
}

fn page_columns(view: Rect, cover: bool) -> (Option<Rect>, Rect) {
    if !cover || view.width() < 586. || view.height() < 300. {
        return (None, view);
    }
    let side = (view.width() * 0.345).min(view.height() * 0.61).min(450.);
    let x = view.left() + (view.width() * 0.042).min(44.);
    let y = (view.center().y - side * 0.5 - view.height() * 0.106).max(view.top());
    let art = Rect::from_min_size(pos2(x, y), Vec2::splat(side));
    let words = Rect::from_min_max(
        pos2(art.right() + (view.width() * 0.022).min(28.), view.top()),
        view.max,
    );
    (Some(art), words)
}

fn cover(app: &mut App, ui: &mut Ui, now: &NowPlaying, rect: Rect) {
    let p = theme::Palette::dark();
    widgets::playing_cover(
        ui,
        &p,
        app.backend.art(),
        "lyrics-plus-cover",
        now.art_url.as_deref().or(now.art_small.as_deref()),
        rect,
        8.,
    );
    let b = ui
        .interact(rect, ui.scope_id().with("plus-cover"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(gettext(app.locale, "Full screen lyrics"));
    if b.clicked() {
        app.actions.push(Action::SetLyricsFullscreen(true));
    }
    if let Some(item) = app.now_playing_item() {
        let context = app.editable_context_playlist();
        fastframe_ui::Menu::new().show_context(&b, |menu| {
            widgets::item_menu(menu, app, &item, context.as_ref(), None)
        });
    }
    let words = Rect::from_min_size(rect.left_bottom() + vec2(0., 15.), vec2(rect.width(), 84.));
    let mut sub = ui.new_child(
        UiBuilder::new()
            .max_rect(words)
            .layout(Layout::top_down(Align::Center)),
    );
    sub.set_clip_rect(words.intersect(ui.clip_rect()));
    sub.spacing_mut().item_spacing.y = 5.;
    clickable_track_text(
        app,
        &mut sub,
        now,
        theme::medium(15.),
        Color32::from_gray(190),
        Align::Center,
    );
}

fn shaded(tint: Color32) -> Color32 {
    Color32::from_rgb(tint.r() / 5, tint.g() / 5, tint.b() / 5)
}

pub(super) fn page(app: &mut App, ui: &mut Ui) {
    let width = ui.available_width();
    let height = (ui.clip_rect().bottom() - ui.cursor().min.y - 48.).max(156.);
    let (page, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let prefs = app.settings.lyrics_plus;
    let bg = if prefs.tinted {
        app.now_playing_tint()
            .map(shaded)
            .unwrap_or(color(prefs.background))
    } else {
        color(prefs.background)
    };
    ui.painter().rect_filled(ui.clip_rect(), 0., bg);
    let Some(now) = app.now_playing() else {
        let mut pane = ui.new_child(UiBuilder::new().max_rect(page));
        controls(app, &mut pane);
        fullscreen_contents(app, &mut pane);
        return;
    };
    let key = Id::unique(("lyrics-find", &now.uri));
    let mut find = ui.data(|d| d.get_temp::<Find>(key)).unwrap_or_default();
    let tools = Rect::from_min_size(page.min, vec2(width, 70.));
    toolbar(app, ui, tools, &mut find, &now);
    if !find.visible && app.settings.lyrics_plus.karaoke && !app.settings.lyrics_plain {
        let custom = local(ui, &now.uri);
        let got = custom
            .as_deref()
            .or_else(|| app.lyrics.get().and_then(Option::as_ref));
        let mode = if custom.is_none() && app.word_searching {
            "Ищу разметку по словам…"
        } else if got.is_some_and(Lyrics::has_words) {
            "Караоке по словам"
        } else if custom.is_none() && app.word_unavailable {
            "Источник разметки недоступен"
        } else if got.is_some_and(|l| l.synced) {
            "Синхронизация по строкам"
        } else if got.is_some_and(|l| !l.instrumental) {
            "Без синхронизации"
        } else {
            ""
        };
        if !mode.is_empty() {
            let from = got.and_then(|l| l.source).map(|s| s.name()).unwrap_or("");
            let label = if from.is_empty() {
                mode.to_owned()
            } else {
                format!("{from} · {mode}")
            };
            ui.painter().text(
                pos2(page.center().x, page.top() + 71.),
                egui::Align2::CENTER_CENTER,
                label,
                theme::medium(12.),
                Color32::from_gray(166),
            );
        }
    }
    let view = Rect::from_min_max(
        page.min + vec2(0., if find.visible { 118. } else { 78. }),
        page.max + vec2(0., 42.),
    );
    let (art, words) = page_columns(view, app.settings.lyrics_plus.cover);
    if let Some(rect) = art {
        cover(app, ui, &now, rect);
    }
    let mut pane = ui.new_child(
        UiBuilder::new()
            .max_rect(words)
            .layout(Layout::top_down(Align::Min)),
    );
    pane.set_clip_rect(ui.clip_rect().intersect(words));
    if let Some(value) = local(ui, &now.uri) {
        rows(app, &mut pane, &now, &value, &mut find);
    } else {
        match &app.lyrics {
            Loadable::Loaded(Some(lyrics)) if !lyrics.instrumental && !lyrics.lines.is_empty() => {
                let lyrics = lyrics.clone();
                rows(app, &mut pane, &now, &lyrics, &mut find);
            }
            Loadable::Loading | Loadable::NotLoaded if app.network_reachable => {
                pane.add_space(words.height() * 0.04);
                for scale in [0.86, 0.64, 0.95, 0.55, 0.78, 0.44, 0.92, 0.72] {
                    let (r, _) = pane.allocate_exact_size(
                        vec2((words.width() - 16.).max(1.) * scale, 39.),
                        Sense::hover(),
                    );
                    pane.painter().rect_filled(r, 9., Color32::from_gray(21));
                    pane.add_space(28.);
                }
            }
            _ => fullscreen_contents(app, &mut pane),
        }
    }
    ui.data_mut(|d| d.insert_temp(key, find));
}

fn rows(app: &mut App, ui: &mut Ui, now: &NowPlaying, lyrics: &Lyrics, find: &mut Find) {
    let viewport = ui.max_rect();
    let prefs = app.settings.lyrics_plus;
    let size = (viewport.width() * 0.065).clamp(23., 39.)
        * f32::from(app.settings.lyrics_size.clamp(16, 34))
        / 24.;
    let synced = lyrics.synced && !app.settings.lyrics_plain;
    let offset = app.lyrics_offset(now) - app.settings.lyrics_delay.clamp(-5000, 5000);
    let sung_at = shifted(now.position_ms, offset);
    let active = if synced {
        lyrics.active_line(sung_at)
    } else {
        None
    };
    let position = lyrics_position(synced, active, now.position_ms, now.duration_ms);
    let scrolling = ui.rect_contains_pointer(viewport)
        && ui.input(|i| {
            i.smooth_scroll_delta.y != 0.0
                || (i.pointer.primary_down() && i.pointer.delta().y != 0.)
        });
    if scrolling && app.lyrics_following {
        app.actions.push(Action::PauseLyricsFollow);
    }
    let following = app.lyrics_following && !scrolling && !find.jump;
    let follow = following && app.lyrics_line_shown != Some(position);
    if !app
        .actions
        .iter()
        .any(|a| matches!(a, Action::FollowLyrics))
    {
        app.actions.push(Action::LyricsLineShown(position));
    }
    let animate = crate::motion::scroll(ui.ctx(), 0.38);
    let active_ink = color(prefs.active);
    let quiet = color(prefs.inactive);
    let term = if find.visible {
        find.query.trim().to_lowercase()
    } else {
        String::new()
    };
    let mut matches = 0;
    let mut visible = false;
    let anchor = viewport.height() * 0.33;
    let compact = prefs.compact && synced && following && term.is_empty();
    let focus = active.unwrap_or_default();
    let top = (anchor - size * 0.65).max(0.);
    let gap = (size * 0.58).max(9.);
    ui.spacing_mut().scroll.fade.strength = 0.;
    egui::ScrollArea::vertical()
        .id_salt(("lyrics-plus", &now.uri, synced, compact))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            if synced {
                ui.add_space(top);
            }
            for (idx, line) in lyrics.lines.iter().enumerate() {
                if compact
                    && (idx < focus.saturating_sub(prefs.before as usize)
                        || idx > focus + prefs.after as usize)
                {
                    continue;
                }
                let current = active == Some(idx);
                let found = !term.is_empty() && line.text.to_lowercase().contains(&term);
                let selected = found && matches == find.index;
                if found {
                    matches += 1;
                }
                let lit = ui.ctx().animate_bool_with_time(
                    ui.scope_id().with(("plus-line", idx)),
                    current,
                    crate::motion::seconds(ui.ctx(), 0.24),
                );
                let fg = if !synced || selected {
                    active_ink
                } else {
                    blend(quiet, active_ink, lit)
                };
                let wrap = (ui.available_width() - 30.).max(8.);
                let font = theme::bold(size);
                let text = if line.text.is_empty() && synced {
                    "♪"
                } else {
                    &line.text
                };
                let g = if prefs.karaoke && current {
                    sung_galley(
                        ui.painter(),
                        line,
                        lyrics.lines.get(idx + 1).and_then(|l| l.at_ms),
                        sung_at,
                        font.clone(),
                        wrap,
                        Filling {
                            quiet,
                            bright: active_ink,
                        },
                    )
                } else {
                    None
                }
                .unwrap_or_else(|| {
                    crate::bidi::layout(ui.painter(), text, font, fg, wrap, usize::MAX, None)
                });
                let (r, b) = ui.allocate_exact_size(
                    vec2(ui.available_width(), g.size().y + gap),
                    if synced {
                        Sense::click()
                    } else {
                        Sense::hover()
                    },
                );
                if current {
                    visible = ui.is_rect_visible(r);
                }
                if ui.is_rect_visible(r) {
                    let fade = if prefs.fade && synced {
                        ((r.center().y - viewport.top()).min(viewport.bottom() - r.center().y)
                            / (size * 2.7))
                            .clamp(0., 1.)
                    } else {
                        1.
                    };
                    if found || (synced && prefs.hover && b.hovered()) {
                        ui.painter().rect_filled(
                            r,
                            14.,
                            color(prefs.highlight).gamma_multiply(if found && !selected {
                                0.52
                            } else {
                                1.
                            }),
                        );
                    }
                    let mut painter = ui.painter().clone();
                    painter.set_opacity(fade);
                    let x = match prefs.align {
                        1 => r.center().x - g.size().x / 2.,
                        2 => r.right() - 15. - g.size().x,
                        _ => r.left() + 15.,
                    };
                    painter.galley(pos2(x, r.center().y - g.size().y / 2.), g, fg);
                    if synced
                        && b.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
                        && let Some(at) = line.at_ms
                    {
                        app.actions.push(Action::Seek(shifted(at, -offset)));
                        app.actions.push(Action::FollowLyrics);
                    }
                }
                if selected && find.jump {
                    ui.scroll_to_rect_animation(r, Some(Align::Center), animate);
                } else if follow && idx == focus {
                    let target =
                        Rect::from_min_size(pos2(r.left(), r.center().y - anchor), vec2(1., 1.));
                    ui.scroll_to_rect_animation(target, Some(Align::Min), animate);
                }
            }
            if let Some(source) = lyrics.source {
                credit(ui, app.locale, source, quiet);
            }
            if synced {
                ui.add_space((viewport.height() - anchor).max(0.));
            } else if follow && !prefs.karaoke {
                show_unsynced_position(
                    ui,
                    viewport.height(),
                    now.position_ms,
                    now.duration_ms,
                    Some(animate),
                );
            }
        });
    find.jump = false;
    if !following && !find.visible {
        let r = Rect::from_center_size(viewport.right_bottom() - vec2(96., 28.), vec2(172., 36.));
        let mut child = ui.new_child(UiBuilder::new().max_rect(r));
        if theme::pill_button(
            &mut child,
            &app.palette,
            &pgettext(app.locale, "lyrics", "Follow"),
            false,
        )
        .clicked()
        {
            app.actions.push(Action::FollowLyrics);
        }
    }
    if synced
        && now.playing
        && let Some(next) = lyrics
            .lines
            .iter()
            .filter_map(|l| l.at_ms)
            .find(|at| *at > sung_at)
    {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(u64::from(next - sung_at)));
    }
    if prefs.karaoke {
        repaint_while_filling(ui.ctx(), app, now, lyrics, active, visible, sung_at);
    }
}

/// Short, independent preview. It must not move the central reader's scroll anchor.
pub(super) fn preview(app: &mut App, ui: &mut Ui) {
    let Some(now) = app.now_playing() else { return };
    let ink = to_come(app.tint_for(now.art_small.as_deref().or(now.art_url.as_deref())));
    let custom = local(ui, &now.uri);
    let Some(lyrics) = custom
        .as_deref()
        .or_else(|| app.lyrics.get().and_then(Option::as_ref))
    else {
        return;
    };
    if lyrics.instrumental || lyrics.lines.is_empty() {
        return;
    }
    let offset = app.lyrics_offset(&now) - app.settings.lyrics_delay.clamp(-5000, 5000);
    let at = shifted(now.position_ms, offset);
    let start = lyrics.active_line(at).unwrap_or_default();

    Frame::new()
        .inner_margin(Margin::symmetric(16, 0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            theme::text(
                ui,
                "Предпросмотр текста",
                theme::semibold(16.),
                app.palette.text,
            );
            ui.add_space(13.);
            let width = ui.available_width();
            let size = (width * 0.066).clamp(17., 24.);
            let mut seek = None;
            for (i, line) in lyrics
                .lines
                .iter()
                .skip(start)
                .filter(|l| !l.text.is_empty())
                .take(3)
                .enumerate()
            {
                let color = if i == 0 {
                    Color32::WHITE
                } else if i == 1 {
                    ink
                } else {
                    ink.gamma_multiply(0.55)
                };
                let galley =
                    widgets::ellipsized(ui, &line.text, theme::bold(size), color, width, 3);
                let b = ui.add(egui::Label::new(galley).sense(Sense::click()));
                if let Some(time) = line.at_ms
                    && b.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
                {
                    seek = Some(shifted(time, -offset));
                }
                ui.add_space(7.);
            }
            if let Some(time) = seek {
                app.actions
                    .extend([Action::Seek(time), Action::FollowLyrics]);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn layout_keeps_lyrics_readable_when_resized() {
        for width in [250., 585., 600., 720., 975., 1440.] {
            let view = Rect::from_min_size(pos2(52., 70.), vec2(width, 700.));
            let (cover, words) = page_columns(view, true);
            assert!(words.width() >= width.min(300.));
            if let Some(square) = cover {
                assert!(square.right() < words.left() && square.bottom() + 84. <= view.bottom());
                assert!((square.width() - square.height()).abs() < 0.1);
            }
            assert_eq!(page_columns(view, false), (None, view));
        }
    }

    #[test]
    fn local_lyrics_decode_offsets_or_stay_plain() {
        let text = pasted("[00:05.00]Beta\n[00:02.30]Alpha").unwrap();
        assert_eq!(text.active_line(2300), Some(0));
        assert_eq!(text.active_line(5000), Some(1));
        assert_eq!(text.lines[0].text, "Alpha");
        let text = pasted("Alpha\nBeta").unwrap();
        assert!(!text.synced);
        assert!(pasted("  ").is_none());
        assert!(pasted(&format!("{}Alpha", "[00:05]".repeat(33))).is_none());
        assert!(pasted(&"A\n".repeat(3001)).is_none());
    }

    #[test]
    fn older_lyrics_preferences_keep_new_defaults() {
        let settings: PlusSettings = serde_json::from_str(r#"{"karaoke":true}"#).unwrap();
        assert!(settings.cover && settings.karaoke && settings.fade);
        assert!(settings.align == 0 && settings.after == 4);
    }
}
