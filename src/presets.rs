//! Presets: which window produces which Discord activity.
//!
//! A preset is a small TOML file. It matches a process name and a window
//! title, turns named regex captures into template fields, and renders the
//! activity sent to Discord. Built-in presets are compiled into the binary;
//! files in `<home>/presences/<id>.toml` override or extend them.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::Path;

use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};

use crate::activity::{
    Activity, Assets, Button, MAX_ASSET_KEY_BYTES, MAX_BUTTONS, MAX_LABEL_BYTES, MAX_TEXT_BYTES,
    MAX_URL_BYTES, Timestamps, truncate_bytes, valid_button_url,
};
use crate::template::Template;

pub const KIND_GAME_PRIORITY: u8 = 80;
pub const KIND_VIDEO_PRIORITY: u8 = 60;
pub const KIND_MUSIC_PRIORITY: u8 = 40;
pub const KIND_OTHER_PRIORITY: u8 = 20;

/// Built-in presets, keyed by id. The sources also live in `presets/` so they
/// are easy to read and copy.
pub const BUILTIN_PRESETS: &[(&str, &str)] = &[
    ("minecraft", include_str!("../presets/minecraft.toml")),
    ("mpv", include_str!("../presets/mpv.toml")),
    ("netflix", include_str!("../presets/netflix.toml")),
    (
        "roblox-studio",
        include_str!("../presets/roblox-studio.toml"),
    ),
    ("spotify", include_str!("../presets/spotify.toml")),
    ("twitch", include_str!("../presets/twitch.toml")),
    ("vlc", include_str!("../presets/vlc.toml")),
    ("vscode", include_str!("../presets/vscode.toml")),
    ("youtube", include_str!("../presets/youtube.toml")),
    (
        "youtube-music",
        include_str!("../presets/youtube-music.toml"),
    ),
];

const BUILTIN_FIELDS: &[&str] = &["preset", "preset_id", "process", "title"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Game,
    Video,
    Music,
    Other,
}

