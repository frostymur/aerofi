//! The unified launcher element: an application, a shell script, or a
//! built-in action.
//!
//! [`Target`] is the single type the scanner produces, the search ranks and
//! the UI renders. Script metadata (`@raycast.*` comment tags) is extracted
//! in [`Target::script_from_file`].
//!
//! Supported Raycast annotations:
//! - `# @raycast.schemaVersion <version>` -> schema version (e.g. 1)
//! - `# @raycast.title <name>` -> display name
//! - `# @raycast.mode <mode>`  -> `silent` | `fullOutput` | `compact` | `inline` | `pipe` | `rofi`
//! - `# @raycast.packageName <pkg>` -> script package/group name
//! - `# @raycast.icon <icon>`  -> emoji or icon path/identifier
//! - `# @raycast.refreshTime <time>` -> refresh interval (e.g. `1h`, `5m`)
//! - `# @raycast.needsConfirmation <bool>` -> confirmation before execution
//! - `# @raycast.argument1..3 <json/text>` -> typed positional input arguments
//! - `# @raycast.description <desc>` -> documentation description
//! - `# @raycast.author <author>` -> author name
//! - `# @raycast.authorURL <url>` -> author website/URL

use crate::core::config::ActionSetConfig;
use String;
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A runtime source filter: a bitmask over [`Target`] variants used to
/// restrict the search list to a subset of sources (a `[modes]` entry
/// resolves to one). A plain `u8` keeps it `Copy` and allocation-free —
/// the search hot path checks it with a single comparison per target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceMask(u8);

impl SourceMask {
    pub const APPS: Self = Self(1 << 0);
    pub const SCRIPTS: Self = Self(1 << 1);
    pub const BUILTINS: Self = Self(1 << 2);
    /// Every source; equivalent to no filter.
    pub const ALL: Self = Self(0x7);

    /// Resolve a single source name from a `[modes]` filter list.
    /// Unknown names yield `None` so callers can warn and skip them.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "apps" => Some(Self::APPS),
            "scripts" => Some(Self::SCRIPTS),
            "builtins" => Some(Self::BUILTINS),
            "all" => Some(Self::ALL),
            _ => None,
        }
    }

    /// Union of two masks (`a | b`).
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Whether `target` belongs to one of the masked sources.
    pub fn contains(self, target: &Target) -> bool {
        let bit = match target {
            Target::App { .. } => Self::APPS,
            Target::Script { .. } => Self::SCRIPTS,
            Target::Builtin { .. } => Self::BUILTINS,
            // Dynamic rows (pipe-in) are not an indexed source; a mode
            // filter never matches them.
            Target::DynamicItem { .. } => return false,
        };
        self.0 & bit.0 != 0
    }
}
/// Output mode of a script (from `@raycast.mode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScriptMode {
    Silent,
    FullOutput,
    Compact,
    Inline,
    Pipe,
    Rofi,
}

impl ScriptMode {
    /// Canonical string form, as it appears in the annotation.
    #[allow(dead_code)]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Silent => "silent",
            Self::FullOutput => "fullOutput",
            Self::Compact => "compact",
            Self::Inline => "inline",
            Self::Pipe => "pipe",
            Self::Rofi => "rofi",
        }
    }

    /// Parse a mode value. Unknown or missing values default to `FullOutput`.
    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "silent" => Self::Silent,
            "compact" => Self::Compact,
            "inline" => Self::Inline,
            "pipe" => Self::Pipe,
            "rofi" => Self::Rofi,
            _ => Self::FullOutput,
        }
    }
}

/// Option inside a dropdown argument in `@raycast.argument*`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptArgumentOption {
    pub title: String,
    pub value: String,
}

/// Typed user input argument parsed from `@raycast.argument1`, `@raycast.argument2`, `@raycast.argument3`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptArgument {
    /// Input type: "text", "password", or "dropdown".
    #[serde(rename = "type", default)]
    pub arg_type: Option<String>,
    /// Placeholder text displayed in the input field.
    #[serde(default)]
    pub placeholder: Option<String>,
    /// Whether the argument is optional.
    #[serde(default)]
    pub optional: Option<bool>,
    /// Whether the argument should be percent-encoded when passed to the script.
    #[serde(rename = "percentEncoded", default)]
    pub percent_encoded: Option<bool>,
    /// Dropdown choices if `arg_type` is "dropdown".
    #[serde(default)]
    pub data: Option<Vec<ScriptArgumentOption>>,
}

impl ScriptArgument {
    /// Parse a JSON object or fallback to a plain placeholder string.
    pub fn parse(value: &str) -> Self {
        let trimmed = value.trim();
        if trimmed.starts_with('{')
            && trimmed.ends_with('}')
            && let Ok(arg) = serde_json::from_str::<ScriptArgument>(trimmed)
        {
            return arg;
        }
        // Fallback: treat raw string as a text argument with the string as placeholder
        Self {
            arg_type: Some("text".to_string()),
            placeholder: Some(trimmed.to_string()),
            optional: None,
            percent_encoded: None,
            data: None,
        }
    }
}

