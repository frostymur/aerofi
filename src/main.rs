//! aerofi: a lightweight, keyboard- and mouse-driven script launcher.
//!
//! Composition root only: scans the scripts folder, opens the GPUI window,
//! wires keystrokes and the global hotkey. Everything else lives in
//! `core/` (types & business logic), `ui/` (rendering) and
//! `sys/` (macOS system calls). See ARCHITECTURE.md.

mod core;
mod sys;
mod ui;

use std::io::{IsTerminal, Write as _};

use gpui::App;
use gpui_platform::application;

fn main() {
    // CLI flags: answer before any scanning or window work so
    // `aerofi --version` is instant and side-effect free. The version
    // and help checks scan every argument (position-insensitive),
    // exactly as before the CLI was added.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("{}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print_help();
        return;
    }

    // Everything after the program name: dispatch. A bare `aerofi` with
    // piped stdin is the one-shot list (the README's
    // `aerospace list-windows | aerofi`); on a terminal it starts the GUI.
    let command = match core::cli::parse(&args, std::io::stdin().is_terminal()) {
        Ok(cmd) => cmd,
        Err(msg) => {
            eprintln!("aerofi: {msg}");
            eprintln!("{}", core::cli::USAGE);
            std::process::exit(core::cli::rofi_exit_code(core::cli::Outcome::Error));
        }
    };

    match command {
        // Unreachable in production (the pre-scan above answered already);
        // kept so the match stays exhaustive over `core::cli::parse`.
        core::cli::CliCommand::Version => {
            println!("{}", env!("CARGO_PKG_VERSION"));
            return;
        }
        core::cli::CliCommand::Help => {
            print_help();
            return;
        }
        core::cli::CliCommand::OneshotCommand(cmd) => {
            run_oneshot(Some(cmd));
            return;
        }
        core::cli::CliCommand::OneshotStdin => {
            run_oneshot(None);
            return;
        }
        core::cli::CliCommand::ShowMode(mode) => {
            ipc_request(&core::cli::IpcCommand::ShowMode(mode));
            return;
        }
        core::cli::CliCommand::OpenScript(name) => {
            ipc_request(&core::cli::IpcCommand::OpenScript(name));
            return;
        }
        core::cli::CliCommand::Run { path, mode } => {
            run_headless(&path, &mode);
            return;
        }
        core::cli::CliCommand::StartGui => {
            // A running daemon owns the launcher window: toggle it
            // instead of starting a second instance.
            if let Some(mut stream) = core::cli::connect_daemon() {
                match core::cli::send_command(&mut stream, &core::cli::IpcCommand::Toggle) {
                    Ok(()) => return,
                    Err(e) => {
                        eprintln!("aerofi: daemon toggle failed: {e}; starting a new instance")
                    }
                }
            }
            // Fall through: start the GUI.
        }
    }
    // Index all targets (applications + scripts).
    let app_config = core::config::AppConfig::load();
    let mut targets = core::scanner::scan_all(&app_config);
    let history = core::history::History::load();
    let app_count = targets
        .iter()
        .filter(|t| matches!(t, core::item::Target::App { .. }))
        .count();
    let script_count = targets
        .iter()
        .filter(|t| matches!(t, core::item::Target::Script { .. }))
        .count();
    let builtin_count = targets
        .iter()
        .filter(|t| matches!(t, core::item::Target::Builtin { .. }))
        .count();
    println!(
        "aerofi: indexed {} target(s) ({} app(s), {} script(s), {} builtin(s))",
        targets.len(),
        app_count,
        script_count,
        builtin_count
    );

    // Global target shortcuts (ADR 0002): resolve the configured combos to
    // keycodes and the named targets. Unknown combos/targets are skipped
    // with a warning and never block startup. A name that is no target
    // falls through to the loaded plugins (the launcher loads its own copy
    // later; the OS caches the dylib, so the double dlopen is cheap).
    let plugins = core::plugin_manager::PluginManager::load_all();
    let mut globals = Vec::new();
    for (combo, name) in &app_config.bindings.global {
        let Some((keycode, modifiers)) = sys::carbon::parse_combo(combo) else {
            eprintln!(
                "aerofi: warning: global shortcut {combo:?}: unsupported combo \
                 (need cmd/ctrl/opt + a key from a-z 0-9 f1-f12 space/tab/return/arrows)"
            );
            continue;
        };
        let Some(target) = sys::carbon::resolve_global_target(name, &targets, &plugins.plugins)
        else {
            eprintln!(
                "aerofi: warning: global shortcut {combo:?}: unknown target or plugin {name:?}"
            );
            continue;
        };
        // Skip pipe-mode scripts: they copy to clipboard, no global hotkey needed.
        if let sys::carbon::GlobalTarget::Target(t) = &target
            && matches!(
                t,
                crate::core::item::Target::Script {
                    mode: crate::core::item::ScriptMode::Pipe,
                    ..
                }
            )
        {
            eprintln!(
                "aerofi: warning: global shortcut {combo:?}: skipping pipe-mode script {name:?}"
            );
            continue;
        }
        globals.push(sys::carbon::GlobalBinding {
            keycode,
            modifiers,
            target,
            label: combo.clone(),
        });
    }

    // Safety net for exits that never return from `application().run`
    // (e.g. a `process::exit` deeper in the stack): libc's `exit()` runs
    // atexit handlers. Idempotent with the explicit call after `run`.
    extern "C" fn quit_cleanup() {
        core::executor::kill_all_scripts();
        core::cli::remove_ipc_socket();
    }
    unsafe { libc::atexit(quit_cleanup) };

    application().run(move |cx: &mut App| {
        // Run as a background accessory (no Dock icon). GPUI's
        // applicationDidFinishLaunching just forced the Regular policy, and
        // we are still inside it, so the Dock icon never appears.
        sys::appkit::hide_from_dock();
        // Collect icon jobs now that the Objective-C run loop is active and
        // MainThreadMarker is available (disk-cached icons are applied here;
        // uncached apps' raw TIFFs are fetched). The CPU-heavy downsample is
        // deferred to a worker thread after the window exists, so the first
        // frame doesn't wait on it.
        let icon_jobs = sys::icons::prepare_icon_jobs(&mut targets);
        // Register bundled fonts (~/.config/aerofi/fonts/) before the first
        // render so a theme's [font] family can reference them.
        let bundled = sys::fonts::load_custom_fonts(cx);
        if bundled > 0 {
            println!("aerofi: registered {bundled} bundled font(s)");
        }
        let theme = core::theme::load_theme(&app_config.theme);
        let toggle_hotkey = app_config.bindings.toggle.clone();
        let watch_sources = app_config.general.watch_sources;
        // Clone for the fs watcher: the original moves into the window
        // below. AppConfig is small (path/name vecs), this is cheap.
        let watch_config = app_config.clone();
        let view =
            ui::window::create_launcher_window(cx, targets.clone(), theme, app_config, history);

        // Hand the uncached apps off to a background icon worker; results
        // are applied to the view when they arrive.
        view.update(cx, |launcher, cx| {
            launcher.start_icon_jobs(icon_jobs, cx);
        });

        // CLI IPC: a second `aerofi` process (or a shell script) controls
        // this daemon over a Unix socket — toggle, show-mode,
        // open-script. The socket file is removed by the atexit handler.
        ui::window::start_ipc(cx.to_async(), view.clone());

        // start_daemon uses only std::thread + cx.spawn (foreground executor).
        // We intentionally do NOT call cx.background_executor() here: that call
        // initializes smol's global thread pool (~8 threads × 2 MB each = 16-20 MB).
        // The foreground executor runs on the main run-loop with zero extra threads.
        let daemon_view = view.clone();
        crate::core::scheduler::start_daemon(cx, &targets, move |path, text, cx| {
            daemon_view.update(cx, |launcher, cx| {
                launcher.apply_inline_output(&path, Some(gpui::SharedString::from(text)));
                if crate::sys::appkit::window_visible() {
                    cx.notify();
                }
            });
        });
        // Watch the application, script, and plugin directories for live
        // changes (new/removed items appear without a Cmd+R); disabled via
        // [general] watch_sources.
        if watch_sources {
            let watcher_view = view.clone();
            crate::core::fs_watcher::start(cx, &watch_config, move |kind, cx| {
                use crate::core::fs_watcher::SourceKind;
                watcher_view.update(cx, |launcher, cx| {
                    match kind {
                        SourceKind::Apps => launcher.rescan_apps(Some(cx)),
                        SourceKind::Scripts => launcher.rescan_scripts(),
                        SourceKind::Plugins => launcher.rescan_plugins(),
                    };
                    if crate::sys::appkit::window_visible() {
                        cx.notify();
                    }
                });
            });
        }
        // Route every keystroke into the launcher while the window is visible.
        // `detach()` keeps the observer alive for the app's lifetime without
        // requiring us to hold the `Subscription` handle.
        // Route every keystroke into the launcher while the window is
        // visible; the resulting action's side effects run inside the view
        // update (mouse interactions on the launcher's elements use the
        // same `perform_action` path).
        // `detach()` keeps the observer alive for the app's lifetime without
        // requiring us to hold the `Subscription` handle.
        let view_clone = view.clone();
        cx.intercept_keystrokes(move |event, _window, cx| {
            if !ui::window::is_visible() {
                return;
            }
            view_clone.update(cx, |launcher, cx| {
                let action = launcher.handle_keystroke(&event.keystroke, Some(cx));
                cx.notify();
                launcher.perform_action(action, false, cx);
            });
        })
        .detach();

        // Global hotkeys: carbon dispatches requests, the UI decides what
        // they do (dependency inversion — sys never names UI types).
        // Carbon events are delivered on the main run loop, so the handler
        // runs on the main thread and the window functions can be called
        // directly.
        sys::carbon::set_hotkey_handler(std::sync::Arc::new(|request| {
            use sys::carbon::{GlobalTarget, HotkeyRequest};
            match request {
                HotkeyRequest::Toggle => ui::window::toggle(),
                HotkeyRequest::GlobalTarget(GlobalTarget::Target(t)) => {
                    ui::window::launch_global_target(&t)
                }
                HotkeyRequest::GlobalTarget(GlobalTarget::Plugin(prefix)) => {
                    ui::window::open_plugin(&prefix)
                }
            }
        }));
        if let Err(e) = sys::carbon::install(&toggle_hotkey, globals) {
            eprintln!("aerofi: failed to register global hotkeys: {e}");
        }

        // Start hidden: drop textures; the launcher never activates the app,
        // so focus stays with whatever was focused before.
        view.update(cx, |launcher, cx| {
            launcher.on_hide();
            cx.notify();
        });
        ui::window::hide();
    });
    // The app has terminated: take down every background script's process
    // group so nothing aerofi spawned survives the process as an orphan.
    core::executor::kill_all_scripts();
}

