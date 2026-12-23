//! What Windows shows of a program (SPEC.md, *What Windows shows of a program*): the `.rsrc` section,
//! which both linkers write. It holds three things and no more: the icon, a version block and a
//! manifest. Strata reads no `.rc` files.

/// The manifest every program has: it scales its own windows for the display each is on, it knows
/// Windows 10 and 11 (one number names both), and it takes long paths.
const MANIFEST: &str = concat!(
    r#"<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">"#,
    r#"<compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1"><application>"#,
    r#"<supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>"#,
    r#"</application></compatibility>"#,
    r#"<a:application xmlns:a="urn:schemas-microsoft-com:asm.v3">"#,
    r#"<a:windowsSettings xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">"#,
    r#"<dpiAwareness>PerMonitorV2</dpiAwareness><longPathAware>true</longPathAware>"#,
    r#"</a:windowsSettings></a:application></assembly>"#
);

/// What a project's manifest says of its program, for Windows to show.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Shown {
    pub name: String,
    /// As written, where it is given.
    pub version: Option<String>,
    pub description: Option<String>,
    /// The bytes of an `.ico` file that [`Icon::read`] took.
    pub icon: Option<Icon>,
}

/// An `.ico` file: its pictures, each with what the file says of it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Icon {
    /// The width, the height, the number of colours, 0, the planes and the bits of a pixel, as the
    /// file has them and a program's group of icons does, and the picture itself.
    pictures: Vec<([u8; 8], Vec<u8>)>,
}

impl Icon {
    pub fn read(bytes: &[u8]) -> Result<Icon, String> {
        let word = |at: usize| bytes.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as usize);
        let long = |at: usize| bytes.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
        let (Some(0), Some(1), Some(count)) = (word(0), word(2), word(4)) else {
            return Err("it is not an .ico file".to_string());
        };
        if count == 0 {
            return Err("it holds no pictures".to_string());
        }
        let mut pictures = Vec::with_capacity(count);
        for i in 0..count {
            let entry = 6 + 16 * i;
            let picture = long(entry + 8).zip(long(entry + 12)).and_then(|(size, at)| bytes.get(at..at.checked_add(size)?)).filter(|p| !p.is_empty());
            let Some(picture) = picture else {
                return Err(format!("it is cut short: picture {} of {count} is not all there", i + 1));
            };
            pictures.push((bytes[entry..entry + 8].try_into().expect("eight bytes"), picture.to_vec()));
        }
        Ok(Icon { pictures })
    }

    /// The `RT_GROUP_ICON` resource naming the pictures, which are the icons 1, 2 and so on.
    fn group(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for word in [0, 1, self.pictures.len() as u16] {
            out.extend_from_slice(&u16::to_le_bytes(word));
        }
        for (i, (what, picture)) in self.pictures.iter().enumerate() {
            out.extend_from_slice(what);
            out.extend_from_slice(&(picture.len() as u32).to_le_bytes());
            out.extend_from_slice(&(i as u16 + 1).to_le_bytes());
        }
        out
    }
}

/// The four numbers Windows wants of a version: those its text starts with, and 0 for the rest.
fn numbers(version: &str) -> [u16; 4] {
    let mut out = [0; 4];
    let mut rest = version;
    for slot in &mut out {
        let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        if digits == 0 {
            break;
        }
        // One too large for its 16 bits is the largest there is.
        *slot = rest[..digits].parse::<u64>().unwrap_or(u64::MAX).min(u16::MAX as u64) as u16;
        let Some(next) = rest[digits..].strip_prefix('.') else { break };
        rest = next;
    }
    out
}

fn pad(out: &mut Vec<u8>) {
    out.resize(out.len().next_multiple_of(4), 0);
}

