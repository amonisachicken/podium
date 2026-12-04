//! Wallpaper discovery, GPU blur and the backdrop widget behind the grid.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;

use gtk::gdk;
use gtk::gsk;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{glib, graphene};

/// Default opacity of the dark scrim over the wallpaper.
const DEFAULT_SCRIM_ALPHA: f32 = 0.55;

/// Find a wallpaper image for the current desktop.
pub fn detect() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("PODIUM_WALLPAPER")
        .map(PathBuf::from)
        .filter(|path| path.is_file())
    {
        return Some(path);
    }
    gnome_background()
        .or_else(kde_background)
        .or_else(sway_background)
}

fn gnome_background() -> Option<PathBuf> {
    let schema =
        gtk::gio::SettingsSchemaSource::default()?.lookup("org.gnome.desktop.background", true)?;
    let settings = gtk::gio::Settings::new("org.gnome.desktop.background");
    for key in ["picture-uri-dark", "picture-uri"] {
        if !schema.has_key(key) {
            continue;
        }
        if let Some(path) = uri_to_path(&settings.string(key))
            && path.is_file()
        {
            return Some(path);
        }
    }
    None
}

fn kde_background() -> Option<PathBuf> {
    let config = std::env::var_os("HOME")
        .map(|home| PathBuf::from(home).join(".config/plasma-org.kde.plasma.desktop-appletsrc"))?;
    let text = std::fs::read_to_string(config).ok()?;
    for line in text.lines() {
        let line = line.trim();
        if let Some(value) = line.strip_prefix("Image=")
            && let Some(path) = uri_to_path(value)
            && path.is_file()
        {
            return Some(path);
        }
    }
    None
}

fn sway_background() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    for name in [".config/sway/config", ".config/i3/config"] {
        let Ok(text) = std::fs::read_to_string(home.join(name)) else {
            continue;
        };
        for line in text.lines() {
            let line = line.trim();
            if !line.starts_with("output") || !line.contains(" bg ") {
                continue;
            }
            let mut tokens = line.split_whitespace();
            while let Some(token) = tokens.next() {
                if token == "bg" {
                    if let Some(raw) = tokens.next() {
                        let raw = raw.trim_matches('"');
                        let path = expand_home(raw);
                        if path.is_file() {
                            return Some(path);
                        }
                    }
                    break;
                }
            }
        }
    }
    None
}

fn expand_home(raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME")
    {
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(raw)
}

fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let uri = uri.trim();
    let raw = uri.strip_prefix("file://")?;
    Some(PathBuf::from(percent_decode(raw)))
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) = (hex(bytes[index + 1]), hex(bytes[index + 2]))
        {
            out.push(high * 16 + low);
            index += 3;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Blur and cover-crop the wallpaper into a texture for the current window
/// size. `push_blur` becomes a GskBlurNode, which the GL and Vulkan renderers
/// implement on the GPU.
pub fn blurred_texture(
    renderer: &gsk::Renderer,
    texture: &gdk::Texture,
    width: f64,
    height: f64,
    radius: f64,
) -> Option<gdk::Texture> {
    let texture_width = f64::from(texture.width());
    let texture_height = f64::from(texture.height());
    if texture_width <= 0.0 || texture_height <= 0.0 || width <= 1.0 || height <= 1.0 {
        return None;
    }

    // Blurring samples transparent pixels outside the image, which leaves a
    // soft transparent ring at the texture borders. Draw an overscanned image
    // and render only the central viewport, so the visible edges are sampled
    // from inside the blurred wallpaper instead of from its border.
    let pad = (radius * 1.5).ceil().max(8.0);
    let out_width = width + pad * 2.0;
    let out_height = height + pad * 2.0;
    let scale = (out_width / texture_width).max(out_height / texture_height);
    let offset_x = (out_width - texture_width * scale) / 2.0 - pad;
    let offset_y = (out_height - texture_height * scale) / 2.0 - pad;

    let snapshot = gtk::Snapshot::new();
    snapshot.push_blur(radius);
    snapshot.save();
    snapshot.translate(&graphene::Point::new(offset_x as f32, offset_y as f32));
    snapshot.scale(scale as f32, scale as f32);
    snapshot.append_texture(
        texture,
        &graphene::Rect::new(0.0, 0.0, texture_width as f32, texture_height as f32),
    );
    snapshot.restore();
    snapshot.pop();

    let node = snapshot.to_node()?;
    let viewport = graphene::Rect::new(0.0, 0.0, width as f32, height as f32);
    Some(renderer.render_texture(&node, Some(&viewport)))
}

// ---------------------------------------------------------------------------
// Backdrop widget
// ---------------------------------------------------------------------------

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Backdrop {
        pub(super) texture: RefCell<Option<gdk::Texture>>,
        pub(super) scrim_alpha: Cell<f32>,
    }

    impl std::fmt::Debug for Backdrop {
        fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.debug_struct("Backdrop").finish_non_exhaustive()
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Backdrop {
        const NAME: &'static str = "PodiumBackdrop";
        type Type = super::Backdrop;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Backdrop {}

    impl WidgetImpl for Backdrop {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            self.obj().draw(snapshot);
        }
    }
}

glib::wrapper! {
    pub struct Backdrop(ObjectSubclass<imp::Backdrop>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for Backdrop {
    fn default() -> Self {
        Self::new()
    }
}

impl Backdrop {
    pub fn new() -> Self {
        let backdrop: Self = glib::Object::new();
        backdrop.imp().scrim_alpha.set(DEFAULT_SCRIM_ALPHA);
        backdrop
    }

    pub fn set_scrim(&self, alpha: f64) {
        let alpha = alpha.clamp(0.0, 1.0) as f32;
        if (self.imp().scrim_alpha.get() - alpha).abs() > f32::EPSILON {
            self.imp().scrim_alpha.set(alpha);
            self.queue_draw();
        }
    }

    pub fn set_texture(&self, texture: Option<gdk::Texture>) {
        self.imp().texture.replace(texture);
        self.queue_draw();
    }

    fn draw(&self, snapshot: &gtk::Snapshot) {
        let width = f64::from(self.width());
        let height = f64::from(self.height());
        if width <= 1.0 || height <= 1.0 {
            return;
        }
        let bounds = graphene::Rect::new(0.0, 0.0, width as f32, height as f32);

        if let Some(texture) = self.imp().texture.borrow().as_ref() {
            let tw = f64::from(texture.width());
            let th = f64::from(texture.height());
            if tw > 0.0 && th > 0.0 {
                let scale = (width / tw).max(height / th);
                let dx = (width - tw * scale) / 2.0;
                let dy = (height - th * scale) / 2.0;
                snapshot.save();
                snapshot.translate(&graphene::Point::new(dx as f32, dy as f32));
                snapshot.scale(scale as f32, scale as f32);
                snapshot.append_texture(
                    texture,
                    &graphene::Rect::new(0.0, 0.0, tw as f32, th as f32),
                );
                snapshot.restore();
            }
        } else {
            snapshot.append_color(&gdk::RGBA::new(0.08, 0.08, 0.10, 1.0), &bounds);
        }

        snapshot.append_color(
            &gdk::RGBA::new(0.05, 0.05, 0.07, self.imp().scrim_alpha.get()),
            &bounds,
        );
    }
}