impl Kind {
    pub fn default_priority(self) -> u8 {
        match self {
            Kind::Game => KIND_GAME_PRIORITY,
            Kind::Video => KIND_VIDEO_PRIORITY,
            Kind::Music => KIND_MUSIC_PRIORITY,
            Kind::Other => KIND_OTHER_PRIORITY,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Game => "game",
            Kind::Video => "video",
            Kind::Music => "music",
            Kind::Other => "other",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresetSource {
    Builtin,
    User,
}

impl PresetSource {
    pub fn as_str(self) -> &'static str {
        match self {
            PresetSource::Builtin => "builtin",
            PresetSource::User => "user",
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPreset {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    kind: Option<Kind>,
    #[serde(default)]
    priority: Option<u8>,
    #[serde(default = "default_true")]
    enabled: bool,
    #[serde(rename = "match")]
    matcher: RawMatch,
    activity: RawActivity,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMatch {
    process: String,
    title: String,
    #[serde(default)]
    exclude_title: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawActivity {
    #[serde(default)]
    details: Option<String>,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    large_image: Option<String>,
    #[serde(default)]
    large_text: Option<String>,
    #[serde(default)]
    small_image: Option<String>,
    #[serde(default)]
    small_text: Option<String>,
    #[serde(default)]
    timestamp: Option<String>,
    #[serde(default)]
    buttons: Vec<RawButton>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawButton {
    label: String,
    url: String,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone)]
struct CompiledButton {
    label: Template,
    url: Template,
}

/// A validated, ready-to-match preset.
#[derive(Debug, Clone)]
pub struct CompiledPreset {
    pub id: String,
    pub name: String,
    pub description: String,
    pub kind: Kind,
    pub priority: u8,
    pub enabled: bool,
    pub source: PresetSource,
    pub process_pattern: String,
    pub title_pattern: String,
    process: Regex,
    title: Regex,
    exclude_title: Option<Regex>,
    details: Option<Template>,
    state: Option<Template>,
    large_image: Option<String>,
    large_text: Option<Template>,
    small_image: Option<String>,
    small_text: Option<Template>,
    since_start: bool,
    buttons: Vec<CompiledButton>,
}

/// Normalizes a process name or path: `C:\Program Files\App.exe` becomes `app`.
pub fn normalize_process(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches('"');
    let base = trimmed.rsplit(['\\', '/']).next().unwrap_or(trimmed);
    let lower = base.to_ascii_lowercase();
    lower.strip_suffix(".exe").unwrap_or(&lower).to_string()
}

pub fn valid_preset_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 48
        && id.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

/// Compiles one preset TOML source. Errors are written for the person editing
/// the preset, so they name the field that needs attention.
pub fn compile_preset(id: &str, source: &str) -> Result<CompiledPreset, String> {
    if !valid_preset_id(id) {
        return Err(format!(
            "invalid preset id '{id}' (use lowercase letters, digits, '-' or '_', starting with a letter or digit)"
        ));
    }
    let raw: RawPreset = toml::from_str(source).map_err(|e| format!("TOML: {}", e.message()))?;

    let name = raw.name.trim().to_string();
    if name.is_empty() || name.chars().count() > 60 {
        return Err("name must be 1 to 60 characters".into());
    }
    let description = raw.description.trim().to_string();
    if description.chars().count() > 240 {
        return Err("description must be at most 240 characters".into());
    }
    let kind = raw.kind.unwrap_or(Kind::Other);
    let priority = raw.priority.unwrap_or_else(|| kind.default_priority());
    if priority > 100 {
        return Err(format!(
            "priority must be between 0 and 100, got {priority}"
        ));
    }
    if raw.matcher.process.trim().is_empty() {
        return Err("match.process must not be empty".into());
    }
    if raw.matcher.title.trim().is_empty() {
        return Err("match.title must not be empty".into());
    }

    let process = RegexBuilder::new(&raw.matcher.process)
        .case_insensitive(true)
        .build()
        .map_err(|e| format!("match.process is not a valid regex: {e}"))?;
    let title = RegexBuilder::new(&raw.matcher.title)
        .build()
        .map_err(|e| format!("match.title is not a valid regex: {e}"))?;
    let exclude_title = match raw.matcher.exclude_title.as_deref() {
        Some(pattern) if !pattern.trim().is_empty() => Some(
            RegexBuilder::new(pattern)
                .build()
                .map_err(|e| format!("match.exclude_title is not a valid regex: {e}"))?,
        ),
        _ => None,
    };

    let mut available: HashSet<&str> = BUILTIN_FIELDS.iter().copied().collect();
    available.extend(title.capture_names().flatten());
    let check_template = |source: &str, field: &str| -> Result<Template, String> {
        let template = Template::parse(source).map_err(|e| format!("activity.{field}: {e}"))?;
        for used in template.fields() {
            if !available.contains(used) {
                let mut known: Vec<&str> = available.iter().copied().collect();
                known.sort_unstable();
                return Err(format!(
                    "activity.{field} uses {{{used}}}, which is not a capture in match.title and not one of: {}",
                    known.join(", ")
                ));
            }
        }
        Ok(template)
    };

    let parse_opt = |raw: &Option<String>, field: &str| -> Result<Option<Template>, String> {
        match raw.as_deref().map(str::trim) {
            Some("") | None => Ok(None),
            Some(text) => check_template(text, field).map(Some),
        }
    };

    let details = parse_opt(&raw.activity.details, "details")?;
    let state = parse_opt(&raw.activity.state, "state")?;
    if details.is_none() && state.is_none() {
        return Err("activity needs details, state or both".into());
    }
    let large_text = parse_opt(&raw.activity.large_text, "large_text")?;
    let small_text = parse_opt(&raw.activity.small_text, "small_text")?;

    let image_key = |raw: &Option<String>, field: &str| -> Result<Option<String>, String> {
        match raw.as_deref().map(str::trim) {
            Some("") | None => Ok(None),
            Some(key) => {
                if key.len() > MAX_ASSET_KEY_BYTES {
                    return Err(format!(
                        "activity.{field} must be at most {MAX_ASSET_KEY_BYTES} bytes"
                    ));
                }
                if key.chars().any(|c| c.is_whitespace() || c.is_control()) {
                    return Err(format!("activity.{field} must not contain spaces"));
                }
                Ok(Some(key.to_string()))
            }
        }
    };
    let large_image = image_key(&raw.activity.large_image, "large_image")?;
    let small_image = image_key(&raw.activity.small_image, "small_image")?;

    let since_start = match raw.activity.timestamp.as_deref().map(str::trim) {
        None | Some("") | Some("none") => false,
        Some("since_start") => true,
        Some(other) => {
            return Err(format!(
                "activity.timestamp must be 'since_start' or 'none', got '{other}'"
            ));
        }
    };

    if raw.activity.buttons.len() > MAX_BUTTONS {
        return Err(format!(
            "activity.buttons allows at most {MAX_BUTTONS} buttons, got {}",
            raw.activity.buttons.len()
        ));
    }
    let mut buttons = Vec::new();
    for (index, raw_button) in raw.activity.buttons.iter().enumerate() {
        let position = index + 1;
        let label = check_template(
            raw_button.label.trim(),
            &format!("buttons[{position}].label"),
        )?;
        let url = check_template(raw_button.url.trim(), &format!("buttons[{position}].url"))?;
        if label.fields().next().is_none() {
            let text = label.render(&HashMap::new());
            let text = text.trim();
            if text.is_empty() || text.len() > MAX_LABEL_BYTES {
                return Err(format!(
                    "activity.buttons[{position}].label must be 1 to {MAX_LABEL_BYTES} bytes"
                ));
            }
        }
        if url.fields().next().is_none() {
            let text = url.render(&HashMap::new());
            let text = text.trim();
            if text.len() > MAX_URL_BYTES || !valid_button_url(text) {
                return Err(format!(
                    "activity.buttons[{position}].url must be an http(s) URL of at most {MAX_URL_BYTES} bytes"
                ));
            }
        }
        buttons.push(CompiledButton { label, url });
    }

    Ok(CompiledPreset {
        id: id.to_string(),
        name,
        description,
        kind,
        priority,
        enabled: raw.enabled,
        source: PresetSource::Builtin,
        process_pattern: raw.matcher.process,
        title_pattern: raw.matcher.title,
        process,
        title,
        exclude_title,
        details,
        state,
        large_image,
        large_text,
        small_image,
        small_text,
        since_start,
        buttons,
    })
}

fn render_text(
    template: Option<&Template>,
    vars: &HashMap<String, String>,
    max: usize,
) -> Option<String> {
    let text = template?.render(vars);
    let text = text.trim();
    if text.len() < 2 {
        return None;
    }
    Some(truncate_bytes(text, max))
}

impl CompiledPreset {
    /// Checks the process name and window title. On a match, returns the
    /// template fields: `process`, `title`, `preset`, `preset_id` and every
    /// named capture of `match.title`.
    pub fn matches(&self, process: &str, title: &str) -> Option<HashMap<String, String>> {
        if !self.process.is_match(process) {
            return None;
        }
        if let Some(exclude) = &self.exclude_title {
            if exclude.is_match(title) {
                return None;
            }
        }
        let captures = self.title.captures(title)?;
        let mut vars = HashMap::new();
        vars.insert("process".to_string(), process.to_string());
        vars.insert("title".to_string(), title.to_string());
        vars.insert("preset".to_string(), self.name.clone());
        vars.insert("preset_id".to_string(), self.id.clone());
        for name in self.title.capture_names().flatten() {
            if let Some(found) = captures.name(name) {
                vars.insert(name.to_string(), found.as_str().trim().to_string());
            }
        }
        Some(vars)
    }

    /// Renders the activity for a matched window. Returns `None` when the
    /// templates collapse to nothing that can be shown.
    pub fn render(&self, vars: &HashMap<String, String>, since_ms: u64) -> Option<Activity> {
        let details = render_text(self.details.as_ref(), vars, MAX_TEXT_BYTES);
        let state = render_text(self.state.as_ref(), vars, MAX_TEXT_BYTES);
        if details.is_none() && state.is_none() {
            return None;
        }

        let assets = Assets {
            large_image: self.large_image.clone(),
            large_text: render_text(self.large_text.as_ref(), vars, MAX_TEXT_BYTES),
            small_image: self.small_image.clone(),
            small_text: render_text(self.small_text.as_ref(), vars, MAX_TEXT_BYTES),
        };
        let assets = if assets.is_empty() {
            None
        } else {
            Some(assets)
        };

        let buttons = self
            .buttons
            .iter()
            .filter_map(|button| {
                let label = truncate_bytes(button.label.render(vars).trim(), MAX_LABEL_BYTES);
                let label = label.trim().to_string();
                let url = button.url.render(vars);
                let url = url.trim();
                if label.is_empty() || !valid_button_url(url) {
                    return None;
                }
                Some(Button {
                    label,
                    url: url.to_string(),
                })
            })
            .collect();

        Some(Activity {
            details,
            state,
            timestamps: self.since_start.then_some(Timestamps {
                start: Some(since_ms),
                end: None,
            }),
            assets,
            buttons,
        })
    }
}

/// A compiled preset set: built-ins overlaid with user files and config.
#[derive(Debug, Clone, Default)]
pub struct PresetSet {
    presets: BTreeMap<String, CompiledPreset>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresetIssue {
    pub source: String,
    pub message: String,
}

impl std::fmt::Display for PresetIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.source, self.message)
    }
}

impl PresetSet {
    /// The presets shipped in the binary.
    pub fn builtin() -> PresetSet {
        let mut presets = BTreeMap::new();
        for (id, source) in BUILTIN_PRESETS {
            let compiled = compile_preset(id, source)
                .unwrap_or_else(|e| panic!("built-in preset '{id}' is broken: {e}"));
            presets.insert((*id).to_string(), compiled);
        }
        PresetSet { presets }
    }

    /// Built-ins overlaid with `<home>/presences/*.toml`. A user file whose id
    /// matches a built-in replaces it. Broken files are reported and skipped.
    pub fn load(home: &Path) -> (PresetSet, Vec<PresetIssue>) {
        let mut set = PresetSet::builtin();
        let mut issues = Vec::new();
        let dir = home.join("presences");
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return (set, issues),
            Err(err) => {
                issues.push(PresetIssue {
                    source: "presences/".into(),
                    message: format!("cannot read folder: {err}"),
                });
                return (set, issues);
            }
        };
        let mut files: Vec<_> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("toml"))
            })
            .collect();
        files.sort();

        for path in files {
            let file_name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let source = format!("presences/{file_name}");
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                issues.push(PresetIssue {
                    source,
                    message: "file name is not valid UTF-8".into(),
                });
                continue;
            };
            let id = stem.to_ascii_lowercase();
            if id != stem {
                issues.push(PresetIssue {
                    source,
                    message: format!(
                        "preset id '{stem}' must be lowercase (rename the file to '{id}.toml')"
                    ),
                });
                continue;
            }
            match fs::read_to_string(&path) {
                Ok(text) => match compile_preset(&id, &text) {
                    Ok(mut compiled) => {
                        compiled.source = PresetSource::User;
                        set.presets.insert(id, compiled);
                    }
                    Err(message) => issues.push(PresetIssue { source, message }),
                },
                Err(err) => issues.push(PresetIssue {
                    source,
                    message: format!("cannot read file: {err}"),
                }),
            }
        }
        (set, issues)
    }

