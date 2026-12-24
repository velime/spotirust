use super::{
    Action, App, Dialog, Filter, Icon, LibrarySort, Palette, gettext, selected_sort, theme,
};
use egui::{Align, Align2, Layout, Rect, Sense, Ui, Vec2, pos2, vec2};

/// None means the listener cleared the shelf: show a mixed library while
/// retaining each shelf's own ordering and the By You preference.
#[derive(Clone, Copy)]
pub(super) struct View {
    pub shelf: Option<Filter>,
    pub spotify_only: bool,
    mixed_sort: LibrarySort,
}

impl Default for View {
    fn default() -> Self {
        Self {
            shelf: Some(Filter::Playlists),
            spotify_only: false,
            mixed_sort: LibrarySort::RecentlyPlayed,
        }
    }
}

impl View {
    pub(super) fn sort(self, app: &App) -> LibrarySort {
        self.shelf
            .map_or(self.mixed_sort, |shelf| selected_sort(app, shelf))
    }

    pub(super) fn includes(self, shelf: Filter) -> bool {
        self.shelf.is_none_or(|selected| selected == shelf)
    }
}

fn button(ui: &Ui, rect: Rect, key: &str, label: &str) -> egui::Response {
    let response = ui
        .interact(rect, ui.scope_id().with(key), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label));
    theme::focus_ring(ui, &response);
    response
}

fn heading(app: &mut App, ui: &Ui, row: Rect, expanded: &mut bool, can_expand: bool) {
    let palette = app.palette;
    let locale = app.locale;
    let y = row.center().y;
    let mut right = row.right() - 9.0;
    if can_expand || *expanded {
        let label = if *expanded {
            gettext(locale, "Restore library width")
        } else {
            gettext(locale, "Expand library")
        };
        let rect = Rect::from_center_size(pos2(right - 16.0, y), Vec2::splat(32.0));
        let expand = button(ui, rect, "expand", &label).on_hover_text(label);
        if expand.hovered() {
            ui.painter()
                .circle_filled(rect.center(), 16.0, palette.surface);
        }
        let stroke = egui::Stroke::new(1.5, palette.text);
        for side in [-1.0, 1.0] {
            let outer = rect.center() + vec2(6.0, -6.0) * side;
            let inner = rect.center() + vec2(1.5, -1.5) * side;
            let (tip, dir) = if *expanded {
                (inner, -side)
            } else {
                (outer, side)
            };
            ui.painter().line_segment([outer, inner], stroke);
            ui.painter()
                .line_segment([tip, tip + vec2(-3.5 * dir, 0.0)], stroke);
            ui.painter()
                .line_segment([tip, tip + vec2(0.0, 3.5 * dir)], stroke);
        }
        if expand.clicked() {
            *expanded = !*expanded;
        }
        right = rect.left() - 10.0;
    }

    let title = gettext(locale, "Your Library");
    let title_font = theme::bold(16.0);
    let title = crate::bidi::layout_line(ui.painter(), title, title_font, palette.text);
    let create_text = crate::bidi::layout_line(
        ui.painter(),
        gettext(locale, "Create"),
        theme::bold(14.0),
        palette.text,
    );
    let space = right - row.left() - 12.0;
    let full = (create_text.size().x + 56.0).max(110.0);
    let width = if title.size().x + full + 12.0 <= space {
        full
    } else {
        36.0
    };
    let create_rect = Rect::from_min_size(pos2(right - width, row.top()), vec2(width, 36.0));
    let title_rect = Rect::from_min_max(
        pos2(row.left() + 12.0, row.top()),
        pos2(create_rect.left() - 8.0, row.bottom()),
    );
    let hide = button(ui, title_rect, "hide", &gettext(locale, "Your Library")).on_hover_text(
        super::super::keys::platform_shortcut(
            &gettext(locale, "Hide sidebar (Ctrl+B)"),
            &gettext(locale, "Hide sidebar (Cmd+B)"),
        ),
    );
    if title_rect.width() >= title.size().x {
        ui.painter().galley(
            Align2::LEFT_CENTER
                .anchor_size(title_rect.left_center(), title.size())
                .min,
            title,
            palette.text,
        );
    } else {
        theme::paint_icon(
            ui,
            Icon::Library,
            Rect::from_min_size(title_rect.min, Vec2::splat(36.0)),
            22.0,
            palette.text,
        );
    }
    if hide.clicked() {
        app.actions.push(Action::ToggleSidebar);
    }

    let label = gettext(locale, "Create a playlist");
    let create = button(ui, create_rect, "create", &label).on_hover_text(label);
    let fill = if create.hovered() {
        palette.surface_active
    } else {
        palette.overlay
    };
    ui.painter().rect_filled(create_rect, 18.0, fill);
    let icon_x = if width > 36.0 {
        let x = create_rect.center().x - (create_text.size().x + 24.0) / 2.0;
        ui.painter().galley(
            pos2(x + 24.0, y - create_text.size().y / 2.0),
            create_text,
            palette.text,
        );
        x + 8.0
    } else {
        create_rect.center().x
    };
    theme::paint_icon(
        ui,
        Icon::Plus,
        Rect::from_center_size(pos2(icon_x, y), Vec2::splat(16.0)),
        18.0,
        palette.text,
    );
    if create.clicked() {
        app.actions.push(Action::ShowDialog(Dialog::CreatePlaylist {
            name: String::new(),
            public: false,
            add_uris: Vec::new(),
        }));
    }
}

