//! Window setup (borderless PopUp panel) and show/hide focus management.
//!
//! Owns the visibility flag and the GPUI re-render hook; the raw AppKit
//! calls live in [`crate::sys::appkit`].

use gpui::{
    App, AsyncApp, Bounds, Entity, WindowBackgroundAppearance, WindowBounds, WindowKind,
    WindowOptions, point, prelude::*, px, size,
};

use crate::core::config::AppConfig;
use crate::core::history::History;
use crate::core::item::{BuiltinAction, Target};
use crate::core::theme::ThemeConfig;
use crate::sys::appkit;
use crate::ui::launcher::Launcher;

/// Handle used to ask the GPUI loop to redraw the launcher.
///
/// Re-showing a hidden window via `makeKeyAndOrderFront` can present a stale
/// surface, so we ask the loop to re-render explicitly. Both the hotkey
/// handler and the GPUI loop run on the main thread, so a `thread_local`
/// (not a `static`) is enough to share this.
#[derive(Clone)]
struct RenderRequest {
    app: AsyncApp,
    view: Entity<Launcher>,
}

std::thread_local! {
    static RENDER_REQUEST: std::cell::RefCell<Option<RenderRequest>> =
        const { std::cell::RefCell::new(None) };
}

/// Ask the GPUI main loop to re-render the launcher view.
fn request_render() {
    let Some(rr) = RENDER_REQUEST.with(|r| r.borrow().clone()) else {
        return;
    };
    let view = rr.view.clone();
    rr.app.update(|cx| {
        view.update(cx, |_, cx| cx.notify());
    });
}

/// Whether the launcher window is currently visible.
pub fn is_visible() -> bool {
    crate::sys::appkit::window_visible()
}

/// Hide the launcher window. The app was never activated (the launcher is a
/// non-activating panel), so the previously focused app simply stays in the
/// foreground — no focus hand-off and no workspace jump. Must be called on
/// the main thread.
pub fn hide() {
    appkit::set_window_visible(false);
    appkit::hide_application();
}

/// Hide the launcher window while leaving the Toast window (if any) visible.
/// Used for compact scripts.
pub fn hide_launcher_only() {
    appkit::set_window_visible(false);
    // The launcher (and its inline subtitles) is off-screen; stop pacing.
    crate::core::scheduler::notify_visibility(false);
    crate::core::fs_watcher::notify_visibility(false);
    appkit::hide_launcher_window();
}

/// Toggle the launcher window. Invoked by the global hotkey on the main thread.
pub fn toggle() {
    if is_visible() {
        notify_hide();
        hide();
    } else {
        appkit::set_window_visible(true);
        notify_show();
        appkit::show_application();
        // Re-showing a hidden window can present a stale surface; force a
        // fresh frame.
        request_render();
    }
}

/// Run a `[bindings.global]` target from its hotkey.
///
/// Rofi-mode scripts need the launcher window for their two-way session, so
/// they are opened as a proper Rofi session (window shown + `StartRofiSession`)
/// instead of being spawned detached with nowhere to display. Everything
/// else runs detached via the executor, as before. Invoked by the global
/// hotkey handler on the main thread.
pub fn launch_global_target(target: &Target) {
    let is_rofi = matches!(
        target,
        Target::Script {
            mode: crate::core::item::ScriptMode::Rofi,
            ..
        }
    );
    if !is_rofi {
        // Builtin actions mutate the launcher itself and have no effect in
        // the fire-and-forget executor (it would silently drop them), so
        // route them through the view — otherwise global bindings like
        // `"ctrl+alt+r" = "Reload Configuration"` never fire. The `match`
        // is exhaustive so a new `BuiltinAction` variant is a compile error
        // here rather than a silently-misrouted hotkey.
        if let Target::Builtin { action, .. } = target {
            if let Some(rr) = RENDER_REQUEST.with(|r| r.borrow().clone()) {
                let view = rr.view.clone();
                rr.app.update(|cx| {
                    view.update(cx, |launcher, cx| {
                        match action {
                            BuiltinAction::ReloadConfig => launcher.reload(),
                        }
                        cx.notify();
                    });
                });
            }
            return;
        }
        crate::core::executor::execute(target);
        return;
    }
    let Some(rr) = RENDER_REQUEST.with(|r| r.borrow().clone()) else {
        crate::core::executor::execute(target);
        return;
    };
    // Start the session first; the launcher shows the window once it has
    // entered Rofi mode and pre-sized it (see `show_for_rofi`), so the first
    // visible frame is already the Rofi layout — not a flash of the search
    // list at the search size that then visibly shrinks ("resize on the go").
    // Same `perform_action` path as picking the script from the search list.
    let view = rr.view.clone();
    let target = target.clone();
    rr.app.update(|cx| {
        view.update(cx, |launcher, cx| {
            launcher.perform_action(
                crate::ui::launcher::LauncherAction::StartRofiSession(target, Vec::new()),
                false,
                cx,
            );
            cx.notify();
        });
    });
}