/// Complete parsed Raycast Script Command metadata (`# @raycast.*`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RaycastMetadata {
    /// Schema version (from `@raycast.schemaVersion`, must be 1).
    pub schema_version: Option<u32>,
    /// Display title (from `@raycast.title`).
    pub title: Option<String>,
    /// Execution output mode (from `@raycast.mode`).
    pub mode: Option<ScriptMode>,
    /// Package or group name (from `@raycast.packageName`).
    pub package_name: Option<String>,
    /// Icon name, emoji, or path (from `@raycast.icon`).
    pub icon: Option<String>,
    /// Automatic update interval (from `@raycast.refreshTime`, e.g. "1h", "5m").
    pub refresh_time: Option<String>,
    /// Whether to prompt before running (from `@raycast.needsConfirmation`).
    pub needs_confirmation: Option<bool>,
    /// Positional argument 1 (from `@raycast.argument1`).
    pub argument1: Option<ScriptArgument>,
    /// Positional argument 2 (from `@raycast.argument2`).
    pub argument2: Option<ScriptArgument>,
    /// Positional argument 3 (from `@raycast.argument3`).
    pub argument3: Option<ScriptArgument>,
    /// Documentation description (from `@raycast.description`).
    pub description: Option<String>,
    /// Author name (from `@raycast.author`).
    pub author: Option<String>,
    /// Author URL / website (from `@raycast.authorURL`).
    pub author_url: Option<String>,
}

/// Built-in launcher actions: list entries with no on-disk target behind
/// them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltinAction {
    /// Re-read `config.toml` and rescan the target list.
    ReloadConfig,
}

/// aerofi-specific script metatags parsed from `# @aerofi.*` annotations.
/// Committed when the script is executed; stay active until the launcher
/// is hidden. Selecting the script never applies them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScriptMetatags {
    /// Hide the search input bar and disable character input (`# @aerofi.show_search false`).
    /// When false the bar is removed from the view and typing (including
    /// backspace) no longer filters the row list.
    pub show_search: Option<bool>,
    /// Override the number of list columns (`# @aerofi.columns N`).
    pub columns: Option<usize>,
    /// Mode name for theme overrides (`# @aerofi.preset emoji`).
    pub layout: Option<String>,
    /// Type-to-route prefix (`# @aerofi.prefix f`): typing the prefix
    /// followed by a space in the main box routes into the script's rofi
    /// session, with the text after the prefix as the initial query.
    /// Read during search; never committed on execute (unlike the UI tags).
    pub prefix: Option<String>,
}

/// A single launchable element: an application bundle, a shell script, or
/// a built-in action.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    /// An application bundle (`.app`).
    App {
        /// Display name (the bundle directory name without the `.app` suffix).
        name: String,
        /// Path to the `.app` bundle on disk.
        path: Arc<Path>,
        /// Path to the cached icon file (TIFF), if extracted.
        icon_path: Option<Arc<Path>>,
    },
    /// A shell script plus its parsed `@raycast.*` and `@aerofi.*` metadata.
    Script {
        /// Display name (from `@raycast.title`, falling back to the file stem).
        name: String,
        /// Path to the script on disk.
        path: Arc<Path>,
        /// Output mode (from `@raycast.mode`, defaulting to `FullOutput`).
        mode: ScriptMode,
        /// Icon (emoji or identifier) from `@raycast.icon`, if present.
        icon: Option<String>,
        /// Pre-resolved path to the icon image (only when `icon` is an image
        /// path). Computed once at parse time so per-frame rendering never
        /// re-runs tilde/dir resolution. `None` for emoji/text icons.
        icon_image_path: Option<Arc<Path>>,
        /// Parsed Raycast metadata tags.
        metadata: Arc<RaycastMetadata>,
        /// aerofi metatags (`@aerofi.*`), if present.
        metatags: ScriptMetatags,
        /// Cached output for `inline` mode scripts (displayed as subtitle in the list).
        /// `None` means the script hasn't run yet or isn't inline mode.
        inline_output: Option<String>,
    },
    /// A built-in action (e.g. reloading the configuration).
    Builtin {
        /// Display name.
        name: String,
        /// The action to run.
        action: BuiltinAction,
        /// Optional icon (e.g. emoji or symbol).
        icon: Option<String>,
    },
    /// A row provided dynamically at runtime rather than from the indexed
    /// scan: today, a one-shot pipe-in line (CLI `-e` / piped stdin).
    DynamicItem {
        /// Display name — for pipe-in rows, also the text printed on select.
        name: String,
        /// Secondary descriptive text (row subtitle).
        subtitle: Option<String>,
        /// Optional icon (emoji, glyph, or image path).
        icon: Option<String>,
        /// Stable identifier (history/frecency key, diagnostics).
        id: String,
    },
}

/// One row of a target's action menu (Cmd+K).
#[derive(Debug, Clone, PartialEq)]
pub struct ActionSpec {
    /// Menu row label.
    pub label: String,
    /// Single glyph for the row (emoji/symbol), matching how rows show icons.
    pub icon: char,
    /// What executing the row does.
    pub kind: ActionKind,
}

/// The effect of executing an action-menu row.
#[derive(Debug, Clone, PartialEq)]
pub enum ActionKind {
    /// `open -R <target path>` — select the item in Finder.
    RevealInFinder,
    /// Copy the target's full path to the clipboard.
    CopyPath,
    /// Smart-launch a new window (apps only; the `make new window`
    /// AppleScript path with the `open -n` fallback).
    NewWindow,
    /// A user-configured shell command, fully template-substituted.
    Custom(String),
}

