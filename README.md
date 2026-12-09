<div align="center">

# aerofi — Fast, native, rofi-inspired macOS launcher

**A blazing-fast, GPU-accelerated launcher and script engine for macOS. Built with Rust & GPUI for zero-lag performance and dynamic UI layouts.**

[![Release](https://img.shields.io/github/v/release/frostymur/aerofi?style=flat-square&color=7aa2f7&label=version)](https://github.com/frostymur/aerofi/releases)
[![CI](https://img.shields.io/github/actions/workflow/status/frostymur/aerofi/ci.yml?branch=main&style=flat-square&label=ci)](https://github.com/frostymur/aerofi/actions)
[![Platform](https://img.shields.io/badge/platform-macOS%2013%2B-lightgrey?style=flat-square&logo=apple)](https://apple.com)
[![Language](https://img.shields.io/badge/language-Rust%202024-orange?style=flat-square&logo=rust)](https://www.rust-lang.org)
[![Memory](https://img.shields.io/badge/memory-30-45MB%20RSS-brightgreen?style=flat-square)](ARCHITECTURE.md)
[![License](https://img.shields.io/badge/license-MIT-blue?style=flat-square)](LICENSE)

<br />

[Features](#features) •
[Installation](#installation) •
[Widgets & Theming](#declarative-widgets--theming) •
[Interactive Scripts](#interactive-rofi-scripts--ipc) •
[Shortcuts](#default-shortcuts)

</div>

---

<div align="center">
<video src="https://github.com/user-attachments/assets/86c5589b-b48e-42b3-9c22-341308eb0811" autoplay loop muted playsinline width="820"></video>
  <p><em>Recorded demo showing instant search, theming with custom theme_switcher script, and a clipboard manager script</em></p>
</div>

---

Aerofi is a modern modal launcher designed for speed-obsessed macOS users. It bridges the gap between lightweight Unix `dmenu`/`rofi` tools and feature-rich productivity shells like Raycast, giving you rich UI components with zero configuration bloat.

## Features

- Pure Rust + GPUI rendering on Metal: instant cold starts, zero-lag typing, 120 FPS — no Electron, no WebViews
- 30–45 MB memory footprint
- Six execution modes: `silent`, `compact`, `inline`, `fullOutput`, `pipe`, and interactive `rofi`
- Two-way stdin/stdout IPC: live lists, keyboard events, markdown previews — no SDKs, any language
- Drop-in compatibility with [Raycast Script Commands](https://github.com/raycast/script-commands)
- Declarative widget engine (custom headers, footers, action buttons, status pills)
- TOML theming: `$palette` tokens, frosted glass blur, fonts, modular `imports` to mix palettes and layouts
- Dynamic Window Shell — the window resizes itself to fit the active preset
- Fuzzy / prefix / glob matching, frecency or lexical ranking, pinned items
- Global hotkeys via the Carbon API — no Accessibility permissions
- GitHub Flavored Markdown rendering inside the launcher
- Multi-select with `Tab`, hover-to-select, clickable rows, instant live updates

---

## How It Compares

| Feature | Rofi / dmenu | Alfred | Raycast | Aerofi |
|---------|--------------|--------|---------|--------|
| **Platform** | Linux (X11/Wayland) | macOS | macOS | **macOS** |
| **Engine & Speed** | C / C++ (CPU Render) | Objective-C / AppKit (Native) | React / Node.js (Heavy SDK) | **Rust + GPUI Metal (Zero-Lag)** |
| **Configuration** | Complex RASI / CSS | Closed GUI / Preferences | Closed GUI / App Settings | **Clean TOML Design Tokens** |
| **Scripting Model** | One-shot stdout | JSON stdout / Scripts | Heavy TS / React Extensions | **Two-way IPC Protocol (No SDKs)** |
| **Window Geometry** | Static window size | Fixed bar + dropdown | Fixed app frame | **Dynamic Window Shell** (Adapts to preset) |
| **Memory (idle)** | ~10–40 MB | 50–90 MB | 250+ MB | **30–45 MB** |
| **macOS Permissions** | None (Linux) | Accessibility | Accessibility + Screen Recording | **None (Carbon hotkeys)** |

---

## The Missing Glue for macOS Ricing

Aerofi is designed to act as the Unix-style orchestrator for your custom macOS setup without requiring heavy background daemons:

- **AeroSpace / yabai**: Pipe `aerospace list-windows` into Aerofi for an instant, blurred window switcher.
- **Native Carbon Hotkeys**: Binds global shortcuts directly via Carbon API — no `skhd` or invasive Accessibility permissions required.
- **Ecosystem Sync**: Trigger scripts that update your Aerofi TOML palette while reloading **SketchyBar**, **Ghostty**, and **Jankyborders** simultaneously.

---

## Installation

### Homebrew (Recommended)
Install aerofi and start it as a native macOS background service:
```bash
brew install frostymur/tap/aerofi

# Start as a background service (starts automatically at login)
brew services start aerofi
```

`brew upgrade aerofi` picks up new releases.

### Prebuilt Binary (Direct Download)
Download the latest prebuilt binary from [GitHub Releases](https://github.com/frostymur/aerofi/releases/latest):

- **Apple Silicon (M1–M6)**: [`aerofi-mac-arm64.tar.gz`](https://github.com/frostymur/aerofi/releases/latest/download/aerofi-mac-arm64.tar.gz)
- **Intel Mac (x86_64)**: [`aerofi-mac-x86_64.tar.gz`](https://github.com/frostymur/aerofi/releases/latest/download/aerofi-mac-x86_64.tar.gz)

Unpack and place in your `$PATH` (e.g. `/usr/local/bin` or `~/.local/bin`):
```bash
# Example for Apple Silicon:
curl -L -o aerofi.tar.gz https://github.com/frostymur/aerofi/releases/latest/download/aerofi-mac-arm64.tar.gz
tar -xzf aerofi.tar.gz
sudo mv aerofi /usr/local/bin/

# Run aerofi:
aerofi &

# Check the version (instant, no window):
aerofi --version
```


### Cargo
```bash
cargo install --git https://github.com/frostymur/aerofi aerofi
```

### Build from Source
```bash
git clone https://github.com/frostymur/aerofi
cd aerofi
cargo build --release
./target/release/aerofi
```

---

## Declarative Widgets & Theming

aerofi is completely customizable via transparent, human-readable TOML files in `~/.config/aerofi/`:

- **Declarative Widget System**: Compose custom headers, footers, status pills, and action strips directly in `theme.toml` using `box`, `text`, `icon`, `image`, `spacer`, `divider`, and `button` widgets.
- **Layout Control**: Freely rearrange the UI hierarchy in `[mainbox]` (e.g. place widgets above `InputBar`, between elements, or below `ListView`).
- **macOS Glassmorphism**: Native translucent frosted glass blur, opacity, border radii, shadows, and reusable `$palette` color tokens.

```toml
# Example: Adding a custom header and action footer in theme.toml
[mainbox]
children = ["header_bar", "InputBar", "ListView", "footer_bar"]

[widgets.header_bar]
type = "box"
orientation = "horizontal"
gap = 8.0
children = ["header_title", "spacer", "status_badge"]

[widgets.header_title]
type = "text"
text = "aerofi"
color = "$accent"
font_weight = "bold"
```

### Bundled Themes & Modular Architecture

The built-in **Dark Transparent** theme is always available. Additional curated
themes ship in [`examples/themes/`](examples/themes/) — copy any of them to
`~/.config/aerofi/themes/` and select it with `theme = "<name>"`:

| Theme | Description |
|---|---|
| **Tokyo Night** | Deep indigo surfaces with neon cyan & sky blue accents and frosted glass blur. |
| **Tokyo Night Grid** | Compact 4-column grid layout with larger application icons. |
| **Catppuccin Mocha** | The Catppuccin Mocha palette in a transparent split two-pane layout. |
| **Gruvbox Dark** | Warm vintage retro-groove palette with high contrast and earthy tones. |
| **Graphite Mono** | Minimal strictly-monochrome graphite palette in a split layout. |

Themes support modular splitting via `imports = ["colors/...", "layouts/..."]` to effortlessly mix-and-match color palettes and window layouts.

> Read the [Customization Guide](docs/customization.md) and explore [`examples/themes/`](examples/themes/) for complete references.

---

## Interactive Rofi Scripts & IPC

Turn any Bash, Python, Node.js, or Swift script into a dynamic macOS mini-app with `@aerofi.mode rofi`:

- **Bidirectional Streaming**: Your script outputs items via `stdout` and receives keyboard events (`Enter`, `Tab`, `Ctrl+D`, custom keys) via `stdin` in real-time.
- **Pango Markup Formatting**: Full support for rich colors, bold text, and badges (`<span foreground="#7aa2f7" weight="bold">Title</span>`).
- **Multi-Selection & Actions**: Interactive multi-select with `Tab`, batch deletion with `Ctrl+D`, and custom keybindings.
- **Instant Live Updates**: Update lists, badges, and search prompts dynamically without restarting the script.
- **Live Sources & Routing Prefixes**: A `rofi` script can keep its own list in its process and re-filter as you type (`\0live-search`); give it an `@aerofi.prefix` (e.g. `f`) and type `f ` in the main box to jump straight into it.

```bash
#!/usr/bin/env bash
# @aerofi.title Theme Switcher
# @aerofi.mode rofi
# @aerofi.icon 🎨

echo -e "\0prompt\x1fSelect a theme:\n\0markup-rows\x1ftrue\n\0flush"
echo -e "<b>Tokyo Night</b>\0icon\x1femoji:🌃\0info\x1fActive"
echo -e "<b>Gruvbox Dark</b>\0icon\x1femoji:🌲\0info\x1fCommunity"
```

### Ready-to-Use Scripts

Real-world scripts available in [`examples/scripts/`](examples/scripts/):

- **[`clipboard.py`](examples/scripts/clipboard.py)** — Interactive clipboard manager with syntax highlighting, multi-select (`Tab`), and item deletion (`Ctrl+D`)
- **[`theme_switcher.py`](examples/scripts/theme_switcher.py)** — Interactive Rofi theme previewer with live swatches and instant config updating
- **[`full-output.sh`](examples/scripts/full-output.sh)** — Markdown viewer rendering formatted GitHub Flavored Markdown inside the launcher
- **[`compact.sh`](examples/scripts/compact.sh)** — Progress tracking with non-blocking floating toast status indicators
- **[`silent.sh`](examples/scripts/silent.sh)** — Background automation with completion notification toasts
- **[`file-search.sh`](examples/scripts/file-search.sh)** — Live file search; the roster stays in the script's process, and typing `f ` routes straight in via `@aerofi.prefix`

Copy any script to `~/.config/aerofi/scripts/` to use it immediately.

> [!TIP]
> **Migrating from Raycast?** Aerofi offers drop-in compatibility with hundreds of open-source [Raycast Script Commands](https://github.com/raycast/script-commands). Just drop your existing `.sh` or `.py` files into `~/.config/aerofi/scripts/`.

> Read the [Scripting & Rofi Protocol Guide](docs/scripts.md) and the [Multi-Step Guide](docs/multi-step-scripts.md), and check out [`examples/scripts/`](examples/scripts/) for working implementations.

---

## For rofi Users

aerofi keeps rofi's Unix philosophy — the same stdin/stdout piping model
(`rofi` script mode), so community scripts port with minimal changes — but
runs natively on macOS instead of through a Linux translation stack:

- Linux rofi under XQuartz costs 200 MB+ RAM, breaks Retina scaling, lacks
  window blur, and drains the battery; aerofi renders natively on Metal at
  120 FPS
- Global hotkeys come from the Carbon API — no Accessibility permissions
  required (Raycast and Alfred both need them)

---

## Default Shortcuts

| Shortcut | Context | Action |
|---|---|---|
| `Option+Space` | Global | Toggle aerofi launcher window |
| `↑` / `↓` (or `Ctrl+P` / `Ctrl+N`) | Launcher | Navigate result list |
| `Enter` | Launcher | Launch item (activates a running app) |
| `Shift+Enter` | Launcher | Open a new window of a running app (AppleScript, `open -n` fallback) |
| `Cmd+K` | Launcher | Action menu for the highlighted row (Reveal in Finder, Copy Path, New Window, custom) |
| `Cmd+R` | Launcher | Reload configuration and rescan sources |
| `Cmd+.` | Launcher | Cycle runtime mode (`[modes]`): All → each mode → All |
| `Escape` | Launcher | Close aerofi window / Clear search |
| `Tab` | Rofi Mode | Toggle multi-selection checkbox |
| `Ctrl+D` | Rofi Mode | Secondary action (e.g. delete item) |

**Launching applications.** `Enter` (or clicking a row) activates an app that is
already running, matching macOS `open`. Press `Shift+Enter` to open a new
window: aerofi first asks the app itself via AppleScript (`make new window`,
same process — no duplicate instance), and falls back to `open -n` for apps
without a scripting dictionary (e.g. Chrome). This is handy for apps like
Terminal or Finder when you want a second window. Set
`[general] new_instance_mode = "force"` to always use `open -n`, or
`"background"` to use `open -n -g` (window lands on the current workspace
without activating the app).

**Filtering sources at runtime.** Define named source filters in
`[modes]` (e.g. `scripts = "scripts,builtins"`) and cycle them with
`Cmd+.` or theme buttons using `action = "mode:<name>"` — the active mode
shows as a badge in the input bar. Useful for script-heavy setups instead
of hand-editing `[sources]`. See [Customization — Runtime Source
Filters](./docs/customization.md#runtime-source-filters-modes).

---

## Getting Help

- **Documentation**: [docs/](./docs/README.md) — config schema, scripting & Rofi protocol, and multi-step guides
- **Examples**: [examples/scripts/](./examples/scripts/) for working scripts
- **Issues**: [GitHub Issues](https://github.com/frostymur/aerofi/issues)
- **Discussions**: [GitHub Discussions](https://github.com/frostymur/aerofi/discussions)

## Community & Showcase

Got a custom theme or an awesome IPC script? 

- **[Share your theme in Discussions](https://github.com/frostymur/aerofi/discussions/categories/themes)**
- **[Showcase your scripts](https://github.com/frostymur/aerofi/discussions/categories/scripts)**
- **[Report a bug](https://github.com/frostymur/aerofi/issues)**

## Contributing

We welcome contributions! See [CONTRIBUTING.md](./CONTRIBUTING.md) for guidelines.

## License

MIT — See [LICENSE](./LICENSE)

## Credits

- Built on [GPUI-CE](https://gpui-ce.github.io/) — the community-edition fork of Zed's GPU-accelerated UI framework
- Inspired by [rofi](https://github.com/davatorium/rofi)
- Drop-in compatibility with community [script-commands](https://github.com/raycast/script-commands)
