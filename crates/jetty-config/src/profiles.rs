//! Launch profiles: named commands, working directories and environments.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer};

use crate::keys::{self, Action, Chord};
use crate::settings::ConfigError;

/// Where a profile's terminal starts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum ProfileCwd {
    /// The focused terminal's directory (default).
    #[default]
    Current,
    /// A fixed directory: `"~"`, `"~/…"` or an absolute path, unexpanded.
    Fixed(String),
}

impl<'de> Deserialize<'de> for ProfileCwd {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        if s == "current" {
            Ok(Self::Current)
        } else if s == "~" || s.starts_with("~/") || std::path::Path::new(&s).is_absolute() {
            Ok(Self::Fixed(s))
        } else {
            Err(serde::de::Error::custom(format!(
                "invalid cwd {s:?}: expected \"current\", \"~\", \"~/…\" or an absolute path"
            )))
        }
    }
}

/// A launchable profile (`[[profiles]]` in the config file).
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct Profile {
    /// Unique display name, 1 to 64 characters.
    pub name: String,
    /// Program and arguments; `None` runs the user's shell.
    pub command: Option<Vec<String>>,
    /// Starting directory.
    pub cwd: ProfileCwd,
    /// Extra environment variables, applied before Jetty's own.
    pub env: BTreeMap<String, String>,
    /// Short glyph shown in menus, at most 4 characters.
    pub icon: Option<String>,
    /// Chord that launches this profile.
    pub shortcut: Option<String>,
    /// Opaque agent adapter id, `[a-z0-9_-]{1,64}`.
    pub agent: Option<String>,
}

/// The built-in profiles: `Shell` and `Claude Code here`.
#[must_use]
pub fn default_profiles() -> Vec<Profile> {
    vec![
        Profile {
            name: "Shell".to_owned(),
            icon: Some(">_".to_owned()),
            ..Profile::default()
        },
        Profile {
            name: "Claude Code here".to_owned(),
            command: Some(vec!["claude".to_owned()]),
            // Not "✳": egui's default fonts (the window chrome) lack it.
            icon: Some("*".to_owned()),
            agent: Some("claude-code".to_owned()),
            ..Profile::default()
        },
    ]
}

/// Resolves each profile's `shortcut` to a chord and the profile's index.
///
/// # Errors
/// [`ConfigError::Binding`] for an unparsable chord, a bare Ctrl+letter chord,
/// or two profiles on the same chord.
pub fn profile_bindings(profiles: &[Profile]) -> Result<Vec<(Chord, usize)>, ConfigError> {
    let mut out: Vec<(Chord, usize)> = Vec::new();
    for (i, p) in profiles.iter().enumerate() {
        let Some(text) = &p.shortcut else { continue };
        let what = format!("profile {:?} shortcut = {text:?}", p.name);
        let chord =
            keys::parse_chord(text).map_err(|e| ConfigError::Binding(format!("{what}: {e}")))?;
        keys::check_reserved(&chord, &what)?;
        if let Some((_, j)) = out.iter().find(|(c, _)| *c == chord) {
            return Err(ConfigError::Binding(format!(
                "profiles {:?} and {:?} have the same shortcut",
                profiles[*j].name, p.name
            )));
        }
        out.push((chord, i));
    }
    Ok(out)
}

/// Most arguments in a profile's `command`: the wire's cap on a launch
/// (`jetty_protocol::MAX_ARGS`), so a profile that loads always launches.
pub const MAX_PROFILE_ARGS: usize = 256;
/// Longest argument, env name or value, or `cwd`, in bytes
/// (`jetty_protocol::MAX_ARG`).
pub const MAX_PROFILE_TEXT: usize = 4096;
/// Most `env` pairs (`jetty_protocol::MAX_ENV`).
pub const MAX_PROFILE_ENV: usize = 256;
/// Longest agent id, in bytes (`jetty_protocol::MAX_AGENT_ID`).
pub const MAX_PROFILE_AGENT: usize = 64;

