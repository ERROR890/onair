//! The decision loop, separated from the clock, the window and Discord so it
//! can be tested with plain values.
//!
//! Each call to [`Engine::step`] takes what the desktop looks like right now
//! and answers one of three things:
//!
//! * `Show`: a preset matched and the activity to display changed.
//! * `Clear`: something was showing and should be removed.
//! * `Keep`: nothing to do.
//!
//! Rules: the highest priority match wins; on a tie the preset already on
//! screen stays, so the card does not jump. While paused or idle, nothing is
//! shown. Switching presets restarts `timestamp = "since_start"`; changing the
//! details of the same preset keeps the original start time.

use std::collections::HashMap;

use crate::activity::Activity;
use crate::presets::{CompiledPreset, PresetSet, normalize_process};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sample {
    pub process: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    /// A foreground window worth looking at.
    Window(Sample),
    /// No foreground window (for example the lock screen).
    NoWindow,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepContext {
    pub input: Input,
    pub idle_seconds: u64,
    pub paused: bool,
    pub now_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Show {
        preset_id: String,
        preset_name: String,
        activity: Box<Activity>,
    },
    Clear,
    Keep,
}

#[derive(Debug, Clone)]
struct Session {
    preset_id: String,
    preset_name: String,
    since_ms: u64,
    activity: Activity,
}

pub struct Engine {
    presets: Vec<CompiledPreset>,
    idle_clear_seconds: u64,
    session: Option<Session>,
}

impl Engine {
    /// `presets` must already have config overrides applied. Disabled presets
    /// are skipped.
    pub fn new(set: &PresetSet, idle_clear_seconds: u64) -> Engine {
        Engine {
            presets: set
                .ordered()
                .into_iter()
                .filter(|preset| preset.enabled)
                .cloned()
                .collect(),
            idle_clear_seconds,
            session: None,
        }
    }

    pub fn step(&mut self, ctx: &StepContext) -> Decision {
        let suppressed = ctx.paused
            || (self.idle_clear_seconds > 0 && ctx.idle_seconds >= self.idle_clear_seconds);
        let sample = match (&ctx.input, suppressed) {
            (Input::Window(sample), false) => Some(sample),
            _ => None,
        };
        let Some(sample) = sample else {
            return self.clear();
        };

        let process = normalize_process(&sample.process);
        let current_id = self.session.as_ref().map(|s| s.preset_id.as_str());
        let mut best: Option<(&CompiledPreset, HashMap<String, String>)> = None;
        for preset in &self.presets {
            let Some(vars) = preset.matches(&process, &sample.title) else {
                continue;
            };
            let better = match &best {
                None => true,
                Some((best_preset, _)) => {
                    preset.priority > best_preset.priority
                        || (preset.priority == best_preset.priority
                            && current_id == Some(preset.id.as_str())
                            && best_preset.id != preset.id)
                }
            };
            if better {
                best = Some((preset, vars));
            }
        }

        let Some((preset, vars)) = best else {
            return self.clear();
        };
        let same_preset = self
            .session
            .as_ref()
            .is_some_and(|s| s.preset_id == preset.id);
        let since_ms = match &self.session {
            Some(session) if same_preset => session.since_ms,
            _ => ctx.now_ms,
        };
        let Some(activity) = preset.render(&vars, since_ms) else {
            return self.clear();
        };
        if same_preset
            && self
                .session
                .as_ref()
                .is_some_and(|session| session.activity == activity)
        {
            return Decision::Keep;
        }

        self.session = Some(Session {
            preset_id: preset.id.clone(),
            preset_name: preset.name.clone(),
            since_ms,
            activity: activity.clone(),
        });
        Decision::Show {
            preset_id: preset.id.clone(),
            preset_name: preset.name.clone(),
            activity: Box::new(activity),
        }
    }

    fn clear(&mut self) -> Decision {
        if self.session.take().is_some() {
            Decision::Clear
        } else {
            Decision::Keep
        }
    }

    /// The preset and activity currently on screen, if any.
    pub fn current(&self) -> Option<(&str, &str, &Activity)> {
        self.session.as_ref().map(|session| {
            (
                session.preset_id.as_str(),
                session.preset_name.as_str(),
                &session.activity,
            )
        })
    }

    pub fn preset_count(&self) -> usize {
        self.presets.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Input::{NoWindow, Window};
    use std::fs;
    use std::path::PathBuf;

    fn temp_home(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("onair-engine-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("presences")).unwrap();
        dir
    }

    fn window(title: &str) -> Input {
        window_in("chrome", title)
    }

    fn window_in(process: &str, title: &str) -> Input {
        Window(Sample {
            process: process.into(),
            title: title.into(),
        })
    }

    fn ctx(input: Input, now_ms: u64) -> StepContext {
        StepContext {
            input,
            idle_seconds: 0,
            paused: false,
            now_ms,
        }
    }

    fn shown(decision: &Decision) -> (&str, &Activity) {
        match decision {
            Decision::Show {
                preset_id,
                activity,
                ..
            } => (preset_id.as_str(), activity.as_ref()),
            other => panic!("expected Show, got {other:?}"),
        }
    }

    #[test]
    fn shows_and_keeps_until_something_changes() {
        let mut engine = Engine::new(&PresetSet::builtin(), 900);
        assert!(engine.current().is_none());

        let d = engine.step(&ctx(
            window("Rust in 100 Seconds - YouTube - Google Chrome"),
            1000,
        ));
        let (id, activity) = shown(&d);
        assert_eq!(id, "youtube");
        assert_eq!(
            activity.details.as_deref(),
            Some("Watching Rust in 100 Seconds")
        );
        assert_eq!(activity.state.as_deref(), Some("on YouTube"));
        assert_eq!(engine.current().unwrap().0, "youtube");

        // Same window again: nothing to do, timestamps stay put.
        assert_eq!(
            engine.step(&ctx(
                window("Rust in 100 Seconds - YouTube - Google Chrome"),
                3000
            )),
            Decision::Keep
        );
        // Another video in the same preset: re-render, same session start.
        let d = engine.step(&ctx(window("Async Rust - YouTube - Google Chrome"), 5000));
        let (_, activity) = shown(&d);
        assert_eq!(activity.details.as_deref(), Some("Watching Async Rust"));
        assert!(activity.timestamps.is_none());
        // Switching presets and back gives a fresh start time.
        let _ = engine.step(&ctx(
            window_in("code", "lib.rs - onair - Visual Studio Code"),
            6000,
        ));
        assert_eq!(engine.current().unwrap().0, "vscode");
        assert_eq!(engine.step(&ctx(NoWindow, 7000)), Decision::Clear);
        assert!(engine.current().is_none());
        assert_eq!(engine.step(&ctx(NoWindow, 8000)), Decision::Keep);
    }

    #[test]
    fn timestamp_keeps_session_start_across_detail_changes() {
        let home = temp_home("since");
        fs::write(
            home.join("presences/song.toml"),
            "name = \"Song\"\n[match]\nprocess = \"music\"\ntitle = '^(?P<t>.+)$'\n[activity]\ndetails = \"{t}\"\ntimestamp = \"since_start\"\n",
        )
        .unwrap();
        let (set, issues) = PresetSet::load(&home);
        assert!(issues.is_empty());
        let mut engine = Engine::new(&set, 0);
        let sample = |title: &str| {
            Window(Sample {
                process: "music.exe".into(),
                title: title.into(),
            })
        };
        let d = engine.step(&ctx(sample("first"), 10_000));
        assert_eq!(shown(&d).1.timestamps.as_ref().unwrap().start, Some(10_000));
        let d = engine.step(&ctx(sample("second"), 12_000));
        assert_eq!(shown(&d).1.timestamps.as_ref().unwrap().start, Some(10_000));
        assert_eq!(engine.step(&ctx(sample("second"), 14_000)), Decision::Keep);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn higher_priority_wins_and_ties_keep_the_current_preset() {
        let home = temp_home("priority");
        fs::write(
            home.join("presences/alpha.toml"),
            "name = \"Alpha\"\npriority = 50\n[match]\nprocess = \"app\"\ntitle = '^both$'\n[activity]\ndetails = \"From alpha\"\n",
        )
        .unwrap();
        fs::write(
            home.join("presences/beta.toml"),
            "name = \"Beta\"\npriority = 50\n[match]\nprocess = \"app\"\ntitle = '^(?:both|only beta)$'\n[activity]\ndetails = \"From beta\"\n",
        )
        .unwrap();
        fs::write(
            home.join("presences/top.toml"),
            "name = \"Top\"\npriority = 90\n[match]\nprocess = \"app\"\ntitle = '^both$'\n[activity]\ndetails = \"From top\"\n",
        )
        .unwrap();
        let (mut set, issues) = PresetSet::load(&home);
        assert!(issues.is_empty());
        let app = |title: &str| {
            Window(Sample {
                process: "app".into(),
                title: title.into(),
            })
        };

        // Initially alpha wins the tie by id and loses to top's priority.
        let mut engine = Engine::new(&set, 0);
        assert_eq!(shown(&engine.step(&ctx(app("both"), 1))).0, "top");

        // With top disabled, beta starts on its own and then keeps the tie.
        let mut disabled = std::collections::BTreeSet::new();
        disabled.insert("top".to_string());
        assert!(
            set.apply_settings(&disabled, &std::collections::BTreeMap::new())
                .is_empty()
        );
        let mut engine = Engine::new(&set, 0);
        assert_eq!(shown(&engine.step(&ctx(app("only beta"), 1))).0, "beta");
        assert_eq!(engine.step(&ctx(app("both"), 2)), Decision::Keep);
        assert_eq!(engine.current().unwrap().0, "beta");

        // A fresh engine has no current preset, so the tie goes to alpha.
        let mut fresh = Engine::new(&set, 0);
        assert_eq!(shown(&fresh.step(&ctx(app("both"), 1))).0, "alpha");
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn paused_and_idle_clear_once_then_resume_fresh() {
        let home = temp_home("pause");
        fs::write(
            home.join("presences/clock.toml"),
            "name = \"Clock\"\n[match]\nprocess = \"app\"\ntitle = '^(?P<t>.+)$'\n[activity]\ndetails = \"{t}\"\ntimestamp = \"since_start\"\n",
        )
        .unwrap();
        let (set, _) = PresetSet::load(&home);
        let mut engine = Engine::new(&set, 60);
        let app = || {
            Window(Sample {
                process: "app".into(),
                title: "working".into(),
            })
        };

        let mut c = ctx(app(), 1000);
        let _ = engine.step(&c);
        // Idle below the threshold: still fine.
        c.idle_seconds = 59;
        assert_eq!(engine.step(&c), Decision::Keep);
        // Idle at the threshold: clear once.
        c.idle_seconds = 60;
        assert_eq!(engine.step(&c), Decision::Clear);
        assert!(engine.current().is_none());
        assert_eq!(engine.step(&c), Decision::Keep);
        // Back at the keyboard: new session with a new start time.
        c.idle_seconds = 0;
        c.now_ms = 9000;
        let d = engine.step(&c);
        assert_eq!(shown(&d).1.timestamps.as_ref().unwrap().start, Some(9000));

        // Paused behaves the same, and pausing with nothing shown is Keep.
        c.paused = true;
        assert_eq!(engine.step(&c), Decision::Clear);
        assert_eq!(engine.step(&c), Decision::Keep);
        c.paused = false;
        c.now_ms = 20_000;
        let d = engine.step(&c);
        assert_eq!(shown(&d).1.timestamps.as_ref().unwrap().start, Some(20_000));
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn zero_idle_timeout_disables_idle_clearing() {
        let mut engine = Engine::new(&PresetSet::builtin(), 0);
        let c = ctx(window("Clip - YouTube - Google Chrome"), 1);
        let _ = engine.step(&c);
        let mut idle = c.clone();
        idle.idle_seconds = 1_000_000;
        assert_eq!(engine.step(&idle), Decision::Keep);
    }

    #[test]
    fn unmatched_window_clears_existing_presence() {
        let mut engine = Engine::new(&PresetSet::builtin(), 900);
        let _ = engine.step(&ctx(window("Clip - YouTube - Google Chrome"), 1));
        assert_eq!(engine.step(&ctx(window("Terminal"), 2)), Decision::Clear);
        assert_eq!(engine.step(&ctx(window("Terminal"), 3)), Decision::Keep);
    }

    #[test]
    fn disabled_presets_are_never_shown() {
        let (mut set, _) = PresetSet::load(&std::env::temp_dir().join("onair-engine-none"));
        let mut disabled = std::collections::BTreeSet::new();
        disabled.insert("youtube".to_string());
        assert!(
            set.apply_settings(&disabled, &std::collections::BTreeMap::new())
                .is_empty()
        );
        let mut engine = Engine::new(&set, 900);
        assert_eq!(
            engine.step(&ctx(window("Clip - YouTube - Google Chrome"), 1)),
            Decision::Keep
        );
        assert!(engine.current().is_none());
    }
}
