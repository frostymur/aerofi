# aerofi Roadmap

Ideas and proposals that came out of development discussions. Not a
commitment — items may be reworked, split, or dropped. This file is kept
honest: shipped work is moved to "Shipped" rather than silently left open.

## Next up

- [ ] **CLI + pipe-in (dmenu/rofi one-shot).** Make aerofi invokable from the
  shell, not only via the global hotkey:
  - `aerofi -e '…'` / **stdin pipe-in** → read items from stdin, return the
    selection to stdout with rofi exit codes — a drop-in for `… | rofi` in
    scripts.
  - `aerofi -show <mode>` / `aerofi <script>` → IPC to the running daemon.
  - `aerofi run <script> <mode>` → headless one-shot.
  This is what makes `aerospace list-windows | aerofi` real (the README's
  promise). Highest-priority gap: the daemon path is hotkey-only today and
  the launcher never reads its own stdin.

## Script UX (Rofi protocol)

- [ ] **Declarative forms (`\0form`)** — *deferred, not dropped.* Native
  text/dropdown/checkbox fields rendered by the launcher. On hold because
  `@aerofi.argument1..3` (text/password/dropdown) plus the two-way `rofi`
  mode (a script can render a "form" as a list step) already cover most
  multi-step inputs without a new core protocol surface. Revisit only with a
  concrete script that needs it.

## Modes & navigation

- [ ] **Mode switcher as a dedicated widget type.** Already composable from
  `button` + `selected_when` (see `examples/themes/widgets/mode-switcher.toml`);
  a single `mode-switcher` type would be convenience sugar, not a new
  capability. Low priority.

## Widgets & theming

- [ ] **Dynamic `text` values** — a built-in clock/date in `text` widgets
  (cheap). *Not* "pipe a script's output into a widget" — that is what
  `inline` mode + `refreshTime` already does; don't duplicate it through the
  theme layer.
- [ ] **Images inside markdown** — `render_md_block` still skips
  `![alt](path)`. Standalone images already work via `\0preview-image`; only
  add inline-image markdown rendering if a script needs it.

## Shipped (recently — moved here so the list stays honest)

- [x] **Selection / active-item events** — the `\0event\x1fselection` stream
  (arrows, j/k, re-emit) drives the cursor-following preview pane.
- [x] **Dynamic right-panel preview** — `\0preview`, `\0preview-file`,
  `\0preview-image`, `\0keep-rows`; rows render two-per-line while the pane
  is open.
- [x] **Action Menus (Cmd+K)** — built-ins (Open, Reveal, Copy Path, New
  Window) plus `[actions.*.custom]` shell entries.
- [x] **Scrollbar indicator** — themable thumb (color/width/position/
  visible), rendered only when the list overflows.
- [x] **Conditional widget state** — `visible_when` / `selected_when`
  (one-comparison grammar); the auto-height measurer evaluates the same
  snapshot so a hidden widget is never rendered *and* never measured.
- [x] **Filesystem watcher** for script folders (`notify`/FSEvents).
- [x] **Global hotkey access to plugins** + **runtime source filters**
  (`[modes]`, `Cmd+.` cycle, `mode:` button actions).

## Explicitly not doing (scope discipline, not "later")

- **Gradients in color fields** — cosmetic and speculative; add on demand.
- **Linux / Windows support** — architecturally excluded from v1 (see
  ARCHITECTURE.md); the GPUI-free `core/` keeps the door open.
- **A 2D layout / absolute-positioning widget canvas** — aerofi is a
  flexbox-style *chrome* engine around a fixed input+list core, not a UI
  design tool. Floating-glass aesthetics are achievable via the window blur +
  alpha fills + per-widget radius/shadow; arbitrary overlay placement is out
  of scope.
