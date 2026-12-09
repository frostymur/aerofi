//! Command-line interface: argument parsing, rofi-compatible exit codes,
//! bounded pipe-in input, and the CLI ⇄ daemon Unix-socket protocol.
//!
//! This module is GPUI-free: everything here runs before (or without) the
//! launcher window, so it is unit-testable on any platform. The window and
//! socket *wiring* lives in `ui/`; this module owns the data they move.
//!
//! # Memory discipline
//!
//! Pipe-in input (stdin or a `-e` command's stdout) is bounded by
//! [`MAX_PIPE_LINES`] and [`MAX_PIPE_BYTES`] — the same head-keeping,
//! drain-the-rest discipline as the script output caps in `executor.rs`.
//! A chatty producer is never held back and never grows a buffer without
//! bound: after a cap is hit the stream is drained byte-by-byte for line
//! counting only.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::core::item::Target;

/// Exit code when the user picked an item (rofi convention).
pub const EXIT_SELECTED: i32 = 0;
/// Exit code when the user cancelled (rofi "no match").
pub const EXIT_CANCELLED: i32 = 1;
/// Exit code for errors (bad arguments, no daemon, no input, ...).
pub const EXIT_ERROR: i32 = 2;

/// The outcome of an interaction that terminates the process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The user picked an item.
    Selected,
    /// The user cancelled (Escape, window deactivation).
    Cancelled,
    /// Something went wrong (bad input, no daemon, ...).
    Error,
}

/// Map an interaction outcome to the rofi-compatible exit code.
pub fn rofi_exit_code(outcome: Outcome) -> i32 {
    match outcome {
        Outcome::Selected => EXIT_SELECTED,
        Outcome::Cancelled => EXIT_CANCELLED,
        Outcome::Error => EXIT_ERROR,
    }
}

/// Max lines kept from pipe-in / `-e` input.
pub const MAX_PIPE_LINES: usize = 10_000;
/// Max bytes kept from pipe-in / `-e` input — the same 8 MiB discipline
/// as the clipboard capture in `executor.rs`.
pub const MAX_PIPE_BYTES: usize = 8 * 1024 * 1024;
/// Max bytes of a single IPC wire line (command or reply).
pub const MAX_IPC_LINE: usize = 1024;
/// How long a CLI client (and the daemon's reply wait) gives the peer.
pub const IPC_TIMEOUT: Duration = Duration::from_secs(5);

/// The synthetic source name for one-shot list rows. The rows are
/// `Target::PluginItem`s (the variant that carries free text without an
/// on-disk path), but this name matches no loadable plugin, so the
/// launcher's plugin routing can never mistake them for a real session.
pub const PIPE_SOURCE: &str = "pipe-in";

/// Usage block printed after a parse error (to stderr).
pub const USAGE: &str = "\
usage: aerofi [OPTIONS|COMMAND]

options:
  -h, --help              Print this help and exit
  -V, --version           Print the version and exit
  -s                      Start or toggle the GUI launcher
  -e <cmd>                One-shot list from <cmd>'s stdout (no daemon needed)
  -show <mode>            Open the running daemon in a named mode

commands:
  <script-name>           Trigger a named script/builtin via the running daemon
  run <path> <mode>       Run a script headless in the given mode
  (no args, piped stdin)  One-shot list from stdin:  some-command | aerofi

One-shot mode (piped stdin or -e) shows only the piped lines in the
launcher, prints the chosen line to stdout and exits 0; Escape exits 1.
Errors (bad arguments, no daemon, no input) exit 2 (rofi-compatible).";

