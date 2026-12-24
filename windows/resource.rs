//! Writes the compiled resource file (`.res`) that puts the icon and the
//! version info into yagura.exe, which would otherwise take rc.exe or llvm-rc.
//! Shared by build.rs and, for the tests, the crate itself.
//!
//! The format, all little-endian: resources one after the other, each a header
//! and its data padded to 4 bytes, starting with an empty one that marks the
//! file as 32-bit. The linker takes it as it is.
//! https://learn.microsoft.com/windows/win32/menurc/resource-file-formats

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_VERSION: u16 = 16;

/// Memory flags. Nothing has read them since 16-bit Windows; these are what
/// rc.exe writes.
const MOVEABLE: u16 = 0x10;
const PURE: u16 = 0x20;
const DISCARDABLE: u16 = 0x1000;

const EN_US: u16 = 0x409;
const UTF_16: u16 = 1200;

pub struct Version<'a> {
    /// Major, minor, patch, 0.
    pub number: [u16; 4],
    /// What the file's properties show, in this order.
    pub strings: &'a [(&'a str, &'a str)],
}

/// The whole `.res` file: `ico` (the contents of an .ico file) as the icon with
/// ID 1, and `version`.
pub fn res(ico: &[u8], version: &Version) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    resource(&mut out, 0, 0, 0, 0, &[]);
    let mut group = ico.get(..6).ok_or("the .ico file is empty")?.to_vec();
    let [_, _, 1, 0, count, 0] = group[..] else {
        return Err("not an .ico file, or one with too many images".into());
    };
    for id in 1..=u16::from(count) {
        // Size, colours and so on (8 bytes), then where the image is.
        let at = 6 + 16 * (usize::from(id) - 1);
        let entry = ico.get(at..at + 16).ok_or("the .ico file ends early")?;
        let number = |at: usize| u32::from_le_bytes(entry[at..at + 4].try_into().unwrap()) as usize;
        let (len, start) = (number(8), number(12));
        let image = start.checked_add(len).and_then(|end| ico.get(start..end));
        resource(
            &mut out,
            RT_ICON,
            id,
            MOVEABLE | DISCARDABLE,
            EN_US,
            image.ok_or("the .ico file ends early")?,
        );
        // The group lists the same, with the image's ID for its position. The
        // number of colour planes is 1; .ico files often leave it at 0.
        group.extend_from_slice(&entry[..4]);
        group.extend_from_slice(&1u16.to_le_bytes());
        group.extend_from_slice(&entry[6..12]);
        group.extend_from_slice(&id.to_le_bytes());
    }
    resource(&mut out, RT_GROUP_ICON, 1, MOVEABLE | PURE | DISCARDABLE, EN_US, &group);
    resource(&mut out, RT_VERSION, 1, MOVEABLE | PURE, EN_US, &version_info(version));
    Ok(out)
}

fn resource(out: &mut Vec<u8>, kind: u16, id: u16, memory: u16, language: u16, data: &[u8]) {
    const HEADER_LEN: u32 = 32;
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&HEADER_LEN.to_le_bytes());
    // 0xffff: a number follows where there could be a name.
    let version = 0;
    for word in [0xffff, kind, 0xffff, id, version, version, memory, language] {
        out.extend_from_slice(&word.to_le_bytes());
    }
    // Another version and the "characteristics", both up to the author.
    out.extend_from_slice(&[0; 8]);
    out.extend_from_slice(data);
    pad(out);
}

fn pad(out: &mut Vec<u8>) {
    out.resize(out.len().next_multiple_of(4), 0);
}

/// https://learn.microsoft.com/windows/win32/menurc/vs-versioninfo
fn version_info(version: &Version) -> Vec<u8> {
    let [major, minor, patch, build] = version.number.map(u32::from);
    let number = [major << 16 | minor, patch << 16 | build];
    // VS_FIXEDFILEINFO: signature, structure version, file and product version,
    // flags mask and flags, VOS_NT_WINDOWS32, VFT_APP, subtype and date.
    let fixed: Vec<u8> = [0xfeef04bd, 0x10000]
        .into_iter()
        .chain(number)
        .chain(number)
        .chain([0, 0, 0x40004, 1, 0, 0, 0])
        .flat_map(u32::to_le_bytes)
        .collect();
    let strings = version.strings.iter().map(|(key, value)| {
        let text = utf16(value);
        block(key, true, text.len() / 2, &text, &[])
    });
    let table = block(&format!("{EN_US:04X}{UTF_16:04X}"), true, 0, &[], &strings.collect::<Vec<_>>());
    let translation = [EN_US.to_le_bytes(), UTF_16.to_le_bytes()].concat();
    let translation = block("Translation", false, translation.len(), &translation, &[]);
    block(
        "VS_VERSION_INFO",
        false,
        fixed.len(),
        &fixed,
        &[
            block("StringFileInfo", true, 0, &[], &[table]),
            block("VarFileInfo", true, 0, &[], &[translation]),
        ],
    )
}