    /// Applies config overrides. Returns the problems found.
    pub fn apply_settings(
        &mut self,
        disabled: &BTreeSet<String>,
        priorities: &BTreeMap<String, u8>,
    ) -> Vec<String> {
        let mut problems = Vec::new();
        for id in disabled {
            match self.presets.get_mut(id) {
                Some(preset) => preset.enabled = false,
                None => problems.push(format!("config: 'disabled' names unknown preset '{id}'")),
            }
        }
        for (id, priority) in priorities {
            match self.presets.get_mut(id) {
                Some(preset) => preset.priority = *priority,
                None => problems.push(format!("config: 'priorities' names unknown preset '{id}'")),
            }
        }
        problems
    }

    pub fn get(&self, id: &str) -> Option<&CompiledPreset> {
        self.presets.get(id)
    }

    pub fn len(&self) -> usize {
        self.presets.len()
    }

    pub fn is_empty(&self) -> bool {
        self.presets.is_empty()
    }

    /// Highest priority first; ties are ordered by id so results are stable.
    pub fn ordered(&self) -> Vec<&CompiledPreset> {
        let mut list: Vec<&CompiledPreset> = self.presets.values().collect();
        list.sort_by(|a, b| b.priority.cmp(&a.priority).then_with(|| a.id.cmp(&b.id)));
        list
    }

