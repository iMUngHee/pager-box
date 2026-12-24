//! pager-box: a macOS menu bar inbox for pager.

mod app;
mod domain;
mod media;
mod shell;
mod store;
mod ui;

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use gpui_kit::*;

use app::inbox::{Files, Inbox};
use domain::message::Origin;
use domain::triage::Kind;
use shell::notify;
use shell::tray::{Tray, TrayCommand};
use store::approval::Signer;
use store::instance::{self, Claim, Instance};
use store::pager::Pager;
use store::text_size;
use ui::shared::art;
use ui::shared::theme::{self, Resize};
use ui::window::mail::{self, MailWindow};

const APP_ID: &str = "io.github.imunghee.pager-box";

/// What outlives any one window.
struct Shell {
    _instance: Instance,
    /// Held because dropping it removes the menu bar item.
    tray: Tray,
    inbox: Entity<Inbox>,
    window: Option<(AnyWindowHandle, WeakEntity<MailWindow>)>,
    /// Whether a window is being opened, which a second request must not
    /// repeat.
    opening: bool,
    /// Whether the person is being asked if drafts may be lost.
    asking: bool,
    /// The mail to show once the window that is being opened is there.
    wanted: Option<Origin>,
    /// The mail with a notification on screen.
    notified: HashSet<Origin>,
}

impl Global for Shell {}

/// Below the home of the person.
const FOLDER: &str = "Library/Application Support/pager-box";

actions!(pager_box, [Hide, Quit, Larger, Smaller, UsualSize]);

fn main() {
    let app = gpui_kit::application()
        .with_assets(art::Assets)
        .with_quit_mode(QuitMode::Explicit);
    app.on_reopen(|cx| {
        // A second app has none while it ends.
        if cx.has_global::<Shell>() {
            show_window(None, cx);
        }
    });
    app.run(|cx| {
        if let Err(error) = start(cx) {
            // Without the menu bar item nothing could reopen or quit the app.
            eprintln!("pager-box: cannot start: {error:#}");
            cx.quit();
        }
    });
}