fn chip(ui: &mut Ui, palette: &Palette, label: &str, accessible: &str, active: bool) -> bool {
    let color = if active { palette.window } else { palette.text };
    let galley = crate::bidi::layout_line(ui.painter(), label, theme::medium(14.0), color);
    let (rect, response) =
        ui.allocate_exact_size(vec2(galley.size().x + 24.0, 32.0), Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), active, accessible)
    });
    let fill = if active {
        palette.text
    } else if response.hovered() {
        palette.surface_hover
    } else {
        palette.surface
    };
    ui.painter().rect_filled(rect, 16.0, fill);
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, color);
    theme::focus_ring(ui, &response);
    response.clicked()
}

fn filters(app: &mut App, ui: &mut Ui, row: Rect, view: &mut View) {
    let locale = app.locale;
    let palette = app.palette;
    let mut strip = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(row)
            .layout(Layout::left_to_right(Align::Center)),
    );
    strip.set_clip_rect(row.expand2(vec2(0.0, 4.0)).intersect(ui.clip_rect()));
    strip.spacing_mut().item_spacing.x = 8.0;
    strip.style_mut().always_scroll_the_only_direction = true;
    let next = ui.scope_id().with("filters-next");
    let mut area = egui::ScrollArea::horizontal()
        .id_salt("library-filters")
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .auto_shrink([false, false]);
    if let Some(offset) = ui.data_mut(|d| d.remove_temp::<f32>(next)) {
        area = area.horizontal_scroll_offset(offset);
    }
    let before = view.shelf;
    let output = area.show(&mut strip, |ui| {
        if before.is_some() {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::hover());
            let clear = button(ui, rect, "clear", &gettext(locale, "Clear"))
                .on_hover_text(gettext(locale, "All"));
            ui.painter().circle_filled(
                rect.center(),
                16.0,
                if clear.hovered() {
                    palette.surface_hover
                } else {
                    palette.surface
                },
            );
            theme::paint_icon(ui, Icon::X, rect, 18.0, palette.text);
            if clear.clicked() {
                view.shelf = None;
                view.spotify_only = false;
            }
        }
        let mut shelves = [
            (Filter::Playlists, gettext(locale, "Playlists")),
            (Filter::Albums, gettext(locale, "Albums")),
            (Filter::Artists, gettext(locale, "Artists")),
            (Filter::Podcasts, gettext(locale, "Podcasts")),
        ];
        // Keep a selected shelf in sight when the strip resets on a
        // narrow window, even if it originally required scrolling.
        if let Some(selected) = shelves.iter().position(|(shelf, _)| Some(*shelf) == before) {
            shelves[..=selected].rotate_right(1);
        }
        for (shelf, label) in shelves {
            if chip(ui, &palette, &label, &label, before == Some(shelf)) {
                view.shelf = Some(shelf);
            }
            if shelf == Filter::Playlists && before == Some(shelf) {
                let by_you = app.settings.library_by_you;
                if chip(
                    ui,
                    &palette,
                    &gettext(locale, "My playlists"),
                    &gettext(locale, "By You"),
                    by_you,
                ) {
                    view.spotify_only = false;
                    app.actions.push(Action::SetLibraryByYou(!by_you));
                }
                let spotify = gettext(locale, "Playlists by Spotify");
                if chip(ui, &palette, &spotify, &spotify, view.spotify_only) {
                    view.spotify_only = !view.spotify_only;
                    if by_you {
                        app.actions.push(Action::SetLibraryByYou(false));
                    }
                }
            }
        }
    });

    let offset = output.state.clamped_offset().x;
    let max = (output.content_size.x - row.width()).max(0.0);
    for (enabled, side, icon, label) in [
        (
            offset > 1.0,
            -1.0,
            Icon::ChevronLeft,
            gettext(locale, "Previous"),
        ),
        (
            offset + 1.0 < max,
            1.0,
            Icon::ChevronRight,
            gettext(locale, "Next"),
        ),
    ] {
        if !enabled {
            continue;
        }
        let edge = row.center().x + side * row.width() / 2.0;
        let rect =
            Rect::from_center_size(pos2(edge - side * 16.0, row.center().y), Vec2::splat(32.0));
        let arrow = button(ui, rect, if side < 0.0 { "back" } else { "next" }, &label);
        let mut fade = egui::Mesh::default();
        let inside = edge - side * 72.0;
        fade.colored_vertex(pos2(edge, row.top()), palette.panel);
        fade.colored_vertex(pos2(edge, row.bottom()), palette.panel);
        fade.colored_vertex(pos2(inside, row.bottom()), egui::Color32::TRANSPARENT);
        fade.colored_vertex(pos2(inside, row.top()), egui::Color32::TRANSPARENT);
        fade.add_triangle(0, 1, 2);
        fade.add_triangle(0, 2, 3);
        ui.painter().add(egui::Shape::mesh(fade));
        ui.painter().circle_filled(
            rect.center(),
            16.0,
            if arrow.hovered() {
                palette.surface_active
            } else {
                palette.overlay
            },
        );
        theme::paint_icon(ui, icon, rect, 22.0, palette.text);
        if arrow.clicked() {
            let target = (offset + side * (row.width() - 72.0)).clamp(0.0, max);
            ui.data_mut(|d| d.insert_temp(next, target));
        }
    }
    if view.shelf != before {
        view.spotify_only = false;
        ui.data_mut(|d| d.insert_temp(next, 0.0_f32));
    }
}

