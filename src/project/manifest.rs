//! Reading `strata.toml`.
//!
//! The file is a small part of TOML: sections, text values, and lists of text. Every manifest
//! is valid TOML. Anything the reader does not know (a section, a key, a kind of value) is an
//! error naming the line, so a misspelt setting is never silently ignored.

use std::path::{Component, Path, PathBuf};

use super::profile::Profile;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetKind {
    Exe,
    Gui,
    Dll,
    /// A library of modules for other code to import: no `main`, no output file.
    Kit,
    /// A workspace of kits released as one (SPEC.md): its members' modules are
    /// `kit.<megakit>.<member>.<module>`, and it has no modules of its own.
    Megakit,
}

impl TargetKind {
    /// Whether this kind produces a program, and so needs a `main` entry point.
    pub fn needs_main(&self) -> bool {
        matches!(self, TargetKind::Exe | TargetKind::Gui)
    }

    fn from_text(text: &str) -> Option<Self> {
        match text {
            "exe" => Some(TargetKind::Exe),
            "gui" => Some(TargetKind::Gui),
            "dll" => Some(TargetKind::Dll),
            "kit" => Some(TargetKind::Kit),
            "megakit" => Some(TargetKind::Megakit),
            _ => None,
        }
    }
}

/// The `[package]` section: one program or one kit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Package {
    pub name: String,
    /// Any text. It is compared for equality and never interpreted, so `1.4.0` and
    /// `0.0.15a build 000098` are both versions.
    pub version: String,
    pub kind: TargetKind,
    /// The file a program starts from, relative to the manifest's folder. A kit has none: all
    /// the modules under its `src` folder are the kit.
    pub entry: Option<PathBuf>,
    /// `stack`: the stack the program's threads get, in bytes, when it is not the default.
    /// Only a program has one; a library runs on the threads of the program that loads it.
    pub stack: Option<u64>,
    /// Whether the manifest gave `version`; a megakit's member may not (SPEC.md).
    pub version_given: bool,
    /// `license`: the licence the package is offered under, an SPDX expression
    /// (`"MIT OR Apache-2.0"`). The compiler keeps it as written; rails' `audit` reads it.
    pub license: Option<String>,
    /// `files`: files and folders that go with the program, relative to the manifest's folder and
    /// inside it (`project::files`).
    pub files: Vec<PathBuf>,
    /// `objects`: the object files, and `.lib`s of them, that the package's `extern "obj"` functions are
    /// in, relative to the manifest's folder and inside it.
    pub objects: Vec<PathBuf>,
    /// `icon`: a program's `.ico` file, relative to the manifest's folder and inside it.
    pub icon: Option<PathBuf>,
    /// `description`: what the package is, in a few words, which Windows shows of a program.
    pub description: Option<String>,
}

/// A whole manifest. A file may hold a package, a workspace, or both.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Manifest {
    pub package: Option<Package>,
    /// `[dependencies]`: installed kits this package uses, by name and exact version, in the
    /// order written.
    pub dependencies: Vec<(String, String)>,
    /// `[dev-dependencies]`: kits used from the folder they are in, while neither is released
    /// (M326): name and folder, relative to the manifest's and allowed outside it.
    pub dev_dependencies: Vec<(String, PathBuf)>,
    /// `[workspace] members`: folders, relative to the manifest's, each holding a package.
    pub members: Option<Vec<PathBuf>>,
    /// `[rails]`: rails' settings for this project, each name, text and line, in the order
    /// written. The compiler keeps them for rails, which reads and checks them (M333): rails is
    /// self-contained, and the compiler carries no knowledge of its checks.
    pub rails: Vec<(String, String, usize)>,
    /// A packed megakit's `[member-siblings]` and `[member-kits]`, written by `strata kit pack`
    /// (M336): for each kit member, the members and the outside kits its modules import.
    pub member_siblings: Vec<(String, Vec<String>)>,
    pub member_kits: Vec<(String, Vec<String>)>,
    /// Each `[test.<name>]`, in the order written.
    pub profiles: Vec<Profile>,
}

impl Manifest {
    /// The `[rails]` setting `name`, as written.
    pub fn rails_setting(&self, name: &str) -> Option<&str> {
        self.rails.iter().find(|(n, _, _)| n == name).map(|(_, v, _)| v.as_str())
    }
}

enum Value {
    Text(String),
    List(Vec<String>),
}

