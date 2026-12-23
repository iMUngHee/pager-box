# pager-box

A macOS menu bar app, in Rust and GPUI, for reading and answering pager mail.

Read before changing code:

- [ARCHITECTURE.md](ARCHITECTURE.md): the layers, what each may use, and how to add to them
- [CONVENTIONS.md](CONVENTIONS.md): the rules, the checks, and what to do after a mistake
- [design-contract.md](design-contract.md): how the app looks and behaves

Run `scripts/check.sh --fast` while working and `scripts/check.sh` before a push. Turn on the
hook in a new clone: `git config core.hooksPath .githooks`.

The person's own inbox is not for testing. Set `PAGER_DB` to another file, and
`PAGER_BOX_SESSION` to another name.
