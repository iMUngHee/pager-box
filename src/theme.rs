//! The look: one dark palette, handed to the component library.

use std::fs;
use std::path::Path;

use anyhow::{Context as _, Result};
use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::*;

/// Behind the list.
pub const WINDOW: u32 = 0x0b0c0d;
/// Behind the open mail.
pub const PANEL: u32 = 0x121315;
/// A bordered part of a message.
pub const BLOCK: u32 = 0x17181b;
pub const FIELD: u32 = 0x1a1b1e;
pub const LINE: u32 = 0x23252a;
/// A line that must be seen on its own, such as the edge of a control: 3:1 on
/// [`PANEL`].
pub const EDGE: u32 = 0x6b707a;
pub const HOVER: u32 = 0x191a1e;
pub const SELECTED: u32 = 0x20222b;
pub const INK: u32 = 0xf2f3f5;
pub const MUTED: u32 = 0x8f959e;
pub const ACCENT: u32 = 0x5e6ad2;
pub const ACCENT_INK: u32 = 0xa3acf5;
pub const GOOD: u32 = 0x5fc992;
pub const WARNING: u32 = 0xe5b567;
pub const BAD: u32 = 0xf28b82;

/// The size that everything else follows, from the smallest to the largest.
const TEXT_SIZES: [f32; 7] = [13., 15., USUAL, 19., 21., 24., 27.];
const USUAL: f32 = 17.;

// In pixels at the usual size. Korean needs more of them than Latin letters.
pub const TITLE: Rems = rems(23. / USUAL);
pub const READING: Rems = rems(16. / USUAL);
pub const NORMAL: Rems = rems(15. / USUAL);
pub const SMALL: Rems = rems(13. / USUAL);

/// Backgrounds of the senders' initials. White reads on each at 4.5:1.
const AVATARS: [u32; 6] = [0x3f6fc4, 0xa85526, 0x2c7a5d, 0x7257bd, 0xa94668, 0x5b6570];

/// How the person changes the size of the text.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Resize {
    Larger,
    Smaller,
    Usual,
}

fn resized(size: f32, by: Resize) -> f32 {
    let mut sizes = TEXT_SIZES.into_iter();
    match by {
        Resize::Larger => sizes.find(|next| *next > size),
        Resize::Smaller => sizes.rfind(|next| *next < size),
        Resize::Usual => Some(USUAL),
    }
    .unwrap_or(size)
}

/// The size that `kept` names, if the app offers it.
fn size_of(kept: &str) -> Option<f32> {
    let kept: f32 = kept.trim().parse().ok()?;
    TEXT_SIZES.into_iter().find(|size| *size == kept)
}

/// Takes the size of the text that `file` keeps.
pub fn restore_text_size(file: &Path, cx: &mut App) {
    // No file means that nobody changed it.
    if let Some(size) = fs::read_to_string(file).ok().as_deref().and_then(size_of) {
        Theme::update(cx, |theme| theme.font_size = px(size));
    }
}

/// Changes the size of all text and keeps it in `file`.
pub fn resize_text(by: Resize, file: &Path, cx: &mut App) -> Result<()> {
    let size = resized(Theme::global(cx).font_size.into(), by);
    Theme::update(cx, |theme| theme.font_size = px(size));
    cx.refresh_windows();
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    fs::write(file, size.to_string()).context("cannot keep the size of the text")
}

pub fn apply(cx: &mut App) {
    Theme::change(ThemeMode::Dark, None, cx);
    Theme::update(cx, |theme| {
        // The library sizes its text in rems of this: 0.875 of it is NORMAL.
        theme.font_size = px(USUAL);
        theme.radius = px(6.);
        theme.radius_lg = px(10.);
        let colors = &mut theme.colors;
        let paint = |slots: &mut [&mut Hsla], color: u32| {
            for slot in slots {
                **slot = rgb(color).into();
            }
        };
        paint(&mut [&mut colors.background], PANEL);
        paint(
            &mut [
                &mut colors.foreground,
                &mut colors.caret,
                &mut colors.popover_foreground,
                &mut colors.secondary_foreground,
                &mut colors.accent_foreground,
                &mut colors.tab_active_foreground,
            ],
            INK,
        );
        paint(
            &mut [
                &mut colors.muted_foreground,
                &mut colors.tab_foreground,
                &mut colors.table_head_foreground,
            ],
            MUTED,
        );
        paint(
            &mut [&mut colors.border, &mut colors.table_row_border],
            LINE,
        );
        paint(&mut [&mut colors.input, &mut colors.switch], EDGE);
        paint(&mut [&mut colors.muted, &mut colors.secondary], FIELD);
        paint(&mut [&mut colors.popover], BLOCK);
        paint(
            &mut [&mut colors.accent, &mut colors.secondary_hover],
            SELECTED,
        );
        paint(
            &mut [
                &mut colors.primary,
                &mut colors.button_primary,
                &mut colors.primary_active,
                &mut colors.button_primary_active,
                &mut colors.slider_bar,
            ],
            ACCENT,
        );
        paint(
            &mut [&mut colors.primary_hover, &mut colors.button_primary_hover],
            0x6a76dc,
        );
        paint(
            &mut [
                &mut colors.primary_foreground,
                &mut colors.button_primary_foreground,
                &mut colors.slider_thumb,
                &mut colors.switch_thumb,
            ],
            0xffffff,
        );
        paint(
            &mut [
                &mut colors.ring,
                &mut colors.link,
                &mut colors.link_hover,
                &mut colors.link_active,
            ],
            ACCENT_INK,
        );
        paint(&mut [&mut colors.danger], BAD);
    });
}

