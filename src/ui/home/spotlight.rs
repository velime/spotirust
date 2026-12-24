//! The space above the filters uses an actual release or playlist and
//! Spotifast's existing cover cache, context controls and menu.

use super::*;
use crate::api::models::join_names;
use egui::{Color32, Ui};

struct Feature {
    name: String,
    artist: String,
    label: String,
    uri: String,
    page: Page,
    image: String,
    owned: Option<Playlist>,
}

fn feature(app: &App, width: f32) -> Option<Feature> {
    let pixels = app.art_px(width);
    if let Some((album, image)) = app
        .home
        .new_releases
        .get()
        .into_iter()
        .flatten()
        .filter(|album| !album.id.is_empty() && !album.uri.is_empty())
        .find_map(|album| Some((album, pick_image(&album.images, pixels)?)))
    {
        return Some(Feature {
            name: album.name.clone(),
            artist: join_names(album.artists.iter().map(|artist| artist.name.as_str())),
            label: gettext(app.locale, "New releases").into_owned(),
            uri: album.uri.clone(),
            page: Page::Album(album.id.clone()),
            image: image.to_owned(),
            owned: None,
        });
    }

    let personal = app
        .home
        .made_for_you
        .get()
        .filter(|_| app.settings.home.made_for_you.visible);
    let (playlist, image) = personal
        .into_iter()
        .chain(app.library.playlists.get())
        .flatten()
        .filter(|playlist| !playlist.id.is_empty() && !playlist.uri.is_empty())
        .find_map(|playlist| Some((playlist, pick_image(&playlist.images, pixels)?)))?;
    Some(Feature {
        name: playlist.name.clone(),
        artist: playlist.owner_name().to_owned(),
        label: gettext(app.locale, "Playlist").into_owned(),
        uri: playlist.uri.clone(),
        page: Page::Playlist(playlist.id.clone()),
        image: image.to_owned(),
        owned: app
            .user_id()
            .is_some_and(|id| playlist.owned_by(id))
            .then(|| playlist.clone()),
    })
}

/// Keep the artwork at 16:9. Give the small byline and controls their own
/// space before fitting the title, even when the centre pane has narrowed.
fn geometry(width: f32) -> Option<Vec2> {
    (width >= 520.0).then(|| {
        let art_width = (width * 0.558).round().min(680.0);
        vec2(art_width, (art_width * 9.0 / 16.0).round())
    })
}