impl Target {
    /// The action menu offered for this target (Cmd+K), resolved against
    /// `[actions]` config: built-ins in a fixed order (disabled ones
    /// dropped), then custom entries in file order. App and script rows
    /// get built-ins; built-in and dynamic rows get an empty menu.
    pub fn actions(&self, config: &crate::core::config::AppConfig) -> Vec<ActionSpec> {
        let (name, path) = match self {
            Self::App { name, path, .. } => (name.clone(), path.to_string_lossy().into_owned()),
            Self::Script { name, path, .. } => (name.clone(), path.to_string_lossy().into_owned()),
            Self::Builtin { .. } | Self::DynamicItem { .. } => return Vec::new(),
        };
        let set: ActionSetConfig = match self {
            Self::App { .. } => config
                .actions
                .as_ref()
                .and_then(|a| a.apps.as_ref())
                .cloned()
                .unwrap_or_default(),
            _ => config
                .actions
                .as_ref()
                .and_then(|a| a.scripts.as_ref())
                .cloned()
                .unwrap_or_default(),
        };
        let mut out = Vec::new();
        if set.reveal {
            out.push(ActionSpec {
                label: "Reveal in Finder".to_string(),
                icon: '\u{1F4C2}',
                kind: ActionKind::RevealInFinder,
            });
        }
        if set.copy_path {
            out.push(ActionSpec {
                label: "Copy Path".to_string(),
                icon: '\u{1F4CB}',
                kind: ActionKind::CopyPath,
            });
        }
        if set.new_window {
            out.push(ActionSpec {
                label: "New Window".to_string(),
                icon: '\u{2795}',
                kind: ActionKind::NewWindow,
            });
        }
        for c in &set.custom {
            let command = c.command.replace("{path}", &path).replace("{name}", &name);
            out.push(ActionSpec {
                label: c.label.clone(),
                icon: '\u{2699}',
                kind: ActionKind::Custom(command),
            });
        }
        out
    }
}

impl Target {
    /// The built-in "Reload Configuration" target.
    pub fn reload_config() -> Self {
        Self::Builtin {
            name: "Reload Configuration".to_string(),
            action: BuiltinAction::ReloadConfig,
            icon: None,
        }
    }

    /// Display name.
    pub fn name(&self) -> &str {
        match self {
            Self::App { name, .. }
            | Self::Script { name, .. }
            | Self::Builtin { name, .. }
            | Self::DynamicItem { name, .. } => name.as_str(),
        }
    }

    /// Stable identifier for history/frecency: the path on disk, or the
    /// display name for built-in actions.
    pub fn identifier(&self) -> &str {
        match self {
            Self::App { path, .. } | Self::Script { path, .. } => path.to_str().unwrap_or(""),
            Self::Builtin { name, .. } => name.as_str(),
            Self::DynamicItem { id, .. } => id.as_ref(),
        }
    }

    /// The on-disk path of this target (apps: the .app bundle, scripts:
    /// the script file). Built-in and dynamic rows have none.
    pub fn path(&self) -> Option<&Path> {
        match self {
            Self::App { path, .. } | Self::Script { path, .. } => Some(path),
            Self::Builtin { .. } | Self::DynamicItem { .. } => None,
        }
    }

    /// Text icon (emoji or identifier) for scripts and built-ins; `None` for apps
    /// (they use a raster icon via [`icon_path`]).
    pub fn icon(&self) -> Option<&str> {
        match self {
            Self::Script { icon, .. } => icon.as_deref(),
            Self::Builtin { icon, .. } => icon.as_deref(),
            Self::DynamicItem { icon, .. } => icon.as_deref(),
            Self::App { .. } => None,
        }
    }

    /// Path to the cached icon file for application bundles.
    /// Returns `None` for scripts and built-in actions.
    pub fn icon_path(&self) -> Option<&Path> {
        match self {
            Self::App { icon_path, .. } => icon_path.as_deref(),
            Self::Script { .. } | Self::Builtin { .. } | Self::DynamicItem { .. } => None,
        }
    }

    /// Pre-resolved path to a script's image icon (from `@raycast.icon`),
    /// or `None` when the icon is an emoji/text glyph (or not a script).
    pub fn icon_image_path(&self) -> Option<&Path> {
        match self {
            Self::Script {
                icon_image_path, ..
            } => icon_image_path.as_deref(),
            _ => None,
        }
    }

    /// aerofi metatags for scripts. Returns `None` for apps and built-ins.
    pub fn metatags(&self) -> Option<&ScriptMetatags> {
        match self {
            Self::Script { metatags, .. } => Some(metatags),
            Self::App { .. } | Self::Builtin { .. } | Self::DynamicItem { .. } => None,
        }
    }

    /// Cached inline output for scripts with `mode = inline`.
    pub fn inline_output(&self) -> Option<&str> {
        match self {
            Self::Script { inline_output, .. } => inline_output.as_deref(),
            _ => None,
        }
    }

    /// Set the cached inline output. Only meaningful for `mode = inline` scripts.
    pub fn set_inline_output(&mut self, output: Option<String>) {
        if let Self::Script { inline_output, .. } = self {
            *inline_output = output;
        }
    }

    /// The `refreshTime` string from metadata (e.g. "5m", "1h").
    pub fn refresh_time(&self) -> Option<&str> {
        match self {
            Self::Script { metadata, .. } => metadata.refresh_time.as_deref(),
            _ => None,
        }
    }

