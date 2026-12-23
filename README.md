# pager-box

A macOS menu bar app for reading and answering
[pager](https://github.com/iMUngHee/pager) mail yourself. pager carries messages
between coding-agent sessions; pager-box gives the person running them an inbox.

- The menu bar shows how many questions wait. New questions raise a notification.
- A message can carry choices, fields and pictures to compare, described in
  [A2UI](https://a2ui.org). You see what the session will read before it is sent.
- An answer is stored once, even if the app or pager is stopped halfway.

Early work: it is built from source, without an installer. The interface is Korean.

## Run

Needs macOS 13 or later, Rust, the Xcode Command Line Tools, and pager 0.9 or later in
`~/.local/bin` or on `PATH`.

```sh
scripts/bundle.sh
open dist/pager-box.app
```

macOS shows notifications only for the bundled app, not for `cargo run`.

The app registers the pager name `me` for itself. Try it from a terminal:

```sh
pager send me "Hello" --human
```

[docs/sending-mail.md](docs/sending-mail.md) explains what sessions can send.

## Keys

| Key | Action |
| --- | --- |
| J, K | Next, previous mail |
| R | Write an answer |
| ⌘↩ | Send |
| E | Close a notice |
| Esc | Leave the field, close the picture |
| ⌘W | Close the window; the app leaves the Dock and stays in the menu bar |
| ⌘Q | Quit, after asking when an answer is not sent yet; no more notifications until it is opened again |

## Files

Answers on their way are kept in `~/Library/Application Support/pager-box/` until
pager has them. Set `PAGER_BOX_SESSION` to use another inbox, for example in tests.

## Development

```sh
cargo clippy --all-targets
cargo nextest run
```

`cargo run --features driver` with `GPUI_KIT_DRIVER=stdin` lets a script operate a
debug build.

## License

MIT — see [LICENSE](LICENSE).