impl Manifest {
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = crate::locate::read_text(path).map_err(|e| format!("failed to read {}: {e}", crate::locate::display(path)))?;
        Self::parse(&text).map_err(|(line, message)| format!("{}:{line}: {message}", crate::locate::display(path)))
    }

    /// Read a manifest's text. An error is the line it is on and what is wrong.
    pub fn parse(text: &str) -> Result<Self, (usize, String)> {
        let mut manifest = Manifest::default();
        let (mut name, mut version, mut kind, mut entry) = (None, None, None, None);
        let mut stack: Option<(usize, u64)> = None;
        let mut license: Option<String> = None;
        let mut files: Option<Vec<PathBuf>> = None;
        let mut objects: Option<Vec<PathBuf>> = None;
        let mut icon: Option<(usize, PathBuf)> = None;
        let mut description: Option<String> = None;
        let mut package_line = None;
        let mut section: Option<String> = None;
        // Each section and each setting already read, with its line: neither is given twice.
        let mut sections: Vec<(String, usize)> = Vec::new();
        let mut settings: Vec<(String, String, usize)> = Vec::new();
        // A UTF-8 byte order mark, as Windows PowerShell writes before a file's text, is not
        // part of the manifest (BUG 350), as it is not part of a source file.
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let lines: Vec<&str> = text.lines().collect();
        let mut i = 0;
        while i < lines.len() {
            let line_no = i + 1;
            check_characters(lines[i]).map_err(|message| (line_no, message))?;
            let line = trim(strip_comment(lines[i])).to_string();
            i += 1;
            if line.is_empty() {
                continue;
            }
            if let Some(rest) = line.strip_prefix('[') {
                let Some(title) = rest.strip_suffix(']') else {
                    return Err((line_no, format!("a section is written [name]: {line}")));
                };
                let mut title = trim(title).to_string();
                let profile = match title.strip_prefix("test.") {
                    Some(name) if name.starts_with(['"', '\'']) => Some(read_key(name).map_err(|message| (line_no, message))?),
                    // What a bare one may be is asked below.
                    Some(name) => Some(name.to_string()),
                    None => None,
                };
                if let Some(name) = &profile {
                    // Quoted or bare, it is the same profile.
                    title = format!("test.{name}");
                    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
                        return Err((line_no, format!("\"{name}\" is not a profile's name: use letters, digits, _ and -")));
                    }
                } else if !matches!(title.as_str(), "package" | "dependencies" | "dev-dependencies" | "workspace" | "rails" | "member-siblings" | "member-kits") {
                    return Err((line_no, format!("unknown section [{title}]; there are [package], [dependencies], [dev-dependencies], [workspace], [rails] and [test.<name>]")));
                }
                if let Some((_, first)) = sections.iter().find(|(seen, _)| *seen == title) {
                    return Err((line_no, format!("section [{title}] is given twice; it is already on line {first}")));
                }
                sections.push((title.clone(), line_no));
                if let Some(name) = profile {
                    manifest.profiles.push(Profile { name, ..Profile::default() });
                }
                if title == "package" {
                    package_line = Some(line_no);
                }
                section = Some(title);
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                return Err((line_no, format!("expected `name = value`: {line}")));
            };
            let key = read_key(trim(key)).map_err(|message| (line_no, message))?;
            // A list may run over several lines; gather it up to its closing bracket.
            let mut value = trim(value).to_string();
            while value.starts_with('[') && !list_is_closed(&value).map_err(|message| (i, format!("`{key}`: {message}")))? {
                let Some(next) = lines.get(i) else {
                    return Err((line_no, format!("the list for `{key}` is never closed with ]")));
                };
                check_characters(next).map_err(|message| (i + 1, message))?;
                value.push(' ');
                value.push_str(trim(strip_comment(next)));
                i += 1;
            }
            let value = parse_value(&value).map_err(|message| (line_no, format!("`{key}`: {message}")))?;
            let Some(section) = section.as_deref() else {
                return Err((line_no, format!("`{key}` is not in a section; a manifest starts with [package] or [workspace]")));
            };
            // The same setting twice is a mistake, not a choice of the last one. A kit listed
            // twice in [dependencies] is refused below, in words of its own.
            if !matches!(section, "dependencies" | "dev-dependencies") {
                if let Some((_, _, first)) = settings.iter().find(|(s, k, _)| s == section && *k == key) {
                    return Err((line_no, format!("`{key}` is set twice in [{section}]; it is already set on line {first}")));
                }
                settings.push((section.to_string(), key.clone(), line_no));
            }
            match (section, key.as_str(), value) {
                ("package", "name", Value::Text(v)) => name = Some((line_no, v)),
                ("package", "version", Value::Text(v)) => version = Some((line_no, v)),
                ("package", "entry", Value::Text(v)) => entry = Some((line_no, v)),
                ("package", "kind", Value::Text(v)) => {
                    let Some(k) = TargetKind::from_text(&v) else {
                        return Err((line_no, format!("unknown kind \"{v}\"; a package is \"exe\", \"gui\", \"dll\", \"kit\" or \"megakit\"")));
                    };
                    kind = Some(k);
                }
                ("package", "stack", Value::Text(v)) => {
                    let bytes = crate::linker::parse_stack_size(&v).map_err(|message| (line_no, format!("`stack`: {message}")))?;
                    stack = Some((line_no, bytes));
                }
                ("package", "license", Value::Text(v)) => {
                    if v.trim().is_empty() {
                        return Err((line_no, "`license` is an SPDX expression, such as \"MIT OR Apache-2.0\"".to_string()));
                    }
                    license = Some(v);
                }
                ("package", "icon", Value::Text(v)) => {
                    icon = Some((line_no, inside_path(&v).map_err(|message| (line_no, format!("`icon`: {message}")))?));
                }
                ("package", "description", Value::Text(v)) => description = Some(v),
                ("package", key @ ("files" | "objects"), Value::List(items)) => {
                    let mut listed: Vec<PathBuf> = Vec::new();
                    for item in items {
                        let path = inside_path(&item).map_err(|message| (line_no, format!("`{key}`: \"{item}\" {message}")))?;
                        if listed.contains(&path) {
                            return Err((line_no, format!("`{key}` lists \"{item}\" twice")));
                        }
                        listed.push(path);
                    }
                    *if key == "files" { &mut files } else { &mut objects } = Some(listed);
                }
                ("package", "files", Value::Text(_)) => {
                    return Err((line_no, "`files` is a list: files = [\"theme.css\", \"sounds\"]".to_string()));
                }
                ("package", "objects", Value::Text(_)) => {
                    return Err((line_no, "`objects` is a list: objects = [\"native/sqlite3.obj\"]".to_string()));
                }
                (section, key, value) if section.starts_with("test.") => {
                    let profile = manifest.profiles.last_mut().expect("its section was just read");
                    match (key, value) {
                        ("only", Value::List(items)) => {
                            if items.is_empty() {
                                return Err((line_no, "`only` lists nothing: with no `only`, every file is in the profile".to_string()));
                            }
                            for item in &items {
                                inside_path(item).map_err(|message| (line_no, format!("`only`: \"{item}\" {message}")))?;
                            }
                            (profile.only, profile.only_line) = (items, line_no);
                        }
                        ("under" | "build" | "timeout", Value::List(_)) => return Err((line_no, format!("`{key}` is text, written in quotes"))),
                        (key, Value::Text(text)) => profile.set(key, &text).map_err(|message| (line_no, message))?,
                        (key, Value::List(_)) => profile.set(key, "").map_err(|message| (line_no, message))?,
                    }
                }
                ("rails", key, Value::Text(v)) => manifest.rails.push((key.to_string(), v, line_no)),
                ("rails", key, Value::List(_)) => {
                    return Err((line_no, format!("`{key}` in [rails] is text, written in quotes")));
                }
                ("package", "out", _) => {
                    return Err((
                        line_no,
                        "`out` is no longer a setting: a project's output goes to its build folder".to_string(),
                    ));
                }
                ("package", "name" | "version" | "entry" | "kind" | "stack" | "license" | "icon" | "description", Value::List(_)) => {
                    return Err((line_no, format!("`{key}` is text, written in quotes")));
                }
                ("member-siblings" | "member-kits", member, Value::List(items)) => {
                    let list = if section == "member-siblings" { &mut manifest.member_siblings } else { &mut manifest.member_kits };
                    list.push((member.to_string(), items));
                }
                ("member-siblings" | "member-kits", member, Value::Text(_)) => {
                    return Err((line_no, format!("`{member}` in [{section}] is a list of names")));
                }
                ("dependencies", kit, Value::Text(v)) => {
                    check_dependency_name(kit).map_err(|message| (line_no, message))?;
                    if v.is_empty() {
                        return Err((line_no, format!("`{kit}` needs the version it is used at")));
                    }
                    check_kit_version(&v).map_err(|message| (line_no, message))?;
                    if manifest.dependencies.iter().any(|(n, _)| n == kit) {
                        return Err((line_no, format!("`{kit}` is listed twice")));
                    }
                    manifest.dependencies.push((kit.to_string(), v));
                }
                ("dependencies", kit, Value::List(_)) => {
                    return Err((line_no, format!("`{kit}` is written with its version: {kit} = \"1.0.0\"")));
                }
                ("dev-dependencies", kit, Value::Text(v)) => {
                    check_kit_name(kit).map_err(|message| (line_no, message))?;
                    let folder = relative_path(&v).map_err(|message| (line_no, format!("`{kit}`: {message}")))?;
                    if manifest.dev_dependencies.iter().any(|(n, _)| n == kit) {
                        return Err((line_no, format!("`{kit}` is listed twice")));
                    }
                    manifest.dev_dependencies.push((kit.to_string(), folder));
                }
                ("dev-dependencies", kit, Value::List(_)) => {
                    return Err((line_no, format!("`{kit}` is written with the folder it is in: {kit} = \"../{kit}\"")));
                }
                ("workspace", "members", Value::List(items)) => {
                    let mut members = Vec::new();
                    for item in items {
                        members.push(inside_path(&item).map_err(|message| (line_no, format!("member \"{item}\": {message}")))?);
                    }
                    manifest.members = Some(members);
                }
                ("workspace", "members", Value::Text(_)) => {
                    return Err((line_no, "`members` is a list: members = [\"app\", \"kits/shapes\"]".to_string()));
                }
                (section, key, _) => {
                    return Err((line_no, format!("unknown setting `{key}` in [{section}]")));
                }
            }
        }

        let had_license = license.is_some();
        if let Some(line_no) = package_line {
            let Some((name_line, name)) = name else {
                return Err((line_no, "[package] needs a name".to_string()));
            };
            let kind = kind.unwrap_or(TargetKind::Exe);
            let version_given = version.is_some();
            let version = match version {
                Some((version_line, version)) => {
                    if matches!(kind, TargetKind::Kit | TargetKind::Megakit) {
                        check_kit_version(&version).map_err(|message| (version_line, message))?;
                    }
                    version
                }
                None => "0.1.0".to_string(),
            };
            if matches!(kind, TargetKind::Kit | TargetKind::Megakit) {
                check_kit_name(&name).map_err(|message| (name_line, message))?;
            } else {
                check_name(&name).map_err(|message| (name_line, message))?;
            }
            let entry = match (kind, entry) {
                // A kit is every module under `src`; an entry written by an older scaffold is
                // accepted and not used.
                (TargetKind::Kit, Some((line_no, text))) => {
                    inside_path(&text).map_err(|message| (line_no, format!("`entry`: {message}")))?;
                    None
                }
                (TargetKind::Kit, None) => None,
                (TargetKind::Megakit, Some((line_no, _))) => {
                    return Err((line_no, "a megakit has no `entry`: its kits are its members".to_string()));
                }
                (TargetKind::Megakit, None) => None,
                (_, Some((line_no, text))) => {
                    Some(inside_path(&text).map_err(|message| (line_no, format!("`entry`: {message}")))?)
                }
                (_, None) => Some(PathBuf::from("src").join("main.str")),
            };
            if let Some((stack_line, _)) = stack
                && matches!(kind, TargetKind::Dll | TargetKind::Kit | TargetKind::Megakit)
            {
                let what = if kind == TargetKind::Dll { "a library" } else { "a kit" };
                return Err((
                    stack_line,
                    format!("`stack` is for programs: {what} runs on the threads of the program that uses it, which sets their stack"),
                ));
            }
            if let Some((icon_line, _)) = icon
                && !kind.needs_main()
            {
                return Err((icon_line, format!("`icon` is for programs, and this is {}", if kind == TargetKind::Dll { "a library" } else { "a kit" })));
            }
            manifest.package = Some(Package {
                name,
                version,
                kind,
                entry,
                stack: stack.map(|(_, bytes)| bytes),
                version_given,
                license,
                files: files.unwrap_or_default(),
                objects: objects.unwrap_or_default(),
                icon: icon.map(|(_, path)| path),
                description,
            });
            if kind == TargetKind::Megakit
                && let Some(p) = manifest.package.as_ref().filter(|p| !p.files.is_empty() || !p.objects.is_empty())
            {
                let key = if p.files.is_empty() { "objects" } else { "files" };
                return Err((line_no, format!("a megakit has no `{key}`: each of its members lists its own")));
            }
            if kind == TargetKind::Megakit && manifest.members.is_none() {
                return Err((line_no, "a megakit is a workspace of kits: list them in [workspace] members".to_string()));
            }
        } else if !manifest.dependencies.is_empty() {
            return Err((1, "[dependencies] belongs to a [package], and there is none".to_string()));
        } else if !manifest.dev_dependencies.is_empty() {
            return Err((1, "[dev-dependencies] belongs to a [package], and there is none".to_string()));
        }
        if let Some((kit, _)) = manifest.dev_dependencies.iter().find(|(n, _)| manifest.dependencies.iter().any(|(d, _)| d == n)) {
            return Err((1, format!("`{kit}` is in both [dependencies] and [dev-dependencies]; a kit comes from one place")));
        }
        if package_line.is_none() && had_license {
            return Err((1, "`license` belongs to a [package], and there is none".to_string()));
        }
        if manifest.package.is_none() && manifest.members.is_none() {
            return Err((1, "a manifest has a [package], a [workspace], or both".to_string()));
        }
        Ok(manifest)
    }
}

