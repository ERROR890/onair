# Preset reference

A preset is a small TOML file that tells onair two things:

1. Which window belongs to it (`[match]`): a process name pattern and a window title pattern.
2. What to show when it matches (`[activity]`): the text, image, timestamp and optional buttons sent to Discord.

Built-in presets are compiled into `onair`. Files in `<config folder>/presences/<id>.toml` replace the built-in preset with the same id, or add a new preset when the id is new. The config folder is `%APPDATA%\onair` on Windows unless `--dir` or `ONAIR_HOME` says otherwise.

Run `onair init --presets` to copy every built-in preset into `presences/` so you can read and edit them. `onair validate` checks every file and lists all problems at once.

## File layout

```toml
name = "Notepad"                    # required, 1 to 60 characters shown in "onair presets"
description = "The file open in Notepad."   # optional, up to 240 characters
kind = "other"                      # game | video | music | other (default: other)
priority = 30                       # optional, 0 to 100 (default: from kind)
enabled = true                      # optional, default true

[match]
process = "notepad"                 # required, regex, case-insensitive
title = '^(?P<file>.+) - Notepad$'  # required, regex, case-sensitive
exclude_title = '^Notepad$'         # optional, regex, case-sensitive

[activity]
details = "Writing {file|cut:80}"   # template
state = "in Notepad"                # template
large_image = "notes"               # asset key
large_text = "Notepad"              # template
small_image = "pencil"              # asset key
small_text = "onair"                # template
timestamp = "since_start"           # "since_start" or "none" (default "none")

[[activity.buttons]]
label = "Open Notepad"
url = "https://example.com/notes"
```

Unknown keys are rejected, so typos are reported instead of silently ignored. A preset id is the file name without `.toml`, must be 1 to 48 characters, start with a lowercase letter or digit, and contain only lowercase letters, digits, `-` and `_`.

## Matching

### `match.process`

The foreground window's process is normalized first: the folder and `.exe` are removed and the name is lowercased. `C:\Program Files\Google\Chrome\Application\chrome.exe` becomes `chrome`. The pattern is then tested as a case-insensitive, unanchored regular expression against that name. Common forms:

- `"chrome"` matches `chrome` anywhere in the name.
- `"(?:chrome|chromium|msedge|firefox)"` matches any of those browsers.
- `"^(?:code|cursor)$"` matches exactly `code` or `cursor`, not `code-insiders`.
- `"(?:javaw|java)"` matches Minecraft's launcher process names.

### `match.title`

The window title is the text as Windows displays it, including any browser suffix or unread prefix. The pattern is a case-sensitive regular expression, unanchored unless you add `^` and `$`. Named groups become template fields:

```toml
title = '^(?P<video>.+?) [-–—] YouTube(?: [-–—] (?:Google Chrome|Mozilla Firefox))?$'
```

- Syntax is the Rust `regex` crate: no lookaround and no backreferences.
- Use `(?P<name>...)` for a named capture. The captured text is trimmed of surrounding whitespace before use.
- Optional groups that did not participate act as empty fields.
- Non-capturing groups `(?:...)` and inline flags such as `(?i)` work as usual.
- Titles from browsers often end with ` - Google Chrome`, ` - Mozilla Firefox` or ` - Personal - Microsoft Edge`. The built-in browser presets account for the common forms. If your browser adds a different suffix, copy the preset and adjust the pattern.

### `match.exclude_title`

An optional case-sensitive regex. If it matches the title, the preset does not match, even when the other two patterns do. It is useful for excluding player or website chrome windows that reuse the same process, such as `Netflix` or `Minecraft Launcher`.

### Choosing between matches

All enabled presets are tried. The engine then picks:

1. The matching preset with the highest priority. A preset's `priority` is its own value, else the value in `[priorities]` in `config.toml`, else the default for its `kind`.
2. On equal priority, the preset that is already on screen stays, so your status does not change between equally valid matches. With nothing on screen yet, the alphabetically first preset id wins.

Default priorities: `game` 80, `video` 60, `music` 40, `other` 20.

A preset is skipped when `enabled = false` in the file or when its id is in `disabled` in `config.toml`.

## Activity

| Key | Type | Notes |
| --- | --- | --- |
| `details` | template | First text line. At least one of `details` or `state` is required. |
| `state` | template | Second text line. |
| `large_image` | asset key | No spaces. Upload the same key under Art Assets in your Discord application. |
| `large_text` | template | Tooltip for the large image. |
| `small_image` | asset key | No spaces. |
| `small_text` | template | Tooltip for the small image. |
| `timestamp` | `"since_start"` or `"none"` | Sends the start time of the current session. Default `none`. |
| `buttons` | array of tables | Up to 2 buttons. Not every Discord client shows them. |

### Template syntax

Activity fields and button values are templates. `{name}` is replaced with a field, and `{{` or `}}` produce literal braces. A field can be followed by filters separated by `|`:

| Filter | Effect |
| --- | --- |
| `upper` | Uppercase the value. |
| `lower` | Lowercase the value. |
| `trim` | Remove leading and trailing whitespace. |
| `cut:N` | Truncate to at most `N` bytes, without splitting a character, adding `...` when text was removed. |

