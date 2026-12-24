//! The Downloads page: the songs being saved, and where and how.

use egui::{Align, Align2, CornerRadius, Frame, Layout, Margin, Rect, Sense, Vec2, pos2, vec2};

use super::widgets;
use crate::app::App;
use crate::downloads::{Entry, Failure, Quality, Status, Tools};
use crate::i18n::{Locale, gettext, ngettext};
use crate::model::Action;
use crate::theme::{self, Icon};

const ROW: f32 = 64.0;
const COVER: f32 = 48.0;

pub fn page(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let locale = app.locale;
    ui.add_space(12.0);
    theme::text(
        ui,
        gettext(locale, "Downloads"),
        theme::bold(30.0),
        palette.text,
    );
    ui.add_space(4.0);
    theme::paragraph(
        ui,
        &gettext(
            locale,
            "Songs are saved from matching recordings on YouTube, with their names and covers from Spotify. Save only what you have the right to.",
        ),
        palette.secondary,
    );
    ui.add_space(14.0);
    quality(app, ui);
    ui.add_space(6.0);
    folder(app, ui);
    ui.add_space(14.0);
    tools(app, ui);

    if app.downloads.reading > 0 {
        widgets::loading_row(ui, &palette, locale);
        ui.add_space(8.0);
    }
    if app.downloads.entries().is_empty() {
        if app.downloads.reading == 0 {
            widgets::empty_state(
                ui,
                &palette,
                Icon::Download,
                &gettext(locale, "No downloads yet"),
                &gettext(
                    locale,
                    "Choose Download in the menu of a song, an album or a playlist.",
                ),
            );
        }
        return;
    }
    let entries = app.downloads.entries();
    let unfinished = app.downloads.unfinished();
    let finished = entries.len() > unfinished;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        if unfinished > 0
            && theme::soft_button(
                ui,
                &palette,
                Some(Icon::X),
                &gettext(locale, "Cancel all"),
                false,
            )
            .clicked()
        {
            app.actions.push(Action::CancelDownloads);
        }
        if finished
            && theme::soft_button(
                ui,
                &palette,
                Some(Icon::Trash),
                &gettext(locale, "Clear finished"),
                false,
            )
            .clicked()
        {
            app.actions.push(Action::ClearDownloads);
        }
    });
    ui.add_space(8.0);
    // What moves comes first, then what waits, then what is over.
    let mut order: Vec<usize> = (0..entries.len()).collect();
    order.sort_by_key(|&index| match entries[index].status {
        Status::Searching | Status::Downloading(_) | Status::Converting => 0,
        Status::Waiting => 1,
        Status::Failed(_) => 2,
        Status::Done(_) => 3,
        Status::Cancelled => 4,
    });
    ui.spacing_mut().item_spacing.y = 0.0;
    for index in order {
        row(app, ui, index);
    }
}

/// The quality choices, on this page and in Settings.
pub fn quality(app: &mut App, ui: &mut egui::Ui) {
    let choices = Quality::ALL.map(|quality| (quality, quality.label()));
    if let Some(quality) =
        widgets::wrapped_chips(ui, &app.palette, &choices, app.settings.download_quality)
    {
        app.actions.push(Action::SetDownloadQuality(quality));
    }
}

/// The folder songs go to, on this page and in Settings.
pub fn folder(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let locale = app.locale;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
        if theme::soft_button(ui, &palette, None, &gettext(locale, "Choose folder"), false)
            .clicked()
        {
            app.actions.push(Action::ChooseDownloadFolder);
        }
        let Some(folder) = app.settings.download_folder() else {
            return;
        };
        if theme::soft_button(
            ui,
            &palette,
            Some(Icon::ExternalLink),
            &gettext(locale, "Open folder"),
            false,
        )
        .clicked()
        {
            app.actions.push(Action::OpenDownloadFolder(folder.clone()));
        }
        theme::subtle(ui, &palette, &folder.display().to_string());
    });
}