    /// The `packageName` string from metadata, displayed as subtitle.
    pub fn package_name(&self) -> Option<&str> {
        match self {
            Self::Script { metadata, .. } => metadata.package_name.as_deref(),
            Self::DynamicItem { subtitle, .. } => subtitle.as_deref(),
            _ => None,
        }
    }

    /// Whether the script requires confirmation before running.
    pub fn needs_confirmation(&self) -> bool {
        match self {
            Self::Script { metadata, .. } => metadata.needs_confirmation.unwrap_or(false),
            _ => false,
        }
    }

    /// Extract all defined arguments from the script.
    pub fn arguments(&self) -> Vec<&ScriptArgument> {
        match self {
            Self::Script { metadata, .. } => {
                let mut args = Vec::new();
                if let Some(a1) = &metadata.argument1 {
                    args.push(a1);
                }
                if let Some(a2) = &metadata.argument2 {
                    args.push(a2);
                }
                if let Some(a3) = &metadata.argument3 {
                    args.push(a3);
                }
                args
            }
            _ => Vec::new(),
        }
    }

    /// Category label for the right-side row badge: "Script", "Application",
    /// "Aerofi", or "Dynamic".
    pub fn category_label(&self) -> &'static str {
        match self {
            Self::Script { .. } => "Script",
            Self::App { .. } => "Application",
            Self::Builtin { .. } => "Aerofi",
            Self::DynamicItem { .. } => "Dynamic",
        }
    }

    /// Parse a single script file into a `Target::Script`.
    pub fn script_from_file(path: &Path) -> Option<Self> {
        let file_stem = path.file_stem()?.to_string_lossy().into_owned();
        let content = read_header(path)?;

        let mut metadata = RaycastMetadata::default();
        let mut metatags = ScriptMetatags::default();

        // Annotations live in the comment lines at the beginning of the script.
        for line in content.lines().take(50) {
            let trimmed = line.trim();
            // Skip shebang, empty lines, or multi-line comment boundaries
            if trimmed.is_empty()
                || trimmed.starts_with("#!")
                || trimmed == "\"\"\""
                || trimmed == "'''"
                || trimmed == "/*"
                || trimmed == "*/"
            {
                continue;
            }
            // Keep only comment lines (`#`, `//`, or `--`).
            let rest = if let Some(r) = trimmed.strip_prefix('#') {
                r
            } else if let Some(r) = trimmed.strip_prefix("//") {
                r
            } else if let Some(r) = trimmed.strip_prefix("--") {
                r
            } else {
                // If we encounter actual code, stop scanning annotations
                break;
            };
            let comment = rest.trim_start();

            // Support both `@aerofi.` and `@raycast.` annotation prefixes interchangeably.
            let annotation_opt = comment
                .strip_prefix("@aerofi.")
                .map(|a| (a, true))
                .or_else(|| comment.strip_prefix("@raycast.").map(|a| (a, false)));

            if let Some((annotation, is_aerofi)) = annotation_opt {
                let Some((field, value)) = annotation.split_once(|c: char| c.is_whitespace())
                else {
                    continue;
                };
                let value = value.trim();
                if value.is_empty() {
                    continue;
                }
                match field.trim() {
                    // aerofi-specific metatags
                    "show_search" if is_aerofi || metatags.show_search.is_none() => {
                        metatags.show_search = Some(value != "false");
                    }
                    "columns" if is_aerofi || metatags.columns.is_none() => {
                        if let Ok(n) = value.parse::<usize>() {
                            metatags.columns = Some(n);
                        }
                    }
                    "preset" if is_aerofi || metatags.layout.is_none() => {
                        metatags.layout = Some(value.to_string());
                    }
                    // aerofi-only routing prefix (type-to-route into a rofi
                    // session); no @raycast.* equivalent.
                    "prefix" if is_aerofi => {
                        metatags.prefix = Some(value.to_string());
                    }
                    // Metadata annotations (supported via @aerofi.* and @raycast.*)
                    "schemaVersion" if is_aerofi || metadata.schema_version.is_none() => {
                        metadata.schema_version = value.parse::<u32>().ok();
                    }
                    "title" if is_aerofi || metadata.title.is_none() => {
                        metadata.title = Some(value.to_string());
                    }
                    "mode" if is_aerofi || metadata.mode.is_none() => {
                        metadata.mode = Some(ScriptMode::parse(value));
                    }
                    "packageName" if is_aerofi || metadata.package_name.is_none() => {
                        metadata.package_name = Some(value.to_string());
                    }
                    "icon" if is_aerofi || metadata.icon.is_none() => {
                        metadata.icon = Some(value.to_string());
                    }
                    "refreshTime" if is_aerofi || metadata.refresh_time.is_none() => {
                        metadata.refresh_time = Some(value.to_string());
                    }
                    "needsConfirmation" if is_aerofi || metadata.needs_confirmation.is_none() => {
                        metadata.needs_confirmation = Some(value.eq_ignore_ascii_case("true"));
                    }
                    "argument1" if is_aerofi || metadata.argument1.is_none() => {
                        metadata.argument1 = Some(ScriptArgument::parse(value));
                    }
                    "argument2" if is_aerofi || metadata.argument2.is_none() => {
                        metadata.argument2 = Some(ScriptArgument::parse(value));
                    }
                    "argument3" if is_aerofi || metadata.argument3.is_none() => {
                        metadata.argument3 = Some(ScriptArgument::parse(value));
                    }
                    "description" if is_aerofi || metadata.description.is_none() => {
                        metadata.description = Some(value.to_string());
                    }
                    "author" if is_aerofi || metadata.author.is_none() => {
                        metadata.author = Some(value.to_string());
                    }
                    "authorURL" if is_aerofi || metadata.author_url.is_none() => {
                        metadata.author_url = Some(value.to_string());
                    }
                    _ => {}
                }
            }
        }

        let name = metadata
            .title
            .clone()
            .unwrap_or_else(|| file_stem.to_string());
        let mode = metadata.mode.unwrap_or(ScriptMode::FullOutput);
        let icon = metadata.icon.clone();
        let icon_image_path = Self::resolve_icon_image(icon.as_deref(), path);

        Some(Self::Script {
            name,
            mode,
            icon,
            icon_image_path,
            path: Arc::from(path),
            metadata: Arc::new(metadata),
            metatags,
            inline_output: None,
        })
    }

    /// If `icon` is a local image path, resolve it to an absolute path once
    /// (expanding a leading `~` and joining bare relative paths onto the
    /// script's directory) and downscale it to a bounded thumbnail so the
    /// renderer never decodes the original (potentially huge) file.
    /// Returns `None` for emoji/glyph icons so callers fall back to text
    /// rendering.
    fn resolve_icon_image(icon: Option<&str>, script_path: &Path) -> Option<Arc<Path>> {
        let icon = icon?;
        if !Self::looks_like_image(icon) {
            return None;
        }
        let resolved = if icon.starts_with('~') || icon.starts_with('/') {
            Self::expand_home(icon)
        } else {
            script_path
                .parent()
                .map(|d| d.join(icon))
                .unwrap_or_else(|| Path::new(icon).to_path_buf())
        };
        let path = crate::sys::icons::thumbnail_for(&resolved).unwrap_or(resolved);
        Some(Arc::from(path))
    }

    /// Whether a string looks like a local image file path (same rules the
    /// UI uses to decide between an icon image and a text glyph).
    fn looks_like_image(s: &str) -> bool {
        s.starts_with('/')
            || s.starts_with("./")
            || s.ends_with(".png")
            || s.ends_with(".jpg")
            || s.ends_with(".jpeg")
            || s.ends_with(".webp")
            || s.ends_with(".tiff")
    }

    /// Expand a leading `~` to the user's home directory.
    fn expand_home(p: &str) -> PathBuf {
        if let Some(rest) = p.strip_prefix('~')
            && let Some(home) = dirs::home_dir()
        {
            return home.join(rest);
        }
        Path::new(p).to_path_buf()
    }
}