Example: `{artist|upper|cut:40}`.

Available fields:

- Every named capture in `match.title`.
- `process`: the normalized process name.
- `title`: the raw window title.
- `preset`: the preset's `name`.
- `preset_id`: the preset's id.

Every field a template uses must exist in `match.title` or be one of the built-in names above. `validate` and every command that loads presets report unknown fields right away instead of leaving a blank in your status.

After rendering:

- Details and state are trimmed. A value shorter than 2 bytes is dropped. If both end up empty, the preset shows nothing and the window counts as unmatched.
- Details and state are capped at 128 bytes using the same character-safe truncation as `cut`.
- Image tooltips are capped at 128 bytes.

### Images

`large_image` and `small_image` are keys you define on your Discord application under Rich Presence > Art Assets. onair cannot upload images for you. If a key does not exist on the application, Discord simply shows no image for it; the text still appears. Built-in presets use these keys:

`youtube`, `youtube_music`, `twitch`, `netflix`, `spotify`, `vlc`, `mpv`, `minecraft`, `vscode`, `roblox_studio`.

### Buttons

```toml
[[activity.buttons]]
label = "Open in browser"
url = "https://example.com/watch?v={video_id}"
```

- At most 2 buttons per preset.
- `label`: template, trimmed, capped at 32 bytes. Must not be empty after rendering.
- `url`: template. The rendered value must be an `http://` or `https://` URL of at most 512 bytes, otherwise that button is skipped. A literal URL is checked at load time.
- Button labels and URLs may use the same fields and filters as the text fields.

### Timestamps

With `timestamp = "since_start"`, onair sends the Unix time in milliseconds when the current session began. The start time stays fixed while you move between videos, tracks or files inside the same preset. It resets when you switch to another preset, when the presence is cleared for a while (idle, pause, no matching window) and starts again, or when you restart the daemon.

## Limits

| Item | Limit |
| --- | --- |
| Preset id | 1 to 48 characters, lowercase letters, digits, `-`, `_` |
| Name | 1 to 60 characters |
| Description | Up to 240 characters |
| Priority | 0 to 100 |
| Details, state | 128 bytes each after rendering; at least one must be non-empty |
| Image key | 256 bytes, no whitespace |
| Image tooltip | 128 bytes after rendering |
| Buttons | At most 2 |
| Button label | 32 bytes |
| Button URL | 512 bytes, `http` or `https` |

## Examples

### Override a built-in preset

Copy `youtube.toml` from `presences/` after `onair init --presets`, or create `%APPDATA%\onair\presences\youtube.toml`:

```toml
name = "YouTube"
description = "A video open in a supported browser."
kind = "video"
priority = 65

[match]
process = '(?:chrome|chromium|msedge|firefox|brave|opera|vivaldi|arc|zen|librewolf)'
title = '^(?:\(\d+\+?\)\s+)?(?P<video>.+?)\s[-–—]\sYouTube(?: [-–—] (?:(?:Personal|Work|Private|Guest|Profile \d+)\s[-–—]\s)?(?:Google Chrome|Chromium|Microsoft Edge|Mozilla Firefox|Brave|Opera|Vivaldi|Arc|Zen|LibreWolf))?$'

[activity]
details = "Watching {video|cut:100}"
state = "on YouTube"
large_image = "youtube"
large_text = "YouTube"

[[activity.buttons]]
label = "Watch on YouTube"
url = "https://www.youtube.com/"
```

### Add a new preset with two buttons

```toml
name = "MusicBee"
description = "The track playing in MusicBee."
kind = "music"
priority = 45

[match]
process = "musicbee"
title = '^(?P<track>.+?)\s[-–—]\s(?P<artist>.+?)\s[-–—]\sMusicBee$'

[activity]
details = "{track|cut:100}"
state = "by {artist|cut:60}"
large_image = "music"
large_text = "MusicBee"
timestamp = "since_start"

[[activity.buttons]]
label = "Artist"
url = "https://www.last.fm/music/{artist}"

[[activity.buttons]]
label = "Search"
url = "https://duckduckgo.com/?q={track}"
```

### Pause while recording

This belongs in `config.toml`, not in a preset:

```toml
paused_when_running = ["obs64", "obs32", "zoom", "discord"]
```

Process names are normalized the same way as `match.process`: no folder, no `.exe`, case-insensitive.

## Testing a preset

```powershell
onair validate
onair test --process chrome --title "Rust in 100 Seconds - YouTube - Google Chrome"
onair test --process chrome --title "Rust in 100 Seconds - YouTube - Google Chrome" --json
onair presets --json
```

`onair test` runs the same matching and rendering code as the daemon, including pause (`--paused`) and idle (`--idle 900`) handling, without opening Discord. When the output is not what you expect:

- Confirm the process name with `onair run --once --json`, which shows the real foreground process and title.
- Remember `match.process` sees the lowercased file name without `.exe`.
- Remember `match.title` is case-sensitive. Start with a loose pattern, test, then tighten it.
- Run `onair validate` after every edit.