/// What the helper programs still need, while they need anything.
fn tools(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let locale = app.locale;
    let state = app.downloads.tools.clone();
    if matches!(state, Tools::Unchecked | Tools::Checking | Tools::Ready) {
        return;
    }
    Frame::new()
        .fill(palette.surface)
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if !crate::downloads::tools::INSTALLABLE {
                theme::text(
                    ui,
                    gettext(locale, "Install yt-dlp and ffmpeg to save songs"),
                    theme::semibold(15.0),
                    palette.text,
                );
                ui.add_space(8.0);
                if theme::pill_button(ui, &palette, &gettext(locale, "Try again"), true).clicked()
                {
                    app.actions.push(Action::CheckDownloadTools);
                }
                return;
            }
            theme::text(
                ui,
                gettext(locale, "Saving songs needs three free programs"),
                theme::semibold(15.0),
                palette.text,
            );
            ui.add_space(2.0);
            theme::paragraph(
                ui,
                &gettext(
                    locale,
                    "yt-dlp, deno and ffmpeg are downloaded once from their GitHub releases, about 190 MB, and checked before use.",
                ),
                palette.secondary,
            );
            if let Tools::Failed(error) = &state {
                ui.add_space(6.0);
                theme::paragraph(ui, error, palette.danger);
            }
            ui.add_space(10.0);
            if let Tools::Installing { received, total } = state {
                let part = if total == 0 {
                    0.0
                } else {
                    received as f32 / total as f32
                };
                let (rect, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 4.0), Sense::hover());
                bar(ui, rect, part, &palette);
                ui.add_space(6.0);
                theme::subtle(
                    ui,
                    &palette,
                    &format!(
                        "{} / {}",
                        crate::storage::format_bytes(received),
                        crate::storage::format_bytes(total)
                    ),
                );
            } else {
                let label = if matches!(state, Tools::Failed(_)) {
                    gettext(locale, "Try again")
                } else {
                    gettext(locale, "Download programs")
                };
                if theme::pill_button(ui, &palette, &label, true).clicked() {
                    app.actions.push(Action::InstallDownloadTools);
                }
            }
        });
    ui.add_space(16.0);
}

fn bar(ui: &egui::Ui, rect: Rect, part: f32, palette: &theme::Palette) {
    let painter = ui.painter();
    painter.rect_filled(rect, 2.0, palette.surface_active);
    let mut filled = rect;
    filled.set_width(rect.width() * part.clamp(0.0, 1.0));
    painter.rect_filled(filled, 2.0, palette.accent);
}

