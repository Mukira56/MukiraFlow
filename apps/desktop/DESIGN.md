# MukiraFlow desktop — design system

MukiraFlow moves one keyboard and mouse between desks. The app is a small
control surface you open rarely: to place a screen, to see who is
connected, to take control back. It should feel like a well-made
instrument panel, not like a web dashboard.

## Idea: the desk plan

The central element is a **plan of the screens**, drawn the way an
architect draws a floor plan: outlined rectangles, true to each screen's
aspect ratio, joined at the edge where the pointer crosses. The edge in use
is the only thing that carries colour. Everything else in the app is
typography and hairlines.

## Tokens

| Token | Light | Dark | Use |
|---|---|---|---|
| `--paper` | `#f4f2ee` | `#16171a` | window background (warm, not white) |
| `--sheet` | `#fbfaf7` | `#1d1e22` | the plan sheet, inputs |
| `--ink` | `#1b1c1f` | `#e9e7e2` | text, screen outlines |
| `--ink-2` | `#5b5d63` | `#a4a39e` | secondary text |
| `--ink-3` | `#8d8e92` | `#6d6d70` | captions, disabled |
| `--rule` | `#dcd8d0` | `#2e2f34` | hairlines (1 px) |
| `--signal` | `#d9481c` | `#ff7a45` | **the crossing edge**, primary action, focus ring |
| `--signal-ink` | `#ffffff` | `#1b0d06` | text on `--signal` |
| `--live` | `#2f7d4f` | `#5cc28a` | "connected" dot only |
| `--fault` | `#b3261e` | `#ff6f66` | errors |
| `--caution` | `#8a5a00` | `#e3a84a` | warnings |

No blue, no gradients, no drop shadows. Colour is information: signal =
where control flows, live = a link is up, fault/caution = problems.

**Type.** System UI stack (Segoe UI Variable on Windows, Cantarell/Noto on
Linux) at 14 px / 1.5. Headings 600 weight, never above 22 px. Fingerprints,
addresses and timings in the mono stack with `font-variant-numeric:
tabular-nums`. Labels in small caps (`font-variant-caps: all-small-caps`,
letter-spacing 0.04em), not uppercase.

**Space.** 4 px base: 4, 8, 12, 16, 24, 32, 48. Content column max 760 px.

**Shape.** Radius 3 px on controls, 0 on the plan's screens (they are
drawings). Borders 1 px `--rule`; the active screen outline 1.5 px `--ink`.

**Motion.** 120 ms ease-out on state changes only; respects
`prefers-reduced-motion`.

## Components

* **Rail** (left, 184 px): wordmark, three sections (Desk, Devices,
  Diagnostics), agent state at the bottom (dot + one word).
* **Status line** (top of Desk): one sentence. "Local — 1 device connected",
  "Controlling *win-laptop*", "Controlled by *win-laptop*". Mode word in
  `--signal` only while control is away from this machine.
* **Desk plan**: this screen in the middle, labelled "this computer";
  each placed device on its side, sized to its reported screen at the same
  scale; the shared edge drawn as a 3 px `--signal` bar. Empty side slots
  are dashed outlines that say "place here" when an unplaced device exists.
* **Device row**: name, short fingerprint (mono), state word, address,
  actions as text buttons. Destructive actions ("Revoke") ask in place:
  the row turns into "Revoke win-laptop? It must pair again. [Revoke]
  [Keep]".
* **Transfer progress**: a 2 px bar under the file's row, `--rule` track
  and `--signal` fill (data moving between computers is "where things
  flow"), square ends. The state column reads "42 % · 1.2 GB of 3.0 GB" in
  tabular figures. While anything moves, the rail shows a compact meter
  above "Check for updates": direction and percentage on one line, the file
  name below, then the bar. The app polls every 400 ms while a transfer is
  active, and every 1.5 s otherwise.
* **Take back control**: a full-width text button with `--signal` outline,
  present on every screen while control is away or the engine is
  recovering. Hotkey reminder beside it: Ctrl+Alt+F12.

## States

Every view has: **loading** (rule-coloured skeleton lines, no spinners
longer than 300 ms), **agent not running** (plain explanation and the
command to start it, copyable), **empty** (what to do next, with the exact
command), **error** (what failed, in words, plus Retry), **disabled** (ink-3,
no hover), **success** (inline confirmation that fades after 2 s).

## Accessibility

Contrast ≥ 4.5:1 for text in both themes. Every action is a real
`<button>`; focus ring 2 px `--signal` offset 2 px. The plan has a text
equivalent (a list of "win-laptop — right of this computer"). State is never
shown by colour alone: dots always come with a word.