fn start(cx: &mut App) -> Result<()> {
    let home = PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?);
    let pager = Pager::from_env();
    let program = std::env::current_exe()?;
    let lock = home
        .join(FOLDER)
        .join(format!("running-{}", pager.session()));
    let instance = match instance::claim(&lock, &program)? {
        Claim::First(instance) => instance,
        Claim::Taken(running) => {
            eprintln!("pager-box: already running: {}", running.display());
            if let Err(error) = instance::show(&running) {
                eprintln!("pager-box: {error:#}");
            }
            cx.quit();
            return Ok(());
        }
    };

    gpui_kit::init(cx);
    // The words inside calendars and menus come from the library.
    gpui_kit::component::set_locale("ko");
    theme::apply(cx);
    mail::bind_keys(cx);
    set_menu(cx);
    cx.set_app_identity(APP_ID, "pager-box");

    let (tray, commands) = Tray::new().context("cannot create the menu bar item")?;
    follow_text_size(&home, cx);
    let files = files_of(&home, &pager);
    let signer = Signer::new(&home.join(FOLDER))?;
    let inbox = cx.new(|cx| Inbox::new(pager, home, signer, files, cx));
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
    // Without a window the app stays in the menu bar only.
    cx.on_window_closed(|cx, _| leave_dock_without_window(cx))
        .detach();
    cx.set_global(Shell {
        _instance: instance,
        tray,
        inbox,
        window: None,
        opening: false,
        asking: false,
        wanted: None,
        notified: HashSet::new(),
    });

    cx.spawn(async move |cx| {
        while let Ok(command) = commands.recv().await {
            cx.update(|cx| match command {
                TrayCommand::Open => show_window(None, cx),
                TrayCommand::Quit => quit(cx),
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

fn leave_dock_without_window(cx: &mut App) {
    if cx.windows().is_empty() && !cx.global::<Shell>().opening {
        cx.set_activation_policy(ActivationPolicy::Accessory);
    }
}

/// Quits, after asking in the window when a draft would be lost.
fn quit(cx: &mut App) {
    let shell = cx.global::<Shell>();
    if !shell.inbox.read(cx).has_unsent_drafts() {
        cx.quit();
        return;
    }
    if std::mem::replace(&mut cx.global_mut::<Shell>().asking, true) {
        return;
    }
    show_window(None, cx);
    let shell = cx.global::<Shell>();
    if !shell.opening
        && let Some((handle, _)) = shell.window
    {
        ask_to_quit(handle, cx);
    }
}

fn ask_to_quit(window: AnyWindowHandle, cx: &mut App) {
    let answer = window.update(cx, |_, window, cx| {
        window.prompt(
            PromptLevel::Warning,
            "쓰던 답이 있습니다",
            Some("종료하면 아직 보내지 않은 답이 사라집니다."),
            &[
                PromptButton::cancel("계속 쓰기"),
                PromptButton::new("버리고 종료"),
            ],
            cx,
        )
    });
    cx.spawn(async move |cx| {
        // No answer means that the window closed, which keeps the drafts.
        let lose = match answer {
            Ok(answer) => answer.await == Ok(1),
            Err(_) => false,
        };
        cx.update(|cx| {
            cx.global_mut::<Shell>().asking = false;
            if lose {
                cx.quit();
            }
        });
    })
    .detach();
}

/// The menu macOS shows while the window is in front.
fn set_menu(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-=", Larger, None),
        KeyBinding::new("cmd-+", Larger, None),
        KeyBinding::new("cmd--", Smaller, None),
        KeyBinding::new("cmd-0", UsualSize, None),
    ]);
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &Quit, cx| quit(cx));
    cx.set_menus([
        Menu::new("pager-box").items([
            MenuItem::action("창 닫기", mail::CloseWindow),
            MenuItem::action("pager-box 가리기", Hide),
            MenuItem::separator(),
            MenuItem::action("pager-box 종료", Quit),
        ]),
        Menu::new("보기").items([
            MenuItem::action("글자 크게", Larger),
            MenuItem::action("글자 작게", Smaller),
            MenuItem::action("기본 글자 크기", UsualSize),
        ]),
    ]);
}

/// Restores the size of the text and lets the person change it.
fn follow_text_size(home: &Path, cx: &mut App) {
    let file = home.join(FOLDER).join("text-size");
    // No file means that nobody changed it.
    if let Some(size) = text_size::read(&file) {
        theme::set_text_size(size, cx);
    }
    let resize = move |by: Resize, cx: &mut App| {
        if let Err(error) = text_size::write(&file, theme::resize_text(by, cx)) {
            eprintln!("pager-box: {error:#}");
        }
    };
    let (larger, smaller, usual) = (resize.clone(), resize.clone(), resize);
    cx.on_action(move |_: &Larger, cx| larger(Resize::Larger, cx));
    cx.on_action(move |_: &Smaller, cx| smaller(Resize::Smaller, cx));
    cx.on_action(move |_: &UsualSize, cx| usual(Resize::Usual, cx));
}

/// Each inbox has its own files, so a test inbox never sends another's answers.
fn files_of(home: &Path, pager: &Pager) -> Files {
    let folder = home.join(FOLDER);
    let session = pager.session();
    Files {
        outbox: folder.join(format!("outbox-{session}.json")),
        record: folder.join(format!("record-{session}.jsonl")),
    }
}

/// Brings the window forward, opening one if it was closed, and shows `mail`
/// in it.
fn show_window(mail: Option<Origin>, cx: &mut App) {
    // Puts the app in the Dock and the app switcher. It comes before the window
    // opens, because macOS gives the window of an app outside the Dock no full
    // screen button, and tiling window managers float such a window.
    cx.set_activation_policy(ActivationPolicy::Regular);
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
            let asking = shell.asking;
            match opened {
                Ok((handle, view)) => {
                    shell.window = Some((handle, view.downgrade()));
                    if let Some(mail) = shell.wanted.take() {
                        // Fails only when the window closed already.
                        let _ = handle.update(cx, |_, window, cx| {
                            view.update(cx, |view, cx| view.request(&mail, window, cx));
                        });
                    }
                    if asking {
                        ask_to_quit(handle, cx);
                    }
                }
                Err(error) => {
                    shell.asking = false;
                    eprintln!("pager-box: cannot open the window: {error:#}");
                }
            }
            leave_dock_without_window(cx);
        });
    })
    .detach();
}
