//! Command line entry point for onair.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use onair::activity::Activity;
use onair::config::{
    self, CLIENT_ID_ENV, CONFIG_FILE, Config, INIT_TEMPLATE, MAX_INTERVAL_MS, MIN_INTERVAL_MS,
    Settings,
};
use onair::discord::{Delivery, DiscordSink};
use onair::engine::{Decision, Engine, Input, Sample, StepContext};
use onair::paths;
use onair::presets::{BUILTIN_PRESETS, PresetSet};
use onair::state::{self, CurrentPresence, DaemonState};
use onair::window;

const VERSION: &str = env!("CARGO_PKG_VERSION");
#[cfg(windows)]
const AUTOSTART_KEY: &str = "onair";

enum CliError {
    /// Bad command line: exit code 2.
    Usage(String),
    /// Failure at run time: exit code 1.
    Runtime(String),
    /// Problems were already printed: exit code 1.
    Reported,
}

fn usage<T>(message: impl Into<String>) -> Result<T, CliError> {
    Err(CliError::Usage(message.into()))
}

fn runtime<T>(message: impl Into<String>) -> Result<T, CliError> {
    Err(CliError::Runtime(message.into()))
}

/// Prints problems and turns them into an exit code 1 without repeating them.
fn fail(problems: Vec<String>) -> CliError {
    eprintln!("onair: found {} problem(s):", problems.len());
    for problem in &problems {
        eprintln!("  - {problem}");
    }
    CliError::Reported
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    match dispatch(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(CliError::Usage(message)) => {
            eprintln!("onair: {message}");
            eprintln!();
            eprintln!("Run 'onair help' for usage.");
            ExitCode::from(2)
        }
        Err(CliError::Runtime(message)) => {
            eprintln!("onair: {message}");
            ExitCode::from(1)
        }
        Err(CliError::Reported) => ExitCode::from(1),
    }
}

fn dispatch(raw_args: Vec<String>) -> Result<(), CliError> {
    let (dir, args) = split_dir(raw_args)?;
    let home = dir.unwrap_or_else(paths::default_home);
    let Some(command) = args.first() else {
        print!("{}", help_text());
        return Ok(());
    };
    let rest = &args[1..];
    match command.as_str() {
        "help" | "-h" | "--help" => {
            print!("{}", help_text());
            Ok(())
        }
        "version" | "-V" | "--version" => {
            println!("onair {VERSION}");
            Ok(())
        }
        "init" => cmd_init(&home, rest),
        "presets" | "list" => cmd_presets(&home, rest),
        "validate" | "check" => cmd_validate(&home, rest),
        "test" => cmd_test(&home, rest),
        "run" | "start" => cmd_run(&home, rest),
        "status" => cmd_status(&home, rest),
        "autostart" => cmd_autostart(&home, rest),
        other if other.starts_with('-') => usage(format!("unknown option '{other}'")),
        other => usage(format!("unknown command '{other}'")),
    }
}

/// Pulls `--dir <path>` / `--dir=<path>` out of the arguments wherever it is.
fn split_dir(args: Vec<String>) -> Result<(Option<PathBuf>, Vec<String>), CliError> {
    let mut dir = None;
    let mut rest = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if arg == "--dir" {
            index += 1;
            let value = args
                .get(index)
                .ok_or_else(|| CliError::Usage("--dir needs a value".into()))?;
            if value.is_empty() {
                return usage("--dir needs a value");
            }
            dir = Some(PathBuf::from(value));
        } else if let Some(value) = arg.strip_prefix("--dir=") {
            if value.is_empty() {
                return usage("--dir needs a value");
            }
            dir = Some(PathBuf::from(value));
        } else {
            rest.push(arg.clone());
        }
        index += 1;
    }
    Ok((dir, rest))
}

fn split_option(arg: &str) -> (&str, Option<&str>) {
    match arg.split_once('=') {
        Some((name, value)) => (name, Some(value)),
        None => (arg, None),
    }
}

fn option_value(
    args: &[String],
    index: &mut usize,
    inline: Option<&str>,
    name: &str,
) -> Result<String, CliError> {
    if let Some(value) = inline {
        if value.is_empty() {
            return usage(format!("{name} needs a value"));
        }
        return Ok(value.to_string());
    }
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or_else(|| CliError::Usage(format!("{name} needs a value")))
}