fn sort_menu(app: &mut App, ui: &Ui, row: Rect, view: &mut View) {
    let locale = app.locale;
    let palette = app.palette;
    let selected = view.sort(app);
    let labels = [
        (LibrarySort::Library, gettext(locale, "Library order")),
        (
            LibrarySort::RecentlyPlayed,
            gettext(locale, "Recently played"),
        ),
        (LibrarySort::Name, gettext(locale, "Name")),
        (
            LibrarySort::RecentlyAdded,
            gettext(locale, "Recently added"),
        ),
        (LibrarySort::Local, gettext(locale, "Local custom order")),
        (
            LibrarySort::Spotify,
            gettext(locale, "Spotify custom order"),
        ),
    ];
    let name = &labels
        .iter()
        .find(|(sort, _)| *sort == selected)
        .expect("sort label")
        .1;
    let label = if selected == LibrarySort::RecentlyPlayed {
        gettext(locale, "Recent")
    } else {
        name.clone()
    };
    let galley = crate::bidi::layout(
        ui.painter(),
        &label,
        theme::medium(14.0),
        palette.text,
        row.width() - 8.0,
        1,
        Some('…'),
    );
    let rect = Rect::from_min_max(
        pos2(row.right() - galley.size().x - 8.0, row.top()),
        row.max,
    );
    let response = button(ui, rect, "sorting", name);
    ui.painter().galley(
        Align2::RIGHT_CENTER
            .anchor_size(rect.right_center(), galley.size())
            .min,
        galley,
        palette.text,
    );
    fastframe_ui::Menu::new().show(&response, |ui| {
        for (sort, label) in &labels {
            let supported = match view.shelf {
                None => matches!(
                    sort,
                    LibrarySort::RecentlyPlayed | LibrarySort::Name | LibrarySort::Library
                ),
                Some(shelf) => {
                    sort.supports(shelf)
                        && !(*sort == LibrarySort::Library && shelf == Filter::Playlists)
                        && !(*sort == LibrarySort::Local && app.settings.sidebar_order.is_empty())
                }
            };
            if supported
                && ui
                    .add(fastframe_ui::MenuItem::new(label.as_ref()).checked(*sort == selected))
                    .clicked()
            {
                if let Some(shelf) = view.shelf {
                    app.actions
                        .push(Action::SetLibrarySort { shelf, sort: *sort });
                } else {
                    view.mixed_sort = *sort;
                }
            }
        }
    });
}