    pub fn enabled_count(&self) -> usize {
        self.presets.values().filter(|p| p.enabled).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_preset() -> CompiledPreset {
        compile_preset(
            "demo",
            r#"
name = "Demo"
description = "A test preset."
kind = "video"
priority = 55

[match]
process = "chrome|firefox"
title = '^(?:(?P<episode>\d+)\s+)?(?P<title>.+?) - Demo$'
exclude_title = '^Secret'

[activity]
details = "Watching {title}"
state = "{episode}"
large_image = "demo"
large_text = "Demo"
timestamp = "since_start"
buttons = [
  { label = "Open demo", url = "https://example.com/" },
]
"#,
        )
        .unwrap()
    }

    #[test]
    fn builtins_all_compile_and_have_unique_ids() {
        let set = PresetSet::builtin();
        assert_eq!(set.len(), BUILTIN_PRESETS.len());
        let mut ids = HashSet::new();
        for (id, _) in BUILTIN_PRESETS {
            assert!(ids.insert(*id), "duplicate built-in id {id}");
            let preset = set.get(id).unwrap_or_else(|| panic!("missing {id}"));
            assert!(preset.enabled);
            assert!(!preset.description.is_empty(), "{id} needs a description");
        }
    }

    #[test]
    fn matches_process_case_insensitively_and_extracts_captures() {
        let preset = sample_preset();
        assert_eq!(preset.priority, 55);
        assert_eq!(preset.kind, Kind::Video);
        let vars = preset.matches("chrome", "7 Rust Tour - Demo").unwrap();
        assert_eq!(vars["episode"], "7");
        assert_eq!(vars["title"], "Rust Tour");
        assert_eq!(vars["process"], "chrome");
        assert_eq!(vars["preset"], "Demo");
        assert_eq!(vars["preset_id"], "demo");
        assert!(preset.matches("msedge", "7 Rust Tour - Demo").is_none());
        assert!(preset.matches("Chrome", "Rust Tour - Demo").is_some());
        assert!(preset.matches("chrome", "Rust Tour").is_none());
        assert!(preset.matches("chrome", "Secret thing - Demo").is_none());
    }

    #[test]
    fn renders_activity_with_limits_and_timestamp() {
        let preset = sample_preset();
        let vars = preset
            .matches("firefox", "42 A very long title - Demo")
            .unwrap();
        let activity = preset.render(&vars, 1_700_000_000_000).unwrap();
        assert_eq!(
            activity.details.as_deref(),
            Some("Watching A very long title")
        );
        assert_eq!(activity.state.as_deref(), Some("42"));
        assert_eq!(
            activity.timestamps.as_ref().unwrap().start,
            Some(1_700_000_000_000)
        );
        assert_eq!(
            activity.assets.as_ref().unwrap().large_image.as_deref(),
            Some("demo")
        );
        assert_eq!(activity.buttons[0].label, "Open demo");
        activity.validate().unwrap();

        let long_title = "x".repeat(500);
        let vars = preset
            .matches("chrome", &format!("{long_title} - Demo"))
            .unwrap();
        let activity = preset.render(&vars, 0).unwrap();
        assert!(activity.details.as_ref().unwrap().len() <= MAX_TEXT_BYTES);
        assert!(activity.details.as_ref().unwrap().ends_with("..."));
        activity.validate().unwrap();
    }

    #[test]
    fn drops_missing_optional_captures_and_keeps_details() {
        let preset = sample_preset();
        let vars = preset.matches("chrome", "No episode here - Demo").unwrap();
        let activity = preset.render(&vars, 0).unwrap();
        assert_eq!(
            activity.details.as_deref(),
            Some("Watching No episode here")
        );
        assert_eq!(activity.state, None, "a one-character state is dropped");
        activity.validate().unwrap();
    }

    #[test]
    fn render_is_none_when_nothing_is_left() {
        let preset = compile_preset(
            "tiny",
            r#"
name = "Tiny"
[match]
process = "app"
title = '^(?P<x>.)?$'
[activity]
details = "{x}"
"#,
        )
        .unwrap();
        let vars = preset.matches("app", "").unwrap();
        assert!(preset.render(&vars, 0).is_none());
    }

    #[test]
    fn rejects_bad_presets_with_helpful_errors() {
        let with_header = |body: &str| {
            format!(
                "{body}\n[match]\nprocess = \"x\"\ntitle = \"y\"\n[activity]\ndetails = \"ok\"\n"
            )
        };
        assert!(
            compile_preset(
                "bad",
                &format!("bogus = 1\n{}", with_header("name = \"Bad\""))
            )
            .unwrap_err()
            .contains("bogus")
        );
        assert!(
            compile_preset("Bad", &with_header("name = \"Bad\""))
                .unwrap_err()
                .contains("lowercase")
        );
        assert!(
            compile_preset("bad", &with_header("name = \"Bad\"\npriority = 101"))
                .unwrap_err()
                .contains("priority")
        );
        assert!(
            compile_preset(
                "bad",
                "name = \"Bad\"\n[match]\nprocess = \"x\"\ntitle = \"y\"\n[activity]\ndetails = \"ok\"\nbogus = 1"
            )
            .unwrap_err()
            .contains("bogus")
        );

        let cases = [
            (
                "name = \"Bad\"\n[match]\nprocess = \"(\"\ntitle = \"y\"\n[activity]\ndetails = \"ok\"",
                "match.process",
            ),
            (
                "name = \"Bad\"\n[match]\nprocess = \"x\"\ntitle = \"(?P<name>y)\"\n[activity]\ndetails = \"{missing}\"",
                "missing",
            ),
            (
                "name = \"Bad\"\n[match]\nprocess = \"x\"\ntitle = \"y\"\n[activity]",
                "details, state",
            ),
            (
                "name = \"Bad\"\n[match]\nprocess = \"x\"\ntitle = \"y\"\n[activity]\ndetails = \"ok\"\ntimestamp = \"later\"",
                "timestamp",
            ),
            (
                "name = \"Bad\"\n[match]\nprocess = \"x\"\ntitle = \"y\"\n[activity]\ndetails = \"ok\"\nbuttons = [{ label = \"a\", url = \"https://a\" }, { label = \"b\", url = \"https://b\" }, { label = \"c\", url = \"https://c\" }]",
                "at most 2",
            ),
            (
                "name = \"Bad\"\n[match]\nprocess = \"x\"\ntitle = \"y\"\n[activity]\ndetails = \"ok\"\nbuttons = [{ label = \"a\", url = \"ftp://a\" }]",
                "http(s)",
            ),
            (
                "name = \"Bad\"\n[match]\nprocess = \"x\"\ntitle = \"y\"\n[activity]\ndetails = \"ok\"\nbuttons = [{ label = \"\", url = \"https://a\" }]",
                "label",
            ),
            (
                "name = \"Bad\"\n[match]\nprocess = \"x\"\ntitle = \"y\"\n[activity]\ndetails = \"ok\"\nlarge_image = \"has space\"",
                "large_image",
            ),
        ];
        for (source, expected) in cases {
            let err = compile_preset("bad", source).unwrap_err();
            assert!(
                err.to_lowercase().contains(&expected.to_lowercase()),
                "error '{err}' should mention '{expected}'"
            );
        }
    }

    #[test]
    fn user_files_override_and_issues_are_reported() {
        let home = std::env::temp_dir().join(format!("onair-presets-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(home.join("presences")).unwrap();
        fs::write(
            home.join("presences/youtube.toml"),
            "name = \"MyTube\"\ndescription = \"custom\"\nkind = \"video\"\n[match]\nprocess = \"chrome\"\ntitle = '^(?P<v>.+) - MyTube$'\n[activity]\ndetails = \"Watching {v}\"\n",
        )
        .unwrap();
        fs::write(
            home.join("presences/custom.toml"),
            "name = \"Custom\"\nkind = \"music\"\n[match]\nprocess = \"app\"\ntitle = \"(?P<t>.+)\"\n[activity]\ndetails = \"In {t}\"\n",
        )
        .unwrap();
        fs::write(home.join("presences/broken.toml"), "name = \"Broken\"\n").unwrap();
        fs::write(home.join("presences/Upper.toml"), "name = \"x\"").unwrap();
        fs::write(home.join("presences/notes.txt"), "ignored").unwrap();

        let (mut set, issues) = PresetSet::load(&home);
        assert_eq!(issues.len(), 2, "{issues:?}");
        assert!(issues.iter().any(|i| i.source == "presences/broken.toml"));
        assert!(issues.iter().any(|i| i.source == "presences/Upper.toml"));
        let youtube = set.get("youtube").unwrap();
        assert_eq!(youtube.name, "MyTube");
        assert_eq!(youtube.source, PresetSource::User);
        assert_eq!(youtube.priority, KIND_VIDEO_PRIORITY);
        let custom = set.get("custom").unwrap();
        assert_eq!(custom.priority, KIND_MUSIC_PRIORITY);
        assert_eq!(custom.source, PresetSource::User);

        let disabled: BTreeSet<String> = ["youtube".to_string()].into_iter().collect();
        let priorities: BTreeMap<String, u8> = [("custom".to_string(), 99)].into_iter().collect();
        let mut problems = set.apply_settings(&disabled, &priorities);
        assert!(problems.is_empty());
        assert!(!set.get("youtube").unwrap().enabled);
        assert_eq!(set.get("custom").unwrap().priority, 99);
        assert_eq!(set.enabled_count(), set.len() - 1);

        let unknown: BTreeSet<String> = ["nope".to_string()].into_iter().collect();
        problems = set.apply_settings(&unknown, &BTreeMap::new());
        assert!(problems[0].contains("nope"));

        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn ordering_is_priority_then_id() {
        let set = PresetSet::builtin();
        let ordered = set.ordered();
        for pair in ordered.windows(2) {
            assert!(
                pair[0].priority > pair[1].priority
                    || (pair[0].priority == pair[1].priority && pair[0].id < pair[1].id)
            );
        }
    }

    #[test]
    fn normalize_process_strips_paths_and_extension() {
        assert_eq!(
            normalize_process("C:\\Program Files\\Google\\Chrome.exe"),
            "chrome"
        );
        assert_eq!(normalize_process("\"firefox\""), "firefox");
        assert_eq!(
            normalize_process("RobloxPlayerBeta.EXE"),
            "robloxplayerbeta"
        );
        assert_eq!(normalize_process("spotify"), "spotify");
    }
}