/// The `--help` text: the version banner followed by the usage block.
fn print_help() {
    println!(
        "aerofi {} — keyboard launcher (window appears via the global hotkey)",
        env!("CARGO_PKG_VERSION")
    );
    println!("{}", core::cli::USAGE);
}

/// Ask the running daemon to run a CLI IPC command; exit 2 when no daemon
/// is up or the daemon reports an error.
fn ipc_request(cmd: &core::cli::IpcCommand) {
    let mut stream = match core::cli::connect_daemon() {
        Some(stream) => stream,
        None => {
            eprintln!("aerofi: no daemon running — start the launcher first (aerofi)");
            std::process::exit(core::cli::rofi_exit_code(core::cli::Outcome::Error));
        }
    };
    if let Err(e) = core::cli::send_command(&mut stream, cmd) {
        eprintln!("aerofi: daemon ipc failed: {e}");
        std::process::exit(core::cli::rofi_exit_code(core::cli::Outcome::Error));
    }
}

/// One-shot list mode (piped stdin or `-e <cmd>`): read the bounded
/// input, open the launcher with only those items (no app/script scan),
/// and exit by the rofi convention — Enter prints the chosen line to
/// stdout and exits 0, Escape exits 1. No daemon needed.
///
/// Stdout is the selection channel in this mode: nothing in this path may
/// print to it (status lines go to stderr).
fn run_oneshot(source: Option<String>) {
    let input = match source {
        Some(cmd) => match core::cli::command_lines(&cmd) {
            Ok(input) => input,
            Err(e) => {
                eprintln!("aerofi: failed to run -e command: {e}");
                std::process::exit(core::cli::EXIT_ERROR);
            }
        },
        None => match core::cli::read_stdin() {
            Ok(input) => input,
            Err(e) => {
                eprintln!("aerofi: failed to read stdin: {e}");
                std::process::exit(core::cli::EXIT_ERROR);
            }
        },
    };
    if !input.lines.iter().any(|l| !l.trim().is_empty()) {
        eprintln!("aerofi: no input lines; nothing to select");
        std::process::exit(core::cli::EXIT_ERROR);
    }
    let config = core::config::AppConfig::load();
    let theme = core::theme::load_theme(&config.theme);
    let targets = core::cli::pipe_targets(&input);
    let history = core::history::History::load();
    eprintln!("aerofi: one-shot list with {} item(s)", targets.len());

    application().run(move |cx: &mut App| {
        // Same accessory policy as the daemon path (the Dock icon must
        // never appear, even for a one-shot).
        sys::appkit::hide_from_dock();
        // Bundled fonts (~/.config/aerofi/fonts/) so the theme's [font]
        // family can reference them.
        sys::fonts::load_custom_fonts(cx);
        let view = ui::window::create_launcher_window(cx, targets, theme, config, history);
        // One-shot session: Enter prints the item and exits 0; any hide
        // (Escape, deactivation) exits 1. See `Launcher::enable_oneshot`.
        view.update(cx, |launcher, cx| {
            launcher.enable_oneshot();
            cx.notify();
        });
        // Show immediately (the daemon path starts hidden) and route
        // keystrokes into the launcher while it is visible.
        ui::window::show_now();
        let view_clone = view.clone();
        cx.intercept_keystrokes(move |event, _window, cx| {
            if !ui::window::is_visible() {
                return;
            }
            view_clone.update(cx, |launcher, cx| {
                let action = launcher.handle_keystroke(&event.keystroke, Some(cx));
                cx.notify();
                launcher.perform_action(action, false, cx);
            });
        })
        .detach();
    });
    // Fallback: the normal exits happen inside the run loop (select = 0,
    // hide = 1). If the loop ever returns without either, the user got no
    // selection — treat it as a cancel so stdout stays the selection
    // channel (0 must always mean "a line was printed").
    std::process::exit(core::cli::rofi_exit_code(core::cli::Outcome::Cancelled));
}

