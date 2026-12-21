//! Text size for the whole window. It scales this process's copy of the GTK font setting, so labels, buttons,
//! entries and the chat text grow together. The desktop's own font family and size stay the base, and nothing
//! outside AssCode changes.
use std::cell::RefCell;

pub const DEFAULT: u16 = 100;
pub const MIN: u16 = 70;
pub const MAX: u16 = 300;
pub const STEP: u16 = 10;

thread_local!(static BASE: RefCell<Option<String>> = const { RefCell::new(None) });

pub fn clamp(percent: u16) -> u16 {
    percent.clamp(MIN, MAX)
}

/// One step bigger or smaller, onto the next multiple of [`STEP`].
pub fn step(percent: u16, bigger: bool) -> u16 {
    let p = clamp(percent);
    clamp(if bigger { (p / STEP + 1) * STEP } else { (p.div_ceil(STEP) - 1) * STEP })
}

/// `base` (a Pango font description such as "Noto Sans 11") at `percent` of its size. A description without a size
/// gets GTK's usual 11 pt as the base.
pub fn scaled_font(base: &str, percent: u16) -> String {
    let mut font = gtk::pango::FontDescription::from_string(base);
    let size = if font.size() > 0 { font.size() } else { 11 * gtk::pango::SCALE };
    let scaled = (f64::from(size) * f64::from(clamp(percent)) / 100.0).round();
    if font.is_size_absolute() {
        font.set_absolute_size(scaled);
    } else {
        font.set_size(scaled as i32);
    }
    font.to_str().to_string()
}

/// Apply `percent` to every AssCode window. At 100 % before any change the desktop's setting is left untouched.
pub fn apply(percent: u16) {
    let Some(settings) = gtk::Settings::default() else { return };
    let base = BASE.with(|slot| {
        if slot.borrow().is_none() && percent == DEFAULT {
            return None;
        }
        Some(
            slot.borrow_mut()
                .get_or_insert_with(|| settings.gtk_font_name().map(|f| f.to_string()).unwrap_or_default())
                .clone(),
        )
    });
    if let Some(base) = base {
        settings.set_gtk_font_name(Some(&scaled_font(&base, percent)));
    }
}

#[test]
fn steps_land_on_tens_and_stay_in_range() {
    assert_eq!(step(100, true), 110);
    assert_eq!(step(100, false), 90);
    assert_eq!(step(105, true), 110);
    assert_eq!(step(105, false), 100);
    assert_eq!(step(MAX, true), MAX);
    assert_eq!(step(MIN, false), MIN);
    assert_eq!(clamp(10), MIN);
    assert_eq!(clamp(1000), MAX);
}

#[test]
fn fonts_scale_and_keep_their_family() {
    assert_eq!(scaled_font("Noto Sans 11", 200), "Noto Sans 22");
    assert_eq!(scaled_font("Noto Sans Bold 10", 150), "Noto Sans Bold 15");
    assert_eq!(scaled_font("Cantarell", 100), "Cantarell 11");
    assert_eq!(scaled_font("Sans 11", 5000), "Sans 33");
}