fn no_value(inline: Option<&str>, name: &str) -> Result<(), CliError> {
    if inline.is_some() {
        return usage(format!("{name} takes no value"));
    }
    Ok(())
}

fn unexpected_argument(arg: &str) -> Result<(), CliError> {
    if arg.starts_with('-') {
        usage(format!("unknown option '{arg}'"))
    } else {
        usage(format!("unexpected argument '{arg}'"))
    }
}

struct Loaded {
    settings: Settings,
    presets: PresetSet,
    config_present: bool,
}

/// Loads config.toml, applies it to the presets and collects every problem.
fn load(home: &Path, env_client: Option<&str>) -> Result<Loaded, Vec<String>> {
    let mut errors = Vec::new();
    let config_path = home.join(CONFIG_FILE);
    let config_present = config_path.exists();
    let config = match config::load(home) {
        Ok(Some(config)) => config,
        Ok(None) => Config::default(),
        Err(err) => {
            errors.push(err);
            Config::default()
        }
    };
    let settings = match config.resolve(env_client) {
        Ok(settings) => settings,
        Err(mut problems) => {
            errors.append(&mut problems);
            Config::default()
                .resolve(None)
                .expect("the default config is valid")
        }
    };
    let (mut presets, issues) = PresetSet::load(home);
    for issue in issues {
        errors.push(issue.to_string());
    }
    errors.extend(presets.apply_settings(&settings.disabled, &settings.priorities));
    if errors.is_empty() {
        Ok(Loaded {
            settings,
            presets,
            config_present,
        })
    } else {
        Err(errors)
    }
}

fn dir_flag(home: &Path) -> String {
    if home == paths::default_home() {
        String::new()
    } else {
        format!(" --dir \"{}\"", home.display())
    }
}

fn cmd_init(home: &Path, args: &[String]) -> Result<(), CliError> {
    let mut force = false;
    let mut copy_presets = false;
    let mut index = 0;
    while index < args.len() {
        let (name, inline) = split_option(&args[index]);
        match name {
            "--force" => {
                no_value(inline, name)?;
                force = true;
            }
            "--presets" => {
                no_value(inline, name)?;
                copy_presets = true;
            }
            "-h" | "--help" => {
                println!("usage: onair init [--presets] [--force]");
                return Ok(());
            }
            other => unexpected_argument(other)?,
        }
        index += 1;
    }

    let presets_dir = home.join("presences");
    fs::create_dir_all(&presets_dir).map_err(|err| {
        CliError::Runtime(format!("cannot create {}: {err}", presets_dir.display()))
    })?;

    let config_path = home.join(CONFIG_FILE);
    if force || !config_path.exists() {
        fs::write(&config_path, INIT_TEMPLATE).map_err(|err| {
            CliError::Runtime(format!("cannot write {}: {err}", config_path.display()))
        })?;
        println!("wrote  {}", config_path.display());
    } else {
        println!(
            "kept   {} (already exists; use --force to replace it)",
            config_path.display()
        );
    }

    if copy_presets {
        let mut written = 0;
        let mut kept = 0;
        for (id, source) in BUILTIN_PRESETS {
            let path = presets_dir.join(format!("{id}.toml"));
            if path.exists() && !force {
                kept += 1;
                continue;
            }
            fs::write(&path, source).map_err(|err| {
                CliError::Runtime(format!("cannot write {}: {err}", path.display()))
            })?;
            written += 1;
        }
        println!(
            "copied {written} preset(s) to {}, kept {kept} existing file(s)",
            presets_dir.display()
        );
    } else {
        println!(
            "ready  {}/ ({} built-in presets are always available; add --presets to copy them for editing)",
            presets_dir.display(),
            BUILTIN_PRESETS.len()
        );
    }

    let flag = dir_flag(home);
    println!();
    println!("Next:");
    println!("  1. Create an application at https://discord.com/developers/applications");
    println!(
        "  2. Put its numeric Application ID in {} as client_id",
        config_path.display()
    );
    println!("  3. onair{flag} validate");
    println!("  4. onair{flag} run");
    Ok(())
}

