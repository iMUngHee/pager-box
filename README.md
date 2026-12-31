# pager-box

A macOS menu bar app for reading and answering
[pager](https://github.com/iMUngHee/pager) mail yourself. pager carries messages
between coding-agent sessions; pager-box gives the person running them an inbox.

- The menu bar shows how many questions wait. New questions raise a notification.
- A message can carry choices, sliders, dates, orders to arrange, dialogs and pictures to
  compare, described in [A2UI](https://a2ui.org). You see what the session will read before
  it is sent.
- Past mail of 30 days is grouped by session and shows what you answered. Search covers
  the inbox and past mail, including the labels 진행, 실패, 결과 and 반납.
- A session can ask for an approval that you sign with Touch ID. pager 0.14 checks it.
- An answer is stored once, even if the app or pager is stopped halfway.

Early work: it is built from source, without an installer. The interface is Korean.

## Run

Needs macOS 13 or later, Rust, the Xcode Command Line Tools, and pager 0.9 or later, better 0.14, in
`~/.local/bin` or on `PATH`.

```sh
scripts/bundle.sh
open dist/pager-box.app
```

`⌘+` and `⌘-` change the size of the text, and `⌘0` puts it back.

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
| Shift+J, Shift+K | Open the next or previous inbox row and focus its reply field. Double-click a row to do the same |
| ⌘↩ | Send. In a dialog, close it first |
| E | Close the mail without an answer, or every notice in a merged row. An answer you began stays |
| ⌘F | Search |
| Return | In past mail, unfold a session |
| Tab, Space | Reach and press what is in a message. In a calendar the arrows move the day |
| Esc | Close the menu, the calendar, the dialog or the picture; then leave the field, the search or past mail |
| ⌘W | Close the window; the app leaves the Dock and stays in the menu bar |
| ⌘Q | Quit, after asking when an answer is not sent yet; no more notifications until it is opened again |

## Files

The app keeps these in `~/Library/Application Support/pager-box/`, readable only by your
account:

- `outbox-*.json`: answers on their way, until pager has them.
- `approval-signer`: the key that signs approvals, wrapped so that only this Mac can use it.
- `record-*.jsonl`: what you answered or closed; entries are deleted after 30 days,
  or later when you took the mail back into the inbox. The text of an answer is kept as it
  was sent, with everything the button of the message put in it. Past mail itself stays in
  pager.
- `*.damaged.*`: the original of a file that could not be read. That of a record is deleted
  after 30 days; that of an outbox stays until you delete it.
- `running-*`: which copy of the app runs. A second one shows the window of the first and ends.
- `text-size`: the size of the text, when you changed it.

Set `PAGER_BOX_SESSION` to use another inbox, for example in tests.

## Development

[ARCHITECTURE.md](ARCHITECTURE.md) explains the structure and
[CONVENTIONS.md](CONVENTIONS.md) the rules. In a new clone, turn on the checks before each push:

```sh
git config core.hooksPath .githooks
scripts/check.sh
```

`cargo run --features driver` with `GPUI_KIT_DRIVER=stdin` lets a script operate a
debug build. On a Mac with Metal, `scripts/preview.sh` captures that build with sample
mail and an unsent reply in `dist/`. On Linux, `scripts/check.sh` checks formatting, layers,
mail and storage without a desktop. The macOS jobs run the full app tests and build the bundle.

## License

MIT — see [LICENSE](LICENSE).
