# design-contract.md

## Scope & Inheritance

- Covers the whole pager-box app: menu bar item, notifications, main window, and every
  component an agent may place in a message. No parent contract.
- Medium: macOS desktop app. Toolkit: GPUI 0.3 through `gpui-kit` 1.2 with
  gpui-component 1.2.
- Host ceiling: no native vibrancy sheets, no web view, no video or audio playback; shadows,
  gradients, rounded clipping, custom fonts and per-pixel positioning are all available.
  The basic A2UI parts Video and AudioPlayer are shown as a file row.
- Last updated: 2026-12-31. Depth: App.

## Surface Type & Craft Profile

An inbox whose items are small working surfaces. It optimises for answering well in few
actions: seeing what needs an answer, deciding with the evidence in view, and knowing exactly
what will be sent.

| Reference | Source | Used for |
| --- | --- | --- |
| Discord Components V2 | https://docs.discord.com/developers/components/reference | Component floor |
| Linear inbox | https://linear.app/docs/inbox | Look: queue, panel, palette |
| Missive | https://missiveapp.com | Compared, not used |
| Ilograph | https://www.ilograph.com | Structure diagram: layers as columns, detail of the chosen box |
| Slack Block Kit | https://docs.slack.dev/reference/block-kit/blocks/ | Table, chart, plan and task blocks |
| LangChain Agent Inbox | https://github.com/langchain-ai/agent-inbox | Notify / question / review split |

## Product Context

One person runs several coding-agent sessions on this Mac and on remote machines. Sessions
send mail through pager; this app is that person's inbox. Success: a question is answered
without opening the terminal the session runs in. Out of scope: starting or steering
sessions, group conversations, mobile.

## UX Model

Screens: menu bar item with count → main window (inbox list, open message) → past mail (the
same list area, switched from the row at its foot) → picture viewer,
send confirmation (only for signed approvals), settings.

### Component catalog

The floor is every Discord Components V2 part. `basic` parts come from the A2UI basic
catalog; `own` parts are added by this app's catalog, which extends the basic one.

| Need | Discord V2 | pager-box | Source |
| --- | --- | --- | --- |
| Text with Markdown | Text Display | Text | basic |
| Groups | Container, Section, Separator | Card, Row, Column, Divider, accent colour | basic + own |
| Folding | Collapsible | Collapsible | own |
| Tabs | — | Tabs | basic |
| Pictures | Thumbnail, Media Gallery | Image, Gallery | basic + own |
| Files | File, File Upload | File, FilePicker | own |
| Buttons | Button, Action Row, Overflow Menu | Button, Menu | basic + own |
| Text entry | Text Input, Label | TextField | basic |
| Pick one or many | Selects, Radio Group, Checkbox Group, Checkbox | ChoicePicker (cards, chips, menu), CheckBox, Switch | basic + own |
| Sessions as options | User, Role, Channel Select | SessionPicker | own |
| Colour | Color Picker | ColorPicker | own |
| Dialog form | Modal | Modal | basic |
| Compare pictures | — | Compare (side by side, wipe, alternate) | own |
| Point at a place | — | Pins on a picture | own |
| Code | — | Code (highlighted, copy) | own |
| Changes | — | Diff with a decision per hunk | own |
| Data | — | Table (sort), Chart (line, bar) | own |
| How parts fit together | — | Structure (layers, links, what changes) | own |
| Progress | — | Steps, Progress, updated by later mail | own |
| Order | — | Rank (drag and up/down buttons) | own |
| Amount | — | Slider, Rating, Number | basic + own |
| Date | — | DateTimeInput with a calendar | basic |
| Warning | — | Alert | own |

### Objects and actions