/// Open a plugin from its global hotkey: put the launcher in the
/// plugin's query mode (prefix pre-filled) and show the window if hidden.
///
/// The state transition runs first because leaving a Rofi session can
/// hide the window again (`rofi_launched_from_hidden`); the visibility
/// check below always wins, so the window ends up shown either way.
pub fn open_plugin(prefix: &str) {
    let Some(rr) = RENDER_REQUEST.with(|r| r.borrow().clone()) else {
        return;
    };
    let view = rr.view.clone();
    rr.app.update(|cx| {
        view.update(cx, |launcher, cx| {
            launcher.open_plugin(Some(&mut *cx), prefix);
            cx.notify();
        });
    });
    if !is_visible() {
        appkit::set_window_visible(true);
        notify_show();
        appkit::show_application();
        // Re-showing a hidden window can present a stale surface; force a
        // fresh frame.
        request_render();
    }
}

/// Show the launcher window (AppKit only: order the panel in and make it key).
///
/// Intended for a Rofi session launched while hidden (global hotkey): the
/// launcher calls this once it has entered Rofi mode and pre-sized the hidden
/// window, so the first visible frame is already the Rofi layout. The caller
/// already holds the launcher (inside an `App` update), so it runs
/// `on_show` itself and notifies — this function must not re-enter
/// `App::update`.
pub fn show_window() {
    appkit::set_window_visible(true);
    appkit::show_application();
}

/// Show the launcher window right now (the one-shot entry point): the
/// daemon path starts hidden, a one-shot must be visible immediately.
/// Must run on the main thread.
pub fn show_now() {
    appkit::set_window_visible(true);
    notify_show();
    appkit::show_application();
    request_render();
}

/// One job queued from the IPC accept thread to the main thread.
struct IpcJob {
    /// The parsed command.
    cmd: crate::core::cli::IpcCommand,
    /// The result is sent back to the accept thread, which writes the
    /// wire reply.
    reply: std::sync::mpsc::Sender<std::result::Result<(), String>>,
}

/// Start the CLI IPC socket: a second `aerofi` process (or a shell
/// script) connects to control this daemon — toggle, show-mode,
/// open-script.
///
/// The accept loop runs on a small dedicated thread (blocking socket I/O
/// never touches the main thread); each parsed command is queued to a
/// foreground-executor task, so the actual window/state work happens on
/// the main thread — the same background-thread → channel → task pattern
/// as the script search pumps. Must be called on the main thread after
/// the launcher window exists.
pub(crate) fn start_ipc(app: AsyncApp, view: Entity<Launcher>) {
    use std::io::Write as _;
    use std::os::unix::net::UnixListener;

    let path = crate::core::cli::ipc_socket_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    // A stale socket from a crashed run would refuse every connection.
    let _ = std::fs::remove_file(&path);
    let listener = match UnixListener::bind(&path) {
        Ok(listener) => listener,
        Err(e) => {
            eprintln!("aerofi: failed to bind IPC socket {}: {e}", path.display());
            return;
        }
    };
    eprintln!("aerofi: IPC socket at {}", path.display());

    let (mut job_tx, mut job_rx) = futures::channel::mpsc::channel::<IpcJob>(4);
    let spawned = std::thread::Builder::new()
        .name("aerofi-ipc".to_string())
        .stack_size(256 * 1024)
        .spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else {
                    break; // accept failed — the daemon is done serving
                };
                let _ = stream.set_read_timeout(Some(crate::core::cli::IPC_TIMEOUT));
                let Ok(Some(line)) =
                    crate::core::cli::read_bounded_line(&stream, crate::core::cli::MAX_IPC_LINE)
                else {
                    continue; // closed before a command arrived
                };
                let Some(cmd) = crate::core::cli::IpcCommand::parse_line(&line) else {
                    let _ = stream.write_all(b"error\x1fmalformed command\n");
                    continue;
                };
                let (reply_tx, reply_rx) = std::sync::mpsc::channel();
                if job_tx
                    .try_send(IpcJob {
                        cmd,
                        reply: reply_tx,
                    })
                    .is_err()
                {
                    break; // the main-thread task is gone (app quitting)
                }
                let reply = match reply_rx.recv_timeout(crate::core::cli::IPC_TIMEOUT) {
                    Ok(Ok(())) => "ok\n".to_string(),
                    Ok(Err(reason)) => format!("error\x1f{reason}\n"),
                    Err(_) => "error\x1ftimeout\n".to_string(),
                };
                let _ = stream.write_all(reply.as_bytes());
                let _ = stream.flush();
            }
        });
    if let Err(e) = spawned {
        eprintln!("aerofi: failed to start IPC thread: {e}");
        let _ = std::fs::remove_file(&path);
        return;
    }

    // The closure clones the AsyncApp handle *before* the async block
    // (the pattern in `sessions.rs`): the future owns the handle instead
    // of borrowing the closure parameter across awaits.
    app.spawn(move |async_app: &mut AsyncApp| {
        let app_async = async_app.clone();
        async move {
            use futures::StreamExt;
            while let Some(job) = job_rx.next().await {
                let result = app_async.update(|cx| dispatch_ipc(&job.cmd, &view, cx));
                let _ = job.reply.send(result);
            }
        }
    })
    .detach();
}