pub(super) fn show(app: &mut App, ui: &mut Ui) {
    let Some(size) = geometry(ui.available_width()) else {
        return;
    };
    let large = size.y >= 240.0;
    let gap = if large { 36.0 } else { 24.0 };
    let palette = app.palette;
    let Some(item) = feature(app, size.x) else {
        // Keep the filters under the pointer while the first page loads.
        if app.home.new_releases.is_loading()
            || app.library.playlists.is_loading()
            || (app.settings.home.made_for_you.visible && app.home.made_for_you.is_loading())
        {
            let (cover, _) = ui.allocate_exact_size(size, Sense::hover());
            if ui.is_rect_visible(cover) {
                ui.painter().rect_filled(cover, 8.0, palette.surface_hover);
                let mut loader = ui.new_child(egui::UiBuilder::new().max_rect(cover).layout(
                    egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
                ));
                theme::spinner(&mut loader, 22.0, palette.text);
            }
            ui.add_space(gap);
        }
        return;
    };
    let locale = app.locale;
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), size.y), Sense::click());
    ui.add_space(gap);
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Link, ui.is_enabled(), &item.name));
    theme::focus_ring(ui, &response);
    if !ui.is_rect_visible(rect) {
        return;
    }

    let cover = Rect::from_min_size(rect.min, size);
    widgets::paint_cover(
        ui,
        &palette,
        Some(&item.image),
        cover,
        8.0,
        Icon::Disc,
        Some(app.backend.art()),
    );
    let left = cover.right() + if large { 24.0 } else { 16.0 };
    let thumb = Rect::from_min_size(
        pos2(left, rect.top() + if large { 20.0 } else { 6.0 }),
        Vec2::splat(if large { 48.0 } else { 38.0 }),
    );
    widgets::paint_cover(
        ui,
        &palette,
        Some(&item.image),
        thumb,
        4.0,
        Icon::Disc,
        Some(app.backend.art()),
    );
    let text_left = thumb.right() + 12.0;
    let byline = Rect::from_min_max(
        pos2(text_left, thumb.top()),
        pos2(rect.right(), thumb.bottom()),
    );
    let painter = ui.painter().with_clip_rect(byline);
    for (text, offset, font) in [
        (
            &item.artist,
            -10.0,
            theme::semibold(if large { 16.0 } else { 14.0 }),
        ),
        (&item.label, 10.0, theme::medium(14.0)),
    ] {
        let line = widgets::ellipsized(ui, text, font, palette.text, byline.width(), 1);
        let pos = crate::bidi::galley_pos(byline, &line)
            + vec2(0.0, (byline.height() - line.size().y) / 2.0 + offset);
        painter.galley(pos, line, palette.text);
    }

    let current = app.playing_context_uri().as_deref() == Some(item.uri.as_str());
    let playing = current && app.believed_playing();
    let label = if playing {
        gettext(locale, "Pause")
    } else {
        gettext(locale, "Listen now")
    };
    let button_font = theme::bold(14.0);
    let button_width = (crate::bidi::layout_line(
        ui.painter(),
        label.as_ref(),
        button_font.clone(),
        palette.text,
    )
    .size()
    .x + 32.0)
        .min(rect.right() - left - 44.0);
    let button = Rect::from_min_size(
        pos2(left, rect.bottom() - if large { 56.0 } else { 38.0 }),
        vec2(button_width, 32.0),
    );
    let title_area = Rect::from_min_max(
        pos2(left, thumb.bottom() + 6.0),
        pos2(rect.right(), button.top() - 6.0),
    );
    let title_size = (size.y * 0.115).clamp(20.0, 32.0);
    let title = widgets::ellipsized(
        ui,
        &item.name,
        theme::bold(title_size),
        palette.text,
        title_area.width(),
        2,
    );
    let title_pos = crate::bidi::galley_pos(title_area, &title)
        + vec2(0.0, (title_area.height() - title.size().y) / 2.0);
    ui.painter()
        .with_clip_rect(title_area)
        .galley(title_pos, title, palette.text);

    let play = ui.interact(button, response.id.with("listen"), Sense::click());
    play.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label.as_ref())
    });
    let fill = if palette.dark {
        if play.hovered() {
            Color32::from_rgb(125, 125, 143)
        } else {
            Color32::from_rgb(104, 104, 121)
        }
    } else if play.hovered() {
        palette.surface_hover
    } else {
        palette.surface
    };
    ui.painter().rect_filled(button, 16.0, fill);
    let text = widgets::ellipsized(
        ui,
        &label,
        button_font,
        palette.text,
        button.width() - 12.0,
        1,
    );
    let bounds = Rect::from_center_size(button.center(), text.size());
    ui.painter()
        .galley(crate::bidi::galley_pos(bounds, &text), text, palette.text);
    theme::focus_ring(ui, &play);
    let more = theme::icon_button_at(
        ui,
        response.id.with("more"),
        Rect::from_min_size(button.right_top() + vec2(8.0, 0.0), Vec2::splat(32.0)),
        Icon::Ellipsis,
        20.0,
        palette.secondary,
        palette.text,
        false,
        &gettext(locale, "More"),
    );
    fastframe_ui::Menu::new()
        .id(response.id.with(&item.uri))
        .show(&more, |ui| {
            widgets::context_menu_items(ui, app, &item.uri, &item.name, item.owned.as_ref());
        });
    if play.clicked() {
        app.actions.push(if current {
            Action::TogglePlay
        } else {
            Action::PlayContext {
                uri: item.uri,
                offset_uri: None,
                offset_index: None,
            }
        });
    } else if response.clicked() && !more.clicked() {
        app.actions.push(Action::Open(item.page));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feature_scales_to_the_content_pane() {
        assert_eq!(geometry(970.0), Some(vec2(541.0, 304.0)));
        assert_eq!(geometry(466.0), None);
        for width in [520.0, 710.0, 970.0, 1800.0] {
            let art = geometry(width).unwrap();
            assert!(width - art.x >= 224.0);
            assert!((art.y - art.x * 9.0 / 16.0).abs() <= 0.5);
        }
    }
}