fn cmd_presets(home: &Path, args: &[String]) -> Result<(), CliError> {
    let mut json = false;
    let mut index = 0;
    while index < args.len() {
        let (name, inline) = split_option(&args[index]);
        match name {
            "--json" => {
                no_value(inline, name)?;
                json = true;
            }
            "-h" | "--help" => {
                println!("usage: onair presets [--json]");
                return Ok(());
            }
            other => unexpected_argument(other)?,
        }
        index += 1;
    }

    let env_client = paths::env_client_id();
    let loaded = load(home, env_client.as_deref()).map_err(fail)?;
    let ordered = loaded.presets.ordered();

    if json {
        let rows: Vec<_> = ordered
            .iter()
            .map(|preset| {
                serde_json::json!({
                    "id": preset.id,
                    "name": preset.name,
                    "description": preset.description,
                    "kind": preset.kind.as_str(),
                    "priority": preset.priority,
                    "enabled": preset.enabled,
                    "source": preset.source.as_str(),
                    "process": preset.process_pattern,
                    "title": preset.title_pattern,
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::Value::Array(rows))
                .expect("preset summaries serialize")
        );
        return Ok(());
    }

    let id_width = ordered
        .iter()
        .map(|p| p.id.len())
        .chain(std::iter::once("ID".len()))
        .max()
        .unwrap_or(2);
    println!(
        "{:<id_width$}  {:>3}  {:<5}  {:<3}  {:<7}  NAME",
        "ID", "PRI", "KIND", "ON", "SOURCE"
    );
    for preset in &ordered {
        println!(
            "{:<id_width$}  {:>3}  {:<5}  {:<3}  {:<7}  {}",
            preset.id,
            preset.priority,
            preset.kind.as_str(),
            if preset.enabled { "yes" } else { "no" },
            preset.source.as_str(),
            preset.name
        );
    }
    println!();
    println!(
        "{} preset(s), {} enabled. Higher priority wins; ties keep the current preset.",
        ordered.len(),
        loaded.presets.enabled_count()
    );
    println!(
        "Edit copies in {} or add <id>.toml files there.",
        home.join("presences").display()
    );
    Ok(())
}

fn cmd_validate(home: &Path, args: &[String]) -> Result<(), CliError> {
    let mut json = false;
    let mut index = 0;
    while index < args.len() {
        let (name, inline) = split_option(&args[index]);
        match name {
            "--json" => {
                no_value(inline, name)?;
                json = true;
            }
            "-h" | "--help" => {
                println!("usage: onair validate [--json]");
                return Ok(());
            }
            other => unexpected_argument(other)?,
        }
        index += 1;
    }

    let env_client = paths::env_client_id();
    let result = load(home, env_client.as_deref());
    let (errors, notes) = match &result {
        Ok(loaded) => {
            let mut notes = Vec::new();
            if !loaded.config_present {
                notes.push(format!(
                    "no config.toml in {} (built-in defaults are in use; run 'onair init')",
                    home.display()
                ));
            }
            if loaded.settings.client_id.is_empty() {
                notes.push(format!(
                    "client_id is empty; set it in config.toml or {CLIENT_ID_ENV} before 'onair run'"
                ));
            }
            (Vec::new(), notes)
        }
        Err(errors) => (errors.clone(), Vec::new()),
    };

    if json {
        let (presets, enabled) = match &result {
            Ok(loaded) => (loaded.presets.len(), loaded.presets.enabled_count()),
            Err(_) => (0, 0),
        };
        let report = serde_json::json!({
            "ok": errors.is_empty(),
            "errors": errors,
            "notes": notes,
            "presets": presets,
            "enabled": enabled,
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&report).expect("report serializes")
        );
        return if errors.is_empty() {
            Ok(())
        } else {
            Err(CliError::Reported)
        };
    }

    if !errors.is_empty() {
        eprintln!("onair: found {} problem(s):", errors.len());
        for error in &errors {
            eprintln!("  - {error}");
        }
        return Err(CliError::Reported);
    }
    let loaded = result.expect("checked above");
    println!(
        "ok: {} preset(s), {} enabled",
        loaded.presets.len(),
        loaded.presets.enabled_count()
    );
    for note in &notes {
        println!("note: {note}");
    }
    Ok(())
}

fn cmd_test(home: &Path, args: &[String]) -> Result<(), CliError> {
    let mut process: Option<String> = None;
    let mut title: Option<String> = None;
    let mut idle_seconds: u64 = 0;
    let mut paused = false;
    let mut json = false;
    let mut index = 0;
    while index < args.len() {
        let (name, inline) = split_option(&args[index]);
        match name {
            "--process" => process = Some(option_value(args, &mut index, inline, name)?),
            "--title" => title = Some(option_value(args, &mut index, inline, name)?),
            "--idle" => {
                let value = option_value(args, &mut index, inline, name)?;
                idle_seconds = value.parse().map_err(|_| {
                    CliError::Usage(format!("--idle expects whole seconds, got '{value}'"))
                })?;
            }
            "--paused" => {
                no_value(inline, name)?;
                paused = true;
            }
            "--json" => {
                no_value(inline, name)?;
                json = true;
            }
            "-h" | "--help" => {
                println!(
                    "usage: onair test --process <name> --title <title> [--idle <secs>] [--paused] [--json]"
                );
                return Ok(());
            }
            other => unexpected_argument(other)?,
        }
        index += 1;
    }
    let process = process.ok_or_else(|| CliError::Usage("test needs --process <name>".into()))?;
    let title = title.ok_or_else(|| CliError::Usage("test needs --title <title>".into()))?;

    let env_client = paths::env_client_id();
    let loaded = load(home, env_client.as_deref()).map_err(fail)?;
    let now = paths::now_ms();
    let mut engine = Engine::new(&loaded.presets, loaded.settings.idle_clear_seconds);
    let decision = engine.step(&StepContext {
        input: Input::Window(Sample {
            process: process.clone(),
            title: title.clone(),
        }),
        idle_seconds,
        paused,
        now_ms: now,
    });
    let priority = match &decision {
        Decision::Show { preset_id, .. } => loaded.presets.get(preset_id).map(|p| p.priority),
        _ => None,
    };

    if json {
        let (preset, name, activity) = decision_parts(&decision);
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "process": process,
                "title": title,
                "idle_seconds": idle_seconds,
                "paused": paused,
                "preset": preset,
                "name": name,
                "priority": priority,
                "activity": activity,
            }))
            .expect("test result serializes")
        );
        return Ok(());
    }

    match decision {
        Decision::Show {
            preset_id,
            preset_name,
            activity,
        } => {
            let priority_text = priority
                .map(|p| format!(", priority {p}"))
                .unwrap_or_default();
            println!("preset: {preset_id} ({preset_name}{priority_text})");
            print_activity(&activity, "  ");
        }
        Decision::Keep | Decision::Clear => {
            println!("no preset matched; nothing would be shown");
        }
    }
    Ok(())
}