/// A parsed invocation (everything after the program name).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliCommand {
    /// Start the GUI (existing default) — or toggle the running daemon
    /// when one is up (`main` decides via IPC).
    StartGui,
    /// One-shot list: items are the non-empty stdout lines of `cmd`.
    OneshotCommand(String),
    /// One-shot list: items are the non-empty lines of stdin.
    OneshotStdin,
    /// Ask the running daemon to open a named mode.
    ShowMode(String),
    /// Ask the running daemon to trigger a named script/builtin.
    OpenScript(String),
    /// Run a script headless in the given mode (no daemon, no window).
    Run {
        /// Path to the script.
        path: String,
        /// Mode name (`pipe`, `silent`, `fullOutput`, `compact`, `inline`).
        mode: String,
    },
    /// Print help (main answers before any other work).
    Help,
    /// Print the version (main answers before any other work).
    Version,
}

/// Parse CLI arguments (everything after the program name).
///
/// `stdin_is_tty` disambiguates a bare `aerofi`: piped stdin is the
/// one-shot list (the README's `aerospace list-windows | aerofi`), an
/// interactive terminal is the GUI. The pure form keeps the TTY check in
/// `main`, where the real environment lives.
pub fn parse(args: &[String], stdin_is_tty: bool) -> Result<CliCommand, String> {
    let mut iter = args.iter();
    let Some(first) = iter.next() else {
        return Ok(if stdin_is_tty {
            CliCommand::StartGui
        } else {
            CliCommand::OneshotStdin
        });
    };
    match first.as_str() {
        "-h" | "--help" => Ok(CliCommand::Help),
        "-V" | "--version" => Ok(CliCommand::Version),
        "-s" => {
            expect_no_extra(args, 1)?;
            Ok(CliCommand::StartGui)
        }
        "-e" => {
            let Some(cmd) = iter.next() else {
                return Err("-e requires a command".to_string());
            };
            expect_no_extra(args, 2)?;
            Ok(CliCommand::OneshotCommand(cmd.clone()))
        }
        "-show" => {
            let Some(mode) = iter.next() else {
                return Err("-show requires a mode name".to_string());
            };
            expect_no_extra(args, 2)?;
            Ok(CliCommand::ShowMode(mode.clone()))
        }
        s if s.starts_with('-') => Err(format!("unknown flag {first:?} (see --help)")),
        "run" => {
            let Some(path) = iter.next() else {
                return Err("run requires <path> <mode>".to_string());
            };
            let Some(mode) = iter.next() else {
                return Err("run requires <path> <mode>".to_string());
            };
            expect_no_extra(args, 3)?;
            Ok(CliCommand::Run {
                path: path.clone(),
                mode: mode.clone(),
            })
        }
        name => {
            expect_no_extra(args, 1)?;
            Ok(CliCommand::OpenScript(name.to_string()))
        }
    }
}

/// Reject arguments beyond position `up_to` (0-based, exclusive).
fn expect_no_extra(args: &[String], up_to: usize) -> Result<(), String> {
    if let Some(extra) = args.get(up_to) {
        Err(format!("unexpected argument {extra:?} (see --help)"))
    } else {
        Ok(())
    }
}

/// Lines read from a bounded input source (stdin or a `-e` command).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PipedInput {
    /// Lines kept for the list (blank lines are kept here and skipped by
    /// [`pipe_targets`]).
    pub lines: Vec<String>,
    /// True when the line or byte cap dropped input.
    pub truncated: bool,
    /// Total line count of the stream when it was fully counted (stdin);
    /// `None` for `-e` output, where the byte cap alone applies.
    pub total_lines: Option<usize>,
}

