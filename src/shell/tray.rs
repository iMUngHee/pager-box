//! The menu bar item.

use std::sync::Arc;

use anyhow::Result;
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

const OPEN: &str = "open";
const QUIT: &str = "quit";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayCommand {
    Open,
    Quit,
}

impl TrayCommand {
    fn from_id(id: &str) -> Option<Self> {
        match id {
            OPEN => Some(Self::Open),
            QUIT => Some(Self::Quit),
            _ => None,
        }
    }
}

pub struct Tray {
    icon: TrayIcon,
}

impl Tray {
    /// Must run on the main thread once the event loop has started, which is
    /// when GPUI calls the launch callback. The item disappears on drop.
    pub fn new() -> Result<(Self, async_channel::Receiver<TrayCommand>)> {
        let menu = Menu::with_items(&[
            &MenuItem::with_id(OPEN, "열기", true, None),
            &MenuItem::with_id(QUIT, "종료", true, None),
        ])?;
        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_icon_templated(outline()?)
            .with_tooltip("pager-box")
            .build()?;

        let (sender, receiver) = async_channel::unbounded();
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            if let Some(command) = TrayCommand::from_id(event.id.as_ref()) {
                // Fails only when the app is already shutting down.
                let _ = sender.try_send(command);
            }
        })));
        Ok((Self { icon }, receiver))
    }

    /// Shows how many mails wait for an answer.
    pub fn set_waiting(&self, waiting: usize) {
        self.icon
            .set_title((waiting > 0).then(|| waiting.to_string()));
    }
}

/// The inbox tray of the app icon as an outline. macOS colours template images
/// itself, so only alpha matters.
fn outline() -> Result<Icon> {
    let picture = image::load_from_memory(include_bytes!("../../assets/icon/menu-bar.png"))?;
    let (width, height) = (picture.width(), picture.height());
    Ok(Icon::from_rgba(
        picture.into_rgba8().into_raw(),
        width,
        height,
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_menu_ids_to_commands() {
        assert_eq!(TrayCommand::from_id(OPEN), Some(TrayCommand::Open));
        assert_eq!(TrayCommand::from_id(QUIT), Some(TrayCommand::Quit));
        assert_eq!(TrayCommand::from_id("other"), None);
    }

    #[test]
    fn draws_an_icon() {
        outline().unwrap();
    }
}
