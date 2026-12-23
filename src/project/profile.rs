//! Profiles (REFERENCE.md §11): groups of tests with a name, each a `[test.<name>]` in `strata.toml`.

use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use super::{MANIFEST_NAME, Manifest, Project, nearest_manifest};
use crate::locate;

/// One `[test.<name>]`, as the manifest gives it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    /// `only`: files and folders, relative to the manifest, `*` standing for any part of a name,
    /// and the line they are listed on. With none, every file.
    pub only: Vec<String>,
    pub only_line: usize,
    /// `under`: only the tests that took less than this when they last ran.
    pub under: Option<Duration>,
    /// `build`: the builds to run, `false` release and `true` debug.
    pub builds: Option<Vec<bool>>,
    /// `timeout`: how long one test may run.
    pub timeout: Option<Duration>,
}

/// A time as a manifest writes it: `100ms` or `30s`.
fn time(text: &str) -> Result<Duration, String> {
    let read = |digits: &str, one: fn(u64) -> Duration| digits.parse::<u64>().ok().filter(|n| *n > 0).map(one);
    let found = match text.strip_suffix("ms") {
        Some(digits) => read(digits, Duration::from_millis),
        None => text.strip_suffix('s').and_then(|digits| read(digits, Duration::from_secs)),
    };
    found.ok_or_else(|| format!("a time is written \"100ms\" or \"30s\", not \"{text}\""))
}

impl Profile {
    /// Read the setting `key`, a text. An error is what is wrong with it.
    pub(super) fn set(&mut self, key: &str, text: &str) -> Result<(), String> {
        match key {
            "under" => self.under = Some(time(text).map_err(|e| format!("`under`: {e}"))?),
            "timeout" => self.timeout = Some(time(text).map_err(|e| format!("`timeout`: {e}"))?),
            "build" => {
                self.builds = Some(match text {
                    "release" => vec![false],
                    "debug" => vec![true],
                    "both" => vec![false, true],
                    _ => return Err(format!("`build` is \"release\", \"debug\" or \"both\", not \"{text}\"")),
                });
            }
            "only" => return Err("`only` is a list: only = [\"tests/audio_*\", \"audio\"]".to_string()),
            _ => return Err(format!("unknown setting `{key}` in [test.{}]; there are `only`, `under`, `build` and `timeout`", self.name)),
        }
        Ok(())
    }

    /// Whether `file`, a path from the manifest's folder, is one of those in `only` or in a folder that is.
    fn takes(&self, file: &Path) -> bool {
        self.only.is_empty() || self.only.iter().any(|pattern| matches(pattern, file))
    }
}

/// Whether `pattern` names `file` or a folder it is in, both relative to the manifest. As in every
/// Windows path, case does not count.
fn matches(pattern: &str, file: &Path) -> bool {
    let parts = |path: &Path| -> Vec<String> {
        path.components().filter(|c| !matches!(c, Component::CurDir)).map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect()
    };
    let (pattern, file) = (parts(Path::new(pattern)), parts(file));
    pattern.len() <= file.len() && pattern.iter().zip(&file).all(|(p, name)| name_matches(p, name))
}

/// Whether `name` is `pattern`, each `*` in which stands for any part of it, or none.
fn name_matches(pattern: &str, name: &str) -> bool {
    let mut pieces = pattern.split('*');
    let Some(mut rest) = name.strip_prefix(pieces.next().unwrap_or("")) else { return false };
    let Some(last) = pieces.next_back() else { return rest.is_empty() };
    // Each piece between two `*` at the first place it is found leaves the most for those after it.
    for piece in pieces {
        match rest.find(piece) {
            Some(at) => rest = &rest[at + piece.len()..],
            None => return false,
        }
    }
    rest.ends_with(last)
}

/// A profile asked for by name, and the folder of the manifest it is in.
pub struct Group {
    pub profile: Profile,
    root: PathBuf,
}

impl Group {
    /// The profile `name` of the manifest at `manifest`. One that is not there is an error, and so is
    /// an entry of its `only` that matches no source file of the manifest's project or projects.
    pub fn of(name: &str, manifest: &Path) -> Result<Group, String> {
        let shown = locate::display(manifest);
        let found = Manifest::load(manifest)?;
        let Some(profile) = found.profiles.iter().find(|p| p.name == name) else {
            let names: Vec<&str> = found.profiles.iter().map(|p| p.name.as_str()).collect();
            let there = if names.is_empty() { "it has none".to_string() } else { format!("there is: {}", names.join(", ")) };
            return Err(format!("{shown}: no profile is named '{name}'; {there}"));
        };
        let group = Group { profile: profile.clone(), root: super::root_of(manifest)? };
        if !profile.only.is_empty() {
            let mut sources = Vec::new();
            for project in &Project::load_all(manifest)?.projects {
                sources.extend(project.sources()?.iter().filter_map(|file| group.within(file)));
            }
            if let Some(nothing) = profile.only.iter().find(|entry| !sources.iter().any(|file| matches(entry, file))) {
                return Err(format!("{shown}:{}: `only` of the profile '{name}' lists \"{nothing}\", which matches no source file", profile.only_line));
            }
        }
        Ok(group)
    }

    /// The profile `name` of the manifest nearest to `folder`.
    pub fn near(name: &str, folder: &Path) -> Result<Group, String> {
        match nearest_manifest(folder)? {
            Some(manifest) => Self::of(name, &manifest),
            None => Err(format!("a profile is in a {MANIFEST_NAME}, and there is none in {} or a folder above", locate::display(folder))),
        }
    }

    /// The path of `file` from the manifest's folder, where it is inside it.
    fn within(&self, file: &Path) -> Option<PathBuf> {
        let file = locate::plain(&locate::identity(file).ok()?);
        file.strip_prefix(&self.root).ok().map(Path::to_path_buf)
    }

    /// Whether the tests of `file` are in the group, their times aside.
    pub fn takes(&self, file: &Path) -> bool {
        self.profile.only.is_empty() || self.within(file).is_some_and(|file| self.profile.takes(&file))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pattern_names_a_file_or_a_folder() {
        let picks = |pattern: &str, file: &str| matches(pattern, Path::new(file));
        for (pattern, file) in [
            ("tests/audio_*", "tests/audio_mix.str"),
            ("tests/audio_*", "tests/audio_mix/deep/a.str"),
            ("audio", "audio/a.str"),
            ("Audio/A.str", "audio\\a.str"),
            ("*", "a.str"),
            ("a*b*c.str", "aXbYbZc.str"),
            ("*_*_*", "a__b_c"),
            ("./audio/", "audio/a.str"),
            ("a*a", "aa"),
        ] {
            assert!(picks(pattern, file), "{pattern} {file}");
        }
        for (pattern, file) in [
            ("audio", "audio2/a.str"),
            ("audio", "tests/audio/a.str"),
            ("tests/audio_*", "tests/audio.str"),
            ("a.str/b", "a.str"),
            ("a*a", "a"),
            ("ab*ba", "aba"),
            ("*/x.str", "x.str"),
        ] {
            assert!(!picks(pattern, file), "{pattern} {file}");
        }
    }

    #[test]
    fn a_time_is_whole_and_above_nothing() {
        assert_eq!(time("100ms"), Ok(Duration::from_millis(100)));
        assert_eq!(time("30s"), Ok(Duration::from_secs(30)));
        for text in ["", "s", "ms", "30", "0s", "0ms", "1.5s", "-1s", "1m", "1 s", "99999999999999999999s"] {
            assert!(time(text).is_err(), "{text}");
        }
    }
}