/// One node of the version info. `value_len` counts characters in a text node,
/// bytes in any other. Every part starts at a multiple of 4 bytes, but the
/// length does not count the padding after the last one.
fn block(key: &str, text: bool, value_len: usize, value: &[u8], children: &[Vec<u8>]) -> Vec<u8> {
    let mut out = vec![0; 2];
    out.extend_from_slice(&(value_len as u16).to_le_bytes());
    out.extend_from_slice(&u16::from(text).to_le_bytes());
    out.extend_from_slice(&utf16(key));
    for part in std::iter::once(value).chain(children.iter().map(Vec::as_slice)) {
        if !part.is_empty() {
            pad(&mut out);
            out.extend_from_slice(part);
        }
    }
    let len = out.len() as u16;
    out[..2].copy_from_slice(&len.to_le_bytes());
    out
}

fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ICO: &[u8] = include_bytes!("../assets/icon.ico");

    fn version() -> Version<'static> {
        Version { number: [1, 2, 3, 0], strings: &[("ProductName", "yagura"), ("ProductVersion", "1.2.3")] }
    }

    fn word(bytes: &[u8], at: usize) -> u16 {
        u16::from_le_bytes([bytes[at], bytes[at + 1]])
    }

    fn dword(bytes: &[u8], at: usize) -> usize {
        u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize
    }

    /// (type, ID, data) of every resource.
    fn resources(res: &[u8]) -> Vec<(u16, u16, &[u8])> {
        let mut found = Vec::new();
        let mut at = 0;
        while at < res.len() {
            let (len, header) = (dword(res, at), dword(res, at + 4));
            let data = at + header;
            found.push((word(res, at + 10), word(res, at + 14), &res[data..data + len]));
            at = (data + len).next_multiple_of(4);
        }
        assert_eq!(at, res.len(), "padded to the end");
        found
    }

    #[test]
    fn the_icon_group_points_at_every_image() {
        let res = res(ICO, &version()).unwrap();
        let resources = resources(&res);
        assert_eq!(resources[0], (0, 0, &[][..]), "the 32-bit marker comes first");
        let &(_, id, group) = resources.iter().find(|r| r.0 == RT_GROUP_ICON).unwrap();
        assert_eq!(id, 1, "the ID main.rs loads");
        assert_eq!(group[..6], ICO[..6]);
        let count = usize::from(word(ICO, 4));
        assert!(count > 1);
        assert_eq!(group.len(), 6 + 14 * count);
        for (i, entry) in group[6..].chunks(14).enumerate() {
            let ico = &ICO[6 + 16 * i..][..16];
            let id = word(entry, 12);
            let image = resources.iter().find(|r| (r.0, r.1) == (RT_ICON, id)).unwrap().2;
            assert_eq!(entry[..4], ico[..4], "size and colours");
            assert_eq!(dword(entry, 8), image.len());
            assert_eq!(image, &ICO[dword(ico, 12)..][..dword(ico, 8)]);
        }
    }

    /// Reads one node back: (key, its value, the nodes under it, what follows).
    fn node(bytes: &[u8]) -> (String, &[u8], &[u8], &[u8]) {
        let (len, value_len, text) = (word(bytes, 0) as usize, word(bytes, 2) as usize, word(bytes, 4));
        let units: Vec<u16> = (6..len).step_by(2).map(|at| word(bytes, at)).take_while(|&c| c != 0).collect();
        let value = (6 + 2 * units.len() + 2).next_multiple_of(4).min(len);
        let end = value + value_len * if text == 1 { 2 } else { 1 };
        let children = &bytes[end.next_multiple_of(4).min(len)..len];
        let rest = &bytes[len.next_multiple_of(4).min(bytes.len())..];
        (String::from_utf16(&units).unwrap(), &bytes[value..end], children, rest)
    }

    #[test]
    fn the_version_can_be_read_back() {
        let res = res(ICO, &version()).unwrap();
        let resources = resources(&res);
        let &(_, id, info) = resources.iter().find(|r| r.0 == RT_VERSION).unwrap();
        assert_eq!(id, 1);
        let (key, fixed, children, rest) = node(info);
        assert_eq!((key.as_str(), fixed.len(), rest.len()), ("VS_VERSION_INFO", 52, 0));
        assert_eq!(dword(fixed, 0), 0xfeef04bd);
        assert_eq!([word(fixed, 10), word(fixed, 8), word(fixed, 14), word(fixed, 12)], [1, 2, 3, 0]);

        let (key, _, tables, rest) = node(children);
        assert_eq!(key, "StringFileInfo");
        let (key, _, mut strings, _) = node(tables);
        assert_eq!(key, "040904B0");
        for (name, text) in version().strings {
            let (key, value, _, rest) = node(strings);
            assert_eq!((key.as_str(), value), (*name, &utf16(text)[..]));
            strings = rest;
        }
        assert!(strings.is_empty());

        let (key, _, vars, _) = node(rest);
        assert_eq!(key, "VarFileInfo");
        let (key, value, ..) = node(vars);
        assert_eq!((key.as_str(), value), ("Translation", &[0x09, 0x04, 0xb0, 0x04][..]));
    }

    #[test]
    fn a_broken_icon_is_an_error() {
        for ico in [&[][..], &ICO[..5], &ICO[..20], &ICO[..ICO.len() - 1], b"\x89PNG\r\n\x1a\n"] {
            assert!(res(ico, &version()).is_err());
        }
    }
}
