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
            .with_icon_templated(envelope()?)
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

/// An envelope outline. macOS colours template images itself, so only alpha
/// matters.
fn envelope() -> Result<Icon> {
    const SIZE: i32 = 36;
    let mut rgba = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let inside = (3..33).contains(&x) && (7..29).contains(&y);
            let border = inside && !((6..30).contains(&x) && (10..26).contains(&y));
            let fold = 10 + (x - 3).min(32 - x) * 2 / 3;
            let flap = inside && (y - fold).abs() <= 1;
            rgba.extend([0, 0, 0, if border || flap { 255 } else { 0 }]);
        }
    }
    Ok(Icon::from_rgba(rgba, SIZE as u32, SIZE as u32)?)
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
        envelope().unwrap();
    }
}