fn decision_parts(decision: &Decision) -> (Option<String>, Option<String>, Option<Activity>) {
    match decision {
        Decision::Show {
            preset_id,
            preset_name,
            activity,
        } => (
            Some(preset_id.clone()),
            Some(preset_name.clone()),
            Some(activity.as_ref().clone()),
        ),
        Decision::Keep | Decision::Clear => (None, None, None),
    }
}

fn print_activity(activity: &Activity, pad: &str) {
    if let Some(details) = &activity.details {
        println!("{pad}details    {details}");
    }
    if let Some(state) = &activity.state {
        println!("{pad}state      {state}");
    }
    if let Some(timestamps) = &activity.timestamps {
        if let Some(start) = timestamps.start {
            println!("{pad}started    {start} (Unix ms)");
        }
        if let Some(end) = timestamps.end {
            println!("{pad}ends       {end} (Unix ms)");
        }
    }
    if let Some(assets) = &activity.assets {
        if let Some(image) = &assets.large_image {
            println!("{pad}image      {image}");
        }
        if let Some(text) = &assets.large_text {
            println!("{pad}image text {text}");
        }
        if let Some(image) = &assets.small_image {
            println!("{pad}small      {image}");
        }
        if let Some(text) = &assets.small_text {
            println!("{pad}small text {text}");
        }
    }
    for button in &activity.buttons {
        println!("{pad}button     {} -> {}", button.label, button.url);
    }
}