/// One block of a version resource: its length, its value's length, whether that is text, its key in
/// UTF-16, its value, and the blocks inside it, each starting at a multiple of four bytes. `out` starts
/// at one too.
fn block(out: &mut Vec<u8>, key: &str, text: bool, value_len: usize, value: &[u8], inside: &dyn Fn(&mut Vec<u8>)) {
    pad(out);
    let start = out.len();
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(&(value_len as u16).to_le_bytes());
    out.extend_from_slice(&(text as u16).to_le_bytes());
    out.extend(key.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
    pad(out);
    out.extend_from_slice(value);
    inside(out);
    let len = (out.len() - start) as u16;
    out[start..start + 2].copy_from_slice(&len.to_le_bytes());
}

/// The `RT_VERSION` resource.
fn version_block(shown: &Shown, is_dll: bool) -> Vec<u8> {
    let [a, b, c, d] = numbers(shown.version.as_deref().unwrap_or("")).map(u32::from);
    let mut fixed = Vec::new();
    for word in [
        0xFEEF_04BD,
        0x0001_0000,
        a << 16 | b,
        c << 16 | d,
        a << 16 | b,
        c << 16 | d,
        0x3F,
        0,
        0x0004_0004, // For Windows NT and what came after it.
        if is_dll { 2 } else { 1 },
        0,
        0,
        0,
    ] {
        fixed.extend_from_slice(&u32::to_le_bytes(word));
    }
    // Explorer and Task Manager show the description as what the program is.
    let mut texts = vec![("FileDescription", shown.description.as_ref().unwrap_or(&shown.name))];
    texts.extend(shown.version.as_ref().map(|v| ("FileVersion", v)));
    texts.push(("ProductName", &shown.name));
    texts.extend(shown.version.as_ref().map(|v| ("ProductVersion", v)));
    let mut out = Vec::new();
    block(&mut out, "VS_VERSION_INFO", false, fixed.len(), &fixed, &|out| {
        block(out, "StringFileInfo", true, 0, &[], &|out| {
            // US English, in UTF-16: what a program that asks for no language in particular looks for.
            block(out, "040904b0", true, 0, &[], &|out| {
                for (key, value) in &texts {
                    let value: Vec<u16> = value.encode_utf16().chain([0]).collect();
                    let bytes: Vec<u8> = value.iter().copied().flat_map(u16::to_le_bytes).collect();
                    block(out, key, true, value.len(), &bytes, &|_| {});
                }
            });
        });
        block(out, "VarFileInfo", true, 0, &[], &|out| {
            block(out, "Translation", false, 4, &[0x09, 0x04, 0xB0, 0x04], &|_| {});
        });
    });
    out
}

/// The `.rsrc` section of a program, or of a DLL, which has a version block and nothing else, for the
/// address `rva`: `None` where there is nothing to put in one.
pub(crate) fn section(shown: Option<&Shown>, is_dll: bool, rva: u32) -> Option<Vec<u8>> {
    const ICON: u32 = 3;
    const GROUP_ICON: u32 = 14;
    const VERSION: u32 = 16;
    const MANIFEST_TYPE: u32 = 24;
    const US_ENGLISH: u32 = 0x409;
    // Each kind and what there is of it, numbered from 1, in the order of the kinds' own numbers.
    let mut kinds: Vec<(u32, Vec<Vec<u8>>)> = Vec::new();
    if let Some(icon) = shown.and_then(|s| s.icon.as_ref()).filter(|_| !is_dll) {
        kinds.push((ICON, icon.pictures.iter().map(|p| p.1.clone()).collect()));
        kinds.push((GROUP_ICON, vec![icon.group()]));
    }
    if let Some(shown) = shown {
        kinds.push((VERSION, vec![version_block(shown, is_dll)]));
    }
    if !is_dll {
        kinds.push((MANIFEST_TYPE, vec![MANIFEST.as_bytes().to_vec()]));
    }
    if kinds.is_empty() {
        return None;
    }

    // Three levels of folders, a kind, a number and a language, then each thing's place, then the things.
    let folder = |entries: usize| 16 + 8 * entries;
    let things: usize = kinds.iter().map(|k| k.1.len()).sum();
    let numbers_at = folder(kinds.len());
    let languages_at = numbers_at + kinds.iter().map(|k| folder(k.1.len())).sum::<usize>();
    let places_at = languages_at + things * folder(1);
    let mut out = Vec::new();
    let open = |out: &mut Vec<u8>, entries: usize| {
        out.extend_from_slice(&[0; 14]);
        out.extend_from_slice(&(entries as u16).to_le_bytes());
    };
    let entry = |out: &mut Vec<u8>, id: u32, at: usize, inner: bool| {
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&(at as u32 | if inner { 0x8000_0000 } else { 0 }).to_le_bytes());
    };
    open(&mut out, kinds.len());
    let mut at = numbers_at;
    for (kind, of) in &kinds {
        entry(&mut out, *kind, at, true);
        at += folder(of.len());
    }
    let mut at = languages_at;
    for (_, of) in &kinds {
        open(&mut out, of.len());
        for i in 0..of.len() {
            entry(&mut out, i as u32 + 1, at, true);
            at += folder(1);
        }
    }
    for i in 0..things {
        open(&mut out, 1);
        entry(&mut out, US_ENGLISH, places_at + 16 * i, false);
    }
    let mut at = places_at + 16 * things;
    for thing in kinds.iter().flat_map(|k| &k.1) {
        for word in [rva + at as u32, thing.len() as u32, 0, 0] {
            out.extend_from_slice(&word.to_le_bytes());
        }
        at += thing.len().next_multiple_of(4);
    }
    for thing in kinds.iter().flat_map(|k| &k.1) {
        out.extend_from_slice(thing);
        pad(&mut out);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_numbers_a_version_starts_with() {
        for (text, wanted) in [
            ("1.2.3", [1, 2, 3, 0]),
            ("6", [6, 0, 0, 0]),
            ("0.0.15a build 000098", [0, 0, 15, 0]),
            ("1.2.3.4.5", [1, 2, 3, 4]),
            ("1..2", [1, 0, 0, 0]),
            ("v1.2", [0; 4]),
            ("", [0; 4]),
            ("70000.99999999999999999999999.1", [65535, 65535, 1, 0]),
        ] {
            assert_eq!(numbers(text), wanted, "{text}");
        }
    }

    #[test]
    fn what_is_no_icon_is_refused() {
        let one = |size: u32, at: u32| {
            let mut b = vec![0, 0, 1, 0, 1, 0, 16, 16, 0, 0, 1, 0, 32, 0];
            b.extend_from_slice(&size.to_le_bytes());
            b.extend_from_slice(&at.to_le_bytes());
            b.extend_from_slice(&[7; 40]);
            b
        };
        assert_eq!(Icon::read(&one(40, 22)).unwrap().pictures, vec![([16, 16, 0, 0, 1, 0, 32, 0], vec![7; 40])]);
        for (bytes, said) in [
            (vec![], "not an .ico file"),
            (b"\x89PNG\r\n\x1a\n".to_vec(), "not an .ico file"),
            (vec![0, 0, 2, 0, 1, 0], "not an .ico file"),
            (vec![0, 0, 1, 0, 0, 0], "no pictures"),
            (vec![0, 0, 1, 0, 1, 0, 16], "picture 1 of 1 is not all there"),
            (one(41, 22), "picture 1 of 1 is not all there"),
            (one(0, 22), "picture 1 of 1 is not all there"),
            (one(u32::MAX, u32::MAX), "picture 1 of 1 is not all there"),
        ] {
            assert!(Icon::read(&bytes).unwrap_err().contains(said), "{bytes:?}");
        }
    }
}
