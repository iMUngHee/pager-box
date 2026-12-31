# Conventions

How code in this repository is written. The structure is in
[ARCHITECTURE.md](ARCHITECTURE.md).

When two sources disagree, the earlier one wins:

1. The rules below, `ARCHITECTURE.md` and `design-contract.md`
2. [Microsoft's Pragmatic Rust Guidelines](https://microsoft.github.io/rust-guidelines/guidelines/checklist/)
   (`M-` ids)
3. [The Rust API Guidelines](https://rust-lang.github.io/api-guidelines/checklist.html)
   (`C-` ids)
4. [WCAG 2.2](https://www.w3.org/TR/WCAG22/) level AA, for what is on screen
5. `rustfmt` and clippy defaults

Existing code is an example, not an authority.

## Checks

```sh
scripts/check.sh --fast   # format, lints, layers
scripts/check.sh          # the same, and every test
```

On Linux the script uses the portable tests for the domain, storage and layer rules.
The macOS CI runs the full suite and builds the app. Each clone turns on the hook that runs it before a
push:

```sh
git config core.hooksPath .githooks
```

## Rules

Each rule tells how it is kept: `[check: …]` names a lint of `Cargo.toml`, a test in
`tests/policy.rs` or `rustfmt`, and `[review: …]` says why no check decides it.

- A layer uses only the layers that `ARCHITECTURE.md` gives it, so that a change to the window
  cannot change what an answer says. [check: layers]
- Text from a session or a file becomes a precise type once, where it enters (C-VALIDATE).
  Code further in takes that type, not the text. [review: a check cannot tell parsing from formatting]
- The program does not stop on something that can happen: return an error, and show the person
  what failed (M-PANIC-IS-STOP). [check: clippy::unwrap_used, clippy::expect_used, clippy::panic]
- Unfinished code does not reach `main`. [check: clippy::todo, clippy::dbg_macro]
- An exception to a lint is `#[expect]` with a reason, so that it goes away with its cause
  (M-LINT-OVERRIDE-EXPECT).
  [check: clippy::allow_attributes, clippy::allow_attributes_without_reason]
- Every `unsafe` block says why it is sound (M-UNSAFE).
  [check: clippy::undocumented_unsafe_blocks]
- Errors are `anyhow` errors with context (M-APP-ERROR). A caller that acts on the kind of
  failure gets an enum, as with `store::pager::Sent`. [review: depends on what the caller does]
- Work on a file or another program runs in the background; the main thread only draws and
  decides. The app's own small files are the exception, because what follows depends on them.
  [review: whether something must come first is a judgment]
- A size of text, or of anything that grows with it, is in `rems`. Colours come from
  `ui::shared::theme` (WCAG 1.4.4).
  [review: lines and picture frames are rightly in pixels]
- Everything the mouse can do, the keyboard can, and the place of the keyboard is visible (WCAG
  2.1.1, 2.4.7). [review: needs the running app]
- What the person reads is Korean and says what happened, with the next step when there is one.
  Code, comments and documents are English. [review: wording]
- A comment gives a reason that the code cannot. It does not tell the history of the code.
  [review: meaning]
- A test is named after the behaviour it protects and fails when that behaviour breaks
  (M-TAUTOLOGICAL-TESTS). Tests run a stand-in for pager, never the person's inbox.
  [review: a passing test does not show what it protects]
- Code is formatted by the formatter. [check: rustfmt]

## When something was wrong

1. Fix it, and add the test that would have caught it.
2. Ask what let it in. When a type or a different owner can rule it out, change that. When a
   lint or `tests/policy.rs` can find it exactly, add the check, and a rule here that names it.
3. When neither can, add a line to the list below. When the same thing happens a second time, it
   becomes a check, or a rule above.
4. Remove a rule or a check whose reason is gone. When an open decision of `ARCHITECTURE.md` is
   made, move it to its decisions, or to the check that carries it.

Seen once:

- A dependency's component dropped a value that a message bound to its data. Parts are tested
  with bound values, not only with written ones.
- A test run used an old binary, because another tool shared the build folder. Tools that change
  the source, such as `cargo mutants`, get a build folder of their own.
