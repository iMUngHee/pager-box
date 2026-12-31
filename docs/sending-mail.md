# Sending mail to the person

pager-box shows the mail of the pager name `me`. Any session can write to it:

```sh
pager send me "$(cat <<'MAIL'
Which login screen should we keep?

B leaves more space between the fields.
MAIL
)"
```

Put the request or result first. Aim for 50 characters. Up to 80, the first line is also
the heading in the reading pane. A heading marker needs a space, so a leading hashtag stays. The rest is Markdown. Pictures in
the text stay closed, and a link shows its address before it opens.

## Questions and reports

Every message counts as a question: it raises a notification and stays in the list until it is
answered. Mark a message that needs no answer, and it is listed below the questions without a
notification:

```sh
pager send me "Release 1.4.2 is out" --kind result
```

The list and search use 진행 for `update`, 실패 for `failure`, 결과 for `result` and 반납
for `release` (returning a resource). Like a result, a release normally needs no answer.
Approval requests have their own label. A message with a button that answers is always a question.

The answer arrives as ordinary pager mail from `me`. It begins with the choice in words, then what
the person wrote. When a button was pressed, an `a2ui` block follows with the action and its
`context`, for programs.

## Approvals

An answer proves nothing: any process of the same user can write mail as the person. Ask for a
signed one before something that cannot be undone:

```sh
pager send me "Delete the table tmp_2025 in production?" --ask-approval
```

In MCP it is `ask_approval: true`. This needs pager 0.14. The person sees the text as you sent it,
without Markdown, and an `a2ui` block is not drawn, so write everything they decide on as plain
text. They approve or decline with Touch ID, or answer in words only. Act only when pager itself
writes `approval: verified` above the answer and says that it was approved.

The key that signs has to be registered once on each machine whose sessions ask. The app shows
the commands with the first question that needs them.

## Choices, fields and pictures

