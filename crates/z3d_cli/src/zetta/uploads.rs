//! Sending files to Zetta 3D: pictures, videos and models go through the API's upload relay
//! (a ticket from `POST /3d/uploads`, then one PUT up to 8 MiB, or the relay's multipart routes
//! above that). The ticket is the authorisation: no sign-in goes to the relay.

use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use super::client::{Client, Req, error_from_response};
use super::{ZResult, ZettaError};

/// Files up to this size go up in one PUT.
pub const PIECE_BYTES: usize = 8 * 1024 * 1024;
pub const IMAGE_MAX_BYTES: u64 = 32 * 1024 * 1024;
pub const VIDEO_MAX_BYTES: u64 = 100 * 1024 * 1024;
pub const MODEL_MAX_BYTES: u64 = 512 * 1024 * 1024;
const RETRY_MS: [u64; 2] = [600, 1800];

/// A file in Zetta's storage.
#[derive(Clone, Debug, PartialEq)]
pub struct Uploaded {
    /// The durable storage key (library imports and pipeline seeds refer to it).
    pub key: String,
    /// A signed URL the engines can read for 24 hours (pass it as an image or model URL).
    pub file_url: String,
    pub bytes: u64,
    pub content_type: String,
}

/// What a file is, from its first bytes (and its name for formats without a signature).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    Png,
    Jpeg,
    Webp,
    Glb,
    Mp4,
    Webm,
    Mov,
    Avi,
    /// Any other model file (OBJ, FBX, ...), or a zip of one with its textures.
    OtherModel,
}

impl FileKind {
    pub fn content_type(self) -> &'static str {
        match self {
            FileKind::Png => "image/png",
            FileKind::Jpeg => "image/jpeg",
            FileKind::Webp => "image/webp",
            FileKind::Glb => "model/gltf-binary",
            FileKind::Mp4 => "video/mp4",
            FileKind::Webm => "video/webm",
            FileKind::Mov => "video/quicktime",
            FileKind::Avi => "video/x-msvideo",
            FileKind::OtherModel => "application/octet-stream",
        }
    }

    pub fn is_image(self) -> bool {
        matches!(self, FileKind::Png | FileKind::Jpeg | FileKind::Webp)
    }

    pub fn is_video(self) -> bool {
        matches!(self, FileKind::Mp4 | FileKind::Webm | FileKind::Mov | FileKind::Avi)
    }

    pub fn extension(self) -> &'static str {
        match self {
            FileKind::Png => "png",
            FileKind::Jpeg => "jpg",
            FileKind::Webp => "webp",
            FileKind::Glb => "glb",
            FileKind::Mp4 => "mp4",
            FileKind::Webm => "webm",
            FileKind::Mov => "mov",
            FileKind::Avi => "avi",
            FileKind::OtherModel => "bin",
        }
    }
}

/// Recognises a file by its first bytes; `name` decides for model formats without a signature.
pub fn detect(head: &[u8], name: &str) -> Option<FileKind> {
    let lower = name.to_ascii_lowercase();
    if head.starts_with(&[0x89, b'P', b'N', b'G']) {
        Some(FileKind::Png)
    } else if head.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(FileKind::Jpeg)
    } else if head.len() >= 12 && &head[0..4] == b"RIFF" && &head[8..12] == b"WEBP" {
        Some(FileKind::Webp)
    } else if head.len() >= 12 && &head[0..4] == b"RIFF" && &head[8..12] == b"AVI " {
        Some(FileKind::Avi)
    } else if head.starts_with(b"glTF") {
        Some(FileKind::Glb)
    } else if head.len() >= 12 && &head[4..8] == b"ftyp" {
        Some(if &head[8..10] == b"qt" { FileKind::Mov } else { FileKind::Mp4 })
    } else if head.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        Some(FileKind::Webm)
    } else if [".obj", ".fbx", ".gltf", ".stl", ".ply", ".dae", ".3ds", ".zip", ".usdz", ".blend"].iter().any(|e| lower.ends_with(e)) {
        Some(FileKind::OtherModel)
    } else {
        None
    }
}

/// Reads a local file and says what it is.
pub fn read_local(path: &Path) -> ZResult<(Vec<u8>, FileKind)> {
    let bytes = std::fs::read(path).map_err(|e| ZettaError::new("FILE_NOT_FOUND", format!("Couldn't read {}: {e}", path.display())))?;
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let kind = detect(&bytes[..bytes.len().min(64)], name).ok_or_else(|| {
        ZettaError::new("UNSUPPORTED_FILE_TYPE", format!("{} isn't a picture (PNG, JPEG, WebP), a video (MP4, WebM, MOV, AVI) or a model file Zetta 3D takes.", path.display()))
    })?;
    let limit = if kind.is_image() {
        IMAGE_MAX_BYTES
    } else if kind.is_video() {
        VIDEO_MAX_BYTES
    } else {
        MODEL_MAX_BYTES
    };
    if bytes.len() as u64 > limit {
        return Err(ZettaError::new("FILE_TOO_LARGE", format!("{} is {} MB; the limit for this kind of file is {} MB.", path.display(), bytes.len() / 1_048_576, limit / 1_048_576)));
    }
    Ok((bytes, kind))
}