/// Read all of `reader` into a [`PipedInput`] bounded by
/// [`MAX_PIPE_LINES`] / [`MAX_PIPE_BYTES`].
///
/// The head of the stream is kept (like `executor::read_capped`); once a
/// cap is hit the rest of the stream is still drained (line count only,
/// no bytes kept) so a chatty producer is never blocked on a full pipe
/// buffer and the truncation note can report the real total.
pub fn read_bounded_lines<R: Read>(mut reader: R) -> std::io::Result<PipedInput> {
    let mut head = Vec::new();
    let mut buf = [0u8; 8192];
    let mut total_lines = 0usize;
    let mut truncated = false;
    // Whether the stream so far ends on a newline. Decides whether a
    // final unterminated line exists *in the stream* — not in the stored
    // head (a byte-capped head can end mid-line without that reflecting
    // the stream's line structure).
    let mut ended_with_newline = true;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        let chunk = &buf[..n];
        if head.len() < MAX_PIPE_BYTES {
            let take = (MAX_PIPE_BYTES - head.len()).min(n);
            head.extend_from_slice(&chunk[..take]);
            if take < n {
                truncated = true;
            }
        } else {
            truncated = true;
        }
        total_lines += chunk.iter().filter(|&&b| b == b'\n').count();
        ended_with_newline = chunk[n - 1] == b'\n';
    }
    // A final line without a trailing newline still counts.
    if !head.is_empty() && !ended_with_newline {
        total_lines += 1;
    }
    let text = String::from_utf8_lossy(&head).into_owned();
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    if lines.len() > MAX_PIPE_LINES {
        lines.truncate(MAX_PIPE_LINES);
        truncated = true;
    }
    Ok(PipedInput {
        lines,
        truncated,
        total_lines: Some(total_lines),
    })
}

/// Read stdin with the pipe-in bounds (the `aerofi < pipe` entry point).
pub fn read_stdin() -> std::io::Result<PipedInput> {
    read_bounded_lines(std::io::stdin())
}

/// Run `cmd` through `sh -c` and capture its stdout as a bounded list
/// input. Reuses the executor's child discipline (own process group,
/// Homebrew PATH, capped capture, registry cleanup) with the 8 MiB pipe
/// cap as the display cap.
pub fn command_lines(cmd: &str) -> std::io::Result<PipedInput> {
    let out = crate::core::executor::run_bounded_command(
        crate::core::executor::shell_command(cmd),
        MAX_PIPE_BYTES,
    )?;
    let mut lines: Vec<String> = out.stdout.lines().map(str::to_string).collect();
    // The executor appends its own truncation note as the final line;
    // fold it into the flag so [`pipe_targets`] renders one consistent
    // note instead of two.
    let mut truncated = false;
    if let Some(last) = lines.last()
        && last.starts_with("… [output truncated")
    {
        lines.pop();
        truncated = true;
    }
    if lines.len() > MAX_PIPE_LINES {
        lines.truncate(MAX_PIPE_LINES);
        truncated = true;
    }
    Ok(PipedInput {
        lines,
        truncated,
        total_lines: None,
    })
}

/// The truncation note appended as a final list row when the input was
/// cut; `None` when nothing was dropped.
pub fn truncation_note(input: &PipedInput) -> Option<String> {
    if !input.truncated {
        return None;
    }
    let kept = input.lines.len();
    match input.total_lines {
        Some(total) if total > kept => Some(format!(
            "… [input truncated: showing first {kept} of {total} lines]"
        )),
        _ => Some("… [input truncated]".to_string()),
    }
}

/// Build the transient list items for a one-shot launch: one row per
/// non-empty line, in pipe order, plus the truncation note when the input
/// was cut. Rows are `Target::PluginItem`s (free text, no on-disk path);
/// the one-shot session intercepts execution before any plugin dispatch
/// happens, so the synthetic `plugin_name` is never routed.
pub fn pipe_targets(input: &PipedInput) -> Vec<Target> {
    let mut targets = Vec::with_capacity(input.lines.len() + 1);
    let mut index = 0usize;
    for line in &input.lines {
        let text = line.trim_end_matches('\r');
        if text.trim().is_empty() {
            continue;
        }
        targets.push(Target::PluginItem {
            name: text.to_string(),
            subtitle: None,
            icon: None,
            plugin_id: format!("pipe-{index}"),
            plugin_name: PIPE_SOURCE.to_string(),
        });
        index += 1;
    }
    if let Some(note) = truncation_note(input) {
        targets.push(Target::PluginItem {
            name: note,
            subtitle: None,
            icon: None,
            plugin_id: "pipe-truncated".to_string(),
            plugin_name: PIPE_SOURCE.to_string(),
        });
    }
    targets
}

