# Building a screen

A screen is a small web page about what you're working on. The user sees it on your card in
Agent Office, beside your brief. Build one when your work is easier to see than to read: a
decision with trade-offs, a long task's progress, a table of results, a draft, a before and
after, a dashboard. Don't build one for a short answer.

## Where it goes

Your screens folder is in the `AGENT_OFFICE_SCREENS` environment variable
(`echo "$AGENT_OFFICE_SCREENS"`). Make one folder per task, named for it:

```
$AGENT_OFFICE_SCREENS/retry-schedule/index.html
$AGENT_OFFICE_SCREENS/retry-schedule/screen.json   {"title": "How often should failed syncs retry?"}
```

Keep working in the same folder for the same task, and update it as things change. The office
reloads the page whenever a file in the folder changes, and keeps the user's place on it.

## The page

Start from this, and link the office's stylesheet and script with these exact paths:

```html
<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>How often should failed syncs retry?</title>
<link rel="stylesheet" href="/_office/office.css">
<script src="/_office/office.js"></script>
</head>
<body>
  <h1>How often should failed syncs retry?</h1>
  <p class="sub">One line: what this is, and what you need from the user.</p>
  …
</body>
</html>
```

- **No network.** External scripts, fonts, images and `fetch` are blocked. Put the data in the
  page. Images can be files in the folder or `data:` URLs.
- **Your own CSS and JavaScript are fine,** inline or as files in the folder.
- **Be truthful.** Use real data, show what's missing or sampled, and don't pad.
- **Plan first.** For long work, make the screen early with the plan and empty sections, then
  fill it in as you go, so the user can watch it come together.

## Buttons that answer you

`data-send="…"` on any element sends that text to you, as the user's message, when they click
it. Use it for decisions:

```html
<button class="main" data-send="Go with every 6 hours.">Go with every 6 hours</button>
```

From a script, `office.send("…")` does the same. Ordinary `https://` links open in the user's
browser. Still put the decision in your brief's `questions`, so it shows in the office too.

**Several questions on one page:** put each in its own `.question` box (or any element with
`data-question="the question"`), with its answer buttons inside. Clicks then pick an answer per
question, and a bar at the bottom sends them all to you as one message, each answer under its
question. With one question, a click sends straight away. The page marks what was picked and sent;
you don't add anything for that. See `examples/questions/`.

## Ready-made parts (office.css)

- Text: `h1`, `.sub` (the line under the title), `h2`, `h3`, `.muted`, `.small`, `code`,
  `.good` (green), `.bad` (red), `.add` / `.del` for line counts.
- Layout: `.row` (side by side), `.stack` (one under another), `.cols` (two columns),
  `.cols.side` (main column with a 360px side column), `.cols.three`, and `.spacer`, which
  pushes the rest of a `.row` to its far end. Parts placed one after another on the page are
  spaced for you, so you don't need an empty element between them.
- Panels: `.card` (white), `.panel` (soft).
- `.tag` with `.green`, `.red`, `.blue` or `.yellow`: a small label.
- `.stats` with `.stat` children, each `<span>label</span><b>figure</b>`.
- `.meter` with a `<span style="width: 40%">` inside: progress.
- Buttons: `button` or `.btn`, `.main` for the main one, `.small`.
- `.option` (and `.option.pick` for your recommendation): full-width choices in a decision, the
  name on top and a line of detail under it:
  `<button class="option" data-send="…"><b>Name</b><br><span class="small">Detail</span></button>`.
  For figures side by side in each option, give `.option` your own grid, as `examples/decision/` does.
- `.checklist` (`ul`): `li.done`, `li.now` (in progress), `li.ask` (waiting on the user), plain `li`.
- `.question`: a question asked right next to what it's about, with a `.row` of buttons.
- `table`, with `th.num` / `td.num` for figures.
- `.bars` with child `div`s, each `style="--v: 0.6"` (height from 0 to 1) and an optional
  `<span>label</span>`. Add `.after` (blue), `.bad` (red) or `.dashed` (planned). Follow it with
  a `.legend` of `<span><i class="after"></i>After</span>` items.
- `.phone`: a phone outline, for showing something at phone size.
- `.doc`: comfortable reading width for drafts.

Colours are variables: `--ink`, `--ink-2`, `--ink-3`, `--paper`, `--paper-2`, `--card`,
`--line`, `--red`, `--green`, `--blue`, `--yellow`, `--grey`, and `--red-bg` and the like for
soft backgrounds.

## Examples

Each is a whole screen to copy from, in `_office/examples/` next to this file:

- `decision/`: options with their costs, a trade-off chart, the data behind it, answer buttons.
- `release-notes/`: a document filling in, with its plan and one question asked in place.
- `dashboard/`: figures, a before and after bar chart, and a table of progress.
- `before-after/`: a fix shown on a phone, before and after, with approve and merge.
- `questions/`: several questions, answered together and sent once.