/// Headless script run (`aerofi run <path> <mode>`): execute the script
/// without the launcher window or a daemon, honoring the mode's output
/// semantics. Exit codes follow the rofi convention (2 = error).
fn run_headless(path: &str, mode: &str) {
    let path = std::path::Path::new(path);
    let mode = core::item::ScriptMode::parse(mode);
    if !path.is_file() {
        eprintln!("aerofi: no such script: {path:?}");
        std::process::exit(core::cli::EXIT_ERROR);
    }
    match mode {
        core::item::ScriptMode::Rofi => {
            eprintln!(
                "aerofi: rofi mode needs the interactive launcher; \
use `aerofi -e 'sh <path>'` for a headless one-shot list"
            );
            std::process::exit(core::cli::EXIT_ERROR);
        }
        core::item::ScriptMode::Pipe => {
            let out = match core::executor::run_bounded(
                path,
                &[],
                core::executor::MAX_CLIPBOARD_OUTPUT,
            ) {
                Ok(out) => out,
                Err(e) => {
                    eprintln!("aerofi: failed to run {path:?}: {e}");
                    std::process::exit(core::cli::EXIT_ERROR);
                }
            };
            if !out.success {
                eprintln!("aerofi: script exited with an error");
                if !out.stderr.is_empty() {
                    eprint!("{}", out.stderr);
                }
                std::process::exit(core::cli::EXIT_ERROR);
            }
            let mut child = match std::process::Command::new("pbcopy")
                .stdin(std::process::Stdio::piped())
                .spawn()
            {
                Ok(child) => child,
                Err(e) => {
                    eprintln!("aerofi: failed to spawn pbcopy: {e}");
                    std::process::exit(core::cli::EXIT_ERROR);
                }
            };
            if let Some(mut stdin) = child.stdin.take() {
                if let Err(e) = stdin.write_all(out.stdout.as_bytes()) {
                    eprintln!("aerofi: failed to write to pbcopy: {e}");
                    let _ = child.kill();
                    std::process::exit(core::cli::EXIT_ERROR);
                }
                drop(stdin);
            }
            match child.wait() {
                Ok(status) if status.success() => {}
                _ => {
                    eprintln!("aerofi: pbcopy failed");
                    std::process::exit(core::cli::EXIT_ERROR);
                }
            }
        }
        core::item::ScriptMode::Silent => {
            // Detached: the script outlives this short-lived CLI process
            // (it is reparented to launchd on our exit).
            if let Err(e) = core::executor::script_command(path)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
            {
                eprintln!("aerofi: failed to run {path:?}: {e}");
                std::process::exit(core::cli::EXIT_ERROR);
            }
        }
        // fullOutput / compact / inline: the headless "viewer" is the
        // terminal; the display cap bounds the capture.
        _ => {
            let out =
                match core::executor::run_bounded(path, &[], core::executor::MAX_DISPLAY_OUTPUT) {
                    Ok(out) => out,
                    Err(e) => {
                        eprintln!("aerofi: failed to run {path:?}: {e}");
                        std::process::exit(core::cli::EXIT_ERROR);
                    }
                };
            if !out.stdout.is_empty() {
                print!("{}", out.stdout);
            }
            if !out.success {
                eprintln!("aerofi: script exited with an error");
                if !out.stderr.is_empty() {
                    eprint!("{}", out.stderr);
                }
                std::process::exit(core::cli::EXIT_ERROR);
            }
        }
    }
}