/// A command sent by the CLI to the running daemon over the Unix socket.
/// Wire form (one line, `\x1f`-delimited like the Rofi protocol):
/// `toggle`, `show\x1f<mode>`, `open\x1f<name>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IpcCommand {
    /// Show the launcher if hidden, hide it if visible.
    Toggle,
    /// Open a named mode (a `[modes]` filter or a plugin).
    ShowMode(String),
    /// Trigger a named script/builtin by display name.
    OpenScript(String),
}

impl IpcCommand {
    /// Encode as the one-line wire form.
    pub fn encode(&self) -> String {
        match self {
            Self::Toggle => "toggle\n".to_string(),
            Self::ShowMode(mode) => format!("show\x1f{mode}\n"),
            Self::OpenScript(name) => format!("open\x1f{name}\n"),
        }
    }

    /// Parse one wire line; `None` for malformed input.
    pub fn parse_line(line: &str) -> Option<Self> {
        let line = line.trim_end_matches(['\r', '\n']);
        let (key, value) = line.split_once('\x1f').unwrap_or((line, ""));
        match key {
            "toggle" => Some(Self::Toggle),
            "show" if !value.is_empty() => Some(Self::ShowMode(value.to_string())),
            "open" if !value.is_empty() => Some(Self::OpenScript(value.to_string())),
            _ => None,
        }
    }
}

/// Parse the daemon's reply: `ok` / `error\x1f<reason>`.
pub fn parse_ipc_reply(line: &str) -> std::io::Result<()> {
    let line = line.trim();
    let (key, value) = line.split_once('\x1f').unwrap_or((line, ""));
    match key {
        "ok" => Ok(()),
        "error" => Err(std::io::Error::other(value.to_string())),
        _ => Err(std::io::Error::other(format!("bad daemon reply: {line:?}"))),
    }
}

/// The socket path: `$XDG_RUNTIME_DIR/aerofi.sock` when the variable is
/// set to an absolute path (it is 0700 and per-session, the right home
/// for a socket), else next to the config in `~/.config/aerofi`.
pub fn ipc_socket_path() -> PathBuf {
    let runtime = std::env::var("XDG_RUNTIME_DIR")
        .ok()
        .filter(|r| !r.is_empty() && Path::new(r).is_absolute());
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    socket_path_in(runtime.as_deref(), &home)
}

/// Pure form of [`ipc_socket_path`] (testable without touching the
/// process environment).
fn socket_path_in(runtime: Option<&str>, home: &Path) -> PathBuf {
    match runtime {
        Some(dir) => PathBuf::from(dir).join("aerofi.sock"),
        None => home.join(".config").join("aerofi").join("aerofi.sock"),
    }
}

/// Remove the socket file (startup cleanup of a stale one, or at exit).
pub fn remove_ipc_socket() {
    let _ = std::fs::remove_file(ipc_socket_path());
}

/// Connect to the running daemon, if any. `None` when no socket file
/// exists or nothing is listening on it.
pub fn connect_daemon() -> Option<UnixStream> {
    let stream = UnixStream::connect(ipc_socket_path()).ok()?;
    let _ = stream.set_read_timeout(Some(IPC_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IPC_TIMEOUT));
    Some(stream)
}

/// Read at most `max_bytes` of `reader` up to (and excluding) the first
/// `\n`; `None` on immediate EOF. The byte cap keeps a hostile or wedged
/// peer from growing the buffer without bound.
pub fn read_bounded_line<R: Read>(
    mut reader: R,
    max_bytes: usize,
) -> std::io::Result<Option<String>> {
    let mut out = Vec::new();
    let mut buf = [0u8; 64];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            return Ok(if out.is_empty() {
                None
            } else {
                Some(String::from_utf8_lossy(&out).into_owned())
            });
        }
        let end = buf[..n].iter().position(|&b| b == b'\n').unwrap_or(n);
        out.extend_from_slice(&buf[..end]);
        if end < n || out.len() >= max_bytes {
            return Ok(Some(String::from_utf8_lossy(&out).into_owned()));
        }
    }
}