/// The width and height of a PNG, JPEG or WebP, from its header.
pub fn image_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) && bytes.len() >= 24 {
        return Some((u32::from_be_bytes(bytes[16..20].try_into().ok()?), u32::from_be_bytes(bytes[20..24].try_into().ok()?)));
    }
    if bytes.starts_with(&[0xFF, 0xD8]) {
        let mut i = 2;
        while i + 9 < bytes.len() {
            if bytes[i] != 0xFF {
                i += 1;
                continue;
            }
            let marker = bytes[i + 1];
            let len = u16::from_be_bytes([bytes[i + 2], bytes[i + 3]]) as usize;
            if matches!(marker, 0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF) {
                let h = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]) as u32;
                let w = u16::from_be_bytes([bytes[i + 7], bytes[i + 8]]) as u32;
                return Some((w, h));
            }
            i += 2 + len;
        }
        return None;
    }
    if bytes.len() >= 30 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        match &bytes[12..16] {
            b"VP8X" => return Some((1 + u32::from_le_bytes([bytes[24], bytes[25], bytes[26], 0]), 1 + u32::from_le_bytes([bytes[27], bytes[28], bytes[29], 0]))),
            b"VP8 " => return Some((u16::from_le_bytes([bytes[26], bytes[27]]) as u32 & 0x3FFF, u16::from_le_bytes([bytes[28], bytes[29]]) as u32 & 0x3FFF)),
            b"VP8L" => {
                let b = &bytes[21..25];
                let w = 1 + (((b[1] as u32 & 0x3F) << 8) | b[0] as u32);
                let h = 1 + (((b[3] as u32 & 0xF) << 10) | ((b[2] as u32) << 2) | ((b[1] as u32 & 0xC0) >> 6));
                return Some((w, h));
            }
            _ => {}
        }
    }
    None
}

/// Checks a picture an engine will read: PNG/JPEG/WebP, each side 128–5000 px, at most 8 MB.
pub fn check_engine_picture(path: &Path, bytes: &[u8], kind: FileKind) -> ZResult<()> {
    if !kind.is_image() {
        return Err(ZettaError::new("INVALID_IMAGE", format!("{} isn't a PNG, JPEG or WebP picture.", path.display())));
    }
    if bytes.len() > 8 * 1024 * 1024 {
        return Err(ZettaError::new("FILE_TOO_LARGE", format!("{} is {} MB; pictures for 3D can be at most 8 MB.", path.display(), bytes.len() / 1_048_576)));
    }
    if let Some((w, h)) = image_size(bytes)
        && (w.min(h) < 128 || w.max(h) > 5000)
    {
        return Err(ZettaError::new("INVALID_IMAGE", format!("{} is {w}x{h}; each side must be 128 to 5000 pixels.", path.display())));
    }
    Ok(())
}

/// Uploads bytes; returns where they are.
pub fn upload(client: &Client, bytes: &[u8], content_type: &str, extension: Option<&str>) -> ZResult<Uploaded> {
    let ticket = || -> ZResult<Value> {
        let mut body = json!({ "contentType": content_type });
        if let Some(e) = extension {
            body["extension"] = json!(e);
        }
        client.post("/3d/uploads", Req::body(body))
    };
    let mut t = ticket()?;
    match send(client, &t, bytes) {
        Err(e) if e.code == "UPLOAD_TICKET_EXPIRED" => {
            t = ticket()?;
            send(client, &t, bytes)?;
        }
        other => other?,
    }
    Ok(Uploaded {
        key: t["key"].as_str().unwrap_or_default().to_string(),
        file_url: t["fileUrl"].as_str().unwrap_or_default().to_string(),
        bytes: bytes.len() as u64,
        content_type: content_type.to_string(),
    })
}

/// Registers an uploaded model as a library item (free).
pub fn register(client: &Client, key: &str, bytes: u64, title: Option<&str>) -> ZResult<Value> {
    let mut body = json!({ "key": key, "bytes": bytes });
    if let Some(t) = title {
        body["title"] = json!(t.chars().take(120).collect::<String>());
    }
    client.post("/3d/uploads/post", Req::body(body).once())
}