| Object | Create | Open | Edit | Remove | Sort | Find | Select many | Undo | Mouse | Keyboard |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Message | no — sessions create it | yes — list row | no — it is the sender's text | open — pager has no delete for one message | no — needs an answer first, then newest | yes — search field | no — each one is a decision | yes — "다시 받은 메일로" in past mail, kept by the app | yes | yes — J / K, Enter |
| Answer | yes — parts and reply field | yes — preview above Send | yes — until sent | yes — by hand, or with the mail | n/a | n/a | n/a | no — the receiver may already have acted; the preview is the safeguard | yes | yes — Tab, Space, ⌘Enter |
| Session | no — appears with its first mail | yes — unfolds its past mail | no — named by pager | no — owned by pager | no — most recent first | yes — same search field | no | n/a | yes | yes |
| Picture | no | yes — click to enlarge | yes — add pins | yes — remove a pin | n/a | n/a | n/a | yes — remove a pin | yes | yes — arrows, + / −, Esc |
| Code, diff | no | yes — in place | no | no | no | no | yes — hunks | yes — before sending | yes | yes |
| Table | no | yes — in place, the rest of a long one on demand | no | no | yes — headers; a third press gives the sender's order back | yes — the search of the list reads it | no — a ChoicePicker asks | n/a | yes | yes — Tab, Enter |
| Chart | no | yes — a place shows its values, a line also as a table | no | no | n/a | yes — same | no | n/a | yes — hover | yes — ← → Home End |
| Structure | no | yes — a box shows its reason, its file and its links | no | no | n/a | yes — same | no | n/a | yes — click, click again to let go | yes — arrows, Enter |
| Signed approval | no | yes — drawn by the app only | no | n/a | n/a | n/a | no | no — confirmed with Touch ID | yes | yes |

Rules that change the result: a local sender's session can end (the reply is refused and the
draft stays); a remote sender gets the reply only after relay; buttons an agent defines send
an ordinary reply and never count as signed approval. A decision that pager does not accept leaves
the question where it is, with the reason.

### Journeys

```text
J1 — Answer a question
1. Mail arrives → menu bar count rises, a notification names the sender and title.
2. Click the notification → the window opens on that message.
3. Choose options, move the wipe, add a note → the preview above Send shows the exact text.
4. ⌘Enter → the button shows sending, then the message leaves the inbox and the next one
   that needs an answer opens at once.

J1b — Sending fails
1. Follow J1 to step 4 with pager failing → the choices stay, the reason shows, and the main
   button says "다시 보내기".
2. Try again → continue from J1 step 4. If only marking read failed, the answer is not sent again.

J1c — The sender's session has ended, or another session took its name
1. Send to an ended session → pager keeps the answer; the app says "남겼지만, 지금은 읽을 세션이
   없습니다" instead of a plain "보냈습니다".
2. Send to a name another session holds now → nothing is sent, the draft stays, and "답 복사" is
   offered.

J1e — pager does not say whether it has the answer
1. pager hangs or is killed → after 30 seconds the answer is locked as "확인하는 중" and tried
   again unchanged until pager confirms it. It is stored once, also after a restart of the app.
2. "그만 확인하고 고치기" → the draft is free again; its tooltip says that two answers can arrive.

J1d — Window closed while sending
1. Close the window during J1 step 4 → sending goes on; failure raises a notification that
   reopens the message with its draft.

J2 — Read a notice
1. Open a notice → it shows "확인" and an optional reply field.
2. 확인 (E) → it leaves the inbox; "다시 받은 메일로" in past mail brings it back.
3. Notices of one session share a row; 확인 closes the ones that are on screen.

J3 — Review a change
1. Open a review → each hunk has Accept and Reject; the footer counts what is undecided.
2. Reject one → a reason field opens under it.
3. Send → the reply lists each hunk with its decision and reason.

J4 — Compare pictures
1. Open → both pictures side by side. 2. Switch to wipe or alternate → same place, same scale.
3. Turn on pins, click a place, write → the note is numbered and joins the answer.

J9 — See how a structure changes
1. Open → layers stand left to right with their parts, and "변경" shows what comes, changes and
   goes, each by colour, sign and word. The counts are beside the title.
2. "전" and "후" show either side alone. Every box stays where it was.
3. Press a box, or move to it with the arrows → what is not linked to it fades, and the line below
   says its name, its reason and its file.
4. Too many layers for the width → the drawing scrolls sideways, also after the keyboard.

J10 — Read figures
1. Bars carry their values. On a line, the pointer or ← → shows the values of one place.
2. "표로 보기" gives the same values as a table, and "그래프로 보기" goes back.
3. A header sorts, numbers from the largest. The same header turns it round, then gives the order
   of the sender back. "나머지 N줄 보기" opens a long table.

J5 — A message the app cannot draw
1. A surface with an unknown part or a missing child fails to parse as a whole → the message
   text, the reason to pass on, and a plain reply field.

J8 — Fill in a form
1. Tab reaches each input; Space or Enter opens a menu, a calendar or a dialog, and the focus
   goes into it. A dialog starts in its first input.
2. In a calendar the arrows move the chosen day and Page Up / Down the month. Enter goes on to the
   time, or closes it when no time is asked.
3. Esc closes only the topmost thing: menu or calendar, then dialog, then the field is left.
4. A value outside the sender's limits → the bar names the limits and nothing is sent.
5. What is missing lies in a fold, a tab or a dialog → pressing the hint opens it there.
6. ⌘Enter closes an open dialog; the next one sends the values as shown.
7. Past mail shows them as text that cannot be changed, with every fold open.

J6 — First run and empty
1. The app registers "me" at start and every hour. If another session holds the name, the panel
   says so with the command that takes it back.
2. No mail → the command that sends a test.

J7 — Find old mail
1. Type in search → sender, title and text match. Inbox matches come
   first, then past mail under its own heading.
2. No match → says what was searched; Esc clears.
3. Without a search: "지난 메일" at the foot of the list → past mail, one row per session with
   its newest title and count, newest session first; a row unfolds to that session's mail by time.
4. Open an answered message → the sent text comes first, then its parts, frozen as chosen.

J11 — Approve
1. Open a question that asks for approval → its text stands in a frame as it was sent, and the
   header says "승인 요청".
2. The key is not registered → "승인" is off and there is no "거절"; the bar says why, with the
   fingerprint and "등록 명령 복사". Run the commands in a terminal and come back → both are on.
3. ⌘Enter or "거절" → macOS asks for Touch ID or the password, and the button says "본인 확인 중".
   Cancel → nothing is sent, the words stay, and the reason shows.
4. Confirm → the answer goes and the next mail opens. The foot says that pager checked the
   signature.
5. pager does not accept it → the mail stays with the reason, a notification tells it when the
   window is away, and it can be decided again unless an earlier decision stands.
6. Write and press "글만 보내기" → the words go without a decision or a signature.
```

