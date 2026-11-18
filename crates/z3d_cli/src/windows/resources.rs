//! Windows resources for a game's `.exe`: its icon, and the name and version Windows
//! shows in the file's Properties. They're written as a `.res` file, which the linker
//! puts into the program, so no Windows resource compiler is needed.

use std::io::Cursor;
use std::path::Path;

use crate::engine::Result;
use crate::export::AppInfo;

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_VERSION: u16 = 16;
/// English (United States), the language Windows tools use when none is set.
const LANGUAGE: u16 = 0x0409;
/// The sizes Windows picks from, for lists, the taskbar, desktop shortcuts and so on.
const ICON_SIZES: [u32; 7] = [256, 128, 64, 48, 32, 24, 16];

/// The `.res` file for a game: version information always, and an icon when the game
/// has `icon.png`.
pub fn resource_file(info: &AppInfo, icon: Option<&Path>) -> Result<Vec<u8>> {
    let mut res = Vec::new();
    // A `.res` file starts with an empty entry.
    write_entry(&mut res, 0, 0, 0, &[]);
    if let Some(icon) = icon {
        let images = icon_images(icon)?;
        let mut group = Vec::new();
        group.extend(0u16.to_le_bytes());
        group.extend(1u16.to_le_bytes()); // icons, not cursors
        group.extend((images.len() as u16).to_le_bytes());
        for (index, (size, png)) in images.iter().enumerate() {
            let id = index as u16 + 1;
            write_entry(&mut res, RT_ICON, id, 0x1010, png);
            // 0 means 256 in an icon directory.
            let side = if *size >= 256 { 0 } else { *size as u8 };
            group.extend([side, side, 0, 0]);
            group.extend(1u16.to_le_bytes()); // colour planes
            group.extend(32u16.to_le_bytes()); // bits per pixel
            group.extend((png.len() as u32).to_le_bytes());
            group.extend(id.to_le_bytes());
        }
        write_entry(&mut res, RT_GROUP_ICON, 1, 0x1030, &group);
    }
    write_entry(&mut res, RT_VERSION, 1, 0x0030, &version_info(info));
    Ok(res)
}

/// The icon at each size, as PNG.
fn icon_images(icon: &Path) -> Result<Vec<(u32, Vec<u8>)>> {
    let image = image::open(icon).map_err(|e| format!("Couldn't read {} as a PNG: {e}", icon.display()))?;
    ICON_SIZES
        .iter()
        .map(|&size| {
            let resized = image.resize_exact(size, size, image::imageops::FilterType::Lanczos3);
            let mut png = Vec::new();
            resized
                .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
                .map_err(|e| format!("Couldn't make the {size}×{size} icon: {e}"))?;
            Ok((size, png))
        })
        .collect()
}

/// One resource: a header naming its type and id, then its data, padded to 4 bytes.
fn write_entry(res: &mut Vec<u8>, kind: u16, id: u16, memory_flags: u16, data: &[u8]) {
    res.extend((data.len() as u32).to_le_bytes());
    res.extend(32u32.to_le_bytes()); // header size
    res.extend([0xFF, 0xFF]);
    res.extend(kind.to_le_bytes());
    res.extend([0xFF, 0xFF]);
    res.extend(id.to_le_bytes());
    res.extend(0u32.to_le_bytes()); // data version
    res.extend(memory_flags.to_le_bytes());
    res.extend((if kind == 0 { 0 } else { LANGUAGE }).to_le_bytes());
    res.extend(0u32.to_le_bytes()); // version
    res.extend(0u32.to_le_bytes()); // characteristics
    res.extend(data);
    pad(res);
}

fn pad(bytes: &mut Vec<u8>) {
    while !bytes.len().is_multiple_of(4) {
        bytes.push(0);
    }
}

fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