fn summarize(activity: &Activity) -> String {
    match (&activity.details, &activity.state) {
        (Some(details), Some(state)) => format!("{details} | {state}"),
        (Some(details), None) => details.clone(),
        (None, Some(state)) => state.clone(),
        (None, None) => "(no text)".into(),
    }
}

fn is_paused(settings: &Settings) -> bool {
    if settings.paused_when_running.is_empty() {
        return false;
    }
    window::running_processes()
        .iter()
        .any(|name| settings.paused_when_running.contains(name))
}

fn cmd_run(home: &Path, args: &[String]) -> Result<(), CliError> {
    let mut once = false;
    let mut dry_run = false;
    let mut verbose = false;
    let mut json = false;
    let mut interval_override: Option<u64> = None;
    let mut ipc_override: Option<PathBuf> = None;
    let mut index = 0;
    while index < args.len() {
        let (name, inline) = split_option(&args[index]);
        match name {
            "--once" => {
                no_value(inline, name)?;
                once = true;
            }
            "--dry-run" => {
                no_value(inline, name)?;
                dry_run = true;
            }
            "--verbose" | "-v" => {
                no_value(inline, name)?;
                verbose = true;
            }
            "--json" => {
                no_value(inline, name)?;
                json = true;
            }
            "--interval" => {
                let value = option_value(args, &mut index, inline, name)?;
                let ms: u64 = value.parse().map_err(|_| {
                    CliError::Usage(format!("--interval expects milliseconds, got '{value}'"))
                })?;
                if !(MIN_INTERVAL_MS..=MAX_INTERVAL_MS).contains(&ms) {
                    return usage(format!(
                        "--interval must be between {MIN_INTERVAL_MS} and {MAX_INTERVAL_MS} ms"
                    ));
                }
                interval_override = Some(ms);
            }
            "--ipc-path" => {
                let value = option_value(args, &mut index, inline, name)?;
                ipc_override = Some(PathBuf::from(value));
            }
            "-h" | "--help" => {
                println!(
                    "usage: onair run [--once] [--dry-run] [--verbose] [--interval <ms>] [--ipc-path <path>]"
                );
                return Ok(());
            }
            other => unexpected_argument(other)?,
        }
        index += 1;
    }
    if json && !once {
        return usage("--json only works together with run --once");
    }

    let env_client = paths::env_client_id();
    let loaded = load(home, env_client.as_deref()).map_err(fail)?;
    if !window::supported() {
        return runtime(
            "live window monitoring is only available on Windows; use 'onair test --process <name> --title <title>' to try presets here",
        );
    }
    if once {
        return run_once(&loaded, json);
    }
    if !dry_run && loaded.settings.client_id.is_empty() {
        return runtime(format!(
            "client_id is empty: create a Discord application, put its Application ID in {} (or set {CLIENT_ID_ENV}), then run again",
            home.join(CONFIG_FILE).display()
        ));
    }
    run_daemon(
        home,
        &loaded,
        dry_run,
        verbose,
        interval_override.unwrap_or_else(|| loaded.settings.interval_ms()),
        ipc_override.or_else(|| loaded.settings.ipc_path.clone()),
    )
}

fn run_once(loaded: &Loaded, json: bool) -> Result<(), CliError> {
    let now = paths::now_ms();
    let mut engine = Engine::new(&loaded.presets, loaded.settings.idle_clear_seconds);
    let (input, window_json, window_text) = match window::foreground() {
        Some(found) => {
            let text = format!("{} - {}", found.process, found.title);
            let json_value = serde_json::json!({ "process": found.process, "title": found.title });
            (
                Input::Window(Sample {
                    process: found.process,
                    title: found.title,
                }),
                Some(json_value),
                Some(text),
            )
        }
        None => (Input::NoWindow, None, None),
    };
    let idle_seconds = window::idle_seconds();
    let paused = is_paused(&loaded.settings);
    let decision = engine.step(&StepContext {
        input,
        idle_seconds,
        paused,
        now_ms: now,
    });

    if json {
        let (preset, name, activity) = decision_parts(&decision);
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "window": window_json,
                "idle_seconds": idle_seconds,
                "paused": paused,
                "preset": preset,
                "name": name,
                "activity": activity,
            }))
            .expect("once result serializes")
        );
        return Ok(());
    }

    println!(
        "window: {}",
        window_text.unwrap_or_else(|| "(no foreground window)".into())
    );
    if idle_seconds > 0 {
        println!("idle:   {idle_seconds}s");
    }
    if paused {
        println!("paused: a paused_when_running process is running");
    }
    match decision {
        Decision::Show {
            preset_id,
            preset_name,
            activity,
        } => {
            println!("preset: {preset_id} ({preset_name})");
            print_activity(&activity, "  ");
        }
        Decision::Keep | Decision::Clear => println!("nothing would be shown"),
    }
    Ok(())
}