## Data & State Model

- Message: sender name, machine, kind (notice, question), title, time, body, parts,
  state (new, seen, answered, acknowledged). A message is a notice only when its sender marked it
  `--kind result` or `release` and it has no button that answers; everything else is a question.
  The title is the first line, or the first text of the surface.
- What the person wrote or chose is kept for each message while the app runs, and the row says
  "작성 중".
- The inbox holds only mail that still needs something. Answered and acknowledged mail is past
  mail and never appears in the inbox without a search.
- Questions and reviews are never merged. Unacknowledged notices of one session share one row,
  the newest with "외 N개"; acknowledging it acknowledges all of them that were shown.
- Only a question or a review raises a macOS notification; a notice changes the list alone.
- Expected load: about 60 sessions and 1,500 messages in 30 days, up to 240 in a day.
- Past mail is shown for 30 days. pager never deletes a person's mail, so the app does the cut.
- pager lists only mail addressed to `me`, so the app keeps its own record of answers: message
  id, sent text, chosen values, time. It is a file only the person's account can read, and its
  entries go after 30 days, except those of mail that is back in the inbox. A past question
  without an entry shows "보낸 답 기록 없음". Fields the sender marked as hidden are left out of
  the values, but the text is kept as it was sent.
- A record that is damaged costs only the damaged lines. The latest original is kept beside it for 30
  days, and the list says so until the person closes that line.

| State | Shows | Way out |
| --- | --- | --- |
| Empty | "받은 메일이 없습니다" and the test command | Copy the command |
| Search without result | "‘…’ 검색 결과가 없습니다" | "검색어 지우기", Esc |
| Loading | The previous list; nothing jumps | — |
| pager failed | Reason at the foot of the list, or in the panel while there is no mail | Tried again every 3 seconds |
| All answered | "모두 답했습니다" and how many | — |
| Long message | One scroll area; the footer stays visible | — |
| Sending | Button shows progress; parts locked | — |

## Interaction Model

J / K move, Space and Page Down scroll the message (with Shift, and Page Up, back), R or Enter
in the list starts an answer, ⌘Enter sends (in a dialog it closes the dialog first), E closes the mail without an answer, Esc
closes the topmost menu, calendar, dialog or picture, or else leaves the field, ⌘W closes the window, ⌘F searches. In past mail and search
results J / K move, Enter unfolds a session, and Esc goes back one step. The line that says what an
answer still needs is a button: it scrolls to that part and marks it. A key
that is held finishes one message, not the ones after it. New mail never moves the open message
or takes the focus, and the list keeps the open row in view.

## Visual System

A triage queue and one work surface in the manner of Linear's inbox: near-black, a quiet list,
one bordered panel that holds the message. Values below are dark; light is derived and not
yet settled. "Sampled" means read from the pixels of `linear-home.png`.