enum Value<'a> {
    None,
    Binary(&'a [u8]),
    Text(&'a str),
}

/// One block of a version resource: length, value length, type, key, value, children,
/// each aligned to 4 bytes from the start of the block.
fn block(key: &str, value: Value, children: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = vec![0u8; 6];
    bytes.extend(utf16(key));
    pad(&mut bytes);
    let (value_length, kind) = match value {
        Value::None => (0, 1u16),
        Value::Binary(data) => {
            bytes.extend(data);
            (data.len(), 0)
        }
        Value::Text(text) => {
            bytes.extend(utf16(text));
            // Text lengths count 16-bit characters, including the final zero.
            (text.encode_utf16().count() + 1, 1)
        }
    };
    for child in children {
        pad(&mut bytes);
        bytes.extend(child);
    }
    let length = bytes.len() as u16;
    bytes[0..2].copy_from_slice(&length.to_le_bytes());
    bytes[2..4].copy_from_slice(&(value_length as u16).to_le_bytes());
    bytes[4..6].copy_from_slice(&kind.to_le_bytes());
    bytes
}

/// "1.2.3" → (1, 2, 3, 0).
fn version_numbers(version: &str) -> [u16; 4] {
    let mut parts = version.split(['.', '-', '+']).map(|p| p.parse::<u16>().unwrap_or(0));
    [parts.next().unwrap_or(0), parts.next().unwrap_or(0), parts.next().unwrap_or(0), 0]
}

fn version_info(info: &AppInfo) -> Vec<u8> {
    let [major, minor, patch, build] = version_numbers(&info.version);
    let ms = (u32::from(major) << 16) | u32::from(minor);
    let ls = (u32::from(patch) << 16) | u32::from(build);
    let mut fixed = Vec::new();
    for value in [
        0xFEEF04BDu32, // signature
        0x0001_0000,   // structure version
        ms,
        ls, // file version
        ms,
        ls,          // product version
        0x3F,        // flags mask
        0,           // flags
        0x0004_0004, // Windows NT
        1,           // an application
        0,
        0,
        0, // no file date
    ] {
        fixed.extend(value.to_le_bytes());
    }
    let exe = format!("{}.exe", exe_name(info));
    let strings: Vec<Vec<u8>> = [
        ("FileDescription", info.display_name.as_str()),
        ("FileVersion", info.version.as_str()),
        ("InternalName", info.executable.as_str()),
        ("OriginalFilename", exe.as_str()),
        ("ProductName", info.display_name.as_str()),
        ("ProductVersion", info.version.as_str()),
    ]
    .iter()
    .map(|(key, value)| block(key, Value::Text(value), &[]))
    .collect();
    // 040904B0: US English, Unicode text.
    let table = block("040904B0", Value::None, &strings);
    let string_info = block("StringFileInfo", Value::None, &[table]);
    let translation = [0x09u8, 0x04, 0xB0, 0x04];
    let var = block("Translation", Value::Binary(&translation), &[]);
    let var_info = block("VarFileInfo", Value::None, &[var]);
    block("VS_VERSION_INFO", Value::Binary(&fixed), &[string_info, var_info])
}

/// The program's file name, without `.exe`: the name people see, with characters Windows
/// doesn't allow in file names replaced.
pub fn exe_name(info: &AppInfo) -> String {
    info.display_name.replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|'], "-")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::Orientation;

    fn info() -> AppInfo {
        AppInfo {
            display_name: "Space Rocks".into(),
            bundle_id: "com.example.space-rocks".into(),
            placeholder_bundle_id: true,
            version: "1.2.3".into(),
            executable: "space-rocks".into(),
            orientation: Orientation::Any,
        }
    }

    /// Reads the entries back: (type, id, data).
    fn entries(res: &[u8]) -> Vec<(u16, u16, Vec<u8>)> {
        let mut found = Vec::new();
        let mut at = 0;
        while at < res.len() {
            let size = u32::from_le_bytes(res[at..at + 4].try_into().unwrap()) as usize;
            let header = u32::from_le_bytes(res[at + 4..at + 8].try_into().unwrap()) as usize;
            let kind = u16::from_le_bytes(res[at + 10..at + 12].try_into().unwrap());
            let id = u16::from_le_bytes(res[at + 14..at + 16].try_into().unwrap());
            found.push((kind, id, res[at + header..at + header + size].to_vec()));
            at += header + size;
            at += (4 - at % 4) % 4;
        }
        found
    }

    #[test]
    fn writes_version_information() {
        let res = resource_file(&info(), None).unwrap();
        let entries = entries(&res);
        assert_eq!(entries.len(), 2, "the empty first entry and the version");
        let (kind, id, data) = &entries[1];
        assert_eq!((*kind, *id), (RT_VERSION, 1));
        assert_eq!(u16::from_le_bytes([data[0], data[1]]) as usize, data.len(), "the block covers all the data");
        let as_text = String::from_utf16_lossy(
            &data.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect::<Vec<_>>(),
        );
        for expected in ["VS_VERSION_INFO", "ProductName", "Space Rocks", "1.2.3", "Space Rocks.exe", "Translation"] {
            assert!(as_text.contains(expected), "{expected} missing");
        }
        // File version 1.2.3.0 in the fixed part, right after the signature.
        let signature = data.windows(4).position(|w| w == 0xFEEF04BDu32.to_le_bytes()).unwrap();
        let ms = u32::from_le_bytes(data[signature + 8..signature + 12].try_into().unwrap());
        assert_eq!(ms, (1 << 16) | 2);
    }

    #[test]
    fn writes_an_icon_in_every_size() {
        let dir = std::env::temp_dir().join(format!("z3d-res-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let icon = dir.join("icon.png");
        image::RgbaImage::from_pixel(64, 64, image::Rgba([200, 30, 30, 255])).save(&icon).unwrap();
        let res = resource_file(&info(), Some(&icon)).unwrap();
        let entries = entries(&res);
        let icons = entries.iter().filter(|(kind, _, _)| *kind == RT_ICON).count();
        assert_eq!(icons, ICON_SIZES.len());
        let (_, _, group) = entries.iter().find(|(kind, _, _)| *kind == RT_GROUP_ICON).unwrap();
        assert_eq!(u16::from_le_bytes([group[4], group[5]]) as usize, ICON_SIZES.len());
        assert_eq!(group[6], 0, "the first image is 256 pixels, written as 0");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