/// Whether Windows keeps `name` for a device (`CON`, `PRN`, `AUX`, `NUL`, `COM1` to `COM9`,
/// `LPT1` to `LPT9`, in any case and with any extension). Nothing can be written under such a
/// name: a file called `nul.exe` is the null device, and what is written to it is gone.
fn is_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ').to_ascii_uppercase();
    let numbered = |prefix: &str| {
        stem.strip_prefix(prefix).is_some_and(|rest| rest.len() == 1 && matches!(rest.as_bytes()[0], b'1'..=b'9'))
    };
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") || numbered("COM") || numbered("LPT")
}

fn device_name_error(name: &str, what: &str) -> String {
    format!("\"{name}\" cannot be {what}: Windows keeps that name for a device, so no file or folder can have it")
}

/// A kit's name is the middle of `kit.name.module`, so it is written like any other name in
/// source: letters, digits and `_`. It is also the name of the folder the kit is installed in.
pub fn check_kit_name(name: &str) -> Result<(), String> {
    let mut chars = name.chars();
    let starts_well = chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_');
    if !starts_well || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(format!(
            "\"{name}\" is not a kit name: use letters, digits and _, starting with a letter or _"
        ));
    }
    if is_device_name(name) {
        return Err(device_name_error(name, "a kit's name"));
    }
    Ok(())
}