fn row(app: &mut App, ui: &mut egui::Ui, index: usize) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
    // A long playlist has thousands of rows and shows a dozen.
    if !ui.is_rect_visible(rect) {
        return;
    }
    let palette = app.palette;
    let locale = app.locale;
    let Entry { order, status } = app.downloads.entries()[index].clone();
    if response.contains_pointer() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(6), palette.surface);
    }
    let cover = Rect::from_center_size(
        pos2(rect.left() + 8.0 + COVER / 2.0, rect.center().y),
        Vec2::splat(COVER),
    );
    widgets::paint_cover(
        ui,
        &palette,
        order.song.cover.as_deref(),
        cover,
        4.0,
        Icon::Music,
        Some(app.backend.art()),
    );

    let controls = Rect::from_min_max(pos2(rect.right() - 96.0, rect.top()), rect.max);
    ui.scope_builder(
        egui::UiBuilder::new()
            .id_salt(("download", order.id))
            .max_rect(controls)
            .layout(Layout::right_to_left(Align::Center)),
        |ui| {
            ui.add_space(8.0);
            let mut button = |icon, label: &str, action: Action| {
                if theme::icon_button(ui, icon, 18.0, palette.secondary, palette.text, label)
                    .clicked()
                {
                    app.actions.push(action);
                }
            };
            match &status {
                Status::Done(path) => button(
                    Icon::ExternalLink,
                    &gettext(locale, "Open folder"),
                    Action::OpenDownloadFolder(
                        path.parent().unwrap_or(path.as_path()).to_path_buf(),
                    ),
                ),
                Status::Failed(_) | Status::Cancelled => button(
                    Icon::Refresh,
                    &gettext(locale, "Try again"),
                    Action::RetryDownload(order.id),
                ),
                _ => button(
                    Icon::X,
                    &gettext(locale, "Cancel"),
                    Action::CancelDownload(order.id),
                ),
            }
        },
    );

    let left = cover.right() + 12.0;
    let right = controls.left() - 8.0;
    // The status takes the right third, under the title where that is tight.
    let status_width = ((right - left) * 0.4).min(280.0);
    let text_right = right - status_width - 12.0;
    let painter = ui.painter().with_clip_rect(rect);
    let line = |y: f32, text: &str, font, color| {
        let galley =
            crate::bidi::layout(&painter, text, font, color, text_right - left, 1, Some('…'));
        painter.galley(pos2(left, y - galley.size().y / 2.0), galley, color);
    };
    line(
        rect.center().y - 10.0,
        &order.song.title,
        theme::medium(15.0),
        palette.text,
    );
    line(
        rect.center().y + 11.0,
        &order.song.artist_line(),
        theme::regular(13.0),
        palette.secondary,
    );

    let (words, color) = words(locale, &status, &palette);
    let part = match status {
        Status::Downloading(part) => Some(part),
        _ => None,
    };
    let y = if part.is_some() {
        rect.center().y - 7.0
    } else {
        rect.center().y
    };
    let clip = Rect::from_min_max(
        pos2(right - status_width, rect.top()),
        pos2(right, rect.bottom()),
    );
    let galley = crate::bidi::layout(
        ui.painter(),
        &words,
        theme::regular(13.0),
        color,
        status_width,
        1,
        Some('…'),
    );
    let elided = galley.elided;
    ui.painter().galley(
        Align2::LEFT_CENTER
            .anchor_size(pos2(clip.left(), y), galley.size())
            .min,
        galley,
        color,
    );
    if elided {
        response.on_hover_text(words);
    }
    if let Some(part) = part {
        bar(
            ui,
            Rect::from_min_size(
                pos2(clip.left(), rect.center().y + 7.0),
                vec2(status_width, 4.0),
            ),
            part,
            &palette,
        );
    }
}

fn words(locale: Locale, status: &Status, palette: &theme::Palette) -> (String, egui::Color32) {
    match status {
        Status::Waiting => (gettext(locale, "Waiting").into_owned(), palette.secondary),
        Status::Searching => (
            gettext(locale, "Looking for the recording…").into_owned(),
            palette.secondary,
        ),
        Status::Downloading(part) => (format!("{:.0}%", part * 100.0), palette.secondary),
        Status::Converting => (
            gettext(locale, "Converting…").into_owned(),
            palette.secondary,
        ),
        Status::Done(_) => (gettext(locale, "Saved").into_owned(), palette.accent),
        Status::Cancelled => (gettext(locale, "Cancelled").into_owned(), palette.secondary),
        Status::Failed(failure) => (failure_words(locale, failure), palette.danger),
    }
}

fn failure_words(locale: Locale, failure: &Failure) -> String {
    match failure {
        Failure::Offline => gettext(locale, "No connection to YouTube").into_owned(),
        // Translators: {reason} is YouTube's own explanation, in English.
        Failure::Refused(reason) => {
            gettext(locale, "YouTube refused: {reason}").replace("{reason}", reason)
        }
        Failure::NoMatch => gettext(locale, "No matching recording found").into_owned(),
        Failure::DiskFull => gettext(locale, "The disk is full").into_owned(),
        // Translators: {reason} is the system's own explanation.
        Failure::Folder(reason) => {
            gettext(locale, "The folder cannot be used: {reason}").replace("{reason}", reason)
        }
        // Translators: {reason} is a program's own explanation, in English.
        Failure::Tool(reason) => {
            gettext(locale, "A program failed: {reason}").replace("{reason}", reason)
        }
    }
}

/// What the toast says once `count` songs joined the queue.
pub fn added(locale: Locale, count: usize) -> String {
    ngettext(
        locale,
        // Translators: Keep {count} exactly as written. It becomes a number of songs.
        "{count} song added to Downloads",
        "{count} songs added to Downloads",
        u32::try_from(count).unwrap_or(u32::MAX),
    )
    .replace("{count}", &count.to_string())
}
