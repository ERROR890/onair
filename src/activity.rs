//! The activity payload sent to Discord, with Discord's field limits.

use serde::{Deserialize, Serialize};

pub const MAX_TEXT_BYTES: usize = 128;
pub const MAX_LABEL_BYTES: usize = 32;
pub const MAX_URL_BYTES: usize = 512;
pub const MAX_ASSET_KEY_BYTES: usize = 256;
pub const MAX_BUTTONS: usize = 2;

/// A Discord Rich Presence activity. Empty fields are left out when serialized.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Activity {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamps: Option<Timestamps>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assets: Option<Assets>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub buttons: Vec<Button>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Timestamps {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Assets {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub large_image: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub large_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub small_image: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub small_text: Option<String>,
}

impl Assets {
    pub fn is_empty(&self) -> bool {
        self.large_image.is_none()
            && self.large_text.is_none()
            && self.small_image.is_none()
            && self.small_text.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Button {
    pub label: String,
    pub url: String,
}

/// Cuts a string to at most `max` bytes without splitting a character,
/// ending it with `...` when something was removed.
pub fn truncate_bytes(value: &str, max: usize) -> String {
    if value.len() <= max {
        return value.to_string();
    }
    if max <= 3 {
        let mut out = String::new();
        for ch in value.chars() {
            if out.len() + ch.len_utf8() > max {
                break;
            }
            out.push(ch);
        }
        return out;
    }
    let mut end = max - 3;
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = String::with_capacity(end + 3);
    out.push_str(&value[..end]);
    out.push_str("...");
    out
}

/// Returns true when `url` is an http(s) URL Discord will accept in a button.
pub fn valid_button_url(url: &str) -> bool {
    let scheme_ok = url
        .strip_prefix("https://")
        .is_some_and(|rest| !rest.is_empty())
        || url
            .strip_prefix("http://")
            .is_some_and(|rest| !rest.is_empty());
    scheme_ok
        && url.len() <= MAX_URL_BYTES
        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

impl Activity {
    /// Checks the limits Discord applies to an activity.
    pub fn validate(&self) -> Result<(), String> {
        if self.details.is_none()
            && self.state.is_none()
            && self.timestamps.is_none()
            && self.assets.is_none()
            && self.buttons.is_empty()
        {
            return Err("activity is empty".into());
        }
        for (label, field) in [("details", &self.details), ("state", &self.state)] {
            if let Some(text) = field {
                if text.len() < 2 || text.len() > MAX_TEXT_BYTES {
                    return Err(format!(
                        "{label} must be 2 to {MAX_TEXT_BYTES} bytes, got {}",
                        text.len()
                    ));
                }
            }
        }
        if let Some(assets) = &self.assets {
            for (label, field) in [
                ("large_image", &assets.large_image),
                ("small_image", &assets.small_image),
            ] {
                if let Some(key) = field {
                    if key.is_empty() || key.len() > MAX_ASSET_KEY_BYTES {
                        return Err(format!("{label} must be 1 to {MAX_ASSET_KEY_BYTES} bytes"));
                    }
                }
            }
            for (label, field) in [
                ("large_text", &assets.large_text),
                ("small_text", &assets.small_text),
            ] {
                if let Some(text) = field {
                    if text.len() < 2 || text.len() > MAX_TEXT_BYTES {
                        return Err(format!(
                            "{label} must be 2 to {MAX_TEXT_BYTES} bytes, got {}",
                            text.len()
                        ));
                    }
                }
            }
            if assets.is_empty() {
                return Err("assets is present but empty".into());
            }
        }
        if self.buttons.len() > MAX_BUTTONS {
            return Err(format!("at most {MAX_BUTTONS} buttons are allowed"));
        }
        for button in &self.buttons {
            if button.label.is_empty() || button.label.len() > MAX_LABEL_BYTES {
                return Err(format!(
                    "button label must be 1 to {MAX_LABEL_BYTES} bytes, got {}",
                    button.label.len()
                ));
            }
            if !valid_button_url(&button.url) {
                return Err(format!(
                    "button url '{}' is not a valid http(s) URL",
                    button.url
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_only_present_fields() {
        let activity = Activity {
            details: Some("Watching a video".into()),
            state: Some("on YouTube".into()),
            timestamps: Some(Timestamps {
                start: Some(1_700_000_000_000),
                end: None,
            }),
            assets: Some(Assets {
                large_image: Some("youtube".into()),
                large_text: Some("YouTube".into()),
                small_image: None,
                small_text: None,
            }),
            buttons: vec![Button {
                label: "Open".into(),
                url: "https://example.com/".into(),
            }],
        };
        let json = serde_json::to_value(&activity).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "details": "Watching a video",
                "state": "on YouTube",
                "timestamps": { "start": 1_700_000_000_000u64 },
                "assets": { "large_image": "youtube", "large_text": "YouTube" },
                "buttons": [{ "label": "Open", "url": "https://example.com/" }]
            })
        );
        activity.validate().unwrap();
    }

    #[test]
    fn empty_activity_is_minimal_json() {
        let json = serde_json::to_string(&Activity::default()).unwrap();
        assert_eq!(json, "{}");
        assert!(Activity::default().validate().is_err());
    }

    #[test]
    fn truncation_respects_char_boundaries() {
        assert_eq!(truncate_bytes("short", 10), "short");
        assert_eq!(truncate_bytes("abcdefgh", 6), "abc...");
        assert_eq!(truncate_bytes("ééééé", 8), "éé...");
        assert_eq!(truncate_bytes("abcdef", 2), "ab");
        for text in ["日本語のタイトルです", "emoji 🎮 here", "plain ascii"] {
            for max in 3..30 {
                assert!(truncate_bytes(text, max).len() <= max);
            }
        }
    }

    #[test]
    fn url_validation() {
        assert!(valid_button_url("https://example.com/watch?v=1"));
        assert!(valid_button_url("http://localhost:8080/x"));
        assert!(!valid_button_url("ftp://example.com"));
        assert!(!valid_button_url("https://"));
        assert!(!valid_button_url("https://example.com/a b"));
        assert!(!valid_button_url(&format!(
            "https://example.com/{}",
            "a".repeat(600)
        )));
    }

    #[test]
    fn limits_are_enforced() {
        let mut a = Activity {
            details: Some("x".into()),
            ..Activity::default()
        };
        assert!(a.validate().is_err());
        a.details = Some("x".repeat(129));
        assert!(a.validate().is_err());
        a.details = Some("ok".into());
        a.buttons = vec![
            Button {
                label: "a".into(),
                url: "https://example.com".into(),
            },
            Button {
                label: "b".into(),
                url: "https://example.com".into(),
            },
            Button {
                label: "c".into(),
                url: "https://example.com".into(),
            },
        ];
        assert!(a.validate().is_err());
    }
}