fn run_daemon(
    home: &Path,
    loaded: &Loaded,
    dry_run: bool,
    verbose: bool,
    interval_ms: u64,
    ipc_path: Option<PathBuf>,
) -> Result<(), CliError> {
    if let Err(err) = fs::create_dir_all(home) {
        return runtime(format!("cannot create {}: {err}", home.display()));
    }
    let mut engine = Engine::new(&loaded.presets, loaded.settings.idle_clear_seconds);
    let mut sink = if dry_run {
        None
    } else {
        Some(DiscordSink::new(
            loaded.settings.client_id.clone(),
            ipc_path,
        ))
    };

    let stop = Arc::new(AtomicBool::new(false));
    {
        let stop = Arc::clone(&stop);
        let _ = ctrlc::set_handler(move || stop.store(true, Ordering::SeqCst));
    }

    let started_at_ms = paths::now_ms();
    let mut last_error_logged: Option<String> = None;
    eprintln!(
        "onair {VERSION}: checking the foreground window every {interval_ms} ms{}",
        if dry_run { " (dry run)" } else { "" }
    );

    while !stop.load(Ordering::SeqCst) {
        let tick_started = Instant::now();
        let now = paths::now_ms();
        let input = match window::foreground() {
            Some(found) => Input::Window(Sample {
                process: found.process,
                title: found.title,
            }),
            None => Input::NoWindow,
        };
        let idle_seconds = window::idle_seconds();
        let paused = is_paused(&loaded.settings);
        let decision = engine.step(&StepContext {
            input,
            idle_seconds,
            paused,
            now_ms: now,
        });
        let current: Option<(String, String, Activity)> = engine
            .current()
            .map(|(id, name, activity)| (id.to_string(), name.to_string(), activity.clone()));
        let desired: Option<Activity> = current.as_ref().map(|(_, _, activity)| activity.clone());

        if verbose {
            let label = match &decision {
                Decision::Show { preset_id, .. } => format!("show {preset_id}"),
                Decision::Clear => "clear".into(),
                Decision::Keep => "keep".into(),
            };
            eprintln!(
                "[tick] {label}; idle {idle_seconds}s; paused {paused}; window {}",
                match &current {
                    Some((_, _, activity)) => summarize(activity),
                    None => "none".into(),
                }
            );
        }

        let mut discord_connected = false;
        let mut note: Option<String> = if dry_run {
            Some("dry run: nothing is sent to Discord".into())
        } else {
            None
        };

        if let Some(sink) = sink.as_mut() {
            let delivery = sink.apply(desired.as_ref(), now);
            discord_connected = sink.is_connected();
            match &delivery {
                Delivery::Sent => {
                    if last_error_logged.take().is_some() {
                        eprintln!("Discord connected");
                    }
                    if let Some((preset_id, _, activity)) = &current {
                        eprintln!("showing {preset_id}: {}", summarize(activity));
                    }
                }
                Delivery::Cleared => {
                    if last_error_logged.take().is_some() {
                        eprintln!("Discord connected");
                    }
                    eprintln!("presence cleared");
                }
                Delivery::Refreshed => {
                    if last_error_logged.take().is_some() {
                        eprintln!("Discord connected");
                    }
                    if verbose {
                        eprintln!("refreshed presence");
                    }
                }
                Delivery::Waiting(message) => {
                    if last_error_logged.as_deref() != Some(message.as_str()) {
                        eprintln!("waiting for Discord: {message}");
                        last_error_logged = Some(message.clone());
                    }
                    note = Some(message.clone());
                }
                Delivery::Unchanged => {
                    if let Some(message) = sink.last_error() {
                        note = Some(message.to_string());
                    }
                }
            }
        } else {
            match &decision {
                Decision::Show {
                    preset_id,
                    activity,
                    ..
                } => eprintln!("[dry run] would show {preset_id}: {}", summarize(activity)),
                Decision::Clear => eprintln!("[dry run] would clear the presence"),
                Decision::Keep => {}
            }
        }

        let snapshot = DaemonState {
            pid: std::process::id(),
            version: VERSION.to_string(),
            started_at_ms,
            updated_at_ms: paths::now_ms(),
            dry_run,
            interval_ms,
            discord_connected,
            current: current.map(|(preset, name, activity)| CurrentPresence {
                preset,
                name,
                activity,
            }),
            note,
        };
        if let Err(err) = state::write(home, &snapshot) {
            if verbose {
                eprintln!("cannot write state file: {err}");
            }
        }

        let interval = Duration::from_millis(interval_ms);
        while !stop.load(Ordering::SeqCst) && tick_started.elapsed() < interval {
            let remaining = interval.saturating_sub(tick_started.elapsed());
            thread::sleep(remaining.min(Duration::from_millis(50)));
        }
    }

    if let Some(sink) = sink.as_mut() {
        let delivery = sink.apply(None, paths::now_ms());
        if verbose {
            eprintln!("shutdown: {delivery:?}");
        }
    }
    state::remove(home);
    eprintln!("onair stopped");
    Ok(())
}