/// Run one IPC command on the main thread. Called from the IPC task, which
/// the foreground executor polls on the main run loop — so the
/// AppKit/window calls inside are legal.
fn dispatch_ipc(
    cmd: &crate::core::cli::IpcCommand,
    view: &Entity<Launcher>,
    cx: &mut App,
) -> std::result::Result<(), String> {
    use crate::core::cli::IpcCommand;
    match cmd {
        IpcCommand::Toggle => {
            toggle();
            Ok(())
        }
        IpcCommand::ShowMode(name) => {
            let entered = view.update(cx, |launcher, cx| {
                let entered = launcher.enter_mode(name, Some(cx));
                cx.notify();
                entered
            });
            if !entered {
                return Err(format!("unknown mode {name:?}"));
            }
            if !is_visible() {
                appkit::set_window_visible(true);
                notify_show();
                appkit::show_application();
                request_render();
            }
            Ok(())
        }
        IpcCommand::OpenScript(name) => {
            let target = view.update(cx, |launcher, _| launcher.find_target_by_name(name));
            match target {
                Some(target) => {
                    launch_global_target(&target);
                    Ok(())
                }
                None => Err(format!("unknown target {name:?}")),
            }
        }
    }
}

/// Drop decoded GPU texture references held by the launcher so macOS can
/// reclaim the memory while hidden.  Safe to call from any context that
/// can reach the GPUI event loop (e.g. `view.update()`).
pub fn notify_hide() {
    // Stop pacing the inline daemons; they stay asleep while hidden.
    crate::core::scheduler::notify_visibility(false);
    crate::core::fs_watcher::notify_visibility(false);
    let Some(rr) = RENDER_REQUEST.with(|r| r.borrow().clone()) else {
        return;
    };
    let view = rr.view.clone();
    rr.app.update(|cx| {
        view.update(cx, |launcher, cx| {
            launcher.on_hide();
            cx.notify();
        });
    });
}

/// Rebuild the filtered list so the next render creates fresh `img()`
/// elements that GPUI will decode on demand.
pub fn notify_show() {
    // Resume pacing and poke the daemons for fresh inline output.
    crate::core::scheduler::notify_visibility(true);
    crate::core::fs_watcher::notify_visibility(true);
    let Some(rr) = RENDER_REQUEST.with(|r| r.borrow().clone()) else {
        return;
    };
    let view = rr.view.clone();
    rr.app.update(|cx| {
        view.update(cx, |launcher, cx| {
            launcher.on_show();
            cx.notify();
        });
    });
}

/// Create the borderless PopUp launcher window and return its root view.
///
/// PopUp => non-activating NSPanel at NSPopUpWindowLevel with
/// CanJoinAllSpaces. This is the Raycast/Sol-style window that tiling WMs
/// (aerospace) ignore, so it won't get tiled.
pub fn create_launcher_window(
    cx: &mut App,
    targets: Vec<Target>,
    theme: ThemeConfig,
    app_config: AppConfig,
    history: History,
) -> Entity<Launcher> {
    let screen_w = cx
        .displays()
        .first()
        .map(|d| d.bounds().size.width.as_f32())
        .unwrap_or(1920.0);
    let screen_h = cx
        .displays()
        .first()
        .map(|d| d.bounds().size.height.as_f32())
        .unwrap_or(1080.0);

    let mut bounds = Bounds::centered(
        None,
        size(
            px(theme.window.width.resolve(screen_w)),
            px(theme.window.height.resolve(screen_h)),
        ),
        cx,
    );
    if theme.window.x_offset != 0.0 || theme.window.y_offset != 0.0 {
        bounds.origin += point(px(theme.window.x_offset), px(theme.window.y_offset));
    }
    let window = cx
        .open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                kind: WindowKind::PopUp,
                titlebar: None,
                is_movable: false,
                focus: false,
                show: false,
                window_background: if theme.window.blur {
                    WindowBackgroundAppearance::Blurred
                } else {
                    WindowBackgroundAppearance::Transparent
                },
                ..Default::default()
            },
            |window, cx| {
                appkit::store_ns_window(window);
                appkit::set_borderless_style(window, theme.window.corner_radius);

                cx.new(|cx| {
                    cx.observe_window_activation(window, |launcher: &mut Launcher, window, cx| {
                        if !window.is_window_active() {
                            crate::ui::window::hide();
                            launcher.on_hide();
                            cx.notify();
                        }
                    })
                    .detach();
                    Launcher::new(targets, theme, app_config, history)
                })
            },
        )
        .unwrap();

    // The root view entity, used to route keystrokes into the launcher.
    let view = window.update(cx, |_, _, cx| cx.entity()).unwrap();

    // Remember how to force a re-render when the window is re-shown.
    RENDER_REQUEST.with(|r| {
        *r.borrow_mut() = Some(RenderRequest {
            app: cx.to_async(),
            view: view.clone(),
        })
    });

    view
}
