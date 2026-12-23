//! The app's own drawings, next to the icons of the component library.

use std::borrow::Cow;

use gpui_kit::assets::AllAssets;
use gpui_kit::{AssetSource, ImageSource, Img, Result, SharedString, Styled as _, img, px};

/// The tray of the app icon, its top sheet showing the state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Art {
    Empty,
    Reading,
    Done,
    Trouble,
}

impl Art {
    const ALL: [Self; 4] = [Self::Empty, Self::Reading, Self::Done, Self::Trouble];

    fn path(self) -> &'static str {
        match self {
            Self::Empty => "art/empty.svg",
            Self::Reading => "art/reading.svg",
            Self::Done => "art/done.svg",
            Self::Trouble => "art/trouble.svg",
        }
    }

    fn bytes(self) -> &'static [u8] {
        match self {
            Self::Empty => include_bytes!("../../../assets/art/empty.svg"),
            Self::Reading => include_bytes!("../../../assets/art/reading.svg"),
            Self::Done => include_bytes!("../../../assets/art/done.svg"),
            Self::Trouble => include_bytes!("../../../assets/art/trouble.svg"),
        }
    }

    pub fn draw(self) -> Img {
        img(ImageSource::from(self.path())).w(px(220.)).h(px(160.))
    }
}

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match Art::ALL.into_iter().find(|art| art.path() == path) {
            Some(art) => Ok(Some(Cow::Borrowed(art.bytes()))),
            None => AllAssets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let art = Art::ALL.into_iter().map(Art::path);
        let mut listed = AllAssets.list(path)?;
        listed.extend(art.filter(|art| art.starts_with(path)).map(Into::into));
        Ok(listed)
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: it would bring in GPUI's `test`, shadowing the built-in one.
    use super::{Art, AssetSource as _, Assets};

    #[test]
    fn finds_its_drawings_and_the_library_icons() {
        for art in Art::ALL {
            let drawing = Assets.load(art.path()).unwrap().unwrap();
            assert_eq!(drawing, art.bytes(), "{art:?}");
        }
        assert!(Assets.load("icons/bell.svg").unwrap().is_some());
        assert_eq!(Assets.list("art/").unwrap().len(), Art::ALL.len());
    }
}