/// A name in `[dependencies]`: a kit's or a megakit's, or one member of a megakit,
/// `<megakit>.<member>` (SPEC.md).
pub fn check_dependency_name(name: &str) -> Result<(), String> {
    match name.split_once('.') {
        Some((mega, member)) => {
            check_kit_name(mega)?;
            check_kit_name(member)
        }
        None => check_kit_name(name),
    }
}

/// A kit's version is also the name of the folder it is installed in, so it has to be one.
/// Nothing else is asked of it: `1.4.0` and `0.0.15a build 000098` are both fine. A folder
/// whose name starts with a dot is the store's own (a kit being copied in), and is not listed
/// as a version, so a version does not start with one.
pub fn check_kit_version(version: &str) -> Result<(), String> {
    let unusable = version.is_empty()
        || version.starts_with([' ', '.'])
        || version.ends_with([' ', '.'])
        || version.chars().any(|c| c.is_control() || "\\/:*?\"<>|".contains(c));
    if unusable {
        return Err(format!(
            "\"{version}\" cannot be a kit's version: it is also a folder name, so it has none of \\ / : * ? \" < > | and does not start or end with a space or a dot"
        ));
    }
    if is_device_name(version) {
        return Err(device_name_error(version, "a kit's version"));
    }
    Ok(())
}

/// A program's name becomes the name of its output file.
pub fn check_name(name: &str) -> Result<(), String> {
    let mut chars = name.chars();
    let starts_well = chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_');
    if !starts_well || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        return Err(format!(
            "\"{name}\" is not a name: use letters, digits, _ and -, starting with a letter or _"
        ));
    }
    if is_device_name(name) {
        return Err(device_name_error(name, "a program's name"));
    }
    Ok(())
}

