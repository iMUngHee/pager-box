# Sending mail to the person

pager-box shows the mail of the pager name `me`. Any session can write to it:

```sh
pager send me "$(cat <<'MAIL'
Which login screen should we keep?

B leaves more space between the fields.
MAIL
)"
```

The first line is the title when it has at most 80 characters. The rest is Markdown. Pictures in
the text stay closed, and a link shows its address before it opens.

## Questions and reports

Every message counts as a question: it raises a notification and stays in the list until it is
answered. Mark a message that needs no answer, and it is listed below the questions without a
notification:

```sh
pager send me "Release 1.4.2 is out" --kind result
```

`--kind release` does the same. A message with a button that answers is always a question.

The answer arrives as ordinary pager mail from `me`. It begins with the choice in words, then what
the person wrote. When a button was pressed, an `a2ui` block follows with the action and its
`context`, for programs. An answer is not a signed approval.

## Choices, fields and pictures

Add one fenced `a2ui` block with [A2UI](https://a2ui.org) v1.0 messages that create one surface
from the basic catalog. [examples/compare.json](../examples/compare.json) is a complete one:

````sh
pager send me "$(printf 'Which one?\n\n```a2ui\n%s\n```' "$(cat examples/compare.json)")"
````

| Component | Notes |
| --- | --- |
| `Text` | Markdown; `variant: "caption"` for small text |
| `Column`, `Row`, `Card`, `Divider`, `Tabs` | `weight` shares the width of a `Row` |
| `Image` | A `file://` URL on the same machine: PNG, JPEG, WebP, or the first frame of a GIF, up to 20 MB. At most 8 for each message; network addresses are not loaded |
| `ChoicePicker` | One option, or many with `variant: "multipleSelection"` |
| `CheckBox`, `TextField` | `variant: "longText"` for several lines |
| `Button` | An `event` answers; the function `openUrl` opens a web address |

Other components of the catalog show their name instead.

- Give each answering button an `event.userMessage`. It is the sentence the person sees before
  sending and the first thing the session reads.
- The only answering button is drawn below the message, next to the person's own words. Several
  buttons stay where they are, and pressing one sends at once.
- Use `checks` on a button to wait for a choice. The person can still answer in words.
- A block that cannot be read leaves the text and says why.