/// Send a command to the daemon and wait for its one-line reply.
/// `Ok(())` is an `ok` reply; `Err` carries the daemon's reason or an
/// I/O failure.
pub fn send_command(stream: &mut UnixStream, cmd: &IpcCommand) -> std::io::Result<()> {
    stream.write_all(cmd.encode().as_bytes())?;
    stream.flush()?;
    let Some(line) = read_bounded_line(stream, MAX_IPC_LINE)? else {
        return Err(std::io::Error::other(
            "daemon closed the connection without a reply",
        ));
    };
    parse_ipc_reply(&line)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_string).collect()
    }

    // ---------- parse ----------

    #[test]
    fn parse_no_args_is_gui_on_tty_and_oneshot_on_pipe() {
        assert_eq!(parse(&[], true), Ok(CliCommand::StartGui));
        assert_eq!(parse(&[], false), Ok(CliCommand::OneshotStdin));
    }

    #[test]
    fn parse_start_flag() {
        assert_eq!(parse(&args("-s"), true), Ok(CliCommand::StartGui));
        assert!(parse(&args("-s extra"), true).is_err());
    }

    #[test]
    fn parse_help_and_version() {
        assert_eq!(parse(&args("-h"), true), Ok(CliCommand::Help));
        assert_eq!(parse(&args("--help"), true), Ok(CliCommand::Help));
        assert_eq!(parse(&args("-V"), true), Ok(CliCommand::Version));
        assert_eq!(parse(&args("--version"), true), Ok(CliCommand::Version));
    }

    #[test]
    fn parse_oneshot_command() {
        // A multi-word command arrives as a single argument (the shell
        // passes it quoted).
        assert_eq!(
            parse(
                &["-e".to_string(), "aerospace list-windows".to_string()],
                true
            ),
            Ok(CliCommand::OneshotCommand(
                "aerospace list-windows".to_string()
            ))
        );
        assert_eq!(
            parse(&["-e".to_string(), "sh -c 'ls'".to_string()], true),
            Ok(CliCommand::OneshotCommand("sh -c 'ls'".to_string()))
        );
        assert!(parse(&args("-e"), true).is_err());
        assert!(parse(&args("-e ls extra"), true).is_err());
    }

    #[test]
    fn parse_show_mode() {
        assert_eq!(
            parse(&args("-show scripts"), true),
            Ok(CliCommand::ShowMode("scripts".to_string()))
        );
        assert!(parse(&args("-show"), true).is_err());
        assert!(parse(&args("-show a b"), true).is_err());
    }

    #[test]
    fn parse_open_script_by_name() {
        assert_eq!(
            parse(&["power-menu".to_string()], true),
            Ok(CliCommand::OpenScript("power-menu".to_string()))
        );
        // A single argument may contain spaces (a target's display name).
        assert_eq!(
            parse(&["Reload Configuration".to_string()], true),
            Ok(CliCommand::OpenScript("Reload Configuration".to_string()))
        );
        assert!(parse(&args("a b"), true).is_err());
    }

    #[test]
    fn parse_run_subcommand() {
        assert_eq!(
            parse(&args("run /tmp/x.sh pipe"), true),
            Ok(CliCommand::Run {
                path: "/tmp/x.sh".to_string(),
                mode: "pipe".to_string(),
            })
        );
        assert!(parse(&args("run"), true).is_err());
        assert!(parse(&args("run /tmp/x.sh"), true).is_err());
        assert!(parse(&args("run /tmp/x.sh pipe extra"), true).is_err());
    }

    #[test]
    fn parse_unknown_flag_is_an_error() {
        assert!(parse(&args("-x"), true).is_err());
        assert!(parse(&args("--nope"), true).is_err());
    }

    // ---------- exit codes ----------

    #[test]
    fn exit_codes_follow_rofi_convention() {
        assert_eq!(rofi_exit_code(Outcome::Selected), 0);
        assert_eq!(rofi_exit_code(Outcome::Cancelled), 1);
        assert_eq!(rofi_exit_code(Outcome::Error), 2);
    }

    // ---------- bounded line reading ----------

    #[test]
    fn bounded_lines_small_input_is_verbatim() {
        let input = read_bounded_lines("a\nb\nc\n".as_bytes()).unwrap();
        assert_eq!(
            input,
            PipedInput {
                lines: vec!["a".to_string(), "b".to_string(), "c".to_string()],
                truncated: false,
                total_lines: Some(3),
            }
        );
    }

    #[test]
    fn bounded_lines_counts_trailing_line_without_newline() {
        let input = read_bounded_lines("a\nb".as_bytes()).unwrap();
        assert_eq!(input.lines, vec!["a".to_string(), "b".to_string()]);
        assert_eq!(input.total_lines, Some(2));
        assert!(!input.truncated);
    }

    #[test]
    fn bounded_lines_empty_input() {
        let input = read_bounded_lines("".as_bytes()).unwrap();
        assert!(input.lines.is_empty());
        assert_eq!(input.total_lines, Some(0));
        assert!(!input.truncated);
    }

    #[test]
    fn bounded_lines_caps_line_count() {
        let data: String = (0..(MAX_PIPE_LINES + 500))
            .map(|i| format!("line-{i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let input = read_bounded_lines(data.as_bytes()).unwrap();
        assert_eq!(input.lines.len(), MAX_PIPE_LINES);
        assert!(input.truncated);
        assert_eq!(input.total_lines, Some(MAX_PIPE_LINES + 500));
        assert_eq!(input.lines[0], "line-0");
        assert_eq!(
            input.lines[MAX_PIPE_LINES - 1],
            format!("line-{}", MAX_PIPE_LINES - 1)
        );
    }

    #[test]
    fn bounded_lines_caps_byte_count_and_keeps_head() {
        // 9 MiB of short lines: the 8 MiB byte cap hits, the head is kept
        // verbatim, and the line count keeps running past the cap.
        let line = "x".repeat(999); // 1000 bytes with the newline
        let mut data = String::new();
        for _ in 0..9000 {
            data.push_str(&line);
            data.push('\n');
        }
        let input = read_bounded_lines(data.as_bytes()).unwrap();
        assert!(input.truncated);
        assert_eq!(input.total_lines, Some(9000));
        // The line cap (10k) did not bite; the byte cap did.
        assert!(input.lines.len() < 9000);
        let joined: String = input.lines.join("\n");
        assert!(
            data.starts_with(&joined),
            "the kept head must be a verbatim prefix of the input"
        );
    }

    #[test]
    fn bounded_lines_caps_a_single_huge_line() {
        // One 20 MiB "line" without a newline: bounded to the byte cap,
        // counted as one line.
        let data = vec![b'a'; 20 * 1024 * 1024];
        let input = read_bounded_lines(data.as_slice()).unwrap();
        assert!(input.truncated);
        assert_eq!(input.total_lines, Some(1));
        assert_eq!(input.lines.len(), 1);
        assert_eq!(input.lines[0].len(), MAX_PIPE_BYTES);
    }

    #[test]
    fn truncation_note_reports_kept_and_total() {
        let input = PipedInput {
            lines: vec!["a".to_string()],
            truncated: true,
            total_lines: Some(42),
        };
        assert_eq!(
            truncation_note(&input),
            Some("… [input truncated: showing first 1 of 42 lines]".to_string())
        );
        // No total (the -e path): a plain note.
        let input = PipedInput {
            lines: vec![],
            truncated: true,
            total_lines: None,
        };
        assert_eq!(
            truncation_note(&input),
            Some("… [input truncated]".to_string())
        );
        // Nothing cut: no note.
        let input = PipedInput::default();
        assert_eq!(truncation_note(&input), None);
    }

    // ---------- pipe targets ----------

    #[test]
    fn pipe_targets_maps_lines_in_order_and_skips_blanks() {
        let input = PipedInput {
            lines: vec!["a".into(), "".into(), "  ".into(), "b".into(), "c\r".into()],
            truncated: false,
            total_lines: Some(5),
        };
        let targets = pipe_targets(&input);
        assert_eq!(targets.len(), 3);
        let names: Vec<&str> = targets.iter().map(Target::name).collect();
        assert_eq!(names, vec!["a", "b", "c"]);
        for (i, t) in targets.iter().enumerate() {
            let Target::PluginItem {
                plugin_id,
                plugin_name,
                ..
            } = t
            else {
                panic!("expected PluginItem, got {t:?}");
            };
            assert_eq!(plugin_id, &format!("pipe-{i}"));
            assert_eq!(plugin_name, PIPE_SOURCE);
        }
    }

    #[test]
    fn pipe_targets_appends_truncation_note() {
        let input = PipedInput {
            lines: vec!["a".into(), "b".into()],
            truncated: true,
            total_lines: Some(10),
        };
        let targets = pipe_targets(&input);
        assert_eq!(targets.len(), 3);
        assert!(targets[2].name().contains("[input truncated"));
    }

    // ---------- ipc protocol ----------

    #[test]
    fn ipc_roundtrip() {
        for cmd in [
            IpcCommand::Toggle,
            IpcCommand::ShowMode("scripts".to_string()),
            IpcCommand::OpenScript("Power Menu".to_string()),
        ] {
            let line: String = cmd.encode().chars().filter(|&c| c != '\n').collect();
            assert_eq!(IpcCommand::parse_line(&line).as_ref(), Some(&cmd));
        }
    }

    #[test]
    fn ipc_parse_rejects_malformed_lines() {
        assert_eq!(IpcCommand::parse_line(""), None);
        assert_eq!(IpcCommand::parse_line("nonsense"), None);
        assert_eq!(IpcCommand::parse_line("show\x1f"), None);
        assert_eq!(IpcCommand::parse_line("open"), None);
        assert_eq!(
            IpcCommand::parse_line("toggle\r\n"),
            Some(IpcCommand::Toggle)
        );
    }

    #[test]
    fn ipc_reply_parsing() {
        assert!(parse_ipc_reply("ok\n").is_ok());
        let err = parse_ipc_reply("error\x1funknown target \"x\"").unwrap_err();
        assert_eq!(err.to_string(), "unknown target \"x\"");
        assert!(parse_ipc_reply("bogus").is_err());
    }

    #[test]
    fn bounded_line_stops_at_newline_or_cap() {
        let line = read_bounded_line(&b"hello\nworld"[..], 1024)
            .unwrap()
            .unwrap();
        assert_eq!(line, "hello");
        // No newline: the cap bounds the read.
        let data = vec![b'x'; 300];
        let line = read_bounded_line(data.as_slice(), 64).unwrap().unwrap();
        assert_eq!(line.len(), 64);
        // Immediate EOF: None.
        assert_eq!(read_bounded_line(&b""[..], 1024).unwrap(), None);
        // Data at EOF without a newline is still returned.
        let line = read_bounded_line(&b"abc"[..], 1024).unwrap().unwrap();
        assert_eq!(line, "abc");
    }

    // ---------- socket path ----------

    #[test]
    fn socket_path_prefers_xdg_runtime_dir() {
        let p = socket_path_in(Some("/run/user/1000"), Path::new("/home/u"));
        assert_eq!(p, PathBuf::from("/run/user/1000/aerofi.sock"));
    }

    #[test]
    fn socket_path_falls_back_to_config_dir() {
        let p = socket_path_in(None, Path::new("/home/u"));
        assert_eq!(p, PathBuf::from("/home/u/.config/aerofi/aerofi.sock"));
    }
}