| Token | Value | Source |
| --- | --- | --- |
| Window | `#0b0c0d` | from Linear home, sidebar (sampled `#0a0b0c`) |
| Panel | `#121315` | from Linear home, panel (sampled) |
| Raised block | `#17181b` | derived: between panel and Linear's `#1a1a1b` |
| Field | `#1a1b1e` | from Linear home (sampled `#1a1a1b`) |
| Line / strong line | `#23252a` / `#3a3d44` | from Linear home (sampled `#23252a`) / derived |
| Control edge, empty marks | `#6b707a`, `#8f959e` | derived: 3:1 on the panel |
| Selected row | `#20222b` | derived: panel mixed with the accent |
| Text / secondary | `#f2f3f5` / `#8f959e` | derived from Linear's text levels |
| Accent / accent text | `#5e6ad2` / `#a3acf5` | departure: chosen indigo, close to Linear's |
| Avatars | `#3f6fc4` `#a85526` `#2c7a5d` `#7257bd` `#a94668` `#5b6570` | derived: white reads at 4.5:1 |
| Good / warning / bad text | `#5fc992` / `#e5b567` / `#f28b82` | derived for contrast on the panel |
| Type | system font with Apple SD Gothic Neo; code in the system monospace | departure: sets Korean well |
| Sizes | 23 title, 16 message text, 15 controls and rows, 13 secondary, at the usual size | departure: the owner found the captured sizes too small for Korean |
| Zoom | ⌘+ and ⌘- in seven steps (13 to 27, usual 17), ⌘0 for the usual one; kept over a restart | owner; everything but the list width follows |
| Radius | 6 controls, 8 blocks and rows, 10 panel, 12 window | derived from the capture |
| Spacing | 18 between parts, 34 panel side padding, 46 rem widest content | derived |
| Heights | 36 answer bar controls, 32 control, 26 small control, 46 panel header, 52 row | derived |
| Icons | Lucide outline, 16, stroke 1.75 | departure: shipped with gpui-kit |
| Series | `#6f7cf0`, `#d28e05`, `#00a888`, in this order; at most three | derived: told apart by people who confuse colours, 3:1 on the block |
| Added / changed / removed | good / warning / bad, with plus, pencil or minus and the word; what goes is dashed and struck out | from the chosen mock-up |
| Structure | box 146 × 62, 26 between boxes, 55 between layers, more where lines or their names need it; line 1.5, corners 8 | from the chosen mock-up |
| App icon, menu bar icon | an inbox tray with stacked mail; `assets/icon/*.svg`, drawn by `scripts/icons.sh` | own |
| Empty states | the same tray, its top sheet showing the state; `assets/art/*.svg` at 220 × 160 | own |
| Motion | switch and progress only, 150 ms; nothing moves when mail arrives | derived |

## Component Rules

- Keep the first line for the title. The sender’s event label sits with the metadata and
  is searchable. Approval takes precedence. A merged row names its newest event.
- Shift+J/K in the inbox list and a double-click open a row for writing when it accepts
  replies. Neither action sends anything. At the end of the list the focus stays put.

- Every part sits in the raised block with one line around it; titles of groups are 13
  semibold above the block, with the value or hint in secondary text beside them.
- Selected options carry the accent line and a filled mark, never colour alone.
- The answer bar and the message share one column, so both begin at the same line.
- The answer bar stays at the panel's foot: exact text, a free reply field, one primary button.
  Words that go as they are written are not repeated above their field.
- The only answering button of a message moves into the bar. Several stay in place and wrap where
  the row is narrow. The bar shows what the one under the pointer or the focus would send under
  its own label, because the primary button and ⌘Enter still send the words alone.
- What is missing is said in the words of the sender's failed check.
- Skipping a question with a draft is named "쓴 답을 버리고 넘기기".
- A sender's label is shown alone only when it is the name an answer goes to; otherwise it is
  quoted beside that name.
- The person can always send only words ("글만 보내기"), also while a choice is missing.
  When something was chosen, the bar says that it does not go along.
- An answer that nobody touched says "보낸 쪽이 미리 채운 값 그대로입니다", or "아직 채운 항목이
  없습니다" when nothing was filled in.
- Without a sentence of the sender, the answer names each input by its label and its value as the
  input shows it, and leaves out empty ones. The values for a program go along unchanged.
- A notice with words in the field becomes an answer. E never throws away an answer that
  could be sent; it says so instead.