fn tools(app: &mut App, ui: &mut Ui, row: Rect, view: &mut View) {
    let locale = app.locale;
    let palette = app.palette;
    let grid = app.settings.sidebar_grid;
    let label = if grid {
        gettext(locale, "Show as list")
    } else {
        gettext(locale, "Show as grid")
    };
    let icon = Rect::from_center_size(pos2(row.right() - 24.0, row.center().y), Vec2::splat(32.0));
    let grid_button = button(ui, icon, "grid", &label).on_hover_text(label);
    let color = if grid_button.hovered() {
        palette.text
    } else {
        palette.text.lerp_to_gamma(palette.panel, 0.12)
    };
    if grid {
        theme::paint_icon(ui, Icon::LayoutGrid, icon, 16.0, color);
    } else {
        for i in [-6.0, 0.0, 6.0] {
            let p = icon.center() + vec2(0.0, i);
            ui.painter().circle_filled(p - vec2(6.0, 0.0), 1.0, color);
            ui.painter()
                .hline(p.x - 3.0..=p.x + 7.0, p.y, egui::Stroke::new(1.5, color));
        }
    }
    if grid_button.clicked() {
        app.actions.push(Action::SetLibraryGrid(!grid));
    }

    let search_id = egui::Id::unique("sidebar-show-search");
    let mut open = !app.library.filter.is_empty()
        || ui.data(|d| d.get_temp::<bool>(search_id)).unwrap_or(false);
    let search_pos = pos2(row.left() + 16.0, row.center().y);
    let search = button(
        ui,
        Rect::from_center_size(search_pos, Vec2::splat(32.0)),
        "search-library",
        &gettext(locale, "Search Your Library"),
    )
    .on_hover_text(if open {
        gettext(locale, "Close")
    } else {
        gettext(locale, "Search Your Library")
    });
    if search.hovered() {
        ui.painter()
            .circle_filled(search_pos, 16.0, palette.surface);
    }
    theme::paint_icon(
        ui,
        if open { Icon::X } else { Icon::Search },
        search.rect,
        18.0,
        if search.hovered() {
            palette.text
        } else {
            palette.secondary
        },
    );
    if search.clicked() {
        open = !open;
    }
    if open {
        let field = Rect::from_min_max(
            pos2(search.rect.right() + 4.0, row.top() - 1.0),
            pos2(icon.left() - 4.0, row.bottom() + 1.0),
        );
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(field));
        let response = super::super::widgets::search_field(
            &mut child,
            &palette,
            locale,
            egui::Id::unique("sidebar-search"),
            &mut app.library.filter,
            &gettext(locale, "Search in Your Library"),
            field.width(),
        );
        if search.clicked() {
            response.request_focus();
        }
        if response.lost_focus()
            && (app.library.filter.is_empty() || ui.input(|i| i.key_pressed(egui::Key::Escape)))
        {
            open = false;
        }
    } else {
        sort_menu(
            app,
            ui,
            Rect::from_min_max(
                pos2(search.rect.right() + 4.0, row.top()),
                pos2(icon.left(), row.bottom()),
            ),
            view,
        );
    }
    if !open && !app.library.filter.is_empty() {
        app.library.filter.clear();
    }
    ui.data_mut(|d| d.insert_temp(search_id, open));
}

pub(super) fn show(app: &mut App, ui: &mut Ui, expanded: &mut bool, can_expand: bool) -> View {
    let key = egui::Id::unique("sidebar-filter");
    let mut view = ui.data(|d| d.get_temp::<View>(key)).unwrap_or_default();
    let spacing = ui.spacing().item_spacing.y;
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), 134.0 - spacing));
    let row = |top, height| {
        Rect::from_min_size(rect.min + vec2(8.0, top), vec2(rect.width() - 8.0, height))
    };
    heading(
        app,
        ui,
        Rect::from_min_size(rect.min, vec2(rect.width(), 36.0)),
        expanded,
        can_expand,
    );
    filters(app, ui, row(52.0, 32.0), &mut view);
    tools(app, ui, row(94.0, 32.0), &mut view);
    ui.data_mut(|d| d.insert_temp(key, view));
    view
}
