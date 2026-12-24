# Architecture

How pager-box is put together and why. What it does for the person using it is in
[README.md](README.md), what sessions can send in
[docs/sending-mail.md](docs/sending-mail.md), how it looks and behaves in
[design-contract.md](design-contract.md), and the rules for changing it in
[CONVENTIONS.md](CONVENTIONS.md).

pager-box is one process with one window at most. It has no server and no database: messages
stay in pager, which the app runs as a command.

## Layers

| Layer | Owns | May use |
| --- | --- | --- |
| `src/domain` | What a message means, what is asked, what can be answered and with which text | nothing here |
| `src/store` | What outlives the app: pager, run as a command, and the person's files | `domain` |
| `src/media.rs` | Opening a picture that a sender names, within its limits | nothing here |
| `src/app` | The state of the inbox while the app runs, with or without a window | `domain`, `store` |
| `src/ui/shared` | The look, drawings, scrolling and popups, without knowing about mail | nothing here |
| `src/ui/form` | Drawing the interactive part of a message, and its inputs | `domain`, `media`, `ui/shared` |
| `src/ui/window` | The window: the list, the open mail, search and past mail | `domain`, `app`, `ui/form`, `ui/shared` |
| `src/shell` | The menu bar item and macOS notifications | `domain`, `app` |
| `src/main.rs` | Putting these together: start, menu, Dock, quitting | everything |

The table `LAYERS` in [tests/policy.rs](tests/policy.rs) is the policy, and this one explains
it. It also says which layers may not touch GPUI, files, other programs or the network:

- `domain` touches none of them, so what an answer says is tested without a window or a disk.
- Only `store` starts another program. Only `store` and `media` open files.
- `store` does not know GPUI. Nothing opens a network connection.
- The check reads paths, not types: a method such as `Path::exists` is left to review.
- `ui/window` does not reach past `app` into `store`. It asks the inbox.

Test code may use every layer.

## An answer, from start to end

1. `app::inbox::Inbox` asks `store::pager::Pager` for unread mail, away from the main thread,
   as soon as `pager wait` says that some came. It makes a `domain::triage::Mail` of each new message.
2. `Mail::new` splits the body and reads its `a2ui` block into a `domain::surface::Surface`.
   When it cannot be read, the mail keeps the reason and shows it with the text.
3. `ui::form::surface_view` draws the surface. What the person enters goes into the surface.
4. `domain::offer::offer` decides what the bar below the mail can do and the exact text that
   would go.
5. `Inbox` writes the answer to `store::outbox` before it runs pager, and removes it after
   pager has it and the mail is marked as read, or when pager refused it or did not accept the
   decision in it, and the words are back in the field. An unfinished one is sent again with the same event id, which pager stores
   once.
6. `store::record` keeps what became of the mail for 30 days.

## Boundaries

**Text from a session.** Another program wrote it. The `a2ui` block is data: `domain::surface`
limits how far it can expand, `domain::parts` lists the parts it can name, and nothing in it
runs. Addresses in it are opened only when the person presses them.

**Files a session names.** Only `media::load` opens one. It takes a `file://` picture on this
machine, refuses paths in relayed mail and network addresses, and limits bytes, pixels and
sides.

**pager.** `store::pager` is the only caller. It passes arguments without a shell, puts `--`
before text from others, and stops a pager that does not end. An answer whose fate is unknown is
asked about again rather than taken for lost.

**The person's files.** `store` keeps the outbox and the record readable by the person's
account only, and moves a file it cannot read aside instead of writing over it.

**The person's word.** An answer is not proof of approval: any process of the same user can
send mail as the person. A session that needs proof asks for a signed one. `domain::approval`
makes the bytes that pager defines, and the bundled helper signs them with a key in the Secure
Enclave after Touch ID or the password. The app never says whose key counts: the person puts the
public half into a file that only an administrator can change, and pager judges. What is signed is
shown as it was sent, with characters that hide or reorder text written out, and stays the same
while the mail is open. What remains: a process of the same user could put a key pair of its own in
place, or replace the app, before the key is registered. Nothing in the app can rule that out.

| Resource | Taken by | Given back |
| --- | --- | --- |
| pager process | `store::pager` | Waited for, or killed after 30 seconds, 90 for `pager wait` |
| The inbox, against a second app | `store::instance` | When the app ends, however it ends |
| Menu bar item | `shell::tray::Tray` | When `Shell` in `main.rs` drops it at the end |
| Window | `show_window` in `main.rs` | When closed; the inbox stays |
| Signing helper | `store::approval` | When the person answers the system prompt; without a time limit |
| Pictures | `ui::form::surface_view` | With the open mail |

## Extension paths

**A part that messages can use.** Describe it in `catalog/parts.json`. Put the rules of its
value in `domain::values`, and what it says in an answer in `domain::surface`. Draw it in
`ui::form`, in a file of its own when it keeps state. `ui/form/rank.rs` is a small example. A
part that is only read is a `domain::figure::Figure`, checked when the message is read, with a view
in `ui/form/figure`, and is shown in `examples/figures.json`. Add any other part to
`examples/parts.json`, and both kinds to `docs/sending-mail.md`.

**Something kept on disk.** A module in `store` that takes a path; `store/text_size.rs` is the
smallest. What is kept is a type of `domain`, or a plain value.

**Another pager command.** A function of `Pager`, called by `Inbox`, which returns the result as
a task. `Inbox::read_past` is an example.

**A layer.** An entry in `LAYERS` and a row above.

## Decisions

- **pager is run, not linked, and its database is not opened.** pager and the app change at
  different times, and `--json` output is the contract between them.
- **pager says when mail comes.** One `pager wait` runs at a time. Its input is a pipe that the
  app holds, so it ends with the app. A pager older than 0.12 cannot wait, and mail is asked for
  every 3 seconds instead.
- **Mail taken back is unread in pager too.** A pager older than 0.11 cannot do that. The record
  then says what is in the inbox, and all mail is listed to find it.
- **The window never waits for pager.** Everything that runs it goes to the background.
- **The open mail and the inbox are separate.** The window can close and open again without
  losing words that were not sent.
- **A decision that does not count leaves the question open.** pager stores the answer, but the
  session still waits. The app also asks for no signature while the key is not registered on this
  machine, so that nobody mistakes the text of an answer for an approval.
- **The answer is text first.** A session reads the text. The data after it is for programs.
- **One crate.** A build of the whole app is the only product. The policy test keeps the
  layers apart without the manifests of a workspace.
- **Calendar and colour inputs are our own.** Those of the component library cannot be used by
  keyboard alone (`ui/form/day_input.rs`, `ui/form/color_input.rs`).

## Debt

- `ui/window/mail.rs` is about 2,550 lines and `ui/form/surface_view.rs` about 1,900, tests
  included. Each still has one job, but both grow with every part.
- A few messages from pager are shown in English.

## Open decisions

- **Tests of large files.** Evidence: `wc -l src/ui/window/mail.rs`. The tests could move to a
  file beside it, or the list and the reading panel could become modules. Proposal: split when
  the next change to the list needs it.
- **Splitting into crates.** `domain` could become a crate, and the compiler would then keep it
  apart. Proposal: when its tests take long to build, or a second program needs it.
- **Unused and risky dependencies.** `cargo-machete` and `cargo-deny` are not run. Proposal: add
  `cargo-deny` for advisories before the first release that people install.
- **Hostile messages.** `Surface::parse` is tested with examples. Fuzzing it would look for
  panics and endless work. Proposal: do it when mail can come from people outside this machine's
  own peers.
