//! Custom-drawn search bar, styled after the macOS 11-15 Launchpad field.

use std::cell::Cell;

use gtk::gdk;
use gtk::gsk;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{glib, graphene};

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct SearchChrome {
        pub(super) focused: Cell<bool>,
    }

    impl std::fmt::Debug for SearchChrome {
        fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter
                .debug_struct("SearchChrome")
                .finish_non_exhaustive()
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SearchChrome {
        const NAME: &'static str = "PodiumSearchChrome";
        type Type = super::SearchChrome;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for SearchChrome {}

    impl WidgetImpl for SearchChrome {
        fn measure(&self, _orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            (0, 0, -1, -1)
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            self.obj().draw(snapshot);
        }
    }
}

glib::wrapper! {
    pub struct SearchChrome(ObjectSubclass<imp::SearchChrome>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for SearchChrome {
    fn default() -> Self {
        Self::new()
    }
}

impl SearchChrome {
    pub fn new() -> Self {
        glib::Object::new()
    }

    fn set_focused(&self, focused: bool) {
        if self.imp().focused.replace(focused) != focused {
            self.queue_draw();
        }
    }

    fn draw(&self, snapshot: &gtk::Snapshot) {
        let width = f64::from(self.width());
        let height = f64::from(self.height());
        if width <= 1.0 || height <= 1.0 {
            return;
        }

        let radius = 16.0_f64.min(height / 2.0) as f32;
        let bounds = graphene::Rect::new(0.0, 0.0, width as f32, height as f32);
        let corner = graphene::Size::new(radius, radius);
        let rounded = gsk::RoundedRect::new(bounds, corner, corner, corner, corner);

        let builder = gsk::PathBuilder::new();
        builder.add_rounded_rect(&rounded);
        let path = builder.to_path();

        snapshot.append_fill(
            &path,
            gsk::FillRule::Winding,
            &gdk::RGBA::new(0.09, 0.10, 0.13, 0.62),
        );
        let border_alpha = if self.imp().focused.get() { 0.22 } else { 0.10 };
        snapshot.append_stroke(
            &path,
            &gsk::Stroke::new(1.0),
            &gdk::RGBA::new(1.0, 1.0, 1.0, border_alpha),
        );

        // Magnifier: a small stroked circle with a handle.
        let center_x = 19.0_f32;
        let center_y = (height / 2.0) as f32;
        let builder = gsk::PathBuilder::new();
        builder.add_circle(&graphene::Point::new(center_x, center_y), 5.6);
        builder.move_to(center_x + 4.0, center_y + 4.0);
        builder.line_to(center_x + 8.6, center_y + 8.6);
        let glass = builder.to_path();
        snapshot.append_stroke(
            &glass,
            &gsk::Stroke::new(1.7),
            &gdk::RGBA::new(1.0, 1.0, 1.0, 0.62),
        );
    }
}

/// Build the search bar: a custom chrome with a transparent `GtkEntry` on top.
pub fn bar() -> (gtk::Overlay, gtk::Entry) {
    let entry = gtk::Entry::builder()
        .placeholder_text("Search applications")
        .has_frame(false)
        .build();
    entry.add_css_class("podium-search");
    // User themes (this session uses WhiteSur) are loaded at USER priority,
    // so the entry styling needs its own provider above them: hide the theme
    // frame/background and the accent focus ring, keep only text and caret.
    let style = gtk::CssProvider::new();
    style.load_from_string(
        "entry {
            background-image: none;
            background-color: transparent;
            border: none;
            box-shadow: none;
            outline-style: none;
            outline-width: 0;
            min-height: 0;
            padding: 0;
            color: rgba(255, 255, 255, 0.94);
            caret-color: #ffffff;
            font-size: 15px;
            transition: none;
        }
        entry:hover, entry:focus-within {
            background-image: none;
            background-color: transparent;
            box-shadow: none;
        }
        entry > text {
            background: transparent;
        }
        entry placeholder {
            color: rgba(255, 255, 255, 0.42);
            opacity: 1;
        }
        entry > text > selection {
            background-color: rgba(255, 255, 255, 0.22);
            color: #ffffff;
        }",
    );
    #[allow(deprecated)]
    entry
        .style_context()
        .add_provider(&style, gtk::STYLE_PROVIDER_PRIORITY_USER + 100);
    entry.set_valign(gtk::Align::Center);
    entry.set_margin_start(36);
    entry.set_margin_end(14);
    entry.set_margin_top(4);
    entry.set_margin_bottom(4);

    let chrome = SearchChrome::new();
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&chrome));
    overlay.add_overlay(&entry);
    overlay.set_size_request(420, 40);
    overlay.set_halign(gtk::Align::Center);
    overlay.set_valign(gtk::Align::Start);

    let chrome_for_focus = chrome.clone();
    entry.connect_has_focus_notify(move |entry| {
        chrome_for_focus.set_focused(entry.has_focus());
    });

    (overlay, entry)
}