fn valid_agent_id(s: &str) -> bool {
    (1..=MAX_PROFILE_AGENT).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

/// Checks what a profile sends in a launch against the wire's caps: the
/// counts and byte lengths, and no NUL in any text.
fn check_launch_caps(p: &Profile) -> Result<(), String> {
    let text = |field: &str, s: &str| {
        if s.len() > MAX_PROFILE_TEXT {
            Err(format!(
                "{field} is {} bytes, over the limit of {MAX_PROFILE_TEXT}",
                s.len()
            ))
        } else if s.contains('\0') {
            Err(format!("{field} holds a NUL character"))
        } else {
            Ok(())
        }
    };
    let args = p.command.as_deref().unwrap_or_default();
    if args.len() > MAX_PROFILE_ARGS {
        return Err(format!(
            "command has {} arguments, over the limit of {MAX_PROFILE_ARGS}",
            args.len()
        ));
    }
    for arg in args {
        text("a command argument", arg)?;
    }
    if let ProfileCwd::Fixed(cwd) = &p.cwd {
        text("cwd", cwd)?;
    }
    if p.env.len() > MAX_PROFILE_ENV {
        return Err(format!(
            "env has {} variables, over the limit of {MAX_PROFILE_ENV}",
            p.env.len()
        ));
    }
    for (key, value) in &p.env {
        text("an env name", key)?;
        text(&format!("env {key:.64?}"), value)?;
    }
    if p.icon.as_deref().is_some_and(|i| i.contains('\0')) {
        return Err("icon holds a NUL character".to_owned());
    }
    Ok(())
}

/// Checks the profile list: names, commands, env, icon, agent, shortcuts
/// (against each other and against `action_bindings`) and `default_profile`.
pub(crate) fn validate(
    profiles: &[Profile],
    action_bindings: &[(Chord, Action)],
    default_profile: Option<&str>,
) -> Result<(), String> {
    if profiles.is_empty() {
        return Err("profiles must contain at least one profile".to_owned());
    }
    for (i, p) in profiles.iter().enumerate() {
        let n = p.name.chars().count();
        if !(1..=64).contains(&n) {
            return Err(format!(
                "profile {:?}: name must be 1 to 64 characters, not {n}",
                p.name
            ));
        }
        if profiles[..i].iter().any(|o| o.name == p.name) {
            return Err(format!("duplicate profile name {:?}", p.name));
        }
        let what = format!("profile {:?}", p.name);
        if p.name.contains('\0') {
            return Err(format!("{what}: name holds a NUL character"));
        }
        if let Some(cmd) = &p.command
            && cmd.first().is_none_or(String::is_empty)
        {
            return Err(format!("{what}: command must name a program"));
        }
        if let Some(key) = p.env.keys().find(|k| k.is_empty() || k.contains('=')) {
            return Err(format!(
                "{what}: env name {key:?} must be non-empty and contain no '='"
            ));
        }
        check_launch_caps(p).map_err(|e| format!("{what}: {e}"))?;
        if let Some(icon) = &p.icon
            && icon.chars().count() > 4
        {
            return Err(format!("{what}: icon {icon:?} is longer than 4 characters"));
        }
        if let Some(agent) = &p.agent
            && !valid_agent_id(agent)
        {
            return Err(format!(
                "{what}: agent {agent:?} must match [a-z0-9_-]{{1,64}}"
            ));
        }
    }
    let chords = profile_bindings(profiles).map_err(|e| e.to_string())?;
    for (chord, i) in &chords {
        if let Some((_, action)) = action_bindings.iter().find(|(c, _)| c == chord) {
            return Err(format!(
                "profile {:?}: shortcut clashes with the {} action",
                profiles[*i].name,
                action.name()
            ));
        }
    }
    if let Some(name) = default_profile
        && !profiles.iter().any(|p| p.name == name)
    {
        return Err(format!("default_profile {name:?} names no profile"));
    }
    Ok(())
}
