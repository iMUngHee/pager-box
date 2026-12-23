//! pager-box: a macOS menu bar inbox for pager.

mod approval;
mod composer;
mod mail;
mod media;
mod pager;
mod surface;
mod surface_view;
mod tray;

use composer::Composer;
use gpui_kit::*;
use mail::MailWindow;
use pager::Pager;
use tray::{Tray, TrayCommand};

const APP_ID: &str = "io.github.imunghee.pager-box";

/// What outlives any one window.
struct Shell {
    /// Held because dropping it removes the menu bar item.
    _tray: Tray,
    window: Option<(AnyWindowHandle, WeakEntity<Composer>)>,
}

impl Global for Shell {}

fn main() {
    let app = gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .with_quit_mode(QuitMode::Explicit);
    app.on_reopen(|cx| show_window(None, cx));
    app.run(|cx| {
        gpui_kit::init(cx);
        cx.set_activation_policy(ActivationPolicy::Accessory);
        cx.set_app_identity(APP_ID, "pager-box");

        let (tray, commands) = match Tray::new() {
            Ok(tray) => tray,
            Err(error) => {
                // Without the menu bar item nothing could reopen or quit the app.
                eprintln!("pager-box: cannot create the menu bar item: {error:#}");
                cx.quit();
                return;
            }
        };
        tray.set_unread(1);
        cx.set_global(Shell {
            _tray: tray,
            window: None,
        });

        cx.spawn(async move |cx| {
            while let Ok(command) = commands.recv().await {
                cx.update(|cx| match command {
                    TrayCommand::Open => show_window(None, cx),
                    TrayCommand::Quit => cx.quit(),
                });
            }
        })
        .detach();

        cx.on_system_notification_response(|response, cx| {
            if response.tag.starts_with(composer::NOTIFICATION_TAG_PREFIX) {
                show_window(Some("알림 클릭을 받았습니다"), cx);
            }
        });
        show_window(None, cx);
    });
}

/// Brings the window forward, opening one if it was closed, and shows `status`
/// in it.
fn show_window(status: Option<&'static str>, cx: &mut App) {
    cx.activate(true);
    let open = cx
        .global::<Shell>()
        .window
        .as_ref()
        .map(|(handle, _)| *handle);
    if let Some(handle) = open
        && handle
            .update(cx, |_, window, _| window.activate_window())
            .is_ok()
    {
        set_status(status, cx);
        return;
    }

    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(760.), px(780.)),
            cx,
        ))),
        titlebar: Some(TitlebarOptions {
            title: Some("pager-box".into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let opening = gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| MailWindow::new(Pager::from_env(), window, cx))
    });
    cx.spawn(async move |cx| match opening.await {
        Ok((handle, view)) => cx.update(|cx| {
            cx.global_mut::<Shell>().window = Some((handle, view.read(cx).composer()));
            set_status(status, cx);
        }),
        Err(error) => eprintln!("pager-box: cannot open the window: {error:#}"),
    })
    .detach();
}

fn set_status(status: Option<&'static str>, cx: &mut App) {
    let Some(status) = status else { return };
    let view = cx
        .global::<Shell>()
        .window
        .as_ref()
        .and_then(|(_, view)| view.upgrade());
    if let Some(view) = view {
        view.update(cx, |view, cx| view.set_status(status, cx));
    }
}