fn format_age(seconds: u64) -> String {
    if seconds < 60 {
        format!("{seconds}s")
    } else if seconds < 3600 {
        format!("{}m {:02}s", seconds / 60, seconds % 60)
    } else if seconds < 86_400 {
        format!("{}h {:02}m", seconds / 3600, (seconds % 3600) / 60)
    } else {
        format!("{}d {}h", seconds / 86_400, (seconds % 86_400) / 3600)
    }
}

fn cmd_status(home: &Path, args: &[String]) -> Result<(), CliError> {
    let mut json = false;
    let mut index = 0;
    while index < args.len() {
        let (name, inline) = split_option(&args[index]);
        match name {
            "--json" => {
                no_value(inline, name)?;
                json = true;
            }
            "-h" | "--help" => {
                println!("usage: onair status [--json]");
                return Ok(());
            }
            other => unexpected_argument(other)?,
        }
        index += 1;
    }

    let snapshot = match state::read(home) {
        Ok(Some(snapshot)) => snapshot,
        Ok(None) => {
            if json {
                println!("null");
            } else {
                println!("not running (no state file in {})", home.display());
            }
            return Ok(());
        }
        Err(err) => return runtime(err),
    };

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&snapshot).expect("state serializes")
        );
        return Ok(());
    }

    let now = paths::now_ms();
    let updated_ago = now.saturating_sub(snapshot.updated_at_ms) / 1000;
    let started_ago = now.saturating_sub(snapshot.started_at_ms) / 1000;
    println!(
        "process:  pid {} (onair {}, started {} ago)",
        snapshot.pid,
        snapshot.version,
        format_age(started_ago)
    );
    println!("updated:  {} ago", format_age(updated_ago));
    let stale_after = (snapshot.interval_ms / 1000).max(15) * 4;
    if updated_ago > stale_after {
        println!("note:     the state file is stale; the daemon may have stopped");
    }
    if snapshot.dry_run {
        println!("discord:  dry run (nothing is sent)");
    } else if snapshot.discord_connected {
        println!("discord:  connected");
    } else {
        println!(
            "discord:  not connected{}",
            snapshot
                .note
                .as_ref()
                .map(|note| format!(" ({note})"))
                .unwrap_or_default()
        );
    }
    if snapshot.dry_run {
        if let Some(note) = &snapshot.note {
            println!("note:     {note}");
        }
    }
    match &snapshot.current {
        Some(current) => {
            println!("showing:  {} ({})", current.preset, current.name);
            print_activity(&current.activity, "          ");
        }
        None => println!("showing:  nothing"),
    }
    Ok(())
}