- Nothing chosen looks different from a chosen first value: "아직 고르지 않음" beside a slider or
  stars, an empty number, "날짜 고르기". A time starts at 09:00 once it is asked for, or at the nearest time the sender allows.
- Sent values are read, not operated: text in a quiet frame, never a faint control.
- The letters J, K, E and R do nothing while a dialog is open.
- A dialog closes with 확인, ✕ or Esc, not with a click beside it, and keeps what was entered.
- An alert carries an icon and a coloured line; its text stays in the text colour.
- A structure is drawn from what the message says about it: layers, parts and links. The app places
  them, so a line never crosses a box. A link to a part that comes or goes does the same.
- A chart has one scale and at most three series. Lines that end close together are named above the drawing instead of at their ends.
- Accept and Reject keep their icon and word; Reject opens a reason field in place.

## Responsive & Accessibility

Window from 860 × 560; below 1000 wide the list narrows to 260 and the margins shrink; pairs stay side by side.
Text contrast at least 4.5:1, focus ring 2 px accent, targets at least 26 px. The list is one Tab
stop with J / K inside, and what the keyboard reaches scrolls into view. Every drag has
buttons or keys that do the same. Reduce Motion stops the alternating picture view.

## Performance & Formatting

Opening a message is instant; pictures fill a reserved frame. Times are relative under one
week, then the date.

## Do / Don't

- The sender and machine are always drawn by the app, outside the agent's parts.
- The exact text is visible before it is sent, and so are the values that go with a choice.
- Pictures are never loaded from the network by themselves; a link shows its address first.
- Colour never carries a state alone.

## Decision Log & Open Questions

- 2026-12-23: components must be very varied, with Discord Components V2 as the floor.
- 2026-12-23: comparisons carry pictures.
- 2026-12-23: the look follows Linear's inbox. There is no Done group, which would only grow; past
  mail has its own view.
- 2026-12-23: past mail is grouped by session and kept 30 days, notices of a session are merged, and
  only questions and reviews raise a notification.
- 2026-12-23: the inbox, answering and the basic parts came first, then past mail, search,
  answered messages as sent and merged notices.
- 2026-12-23: the app is in the Dock and the app switcher while its window is open, and only in the
  menu bar otherwise.
- 2026-12-23: a session with one past mail shows that mail as its row, without a step to unfold.
- 2026-12-23: during a search, finishing a mail opens the next result and never one outside the
  results. A result inside a merged row is marked and scrolled to.
- 2026-12-23: an answer to a merged row closes the other notices only after pager has the answer.
- 2026-12-23: E passes over a question too. Past mail can bring it back, and a key that did nothing
  looked broken.
- 2026-12-23: a damaged file is news to close, not a failure that takes the panel.
- 2026-12-23: the app has its own A2UI catalog, `catalog/parts.json`, which extends the basic one.
  Switch, Number, Rating, Rank, ColorPicker, Alert and Collapsible are in it. Picture compare with
  pins, diffs and progress come next.
- 2026-12-23: the date field and the stars are drawn by the app. The library's calendar cannot be
  reached with the keyboard, and its focus mark covers the star.
- Open: the light theme's values.
- Open: pictures from a remote machine need attachments in pager.
- 2026-12-23: the colour field is drawn by the app. The library's picker offers transparency, which
  `#rrggbb` cannot say, and does not mark the colour that has the keyboard.
- 2026-12-23: ⌘Enter in a dialog closes it instead of sending, because the dialog hides the text
  that would go and sending has no undo.
- 2026-12-24: text is larger than in the reference and can be resized, because the owner found it
  too small. Popups open below, above or beside their field, whichever leaves it in view.
- 2026-12-24: changes in code are shown as a structure rather than as lines of a diff. The owner chose
  layers as columns from left to right, over layers as rows and over two drawings side by side.
- 2026-12-24: a table is for reading. Choosing rows is left to the ChoicePicker until a message needs it.
- 2026-12-24: a question for approval is shown as plain text in a frame, because the person signs
  exactly that. Approve and decline sit in the bar, and macOS asks who they are. Until the key is
  registered both are off, and the bar gives the commands and the fingerprint.

Decided for you
- Mail that needs an answer comes first; notices sit below it.
- Sending has no undo; the exact text is shown above the button instead.
- After an answer the next message that needs one opens by itself.
- The app keeps its own record of sent answers.
- Video and audio appear as a file row.