/// Sends bytes to a ticket's upload URL.
pub fn send(client: &Client, ticket: &Value, bytes: &[u8]) -> ZResult<()> {
    let url = ticket["uploadUrl"].as_str().ok_or_else(|| ZettaError::new("INVALID_RESPONSE", "The upload ticket had no address."))?;
    let method = ticket["method"].as_str().filter(|m| !m.is_empty()).unwrap_or("PUT");
    let headers: Vec<(String, String)> = ticket["headers"].as_object().map(|h| h.iter().filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string()))).collect()).unwrap_or_default();
    match relay_of(url) {
        Some((base, relay_ticket)) if bytes.len() > PIECE_BYTES => {
            let q = |extra: &str| format!("?ticket={}{extra}", super::client::encode(&relay_ticket));
            let (_, body) = attempt(client, "POST", &format!("{base}/multipart{}", q("")), &[], &[])?;
            let upload_id = serde_json::from_str::<Value>(&body).ok().and_then(|v| v["uploadId"].as_str().map(str::to_string)).ok_or_else(|| ZettaError::new("UPLOAD_FAILED", "The upload couldn't be started."))?;
            let id = format!("&uploadId={}", super::client::encode(&upload_id));
            let result = (|| {
                let mut part = 0;
                for piece in bytes.chunks(PIECE_BYTES) {
                    part += 1;
                    attempt(client, "PUT", &format!("{base}/multipart/part{}", q(&format!("{id}&part={part}"))), &headers, piece)?;
                }
                attempt(client, "POST", &format!("{base}/multipart/complete{}", q(&format!("{id}&parts={part}&bytes={}", bytes.len()))), &[], &[])?;
                Ok(())
            })();
            if result.is_err() {
                client.delete_url(&format!("{base}/multipart{}", q(&id)));
            }
            result
        }
        _ => attempt(client, method, url, &headers, bytes).map(|_| ()),
    }
}

fn attempt(client: &Client, method: &str, url: &str, headers: &[(String, String)], bytes: &[u8]) -> ZResult<(u16, String)> {
    let mut tries = 0;
    loop {
        let outcome = client.send_bytes(method, url, headers, bytes);
        let (status, body) = match outcome {
            Ok(r) => r,
            Err(_) if tries < RETRY_MS.len() => {
                std::thread::sleep(Duration::from_millis(RETRY_MS[tries]));
                tries += 1;
                continue;
            }
            Err(_) => return Err(ZettaError::new("NETWORK_ERROR", "The upload couldn't reach Zetta 3D. Check the connection and try again.")),
        };
        if (200..300).contains(&status) {
            return Ok((status, body));
        }
        if status == 410 {
            return Err(ZettaError { code: "UPLOAD_TICKET_EXPIRED".into(), message: "The upload ticket expired.".into(), status, details: json!({}), hint: None });
        }
        if (status >= 500 || status == 429) && tries < RETRY_MS.len() {
            std::thread::sleep(Duration::from_millis(RETRY_MS[tries]));
            tries += 1;
            continue;
        }
        let e = error_from_response(status, &body, None);
        return Err(ZettaError { code: if e.code == "PAYLOAD_TOO_LARGE" { "FILE_TOO_LARGE".into() } else { e.code }, message: format!("The file couldn't be uploaded: {}", e.message), status, details: e.details, hint: None });
    }
}

/// The relay's base and ticket, when an upload URL is the API's relay.
fn relay_of(url: &str) -> Option<(String, String)> {
    let (base, query) = url.split_once('?')?;
    if !base.ends_with("/3d/uploads/relay") {
        return None;
    }
    let ticket = query.split('&').find_map(|pair| pair.strip_prefix("ticket="))?;
    Some((base.to_string(), percent_decode(ticket)))
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(b) = u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("zz"), 16)
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_recognised() {
        assert_eq!(detect(&[0x89, b'P', b'N', b'G', 0, 0], ""), Some(FileKind::Png));
        assert_eq!(detect(b"glTF\x02\0\0\0", "x.glb"), Some(FileKind::Glb));
        assert_eq!(detect(b"o cube\nv 0 0 0", "cube.obj"), Some(FileKind::OtherModel));
        assert_eq!(detect(b"\0\0\0\x18ftypmp42", ""), Some(FileKind::Mp4));
        assert_eq!(detect(b"hello", "notes.txt"), None);
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R'];
        png.extend_from_slice(&640u32.to_be_bytes());
        png.extend_from_slice(&480u32.to_be_bytes());
        assert_eq!(image_size(&png), Some((640, 480)));
    }

    #[test]
    fn the_relay_is_recognised() {
        assert_eq!(relay_of("https://api.zetta3d.ai/api/3d/uploads/relay?ticket=ab%2Bc&x=1"), Some(("https://api.zetta3d.ai/api/3d/uploads/relay".into(), "ab+c".into())));
        assert_eq!(relay_of("https://bucket.example/put?sig=1"), None);
    }
}