/// `name`, a part of a path, unless it has a `:`: `C:x` after `./` would be a drive once it stands alone.
fn no_drive(name: &std::ffi::OsStr) -> Result<&std::ffi::OsStr, String> {
    if name.to_string_lossy().contains(':') { Err("has a `:` in it, and no file's name can".to_string()) } else { Ok(name) }
}

/// A path written in a manifest. It must stay inside the manifest's folder: it is relative and
/// never climbs out with `..`.
fn inside_path(text: &str) -> Result<PathBuf, String> {
    let path = Path::new(text);
    if text.is_empty() {
        return Err("is empty".to_string());
    }
    let mut inside = PathBuf::new();
    for part in path.components() {
        match part {
            Component::Normal(name) => inside.push(no_drive(name)?),
            Component::CurDir => {}
            Component::ParentDir => return Err("must stay inside the manifest's folder (no `..`)".to_string()),
            Component::Prefix(_) | Component::RootDir => {
                return Err("must be relative to the manifest's folder".to_string());
            }
        }
    }
    if inside.as_os_str().is_empty() {
        return Err("names no file".to_string());
    }
    Ok(inside)
}

/// A dev dependency's folder: relative to the manifest's, and unlike the manifest's other paths
/// allowed to leave it (`../engine`), since the kit is another project's.
fn relative_path(text: &str) -> Result<PathBuf, String> {
    if text.is_empty() {
        return Err("names no folder".to_string());
    }
    let mut out = PathBuf::new();
    for part in Path::new(text).components() {
        match part {
            Component::Normal(name) => out.push(no_drive(name)?),
            Component::CurDir => {}
            Component::ParentDir => out.push(".."),
            Component::Prefix(_) | Component::RootDir => {
                return Err("is a folder relative to the manifest's, such as \"../engine\"".to_string());
            }
        }
    }
    if out.as_os_str().is_empty() {
        return Err("names the manifest's own folder, not a kit's".to_string());
    }
    Ok(out)
}

/// A line without its comment. A `#` inside quotes is part of the text.
fn strip_comment(line: &str) -> &str {
    let mut quote = None;
    let mut escaped = false;
    for (at, c) in line.char_indices() {
        match quote {
            Some('"') if escaped => escaped = false,
            Some('"') if c == '\\' => escaped = true,
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '#' => return &line[..at],
            None => {}
        }
    }
    line
}

/// `text` without the spaces and tabs around it. They are TOML's only blanks: a no-break space is not one.
fn trim(text: &str) -> &str {
    text.trim_matches([' ', '\t'])
}

/// TOML has no control characters but the tab, in text and comments too.
fn check_characters(line: &str) -> Result<(), String> {
    match line.chars().find(|c| c.is_ascii_control() && *c != '\t') {
        Some(c) => Err(format!("a control character, number {}, cannot be in a manifest", c as u32)),
        None => Ok(()),
    }
}

/// A setting's or a profile's name: letters, digits, `_`, `-` and `.`, or anything in quotes.
fn read_key(key: &str) -> Result<String, String> {
    if key.starts_with(['"', '\'']) {
        let (name, after) = parse_text(key)?;
        return if after.is_empty() { Ok(name) } else { Err(format!("unexpected text after the name: {after}")) };
    }
    if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')) {
        return Err(format!("`{key}` is not a name: use letters, digits, _ and -"));
    }
    // TOML has a name before each `.` and after it.
    if key.split('.').any(str::is_empty) {
        return Err(format!("`{key}` is not a name: a `.` stands between two"));
    }
    Ok(key.to_string())
}

/// Whether a list's text has reached the `]` that closes it (one not inside quotes). A text in it ends on
/// the line it starts on.
fn list_is_closed(text: &str) -> Result<bool, String> {
    let mut quote = None;
    let mut escaped = false;
    for c in text.chars() {
        match quote {
            Some('"') if escaped => escaped = false,
            Some('"') if c == '\\' => escaped = true,
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == ']' => return Ok(true),
            None => {}
        }
    }
    match quote {
        Some(q) => Err(format!("text is never closed with {q}")),
        None => Ok(false),
    }
}

fn parse_value(text: &str) -> Result<Value, String> {
    if let Some(rest) = text.strip_prefix('[') {
        let mut items = Vec::new();
        let mut rest = rest.trim_start_matches([' ', '\t']);
        loop {
            if let Some(after) = rest.strip_prefix(']') {
                if !trim(after).is_empty() {
                    return Err(format!("unexpected text after the list: {}", trim(after)));
                }
                return Ok(Value::List(items));
            }
            let (item, after) = parse_text(rest)?;
            items.push(item);
            rest = after.trim_start_matches([' ', '\t']);
            if let Some(after) = rest.strip_prefix(',') {
                rest = after.trim_start_matches([' ', '\t']);
            } else if !rest.starts_with(']') {
                return Err("list items are separated by commas".to_string());
            }
        }
    }
    let (value, after) = parse_text(text)?;
    if !trim(after).is_empty() {
        return Err(format!("unexpected text after the value: {}", trim(after)));
    }
    Ok(Value::Text(value))
}

