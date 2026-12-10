//! Profiles in the UI: resolving a configured [`Profile`] into the
//! [`LaunchSpec`] the server runs, the labels the tab bar's profile list and
//! the Tab menu show, and the command palette's "New Tab: <name>" entries.

use jetty_config::{Chord, Profile, ProfileCwd, ProfileSplit, profile_bindings};
use jetty_protocol::{LaunchCwd, LaunchSpec, SessionView, SplitDir, TerminalId};

use crate::menus::{Command, profile_chord_label};
use crate::palette::{PaletteContext, PaletteEntry, PaletteSource, PaletteTarget};

/// The launch for `profile`: its command (empty for the user's shell), its
/// environment as pairs sorted by name, its agent id and name, and where it
/// starts. A `Current` folder is `focused`'s folder (the server's default
/// with no focused terminal); a fixed `~` or `~/…` is expanded against
/// `home` (the server's default when `home` is unknown); an absolute path
/// is sent as given.
#[must_use]
pub fn launch_spec(
    profile: &Profile,
    focused: Option<TerminalId>,
    home: Option<&str>,
    shell_integration: bool,
) -> LaunchSpec {
    let mut spec = LaunchSpec::default();
    spec.profile.clone_from(&profile.name);
    spec.command = profile.command.clone().unwrap_or_default();
    spec.cwd = match &profile.cwd {
        ProfileCwd::Fixed(path) => fixed_cwd(path, home),
        // `Current` and any future kind: the focused terminal's folder.
        _ => focused.map_or(LaunchCwd::Default, LaunchCwd::FromTerminal),
    };
    // A `BTreeMap` iterates in key order.
    spec.env = profile
        .env
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    spec.shell_integration = shell_integration;
    spec.agent.clone_from(&profile.agent);
    spec
}

/// The launch a split starts: a shell in the same place. `from` names the profile the split
/// terminal was launched from.
///
/// - That profile again, when its `split` says `duplicate`, or says nothing and the profile runs
///   a shell (no `command`, no `agent`).
/// - Otherwise the default profile (`default` indexes `profiles`), unless it hosts an agent: a
///   split never starts a second agent, so that gives the user's shell, with no profile.
///
/// It starts in `cwd_from`'s folder whatever the profile's `cwd` says.
#[must_use]
pub fn split_launch(
    profiles: &[Profile],
    from: Option<&str>,
    default: usize,
    cwd_from: Option<TerminalId>,
    home: Option<&str>,
    shell_integration: bool,
) -> LaunchSpec {
    let duplicate = from
        .and_then(|name| profiles.iter().find(|p| p.name == name))
        .filter(|p| splits_into_itself(p));
    let profile = duplicate.or_else(|| profiles.get(default).filter(|p| p.agent.is_none()));
    let mut spec = if let Some(p) = profile {
        launch_spec(p, cwd_from, home, shell_integration)
    } else {
        let mut spec = LaunchSpec::default();
        spec.shell_integration = shell_integration;
        spec
    };
    spec.cwd = cwd_from.map_or(LaunchCwd::Default, LaunchCwd::FromTerminal);
    spec
}

/// Whether a split of a terminal started from `p` starts `p` again.
fn splits_into_itself(p: &Profile) -> bool {
    match p.split {
        Some(ProfileSplit::Duplicate) => p.agent.is_none(),
        None => p.command.is_none() && p.agent.is_none(),
        // `Default` and any future kind.
        _ => false,
    }
}

/// The launch that reopens the closed session `s`: `Ok(None)` when it ran no
/// profile, else the profile of that name resolved as for any launch (the
/// server keeps no profile table; it uses the record's folder, not the
/// profile's). `Err(name)` when the profile no longer exists.
///
/// # Errors
/// The profile's name, when `profiles` has no profile of that name.
pub fn reopen_launch(
    s: &SessionView,
    profiles: &[Profile],
    home: Option<&str>,
    shell_integration: bool,
) -> Result<Option<LaunchSpec>, String> {
    let Some(name) = s.profile.as_deref() else {
        return Ok(None);
    };
    profiles
        .iter()
        .find(|p| p.name == name)
        .map(|p| Some(launch_spec(p, None, home, shell_integration)))
        .ok_or_else(|| name.to_owned())
}

/// A fixed folder: `~` and `~/…` expanded against `home`, else as given.
fn fixed_cwd(path: &str, home: Option<&str>) -> LaunchCwd {
    let rest = if path == "~" {
        ""
    } else if let Some(rest) = path.strip_prefix("~/") {
        rest
    } else {
        return LaunchCwd::Path(path.to_owned());
    };
    let Some(home) = home.filter(|h| !h.is_empty()) else {
        return LaunchCwd::Default;
    };
    let home = home.trim_end_matches('/');
    LaunchCwd::Path(match (home.is_empty(), rest.is_empty()) {
        (true, true) => "/".to_owned(),
        (_, true) => home.to_owned(),
        (_, false) => format!("{home}/{rest}"),
    })
}