#[cfg(windows)]
fn cmd_autostart(home: &Path, args: &[String]) -> Result<(), CliError> {
    if args.len() != 1 || matches!(args[0].as_str(), "-h" | "--help") {
        println!("usage: onair autostart on|off");
        return if args.len() == 1 {
            Ok(())
        } else {
            usage("autostart needs 'on' or 'off'")
        };
    }
    let action = args[0].as_str();
    if action != "on" && action != "off" {
        return usage(format!("autostart expects 'on' or 'off', got '{action}'"));
    }

    let run_key = "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run";
    if action == "on" {
        let exe = env::current_exe()
            .map_err(|err| CliError::Runtime(format!("cannot find the onair executable: {err}")))?;
        let mut value = format!("\"{}\" run", exe.display());
        if home != paths::default_home() {
            value.push_str(&format!(" --dir \"{}\"", home.display()));
        }
        let status = std::process::Command::new("reg.exe")
            .args([
                "add",
                run_key,
                "/v",
                AUTOSTART_KEY,
                "/t",
                "REG_SZ",
                "/d",
                &value,
                "/f",
            ])
            .status()
            .map_err(|err| CliError::Runtime(format!("cannot run reg.exe: {err}")))?;
        if !status.success() {
            return runtime("reg.exe could not add the startup entry");
        }
        println!("onair will start at sign-in: {value}");
    } else {
        let status = std::process::Command::new("reg.exe")
            .args(["delete", run_key, "/v", AUTOSTART_KEY, "/f"])
            .status()
            .map_err(|err| CliError::Runtime(format!("cannot run reg.exe: {err}")))?;
        if !status.success() {
            return runtime("there was no startup entry to remove");
        }
        println!("removed the onair startup entry");
    }
    Ok(())
}

#[cfg(not(windows))]
fn cmd_autostart(_home: &Path, args: &[String]) -> Result<(), CliError> {
    if args
        .first()
        .is_some_and(|arg| matches!(arg.as_str(), "-h" | "--help"))
    {
        println!("usage: onair autostart on|off (Windows only)");
        return Ok(());
    }
    runtime("autostart is only supported on Windows")
}

fn help_text() -> String {
    format!(
        r#"onair {VERSION} - put what you are watching, listening to and playing on your Discord profile

USAGE:
  onair [--dir <path>] <command> [options]

COMMANDS:
  run        Watch the foreground window and show your presence (Windows)
  init       Create the config folder and write config.toml
  presets    List presets, priorities and where each one comes from
  validate   Check config.toml and presets for problems
  test       Simulate a window and show what would be shown (no Discord needed)
  status     Show what the running daemon last reported
  autostart  on|off: add or remove the Windows sign-in entry
  version    Print the version
  help       Show this help

GLOBAL OPTIONS:
  --dir <path>      Use this folder instead of the default config folder
                    (default: %APPDATA%\onair; also ONAIR_HOME)

RUN OPTIONS:
  --once            Sample the foreground window once, print the result and exit
  --dry-run         Log what would be shown without talking to Discord
  --verbose, -v     Print each tick and delivery details
  --interval <ms>   Override interval_ms for this run (250 to 60000)
  --ipc-path <p>    Override the Discord IPC path (also ipc_path in config)
  --json            With --once: print the result as JSON

INIT OPTIONS:
  --presets         Copy the built-in presets into <dir>\presences for editing
  --force           Replace config.toml and preset copies that already exist

PRESETS / VALIDATE / STATUS OPTIONS:
  --json            Print machine-readable JSON

TEST OPTIONS:
  --process <name>  Process name as the window sampler reports it (for example chrome)
  --title <title>   Window title to test
  --idle <seconds>  Idle time to pretend (default 0)
  --paused          Pretend a paused_when_running process is running
  --json            Print the result as JSON

ENVIRONMENT:
  ONAIR_HOME        Config folder (same as --dir)
  ONAIR_CLIENT_ID   Discord Application ID, overrides client_id in config.toml

EXIT CODES:
  0 success, 1 failure or invalid config, 2 bad usage

Presets live in <dir>\presences\<id>.toml and replace built-in presets with the
same id. Run 'onair init --presets' to get editable copies of every built-in.
"#
    )
}