/// Read one quoted text from the start of `text`. Returns it and what follows.
fn parse_text(text: &str) -> Result<(String, &str), String> {
    if let Some(rest) = text.strip_prefix('\'') {
        let Some(end) = rest.find('\'') else {
            return Err("text is never closed with '".to_string());
        };
        return Ok((rest[..end].to_string(), &rest[end + 1..]));
    }
    let Some(rest) = text.strip_prefix('"') else {
        return Err(format!("expected text in quotes, found: {text}"));
    };
    let mut value = String::new();
    let mut chars = rest.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '"' => return Ok((value, &rest[at + 1..])),
            '\\' => match chars.next() {
                Some((_, '\\')) => value.push('\\'),
                Some((_, '"')) => value.push('"'),
                Some((_, 'n')) => value.push('\n'),
                Some((_, 't')) => value.push('\t'),
                Some((_, other)) => return Err(format!("unknown escape \\{other}")),
                None => break,
            },
            c => value.push(c),
        }
    }
    Err("text is never closed with \"".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn error_of(text: &str) -> (usize, String) {
        Manifest::parse(text).expect_err("this manifest should be refused")
    }

    #[test]
    fn a_byte_order_mark_before_the_text_is_not_read() {
        let m = Manifest::parse("\u{feff}[package]\nname = \"editor\"\n").unwrap();
        assert_eq!(m.package.unwrap().name, "editor");
        // An error after it still names its own line.
        assert_eq!(error_of("\u{feff}[package]\nname = \"editor\"\nnonsense\n").0, 3);
    }

    #[test]
    fn a_dot_in_a_name_stands_between_two() {
        for name in [".a", "a.", "a..b", "."] {
            let (line, message) = error_of(&format!("[package]\nname = \"editor\"\n[rails]\n{name} = \"1\"\n"));
            assert!(line == 4 && message.contains("stands between two"), "{name}: {message}");
        }
        assert!(Manifest::parse("[package]\nname = \"editor\"\n[dependencies]\ndemo.render = \"1.0\"\n").is_ok());
    }

    #[test]
    fn a_package_is_read_with_its_defaults() {
        let m = Manifest::parse("[package]\nname = \"editor\"\n").unwrap();
        let p = m.package.unwrap();
        assert_eq!((p.name.as_str(), p.version.as_str(), p.kind), ("editor", "0.1.0", TargetKind::Exe));
        assert_eq!(p.entry, Some(PathBuf::from("src").join("main.str")));
        assert!(m.dependencies.is_empty() && m.members.is_none());
    }

    #[test]
    fn every_setting_is_read() {
        let text = "# an editor\n[package]\nname = \"editor\"   # the name\nversion = \"0.0.15a build 000098\"\nkind = 'gui'\nentry = \"src/app/start.str\"\n\n[dependencies]\njson = \"1.4.0\"\n\"rich_text\" = \"2.0.0-rc.1\"\n";
        let m = Manifest::parse(text).unwrap();
        let p = m.package.unwrap();
        assert_eq!(p.version, "0.0.15a build 000098");
        assert_eq!(p.kind, TargetKind::Gui);
        assert_eq!(p.entry, Some(PathBuf::from("src").join("app").join("start.str")));
        assert_eq!(
            m.dependencies,
            [("json".to_string(), "1.4.0".to_string()), ("rich_text".to_string(), "2.0.0-rc.1".to_string())]
        );
    }

    #[test]
    fn dev_dependencies_name_a_kit_by_its_folder() {
        let m = Manifest::parse("[package]\nname = \"game\"\n[dev-dependencies]\nengine = \"../strata3d/kits/engine\"\n").unwrap();
        assert_eq!(m.dev_dependencies, vec![("engine".to_string(), PathBuf::from("..").join("strata3d").join("kits").join("engine"))]);
        let err = |t: &str| Manifest::parse(t).unwrap_err().1;
        assert!(err("[package]\nname = \"g\"\n[dev-dependencies]\nengine = \"C:/engine\"\n").contains("relative to the manifest's"));
        assert!(err("[package]\nname = \"g\"\n[dev-dependencies]\ne = \"../e\"\ne = \"../f\"\n").contains("`e` is listed twice"));
        assert!(err("[package]\nname = \"g\"\n[dependencies]\ne = \"1.0.0\"\n[dev-dependencies]\ne = \"../e\"\n").contains("in both [dependencies] and [dev-dependencies]"));
        assert!(err("[workspace]\nmembers = []\n[dev-dependencies]\ne = \"../e\"\n").contains("[dev-dependencies] belongs to a [package]"));
    }

    #[test]
    fn a_workspace_lists_its_members_on_one_line_or_several() {
        let one = Manifest::parse("[workspace]\nmembers = [\"app\", \"kits/shapes\"]\n").unwrap();
        let several = Manifest::parse("[workspace]\nmembers = [\n    \"app\",   # the program\n    \"kits/shapes\",\n]\n").unwrap();
        assert_eq!(one.members, Some(vec![PathBuf::from("app"), PathBuf::from("kits").join("shapes")]));
        assert_eq!(one, several);
        assert!(one.package.is_none());
        let both = Manifest::parse("[workspace]\nmembers = []\n[package]\nname = \"root\"\n").unwrap();
        assert!(both.package.is_some() && both.members == Some(vec![]));
    }

    #[test]
    fn a_licence_and_the_licences_accepted_are_kept_as_written() {
        let m = Manifest::parse("[package]\nname = \"game\"\nlicense = \"MIT OR Apache-2.0\"\n[rails]\nlicenses = \"MIT OR Apache-2.0 OR BSD-3-Clause\"\n").unwrap();
        assert_eq!(m.package.as_ref().unwrap().license.as_deref(), Some("MIT OR Apache-2.0"));
        assert_eq!(m.rails_setting("licenses"), Some("MIT OR Apache-2.0 OR BSD-3-Clause"));
        assert!(error_of("[package]\nname = \"game\"\nlicense = \"\"\n").1.contains("SPDX expression"));
        // `[rails]` is rails' to read: the compiler keeps each setting and its line.
        let r = Manifest::parse("[package]\nname = \"game\"\n[rails]\nseeds = \"20\"\nmemory = \"moderate\"\n").unwrap();
        assert_eq!(r.rails, vec![("seeds".to_string(), "20".to_string(), 4), ("memory".to_string(), "moderate".to_string(), 5)]);
        assert!(error_of("[package]\nname = \"game\"\n[rails]\nlicenses = [\"MIT\"]\n").1.contains("is text, written in quotes"));
    }

    #[test]
    fn a_kit_has_no_entry() {
        let m = Manifest::parse("[package]\nname = \"shapes\"\nkind = \"kit\"\n").unwrap();
        assert_eq!(m.package.unwrap().entry, None);
        // An entry written by an older scaffold is accepted and not used.
        let m = Manifest::parse("[package]\nname = \"shapes\"\nentry = \"src/kit.str\"\nkind = \"kit\"\n").unwrap();
        assert_eq!(m.package.unwrap().entry, None);
    }

    #[test]
    fn what_is_not_known_is_refused_with_its_line() {
        assert_eq!(error_of("[package]\nname = \"a\"\nnmae = \"b\"\n").0, 3);
        assert!(error_of("[package]\nname = \"a\"\nnmae = \"b\"\n").1.contains("unknown setting `nmae` in [package]"));
        assert!(error_of("[pakage]\nname = \"a\"\n").1.contains("unknown section [pakage]"));
        assert!(error_of("name = \"a\"\n").1.contains("is not in a section"));
        assert!(error_of("[package]\nname = \"a\"\nkind = \"exee\"\n").1.contains("unknown kind \"exee\""));
        assert!(error_of("[package]\nname = a\n").1.contains("expected text in quotes"));
        assert!(error_of("[package]\nname = \"a\n").1.contains("never closed"));
        assert!(error_of("[package]\nname = \"a\" extra\n").1.contains("unexpected text after the value"));
        assert!(error_of("[package]\nversion = \"1\"\n").1.contains("needs a name"));
        assert!(error_of("[package]\nname = \"has space\"\n").1.contains("is not a name"));
        // A program may be `my-app`; a kit is named in source, so it may not.
        assert!(Manifest::parse("[package]\nname = \"my-app\"\n").is_ok());
        assert!(error_of("[package]\nname = \"my-kit\"\nkind = \"kit\"\n").1.contains("is not a kit name"));
        assert!(error_of("[package]\nname = \"a\"\n[dependencies]\nrich-text = \"1\"\n").1.contains("is not a kit name"));
        assert!(error_of("[package]\nname = \"a\"\n[dependencies]\njson = \"1\"\njson = \"2\"\n").1.contains("listed twice"));
        assert!(error_of("[package]\nname = \"a\"\n[dependencies]\njson = \"\"\n").1.contains("needs the version"));
        assert!(error_of("[dependencies]\njson = \"1\"\n").1.contains("belongs to a [package]"));
        assert!(error_of("# nothing\n").1.contains("has a [package], a [workspace], or both"));
        assert!(error_of("[workspace]\nmembers = \"app\"\n").1.contains("`members` is a list"));
        assert!(error_of("[workspace]\nmembers = [\"app\"\n").1.contains("never closed with ]"));
    }

    #[test]
    fn nothing_is_given_twice() {
        let (line, message) = error_of("[package]\nname = \"first\"\nname = \"second\"\n");
        assert_eq!((line, message.as_str()), (3, "`name` is set twice in [package]; it is already set on line 2"));
        // Quoted or bare, it is the same setting.
        assert_eq!(error_of("[package]\nname = \"a\"\nkind = \"gui\"\n\"kind\" = \"exe\"\n").0, 4);
        assert!(error_of("[package]\nname = \"a\"\nentry = \"a.str\"\nversion = \"1\"\nentry = \"b.str\"\n").1.contains("`entry` is set twice"));
        assert!(error_of("[workspace]\nmembers = [\"a\"]\nmembers = [\"b\"]\n").1.contains("`members` is set twice in [workspace]"));
        let (line, message) = error_of("[package]\nname = \"a\"\n[dependencies]\n[package]\nversion = \"2\"\n");
        assert_eq!((line, message.as_str()), (4, "section [package] is given twice; it is already on line 1"));
        // The same name in two sections is two settings.
        assert!(Manifest::parse("[package]\nname = \"a\"\nversion = \"1\"\n[dependencies]\nname = \"1\"\nversion = \"2\"\n").is_ok());
    }

    #[test]
    fn bug573_what_is_not_toml_is_not_a_manifest() {
        // Quoted or bare, it is the same profile, and the same member.
        let (line, message) = error_of("[package]\nname = \"a\"\n[test.quick]\n[test.\"quick\"]\n");
        assert_eq!((line, message.as_str()), (4, "section [test.quick] is given twice; it is already on line 3"));
        assert!(error_of("[package]\nname = \"a\"\n[member-kits]\nm = []\n'm' = [\"k\"]\n").1.contains("`m` is set twice in [member-kits]"));
        assert_eq!(Manifest::parse("[package]\n'name' = \"a\"\n").unwrap().package.unwrap().name, "a");
        // A name is letters, or in both its quotes.
        for key in ["\"seeds", "seeds\"", "the seeds", "'seeds\"", "\"seeds\" x", ""] {
            assert_eq!(error_of(&format!("[package]\nname = \"a\"\n[rails]\n{key} = \"2\"\n")).0, 4, "{key}");
        }
        // Text ends on its own line, in a list too, and the line named is the one it starts on.
        let (line, message) = error_of("[workspace]\nmembers = [\n    \"app\",\n    \"kits/sha\npes\",\n]\n");
        assert_eq!((line, message.as_str()), (4, "`members`: text is never closed with \""));
        // Nor are there control characters, even in a comment, or blanks but the space and the tab.
        assert_eq!(error_of("[package]\nname = \"a\" # \u{5}\n"), (2, "a control character, number 5, cannot be in a manifest".to_string()));
        assert_eq!(error_of("[package]\nname = \"a\"\ndescription = \"b\rc\"\n").0, 3);
        assert_eq!(error_of("[workspace]\nmembers = [\n    \"app\", # \u{7f}\n]\n").0, 3);
        assert_eq!(error_of("[package]\nname = \"a\"\u{a0}\n").0, 2);
        assert!(Manifest::parse("[package]\r\n\tname\t=\t\"a\"\t# \u{a0}\u{e9}\r\n").is_ok());
    }

    #[test]
    fn a_name_windows_keeps_for_a_device_is_refused() {
        for name in ["nul", "con", "CON", "Prn", "aux", "com1", "COM9", "lpt1", "LPT5"] {
            let program = format!("[package]\nname = \"{name}\"\n");
            assert_eq!(error_of(&program).0, 2, "{name}");
            assert!(error_of(&program).1.contains("Windows keeps that name for a device"), "{name}");
            let kit = format!("[package]\nname = \"{name}\"\nkind = \"kit\"\n");
            assert!(error_of(&kit).1.contains("cannot be a kit's name"), "{name}");
            let user = format!("[package]\nname = \"app\"\n[dependencies]\n{name} = \"1\"\n");
            assert!(error_of(&user).1.contains("cannot be a kit's name"), "{name}");
        }
        // A device name with an extension is still the device; a longer name is not one.
        for version in ["nul", "con.5", "COM1.0"] {
            let kit = format!("[package]\nname = \"shapes\"\nkind = \"kit\"\nversion = \"{version}\"\n");
            assert!(error_of(&kit).1.contains("cannot be a kit's version"), "{version}");
        }
        for name in ["null", "console", "com0", "com10", "lpt", "nul_", "_nul", "con-1"] {
            assert!(Manifest::parse(&format!("[package]\nname = \"{name}\"\n")).is_ok(), "{name}");
        }
    }

    #[test]
    fn a_kits_version_is_any_text_that_can_name_a_folder() {
        for version in ["1.4.0", "2.0.0-rc.1+build.7", "0.0.15a build 000098", "v2"] {
            let text = format!("[package]\nname = \"shapes\"\nkind = \"kit\"\nversion = \"{version}\"\n[dependencies]\njson = \"{version}\"\n");
            assert_eq!(Manifest::parse(&text).unwrap().package.unwrap().version, version);
        }
        for version in ["1/2", "a:b", "what?", "1.0.", " 1.0", "..", "a|b", ".5", ".installing-1"] {
            let kit = format!("[package]\nname = \"shapes\"\nkind = \"kit\"\nversion = '{version}'\n");
            assert_eq!(error_of(&kit).0, 4, "{version}");
            assert!(error_of(&kit).1.contains("cannot be a kit's version"), "{version}");
            let user = format!("[package]\nname = \"app\"\n[dependencies]\njson = '{version}'\n");
            assert!(error_of(&user).1.contains("cannot be a kit's version"), "{version}");
            // A program's own version names no folder, so it is not restricted.
            let program = format!("[package]\nname = \"app\"\nversion = '{version}'\n");
            assert_eq!(Manifest::parse(&program).unwrap().package.unwrap().version, version);
        }
    }

    #[test]
    fn a_path_in_a_manifest_stays_inside_its_folder() {
        for entry in ["../outside.str", "src/../../outside.str", "C:/elsewhere/main.str", "/main.str", "\\\\host\\share\\main.str"] {
            let text = format!("[package]\nname = \"a\"\nentry = '{entry}'\n");
            let (line, message) = error_of(&text);
            assert_eq!(line, 3, "{entry}");
            assert!(message.contains("must stay inside") || message.contains("must be relative"), "{entry}: {message}");
        }
        assert!(error_of("[workspace]\nmembers = [\"../other\"]\n").1.contains("must stay inside"));
        // The old way to send the output anywhere is gone, and says so.
        assert!(error_of("[package]\nname = \"a\"\nout = \"../../x.exe\"\n").1.contains("`out` is no longer a setting"));
        // What stands alone once `./` is gone is no drive (BUG 641).
        for path in ["./C:x.txt", "a/D:/x.txt", "x.txt:more"] {
            let settings = [format!("files = [\"{path}\"]"), format!("entry = \"{path}\""), format!("[dev-dependencies]\nk = \"{path}\"")];
            for setting in settings {
                let message = error_of(&format!("[package]\nname = \"a\"\n{setting}\n")).1;
                assert!(message.contains("has a `:` in it"), "{setting}: {message}");
            }
        }
        // `./` is fine.
        let m = Manifest::parse("[package]\nname = \"a\"\nentry = \"./src/main.str\"\n").unwrap();
        assert_eq!(m.package.unwrap().entry, Some(PathBuf::from("src").join("main.str")));
    }
}