/// What a profile's row shows: its icon, if any, then its name.
#[must_use]
pub fn item_text(profile: &Profile) -> String {
    match profile.icon.as_deref() {
        Some(icon) if !icon.is_empty() => format!("{icon}  {}", profile.name),
        _ => profile.name.clone(),
    }
}

/// One row of the tab bar's profile list, built when the settings load (not
/// every frame).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileLabel {
    /// The icon and name ([`item_text`]).
    pub text: String,
    /// The profile's shortcut, as "Ctrl+Shift+L".
    pub shortcut: Option<String>,
}

/// The rows of the profile list, one per profile, in order.
#[must_use]
pub fn profile_labels(profiles: &[Profile], bindings: &[(Chord, usize)]) -> Vec<ProfileLabel> {
    profiles
        .iter()
        .enumerate()
        .map(|(i, p)| ProfileLabel {
            text: item_text(p),
            shortcut: profile_chord_label(bindings, i),
        })
        .collect()
}

/// Command palette entries "New Tab: <name>", one per configured profile,
/// with the profile's shortcut, then (while a pane has focus) "Split with
/// Profile: <name>", splitting it right. Registered by the composition root
/// after the built-in actions.
pub struct ProfileSource;

impl PaletteSource for ProfileSource {
    fn entries(&self, cx: &PaletteContext<'_>, out: &mut Vec<PaletteEntry>) {
        // The settings loader rejects bad shortcuts; a mismatch shows none.
        let bindings = profile_bindings(&cx.settings.profiles, cx.bindings).unwrap_or_default();
        out.extend(
            cx.settings
                .profiles
                .iter()
                .enumerate()
                .map(|(i, p)| PaletteEntry {
                    label: format!("New Tab: {}", p.name),
                    keywords: format!("profile {}", p.name),
                    shortcut: profile_chord_label(&bindings, i),
                    target: PaletteTarget::Command(Command::NewTabWith(i)),
                }),
        );
        if let Some(t) = cx.focused {
            out.extend(
                cx.settings
                    .profiles
                    .iter()
                    .enumerate()
                    .map(|(i, p)| PaletteEntry {
                        label: format!("Split with Profile: {}", p.name),
                        keywords: format!("split pane profile {}", p.name),
                        shortcut: None,
                        target: PaletteTarget::Command(Command::SplitWith(t, SplitDir::Right, i)),
                    }),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jetty_config::{
        ProfileCwd, ProfileSplit, Settings, default_bindings, default_profiles, parse_chord,
    };
    use jetty_protocol::{LaunchCwd, SplitDir};

    use crate::palette::{ActionSource, Palette};

    /// A split is a shell in the same place, and never a second agent.
    #[test]
    fn a_split_duplicates_a_shell_profile_else_starts_the_default() {
        let focus = Some(TerminalId::from(4));
        let here = LaunchCwd::FromTerminal(TerminalId::from(4));
        let split = |profiles: &[Profile], from: Option<&str>, default: usize| {
            split_launch(profiles, from, default, focus, Some("/home/u"), true)
        };
        let mut notes = Profile::default();
        notes.name = "Notes".into();
        notes.cwd = ProfileCwd::Fixed("~/notes".into());
        notes.env.insert("K".into(), "v".into());
        let mut ssh = Profile::default();
        ssh.name = "Box".into();
        ssh.command = Some(vec!["ssh".into(), "box".into()]);
        let mut profiles = default_profiles();
        profiles.extend([notes, ssh]);

        // A shell profile is duplicated, env and all, in the focused folder
        // (not its own fixed one).
        let spec = split(&profiles, Some("Notes"), 0);
        assert_eq!(spec.profile, "Notes");
        assert_eq!(spec.env, [("K".to_owned(), "v".to_owned())]);
        assert_eq!(spec.cwd, here);
        // An agent profile, a command profile, an unknown name or none: the
        // default profile.
        for from in [Some("Claude Code here"), Some("Box"), Some("Gone"), None] {
            let spec = split(&profiles, from, 0);
            assert_eq!(spec.profile, "Shell", "{from:?}");
            assert_eq!(spec.cwd, here, "{from:?}");
        }
        // `split = "duplicate"` connects again; `"default"` does not duplicate.
        profiles[3].split = Some(ProfileSplit::Duplicate);
        assert_eq!(split(&profiles, Some("Box"), 0).command, ["ssh", "box"]);
        profiles[2].split = Some(ProfileSplit::Default);
        assert_eq!(split(&profiles, Some("Notes"), 0).profile, "Shell");
        // An agent default profile gives the user's shell, no profile.
        let spec = split(&profiles, Some("Claude Code here"), 1);
        assert_eq!(spec.profile, "");
        assert_eq!(spec.command, Vec::<String>::new());
        assert_eq!(spec.agent, None);
        assert_eq!(spec.cwd, here);
        assert!(spec.shell_integration);
    }

    #[test]
    fn profile_limits_are_the_wire_caps() {
        // jetty-config cannot depend on jetty-protocol (both are leaf crates),
        // so it repeats the numbers; a profile that loads must pass the
        // server's launch validation.
        assert_eq!(jetty_config::MAX_PROFILE_ARGS, jetty_protocol::MAX_ARGS);
        assert_eq!(jetty_config::MAX_PROFILE_TEXT, jetty_protocol::MAX_ARG);
        assert_eq!(jetty_config::MAX_PROFILE_ENV, jetty_protocol::MAX_ENV);
        assert_eq!(
            jetty_config::MAX_PROFILE_AGENT,
            jetty_protocol::MAX_AGENT_ID
        );
    }

    #[test]
    fn a_profile_at_every_config_limit_passes_launch_validation() {
        use jetty_config::{MAX_PROFILE_ARGS, MAX_PROFILE_ENV, MAX_PROFILE_TEXT};
        let x = "x".repeat(MAX_PROFILE_TEXT);
        let mut p = Profile::default();
        p.name = "n".repeat(64);
        p.command = Some(vec![x.clone(); MAX_PROFILE_ARGS]);
        p.cwd = ProfileCwd::Fixed(format!("/{}", &x[1..]));
        p.env = (0..MAX_PROFILE_ENV)
            .map(|i| (format!("K{i}"), x.clone()))
            .collect();
        p.agent = Some("a".repeat(64));
        let spec = launch_spec(&p, None, None, true);
        let msg = jetty_protocol::ClientMsg::Launch {
            spec,
            place: jetty_protocol::LaunchPlace::NewTab,
        };
        assert_eq!(jetty_protocol::validate_client_msg(&msg), Ok(()));
    }

    #[test]
    fn reopen_launch_resolves_by_name_and_reports_a_missing_profile() {
        let mut p = Profile::default();
        p.name = "Claude Code here".into();
        p.command = Some(vec!["claude".into()]);
        let profiles = [p];
        let mut s = SessionView::default();
        assert_eq!(reopen_launch(&s, &profiles, None, true), Ok(None));

        s.profile = Some("Claude Code here".into());
        let spec = reopen_launch(&s, &profiles, None, false)
            .unwrap()
            .expect("a launch");
        assert_eq!(spec.profile, "Claude Code here");
        assert_eq!(spec.command, ["claude"]);
        assert!(!spec.shell_integration);

        s.profile = Some("Gone".into());
        assert_eq!(
            reopen_launch(&s, &profiles, None, true),
            Err("Gone".to_owned())
        );
    }

    fn t(n: u64) -> TerminalId {
        TerminalId::from(n)
    }

    fn with_cwd(cwd: ProfileCwd) -> Profile {
        let mut p = Profile::default();
        p.name = "p".into();
        p.cwd = cwd;
        p
    }

    fn cwd_of(cwd: ProfileCwd, focused: Option<TerminalId>, home: Option<&str>) -> LaunchCwd {
        launch_spec(&with_cwd(cwd), focused, home, true).cwd
    }

    #[test]
    fn launch_spec_resolves_cwd_and_home() {
        let home = Some("/home/u");
        assert_eq!(
            cwd_of(ProfileCwd::Current, Some(t(4)), home),
            LaunchCwd::FromTerminal(t(4))
        );
        assert_eq!(cwd_of(ProfileCwd::Current, None, home), LaunchCwd::Default);
        assert_eq!(
            cwd_of(ProfileCwd::Fixed("~/logs".into()), Some(t(4)), home),
            LaunchCwd::Path("/home/u/logs".into())
        );
        assert_eq!(
            cwd_of(ProfileCwd::Fixed("~".into()), None, home),
            LaunchCwd::Path("/home/u".into())
        );
        assert_eq!(
            cwd_of(ProfileCwd::Fixed("~/x".into()), Some(t(4)), None),
            LaunchCwd::Default
        );
        assert_eq!(
            cwd_of(ProfileCwd::Fixed("/srv".into()), Some(t(4)), None),
            LaunchCwd::Path("/srv".into())
        );
        // A trailing slash on HOME does not double up.
        assert_eq!(
            cwd_of(ProfileCwd::Fixed("~/logs".into()), None, Some("/home/u/")),
            LaunchCwd::Path("/home/u/logs".into())
        );

        let mut p = with_cwd(ProfileCwd::Current);
        p.name = "Logs".into();
        p.env.insert("ZED".into(), "1".into());
        p.env.insert("ALPHA".into(), "2".into());
        let spec = launch_spec(&p, None, home, false);
        assert_eq!(spec.command, Vec::<String>::new());
        assert_eq!(
            spec.env,
            vec![("ALPHA".into(), "2".into()), ("ZED".into(), "1".into())]
        );
        assert!(!spec.shell_integration);
        assert_eq!(spec.agent, None);
        assert_eq!(spec.profile, "Logs");

        let claude = &default_profiles()[1];
        let spec = launch_spec(claude, Some(t(2)), home, true);
        assert_eq!(spec.command, vec!["claude".to_owned()]);
        assert_eq!(spec.agent.as_deref(), Some("claude-code"));
        assert_eq!(spec.profile, "Claude Code here");
        assert!(spec.shell_integration);
        assert_eq!(spec.cwd, LaunchCwd::FromTerminal(t(2)));
    }

    #[test]
    fn profile_source_lists_each_profile_as_new_tab() {
        let mut s = Settings::default();
        s.profiles = default_profiles();
        s.profiles[1].shortcut = Some("ctrl+shift+l".into());
        let b = default_bindings();
        let cx = PaletteContext {
            settings: &s,
            bindings: &b,
            workspaces: &[],
            active_tab: None,
            focused: None,
            movable_pane: None,
        };
        let mut out = Vec::new();
        ProfileSource.entries(&cx, &mut out);
        let rows: Vec<_> = out
            .iter()
            .map(|e| (e.label.as_str(), e.shortcut.as_deref(), e.target.clone()))
            .collect();
        assert_eq!(
            rows,
            vec![
                (
                    "New Tab: Shell",
                    Some("Ctrl+Shift+1"),
                    PaletteTarget::Command(Command::NewTabWith(0))
                ),
                (
                    "New Tab: Claude Code here",
                    Some("Ctrl+Shift+L"),
                    PaletteTarget::Command(Command::NewTabWith(1))
                ),
            ]
        );
        assert_eq!(out[1].keywords, "profile Claude Code here");

        let mut all = Vec::new();
        ActionSource.entries(&cx, &mut all);
        ProfileSource.entries(&cx, &mut all);
        let mut p = Palette::new(all);
        p.set_query("claude");
        assert_eq!(
            p.chosen().map(|e| e.target.clone()),
            Some(PaletteTarget::Command(Command::NewTabWith(1)))
        );
    }

    #[test]
    fn profile_source_lists_split_with_profile_when_a_pane_has_focus() {
        let s = Settings::default();
        let b = default_bindings();
        let mut cx = PaletteContext {
            settings: &s,
            bindings: &b,
            workspaces: &[],
            active_tab: None,
            focused: None,
            movable_pane: None,
        };
        let splits = |cx: &PaletteContext<'_>| {
            let mut out = Vec::new();
            ProfileSource.entries(cx, &mut out);
            out.into_iter()
                .filter(|e| e.label.starts_with("Split"))
                .map(|e| (e.label, e.target))
                .collect::<Vec<_>>()
        };
        assert_eq!(splits(&cx), []);
        cx.focused = Some(t(4));
        assert_eq!(
            splits(&cx),
            [
                (
                    "Split with Profile: Shell".to_owned(),
                    PaletteTarget::Command(Command::SplitWith(t(4), SplitDir::Right, 0))
                ),
                (
                    "Split with Profile: Claude Code here".to_owned(),
                    PaletteTarget::Command(Command::SplitWith(t(4), SplitDir::Right, 1))
                ),
            ]
        );
    }

    #[test]
    fn profile_labels_show_icon_name_and_shortcut() {
        let mut ps = default_profiles();
        ps[1].shortcut = Some("ctrl+shift+l".into());
        let chord = parse_chord("ctrl+shift+l").unwrap();
        let labels = profile_labels(&ps, &[(chord, 1)]);
        assert_eq!(labels[0].text, ">_  Shell");
        assert_eq!(labels[0].shortcut, None);
        assert_eq!(labels[1].text, "*  Claude Code here");
        assert_eq!(labels[1].shortcut.as_deref(), Some("Ctrl+Shift+L"));
    }

    #[test]
    fn built_in_icons_render_in_the_chrome_font() {
        // The chrome uses Inter with egui's default fonts behind it: a glyph
        // they all lack is drawn as a box. Buttons and menu rows (the New
        // list's profile rows among them) use the proportional family; the
        // New button's "▾" is checked with the chrome's other glyphs in
        // `chrome`'s tests.
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::chrome::fonts());
        let mut out = ctx.run_ui(egui::RawInput::default(), |_| {});
        out.textures_delta.clear();
        let proportional = egui::FontId::proportional(14.0);
        for p in default_profiles() {
            let icon = p.icon.unwrap_or_default();
            assert!(
                ctx.fonts_mut(|f| f.has_glyphs(&proportional, &icon)),
                "{icon:?} has no glyph in the chrome font"
            );
        }
    }
}