/// The initials of `name` and the background that is always its own.
pub fn avatar(name: &str) -> impl IntoElement {
    let sum = name.bytes().map(usize::from).sum::<usize>();
    let color: Hsla = rgb(AVATARS[sum % AVATARS.len()]).into();
    div()
        .size(rems(1.75))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        // Darker downwards, so white reads at least as well as on the colour.
        .bg(linear_gradient(
            180.,
            linear_color_stop(color, 0.),
            linear_color_stop(color.blend(black().opacity(0.28)), 1.),
        ))
        .text_color(white())
        .text_size(SMALL)
        .font_weight(FontWeight::SEMIBOLD)
        .child(initials(name))
}

/// Two letters, from two words when the name has them.
fn initials(name: &str) -> String {
    let mut words = name
        .split(|letter: char| !letter.is_alphanumeric())
        .filter(|word| !word.is_empty());
    let (first, second) = (words.next().unwrap_or("?"), words.next());
    let letters: String = match second {
        Some(second) => first
            .chars()
            .take(1)
            .chain(second.chars().take(1))
            .collect(),
        None => first.chars().take(2).collect(),
    };
    letters.to_uppercase()
}

#[cfg(test)]
mod tests {
    // Not `super::*`: it would bring in GPUI's `test`, shadowing the built-in one.
    use super::{
        ACCENT, ACCENT_INK, AVATARS, BAD, BLOCK, EDGE, FIELD, GOOD, INK, MUTED, PANEL, Resize,
        SELECTED, WARNING, WINDOW, initials, resized, size_of,
    };

    #[test]
    fn the_text_grows_and_shrinks_in_steps() {
        assert_eq!(resized(17., Resize::Larger), 19.);
        assert_eq!(resized(17., Resize::Smaller), 15.);
        assert_eq!(resized(27., Resize::Larger), 27.);
        assert_eq!(resized(13., Resize::Smaller), 13.);
        assert_eq!(resized(24., Resize::Usual), 17.);
        assert_eq!(size_of("19\n"), Some(19.));
        for unusable in ["", "18", "900", "NaN", "크게"] {
            assert_eq!(size_of(unusable), None, "{unusable}");
        }
    }

    fn luminance(color: u32) -> f64 {
        let channel = |shift: u32| {
            let value = f64::from((color >> shift) & 0xff) / 255.;
            if value <= 0.03928 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
    }

    fn contrast(one: u32, other: u32) -> f64 {
        let (one, other) = (luminance(one) + 0.05, luminance(other) + 0.05);
        one.max(other) / one.min(other)
    }

    #[test]
    fn text_and_control_edges_can_be_told_from_what_is_behind_them() {
        for behind in [WINDOW, PANEL, BLOCK, FIELD, SELECTED] {
            for ink in [INK, MUTED, ACCENT_INK, GOOD, WARNING, BAD] {
                assert!(contrast(ink, behind) >= 4.5, "{ink:06x} on {behind:06x}");
            }
        }
        for behind in [WINDOW, PANEL, BLOCK] {
            assert!(contrast(EDGE, behind) >= 3., "{behind:06x}");
        }
        for color in AVATARS.into_iter().chain([ACCENT]) {
            assert!(contrast(color, 0xffffff) >= 4.5, "white on {color:06x}");
        }
    }

    #[test]
    fn initials_tell_similar_names_apart() {
        assert_eq!(initials("search-api"), "SA");
        assert_eq!(initials("search"), "SE");
        assert_eq!(initials("검색 서버"), "검서");
        assert_eq!(initials(""), "?");
    }
}