Add one fenced `a2ui` block with [A2UI](https://a2ui.org) v1.0 messages that create one surface
from the basic catalog or from the app's own, which adds more inputs to it.
[examples/compare.json](../examples/compare.json),
[examples/parts.json](../examples/parts.json) and
[examples/figures.json](../examples/figures.json) are complete ones:

````sh
pager send me "$(printf 'Which one?\n\n```a2ui\n%s\n```' "$(cat examples/compare.json)")"
````

From the basic catalog:

| Component | Notes |
| --- | --- |
| `Text` | Markdown; `variant: "caption"` for small text |
| `Column`, `Row`, `Card`, `Divider`, `Tabs` | `weight` shares the width of a `Row` |
| `List` | Its `children` can be a template over an array in the data |
| `Modal` | A button (`trigger`) that opens a dialog (`content`). The button needs an `action`, but only opens the dialog. Inputs in it belong to the same answer |
| `Icon` | A name of the catalog, an SVG path on 24 × 24, or a path in the data to either |
| `Image` | A `file://` URL on the same machine: PNG, JPEG, WebP, or the first frame of a GIF, up to 20 MB. At most 8 for each message; network addresses are not loaded |
| `Video`, `AudioPlayer` | A row with the name and the address; the app does not play them |
| `ChoicePicker` | One option, or many with `variant: "multipleSelection"`. `displayStyle: "chips"` for short options, `filterable: true` for a menu with a search field |
| `CheckBox`, `TextField` | `variant: "longText"` for several lines |
| `Slider` | `min`, `max`, `steps` |
| `DateTimeInput` | `enableDate`, `enableTime`, or both; `min` and `max` |
| `Button` | An `event` answers; the function `openUrl` opens a web address |

From the app's own catalog. A surface that uses them names this `catalogId`, and other A2UI apps
do not show it:

```text
https://github.com/iMUngHee/pager-box/blob/main/catalog/parts.json
```

| Component | Notes |
| --- | --- |
| `Switch` | On or off |
| `Number` | `min`, `max`, `step`, `unit`; `null` while nothing is typed |
| `Rating` | `max` stars, 5 without it; `null` while nothing is given |
| `Rank` | Options to put in order. The answer always holds the order that was shown |
| `ColorPicker` | `#rrggbb`; `swatches` are offered first |
| `Alert` | `info`, `success`, `warning` or `error`; `text` is Markdown |
| `Collapsible` | A part that folds; `open: true` starts it open |
| `Structure` | Layers of parts, the links between them, and what changes |
| `Chart` | `variant` `bar` or `line`; up to 3 `series` over the same `labels`; `unit` |
| `Table` | `columns` of the `kind` `text`, `code`, `number` or `change`, and `rows` that the person can sort |

One of each input, to copy. Every `value` is bound to the data model, so that the answer can hold
it:

```json
[
  {"id": "kind", "component": "ChoicePicker", "label": "How", "displayStyle": "chips",
    "value": {"@path": "/kind"},
    "options": [{"label": "At once", "value": "all"}, {"label": "In steps", "value": "steps"}]},
  {"id": "owner", "component": "ChoicePicker", "label": "Who", "filterable": true,
    "value": {"@path": "/owner"},
    "options": [{"label": "search-api", "value": "search"}, {"label": "web", "value": "web"}]},
  {"id": "start", "component": "DateTimeInput", "label": "Start", "enableDate": true,
    "enableTime": true, "min": "2026-12-24", "value": {"@path": "/start"}},
  {"id": "share", "component": "Slider", "label": "Traffic (%)", "min": 0, "max": 100,
    "steps": 20, "value": {"@path": "/share"}},
  {"id": "limit", "component": "Number", "label": "Errors to accept", "min": 0, "unit": "errors",
    "value": {"@path": "/limit"}},
  {"id": "trust", "component": "Rating", "label": "Confidence", "value": {"@path": "/trust"}},
  {"id": "undo", "component": "Switch", "label": "Undo on errors", "value": {"@path": "/undo"}},
  {"id": "order", "component": "Rank", "label": "What comes first", "value": {"@path": "/order"},
    "options": [{"label": "Slow search", "value": "slow"}, {"label": "Log-in", "value": "login"}]},
  {"id": "color", "component": "ColorPicker", "label": "Colour", "swatches": ["#e5484d", "#30a46c"],
    "value": {"@path": "/color"}},
  {"id": "note", "component": "Alert", "variant": "warning", "title": "Friday",
    "text": "It is hard to undo on a weekend."},
  {"id": "more", "component": "Collapsible", "title": "Details", "child": "note"},
  {"id": "why", "component": "TextField", "label": "Why", "variant": "longText",
    "value": {"@path": "/why"}},
  {"id": "ask", "component": "Button", "child": "ask_text", "action": {"event": {"name": "open"}}},
  {"id": "ask_text", "component": "Text", "text": "Add a reason"},
  {"id": "reason", "component": "Modal", "trigger": "ask", "content": "why"}
]
```

To explain a change in code, show the structure rather than the lines. The app places the boxes and
the lines, and the person looks at it before, after, or with the changes marked:

```json
[
  {"id": "shape", "component": "Structure", "label": "How mail arrives",
    "layers": [
      {"name": "App", "parts": [
        {"id": "timer", "name": "Timer", "icon": "timer", "change": "removed",
          "note": "Asked every 3 seconds.", "file": "src/inbox.rs"},
        {"id": "inbox", "name": "Inbox", "icon": "inbox", "change": "changed"}]},
      {"name": "Store", "parts": [{"id": "pager", "name": "pager", "icon": "terminal"}]}],
    "links": [
      {"from": "timer", "to": "pager"},
      {"from": "inbox", "to": "pager", "label": "wait", "change": "added"}]},
  {"id": "speed", "component": "Chart", "label": "Until mail is shown", "unit": "s",
    "labels": ["before", "after"], "series": [{"name": "median", "values": [1.13, 0.13]}]},
  {"id": "lines", "component": "Table", "label": "Lines",
    "columns": [{"label": "File", "kind": "code"}, {"label": "Change", "kind": "change"}],
    "rows": [["src/inbox.rs", -120], ["src/app/inbox.rs", 310]]}
]
```

A message draws up to 20 of these. Numbers go up to 10¹⁵; send a longer one as text.

- Layers go from the one that uses to the one that is used, at most 8 of 12 parts. Four fit without
  scrolling. A link to a part that is added or removed is so too, and needs no `change`.
- `note` says why, and `file` where. Both are shown when the box is pressed.
- The values of these three are written out: a path into the data model is refused.

A date with a time comes back with the person's UTC offset, `2026-12-24T15:30:00+09:00`; a date
alone as `2026-12-24` and a time alone as `15:30`. `min` and `max` take the same forms, and a time
without an offset means the person's own clock. A number or a date outside its limits is not
sent: the app names the limits instead. A date or a time that you fill in goes back in these
forms too, also when nobody changes it.

- Give each answering button an `event.userMessage`. It is the sentence the person sees before
  sending and the first thing the session reads. Without it the app writes the label and the value
  of each input that is filled in, and the exact values are in the `a2ui` block as always.
- The only answering button is drawn below the message, next to the person's own words. Several
  buttons stay where they are, and pressing one sends at once.
- Use `checks` on a button to wait for a choice. The person can still answer in words.
- A block that cannot be read leaves the text and says why.
