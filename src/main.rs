//! pager-box: a macOS menu bar inbox for pager.

mod answer_bar;
#[expect(dead_code, reason = "signs approvals once pager can verify them")]
mod approval;
mod inbox;
mod mail;
mod media;
mod notify;
mod outbox;
mod pager;
mod reveal;
mod rich_text;
mod surface;
mod surface_view;
mod theme;
mod tray;
mod triage;

use std::collections::HashSet;
use std::path::PathBuf;

use anyhow::{Context as _, Result};
use gpui_kit::*;
use inbox::Inbox;
use mail::MailWindow;
use pager::{Origin, Pager};
use tray::{Tray, TrayCommand};
use triage::Kind;

const APP_ID: &str = "io.github.imunghee.pager-box";

/// What outlives any one window.
struct Shell {
    /// Held because dropping it removes the menu bar item.
    tray: Tray,
    inbox: Entity<Inbox>,
    window: Option<(AnyWindowHandle, WeakEntity<MailWindow>)>,
    /// Whether a window is being opened, which a second request must not
    /// repeat.
    opening: bool,
    /// The mail to show once the window that is being opened is there.
    wanted: Option<Origin>,
    /// The mail with a notification on screen.
    notified: HashSet<Origin>,
}

impl Global for Shell {}

fn main() {
    let app = gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .with_quit_mode(QuitMode::Explicit);
    app.on_reopen(|cx| show_window(None, cx));
    app.run(|cx| {
        if let Err(error) = start(cx) {
            // Without the menu bar item nothing could reopen or quit the app.
            eprintln!("pager-box: cannot start: {error:#}");
            cx.quit();
        }
    });
}

fn start(cx: &mut App) -> Result<()> {
    gpui_kit::init(cx);
    theme::apply(cx);
    mail::bind_keys(cx);
    cx.set_activation_policy(ActivationPolicy::Accessory);
    cx.set_app_identity(APP_ID, "pager-box");

    let (tray, commands) = Tray::new().context("cannot create the menu bar item")?;
    let home = PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?);
    let pager = Pager::from_env();
    let outbox = outbox_path(&home, &pager);
    let inbox = cx.new(|cx| Inbox::new(pager, home, outbox, cx));
    cx.observe(&inbox, |inbox, cx| {
        let questions = inbox.read(cx).of_kind(Kind::Question).count();
        let listed: HashSet<Origin> = Kind::ALL
            .into_iter()
            .flat_map(|kind| inbox.read(cx).of_kind(kind))
            .map(|mail| mail.origin().clone())
            .collect();
        let shell = cx.global_mut::<Shell>();
        shell.tray.set_waiting(questions);
        let gone: Vec<Origin> = shell.notified.difference(&listed).cloned().collect();
        for origin in gone {
            cx.global_mut::<Shell>().notified.remove(&origin);
            cx.dismiss_system_notification(&notify::tag_of(&origin))
                .detach();
        }
    })
    .detach();
    cx.subscribe(&inbox, |_, announcement, cx| {
        // Whoever looks at the window sees the list change.
        if cx.active_window().is_none() {
            let notification = notify::notification(announcement);
            if let Some(origin) = notify::origin_of(&notification.tag) {
                cx.global_mut::<Shell>().notified.insert(origin);
            }
            cx.show_system_notification(notification);
        }
    })
    .detach();
    cx.set_global(Shell {
        tray,
        inbox,
        window: None,
        opening: false,
        wanted: None,
        notified: HashSet::new(),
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
        show_window(notify::origin_of(&response.tag), cx);
    });
    show_window(None, cx);
    Ok(())
}

/// Each inbox has its own file, so a test inbox never sends another's answers.
fn outbox_path(home: &std::path::Path, pager: &Pager) -> PathBuf {
    home.join("Library/Application Support/pager-box")
        .join(format!("outbox-{}.json", pager.session()))
}

/// Brings the window forward, opening one if it was closed, and shows `mail`
/// in it.
fn show_window(mail: Option<Origin>, cx: &mut App) {
    cx.activate(true);
    let shell = cx.global_mut::<Shell>();
    if let Some((handle, view)) = shell.window.clone() {
        let shown = handle.update(cx, |_, window, cx| {
            window.activate_window();
            if let Some(mail) = &mail {
                // Fails only when the window is closing.
                let _ = view.update(cx, |view, cx| view.request(mail, window, cx));
            }
        });
        if shown.is_ok() {
            return;
        }
    }
    let shell = cx.global_mut::<Shell>();
    shell.wanted = mail.or(shell.wanted.take());
    if std::mem::replace(&mut shell.opening, true) {
        return;
    }
    let inbox = shell.inbox.clone();
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(1180.), px(780.)),
            cx,
        ))),
        window_min_size: Some(size(px(860.), px(560.))),
        titlebar: Some(TitlebarOptions {
            title: Some("pager-box".into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(18.), px(18.))),
        }),
        ..Default::default()
    };
    let opening = gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| MailWindow::new(inbox, window, cx))
    });
    cx.spawn(async move |cx| {
        let opened = opening.await;
        cx.update(|cx| {
            let shell = cx.global_mut::<Shell>();
            shell.opening = false;
            match opened {
                Ok((handle, view)) => {
                    shell.window = Some((handle, view.downgrade()));
                    if let Some(mail) = shell.wanted.take() {
                        // Fails only when the window closed already.
                        let _ = handle.update(cx, |_, window, cx| {
                            view.update(cx, |view, cx| view.request(&mail, window, cx));
                        });
                    }
                }
                Err(error) => eprintln!("pager-box: cannot open the window: {error:#}"),
            }
        });
    })
    .detach();
}