/// Maximum bytes read from a script for header parsing. Annotations are
/// limited to the first 50 comment lines, so 32 KiB covers them with wide
/// margin; scripts longer than this only cost a fixed 32 KiB read instead
/// of their full size when indexed.
const HEADER_READ_LIMIT: usize = 32 * 1024;

/// Read the first [`HEADER_READ_LIMIT`] bytes of `path` as a string for
/// header parsing, instead of the whole file. Returns `None` for an
/// unreadable file or non-UTF-8 content (matching `read_to_string`'s
/// failure mode). If the read hits the limit mid-line, the trailing
/// partial line is dropped so an annotation is never parsed half-way.
fn read_header(path: &Path) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut buf = vec![0u8; HEADER_READ_LIMIT];
    let n = file.read(&mut buf).ok()?;
    buf.truncate(n);
    if n == HEADER_READ_LIMIT && !buf.ends_with(b"\n") {
        let pos = buf.iter().rposition(|&b| b == b'\n')?;
        buf.truncate(pos);
    }
    String::from_utf8(buf).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::path::PathBuf;

    #[test]
    fn parses_all_raycast_tags() {
        let dir = std::env::temp_dir();
        let file_path = dir.join(format!("test_raycast_{}.sh", std::process::id()));
        let mut file = std::fs::File::create(&file_path).unwrap();
        writeln!(
            file,
            r#"#!/bin/bash

# Required parameters:
# @raycast.schemaVersion 1
# @raycast.title GitHub Repository Stars
# @raycast.mode compact

# Optional parameters:
# @raycast.packageName Developer Utilities
# @raycast.icon ⭐️
# iconDark is intentionally kept: unrecognized tags must be ignored gracefully
# @raycast.iconDark 🌟
# @raycast.refreshTime 5m
# @raycast.needsConfirmation true
# @raycast.argument1 {{ "type": "text", "placeholder": "owner/repo", "optional": false, "percentEncoded": true }}
# @raycast.argument2 {{ "type": "dropdown", "placeholder": "Branch", "data": [{{"title": "Main", "value": "main"}}, {{"title": "Dev", "value": "dev"}}] }}
# @raycast.argument3 plain_argument_placeholder

# Documentation:
# @raycast.description Show GitHub star count for a repository
# @raycast.author Timur Iskakov
# @raycast.authorURL https://github.com/frostymur

# @aerofi.show_search false
# @aerofi.columns 3
# @aerofi.preset list

echo "Running script..."
"#
        )
        .unwrap();

        let target = Target::script_from_file(&file_path).expect("Failed to parse script");
        let Target::Script {
            name,
            mode,
            icon,
            metadata,
            metatags,
            ..
        } = target
        else {
            panic!("Expected Target::Script");
        };

        assert_eq!(name.as_str(), "GitHub Repository Stars");
        assert_eq!(mode, ScriptMode::Compact);
        assert_eq!(icon.as_deref(), Some("⭐️"));

        assert_eq!(metadata.schema_version, Some(1));
        assert_eq!(metadata.title.as_deref(), Some("GitHub Repository Stars"));
        assert_eq!(metadata.mode, Some(ScriptMode::Compact));
        assert_eq!(
            metadata.package_name.as_deref(),
            Some("Developer Utilities")
        );
        assert_eq!(metadata.icon.as_deref(), Some("⭐️"));
        assert_eq!(metadata.refresh_time.as_deref(), Some("5m"));
        assert_eq!(metadata.needs_confirmation, Some(true));

        // Argument 1
        let arg1 = metadata.argument1.as_ref().expect("arg1 missing");
        assert_eq!(arg1.arg_type.as_deref(), Some("text"));
        assert_eq!(arg1.placeholder.as_deref(), Some("owner/repo"));
        assert_eq!(arg1.optional, Some(false));
        assert_eq!(arg1.percent_encoded, Some(true));

        // Argument 2
        let arg2 = metadata.argument2.as_ref().expect("arg2 missing");
        assert_eq!(arg2.arg_type.as_deref(), Some("dropdown"));
        assert_eq!(arg2.placeholder.as_deref(), Some("Branch"));
        let data = arg2.data.as_ref().expect("arg2 dropdown data missing");
        assert_eq!(data.len(), 2);
        assert_eq!(data[0].title, "Main");
        assert_eq!(data[0].value, "main");

        // Argument 3 (fallback plain string)
        let arg3 = metadata.argument3.as_ref().expect("arg3 missing");
        assert_eq!(arg3.arg_type.as_deref(), Some("text"));
        assert_eq!(
            arg3.placeholder.as_deref(),
            Some("plain_argument_placeholder")
        );

        // Documentation
        assert_eq!(
            metadata.description.as_deref(),
            Some("Show GitHub star count for a repository")
        );
        assert_eq!(metadata.author.as_deref(), Some("Timur Iskakov"));
        assert_eq!(
            metadata.author_url.as_deref(),
            Some("https://github.com/frostymur")
        );

        // Metatags
        assert_eq!(metatags.show_search, Some(false));
        assert_eq!(metatags.columns, Some(3));
        assert_eq!(metatags.layout.as_deref(), Some("list"));

        let _ = std::fs::remove_file(&file_path);
    }

    #[test]
    fn parses_all_aerofi_tags() {
        let temp_dir = std::env::temp_dir();
        let file_path = temp_dir.join(format!("test_aerofi_tags_{}.sh", std::process::id()));

        std::fs::write(
            &file_path,
            r#"#!/usr/bin/env bash
# @aerofi.schemaVersion 1
# @aerofi.title Theme Switcher
# @aerofi.mode rofi
# @aerofi.packageName aerofi Utilities
# @aerofi.icon 🎨
# @aerofi.refreshTime 10m
# @aerofi.needsConfirmation false
# @aerofi.argument1 {"type": "text", "placeholder": "Theme name"}
# @aerofi.description Interactive theme previewer and switcher
# @aerofi.author Timur Iskakov
# @aerofi.authorURL https://github.com/frostymur
# @aerofi.show_search true
# @aerofi.columns 2

echo "Theme switcher..."
"#,
        )
        .unwrap();

        let target =
            Target::script_from_file(&file_path).expect("Failed to parse script with @aerofi tags");
        let Target::Script {
            name,
            mode,
            icon,
            metadata,
            metatags,
            ..
        } = target
        else {
            panic!("Expected Target::Script");
        };

        assert_eq!(name.as_str(), "Theme Switcher");
        assert_eq!(mode, ScriptMode::Rofi);
        assert_eq!(icon.as_deref(), Some("🎨"));

        assert_eq!(metadata.schema_version, Some(1));
        assert_eq!(metadata.title.as_deref(), Some("Theme Switcher"));
        assert_eq!(metadata.mode, Some(ScriptMode::Rofi));
        assert_eq!(metadata.package_name.as_deref(), Some("aerofi Utilities"));
        assert_eq!(metadata.icon.as_deref(), Some("🎨"));
        assert_eq!(metadata.refresh_time.as_deref(), Some("10m"));
        assert_eq!(metadata.needs_confirmation, Some(false));

        let arg1 = metadata.argument1.as_ref().expect("arg1 missing");
        assert_eq!(arg1.arg_type.as_deref(), Some("text"));
        assert_eq!(arg1.placeholder.as_deref(), Some("Theme name"));

        assert_eq!(
            metadata.description.as_deref(),
            Some("Interactive theme previewer and switcher")
        );
        assert_eq!(metadata.author.as_deref(), Some("Timur Iskakov"));
        assert_eq!(
            metadata.author_url.as_deref(),
            Some("https://github.com/frostymur")
        );

        assert_eq!(metatags.show_search, Some(true));
        assert_eq!(metatags.columns, Some(2));

        let _ = std::fs::remove_file(&file_path);
    }

    #[test]
    fn parses_aerofi_prefix() {
        let temp_dir = std::env::temp_dir();
        let file_path = temp_dir.join(format!("test_aerofi_prefix_{}.sh", std::process::id()));

        std::fs::write(
            &file_path,
            r#"#!/usr/bin/env bash
# @aerofi.schemaVersion 1
# @aerofi.title File Search
# @aerofi.mode rofi
# @aerofi.prefix fs
echo hi
"#,
        )
        .unwrap();

        let target =
            Target::script_from_file(&file_path).expect("Failed to parse script with prefix");
        let Target::Script { metatags, mode, .. } = target else {
            panic!("Expected Target::Script");
        };

        assert_eq!(mode, ScriptMode::Rofi);
        assert_eq!(metatags.prefix.as_deref(), Some("fs"));

        let _ = std::fs::remove_file(&file_path);
    }

    #[test]
    fn power_menu_example_parses_cleanly() {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let script_path = manifest_dir.join("examples/scripts/power-menu.sh");
        let target = Target::script_from_file(&script_path).expect("power-menu.sh should parse");
        let Target::Script { metatags, .. } = target else {
            panic!("Expected Target::Script");
        };
        assert_eq!(metatags.show_search, Some(false));
        assert_eq!(metatags.columns, Some(5));
    }

    #[test]
    fn theme_switcher_example_script_parses_cleanly() {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let script_path = manifest_dir.join("examples/scripts/theme_switcher.py");
        let target =
            Target::script_from_file(&script_path).expect("theme_switcher.py should parse");
        let Target::Script {
            name,
            mode,
            icon,
            metadata,
            ..
        } = target
        else {
            panic!("Expected Target::Script");
        };

        assert_eq!(name.as_str(), "Theme Switcher");
        assert_eq!(mode, ScriptMode::Rofi);
        assert_eq!(icon.as_deref(), Some("\u{f1fc}"));
        assert_eq!(metadata.package_name.as_deref(), Some("aerofi"));
    }

    #[test]
    fn clipboard_example_script_parses_cleanly() {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let script_path = manifest_dir.join("examples/scripts/clipboard.py");
        let target = Target::script_from_file(&script_path).expect("clipboard.py should parse");
        let Target::Script {
            name,
            mode,
            icon,
            metadata,
            ..
        } = target
        else {
            panic!("Expected Target::Script");
        };

        assert_eq!(name.as_str(), "Clipboard History");
        assert_eq!(mode, ScriptMode::Rofi);
        assert_eq!(icon.as_deref(), Some("\u{f0ea}"));
        assert_eq!(metadata.package_name.as_deref(), Some("System"));
    }

    #[test]
    fn mode_example_scripts_parse_cleanly() {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let scripts = [
            ("silent.sh", ScriptMode::Silent),
            ("compact.sh", ScriptMode::Compact),
            ("inline.sh", ScriptMode::Inline),
            ("full-output.sh", ScriptMode::FullOutput),
            ("pipe.sh", ScriptMode::Pipe),
            ("rofi.sh", ScriptMode::Rofi),
        ];

        for (filename, expected_mode) in scripts {
            let path = manifest_dir.join("examples/scripts").join(filename);
            let target = Target::script_from_file(&path)
                .unwrap_or_else(|| panic!("failed to parse {}", path.display()));
            let Target::Script { mode, .. } = target else {
                panic!("expected Target::Script for {}", filename);
            };
            assert_eq!(mode, expected_mode, "mode mismatch for {}", filename);
        }
    }

    #[test]
    fn parses_all_script_modes() {
        assert_eq!(ScriptMode::parse("silent"), ScriptMode::Silent);
        assert_eq!(ScriptMode::parse("fullOutput"), ScriptMode::FullOutput);
        assert_eq!(ScriptMode::parse("compact"), ScriptMode::Compact);
        assert_eq!(ScriptMode::parse("inline"), ScriptMode::Inline);
        assert_eq!(ScriptMode::parse("pipe"), ScriptMode::Pipe);
        assert_eq!(ScriptMode::parse("unknown_mode"), ScriptMode::FullOutput);
    }

    #[test]
    fn category_label_matches_target_variant() {
        let app = Target::App {
            name: "Safari".into(),
            path: Arc::from(PathBuf::from("/Applications/Safari.app")),
            icon_path: None,
        };
        let script = Target::Script {
            name: "hello".into(),
            path: Arc::from(PathBuf::from("/tmp/hello.sh")),
            mode: ScriptMode::FullOutput,
            icon: None,
            icon_image_path: None,
            metadata: Arc::new(RaycastMetadata::default()),
            metatags: ScriptMetatags::default(),
            inline_output: None,
        };
        let builtin = Target::reload_config();
        assert_eq!(app.category_label(), "Application");
        assert_eq!(script.category_label(), "Script");
        assert_eq!(builtin.category_label(), "Aerofi");
        assert_eq!(builtin.icon(), None);
    }

    #[test]
    fn source_mask_resolves_names_and_filters_targets() {
        let app = Target::App {
            name: "Safari".into(),
            path: Arc::from(PathBuf::from("/Applications/Safari.app")),
            icon_path: None,
        };
        let script = Target::Script {
            name: "hello".into(),
            path: Arc::from(PathBuf::from("/tmp/hello.sh")),
            mode: ScriptMode::FullOutput,
            icon: None,
            icon_image_path: None,
            metadata: Arc::new(RaycastMetadata::default()),
            metatags: ScriptMetatags::default(),
            inline_output: None,
        };
        let builtin = Target::reload_config();

        assert_eq!(SourceMask::from_name("apps"), Some(SourceMask::APPS));
        assert_eq!(SourceMask::from_name("scripts"), Some(SourceMask::SCRIPTS));
        assert_eq!(
            SourceMask::from_name("builtins"),
            Some(SourceMask::BUILTINS)
        );
        // Unknown source names (e.g. the old reserved `plugins` key) are
        // rejected: the caller warns and skips them.
        assert_eq!(SourceMask::from_name("plugins"), None);
        assert_eq!(SourceMask::from_name("all"), Some(SourceMask::ALL));
        assert_eq!(SourceMask::from_name("nonsense"), None);
        assert_eq!(
            SourceMask::from_name("Apps"),
            None,
            "names are case-sensitive"
        );

        assert!(SourceMask::ALL.contains(&app));
        assert!(SourceMask::ALL.contains(&script));
        assert!(SourceMask::ALL.contains(&builtin));

        assert!(SourceMask::APPS.contains(&app));
        assert!(!SourceMask::APPS.contains(&script));
        assert!(!SourceMask::SCRIPTS.contains(&app));
        assert!(SourceMask::SCRIPTS.contains(&script));
        assert!(!SourceMask::SCRIPTS.contains(&builtin));
        assert!(SourceMask::BUILTINS.contains(&builtin));
    }

    #[test]
    fn header_parsed_from_large_script_without_reading_body() {
        let dir = std::env::temp_dir();
        let file_path = dir.join(format!("test_large_{}.sh", std::process::id()));
        let mut file = std::fs::File::create(&file_path).unwrap();
        writeln!(
            file,
            r#"#!/bin/bash
# @aerofi.title Big Script
# @aerofi.mode fullOutput
"#
        )
        .unwrap();
        // Pad the body well past HEADER_READ_LIMIT so only a prefix is read.
        let filler = "echo \"padding line to grow the body\";\n";
        while file.metadata().unwrap().len() < HEADER_READ_LIMIT as u64 + 4096 {
            file.write_all(filler.as_bytes()).unwrap();
        }

        let target = Target::script_from_file(&file_path).expect("Failed to parse script");
        let Target::Script { name, mode, .. } = target else {
            panic!("Expected Target::Script");
        };
        assert_eq!(name.as_str(), "Big Script");
        assert_eq!(mode, ScriptMode::FullOutput);

        let _ = std::fs::remove_file(&file_path);
    }

    #[test]
    fn target_actions_defaults_and_config() {
        use crate::core::config::{ActionSetConfig, ActionsConfig, AppConfig, CustomActionConfig};
        let app = Target::App {
            name: "Safari".into(),
            path: Arc::from(PathBuf::from("/Applications/Safari.app")),
            icon_path: None,
        };
        let script = Target::Script {
            name: "my-script".into(),
            path: Arc::from(PathBuf::from("/usr/local/bin/my-script.sh")),
            mode: ScriptMode::FullOutput,
            icon: None,
            icon_image_path: None,
            metadata: Arc::new(RaycastMetadata::default()),
            metatags: ScriptMetatags::default(),
            inline_output: None,
        };
        let builtins = Target::reload_config();

        // No [actions] config: app and script both get the full built-in
        // set (New Window is an action for both — apps: smart launch,
        // scripts: open in Terminal); builtins get nothing.
        let cfg = AppConfig::default();
        let app_actions = app.actions(&cfg);
        assert_eq!(app_actions.len(), 3);
        assert_eq!(app_actions[0].label, "Reveal in Finder");
        assert_eq!(app_actions[1].label, "Copy Path");
        assert_eq!(app_actions[2].kind, ActionKind::NewWindow);
        let script_actions = script.actions(&cfg);
        assert_eq!(script_actions.len(), 3);
        assert!(builtins.actions(&cfg).is_empty());
        assert_eq!(script_actions[2].kind, ActionKind::NewWindow);

        // Config: disable copy_path, add a custom with templates.
        let mut cfg = AppConfig::default();
        cfg.actions = Some(ActionsConfig {
            apps: Some(ActionSetConfig {
                reveal: true,
                copy_path: false,
                new_window: true,
                custom: vec![CustomActionConfig {
                    label: "Open in Terminal".into(),
                    command: "open -a Terminal {path}".into(),
                }],
            }),
            scripts: None,
        });
        let app_actions = app.actions(&cfg);
        assert_eq!(app_actions.len(), 3);
        assert_eq!(app_actions[0].label, "Reveal in Finder");
        assert_eq!(app_actions[1].label, "New Window");
        assert_eq!(
            app_actions[2].kind,
            ActionKind::Custom("open -a Terminal /Applications/Safari.app".into())
        );
        // The scripts section is unaffected by the apps section — the
        // script keeps its full default set.
        assert_eq!(script.actions(&cfg).len(), 3);

        // Template substitution covers {name} too.
        let mut cfg = AppConfig::default();
        cfg.actions = Some(ActionsConfig {
            apps: None,
            scripts: Some(ActionSetConfig {
                reveal: false,
                copy_path: false,
                new_window: false,
                custom: vec![CustomActionConfig {
                    label: "Edit".into(),
                    command: "code {name}".into(),
                }],
            }),
        });
        // The scripts section is explicit here, so New Window stays off.
        let script_actions = script.actions(&cfg);
        assert_eq!(script_actions.len(), 1);
        assert_eq!(
            script_actions[0].kind,
            ActionKind::Custom("code my-script".into())
        );
    }
}
