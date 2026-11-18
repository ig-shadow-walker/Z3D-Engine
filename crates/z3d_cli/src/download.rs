//! Downloading and unpacking tools z3d installs for itself, with checksums checked
//! before anything is unpacked.

use std::fs::{self, File};
use std::io::{self, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};

use sha1::Digest as _;

use crate::engine::Result;

/// The checksum a download must match, as published by whoever ships the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Checksum {
    Sha1(String),
    Sha256(String),
}

/// A file to download.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Download {
    pub url: String,
    pub checksum: Checksum,
}

/// Downloads `download` into `folder`, checks its checksum and returns the file's path.
/// A file already there with the right checksum isn't downloaded again, and an
/// interrupted download continues where it stopped.
pub fn fetch(download: &Download, folder: &Path, what: &str, json: bool) -> Result<PathBuf> {
    fs::create_dir_all(folder).map_err(|e| format!("Couldn't create {}: {e}", folder.display()))?;
    let name = download.url.rsplit('/').next().unwrap_or("download").replace("%2B", "+");
    let path = folder.join(&name);
    if path.is_file() && matches_checksum(&path, &download.checksum)? {
        return Ok(path);
    }
    let partial = folder.join(format!("{name}.part"));
    let already = fs::metadata(&partial).map(|m| m.len()).unwrap_or(0);
    let mut request = ureq::get(&download.url);
    if already > 0 {
        request = request.header("Range", &format!("bytes={already}-"));
    }
    let response = match request.call() {
        Ok(response) => response,
        // Asking for the rest of a file that's already complete.
        Err(ureq::Error::StatusCode(416)) if already > 0 => return finish(download, &partial, &path, what),
        Err(e) => return Err(format!("Couldn't download {what} from {}: {e}", download.url)),
    };
    let resumed = response.status().as_u16() == 206;
    let remaining: Option<u64> = response
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok());
    let mut reader = response.into_body().into_reader();
    let mut file = if resumed {
        fs::OpenOptions::new().append(true).open(&partial)
    } else {
        File::create(&partial)
    }
    .map_err(|e| format!("Couldn't write {}: {e}", partial.display()))?;
    let start = if resumed { already } else { 0 };
    let total = remaining.map(|r| r + start);
    let show_progress = !json && io::stderr().is_terminal();
    let mut buffer = vec![0u8; 1 << 16];
    let mut done: u64 = start;
    let mut last_shown = 0;
    loop {
        let read = reader
            .read(&mut buffer)
            .map_err(|e| format!("Downloading {what} stopped ({e}). Run the command again to continue where it stopped."))?;
        if read == 0 {
            break;
        }
        file.write_all(&buffer[..read]).map_err(|e| format!("Couldn't write {}: {e}", partial.display()))?;
        done += read as u64;
        if show_progress && done - last_shown > (1 << 20) {
            last_shown = done;
            let progress = match total {
                Some(total) if total > 0 => format!("{}% of {} MB", done * 100 / total, total >> 20),
                _ => format!("{} MB", done >> 20),
            };
            eprint!("\r\x1b[2K  Downloading {what}: {progress}");
            let _ = io::stderr().flush();
        }
    }
    if show_progress {
        eprint!("\r\x1b[2K");
    }
    drop(file);
    finish(download, &partial, &path, what)
}

/// Checks a finished download and moves it into place.
fn finish(download: &Download, partial: &Path, path: &Path, what: &str) -> Result<PathBuf> {
    if !matches_checksum(partial, &download.checksum)? {
        let _ = fs::remove_file(partial);
        return Err(format!(
            "The download of {what} from {} didn't match its published checksum, so it wasn't used. \
             Try again; if it keeps happening, the download is being changed on its way.",
            download.url
        ));
    }
    fs::rename(partial, path).map_err(|e| format!("Couldn't move {} into place: {e}", path.display()))?;
    Ok(path.to_path_buf())
}

fn matches_checksum(path: &Path, checksum: &Checksum) -> Result<bool> {
    let mut file = File::open(path).map_err(|e| format!("Couldn't open {}: {e}", path.display()))?;
    let mut buffer = vec![0u8; 1 << 16];
    let mut read_all = |update: &mut dyn FnMut(&[u8])| -> Result<()> {
        loop {
            let read = file.read(&mut buffer).map_err(|e| format!("Couldn't read {}: {e}", path.display()))?;
            if read == 0 {
                return Ok(());
            }
            update(&buffer[..read]);
        }
    };
    let (actual, expected) = match checksum {
        Checksum::Sha1(expected) => {
            let mut hasher = sha1::Sha1::new();
            read_all(&mut |bytes| hasher.update(bytes))?;
            (hex(&hasher.finalize()), expected)
        }
        Checksum::Sha256(expected) => {
            let mut hasher = sha2::Sha256::new();
            read_all(&mut |bytes| hasher.update(bytes))?;
            (hex(&hasher.finalize()), expected)
        }
    };
    Ok(actual.eq_ignore_ascii_case(expected))
}

/// Holds a folder's install lock while it's alive, so two z3d commands don't install the
/// same tools at once. A second command waits, then finds them installed.
pub struct InstallLock {
    _file: File,
}

pub fn lock(folder: &Path, json: bool) -> Result<InstallLock> {
    fs::create_dir_all(folder).map_err(|e| format!("Couldn't create {}: {e}", folder.display()))?;
    let path = folder.join(".install.lock");
    let file = File::create(&path).map_err(|e| format!("Couldn't create {}: {e}", path.display()))?;
    if file.try_lock().is_err() {
        if !json {
            eprintln!("Another z3d command is installing tools in {}; waiting for it...", folder.display());
        }
        file.lock().map_err(|e| format!("Couldn't lock {}: {e}", path.display()))?;
    }
    Ok(InstallLock { _file: file })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Unpacks a `.zip`, `.tar.gz` or `.tgz` archive into `into`, which is replaced. Unix
/// permissions and symbolic links are kept; entries that would land outside `into` are
/// refused.
pub fn unpack(archive: &Path, into: &Path) -> Result<()> {
    let staging = into.with_extension("unpacking");
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging).map_err(|e| format!("Couldn't create {}: {e}", staging.display()))?;
    let name = archive.to_string_lossy();
    let result = if name.ends_with(".zip") {
        unzip(archive, &staging)
    } else if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
        untar(archive, &staging)
    } else if name.ends_with(".tar.xz") {
        untar_xz(archive, &staging)
    } else if name.ends_with(".deb") {
        unar(archive, &staging)
    } else {
        Err(format!("Don't know how to unpack {}", archive.display()))
    };
    if let Err(message) = result {
        let _ = fs::remove_dir_all(&staging);
        return Err(message);
    }
    let _ = fs::remove_dir_all(into);
    fs::rename(&staging, into).map_err(|e| format!("Couldn't move {} into place: {e}", into.display()))
}

/// `.tar.xz` archives, such as Zig's, without needing an `xz` program.
fn untar_xz(archive: &Path, into: &Path) -> Result<()> {
    let file = File::open(archive).map_err(|e| format!("Couldn't open {}: {e}", archive.display()))?;
    let mut tar = tar::Archive::new(lzma_rust2::XzReader::new(io::BufReader::new(file), true));
    tar.set_preserve_permissions(true);
    tar.unpack(into).map_err(|e| format!("Couldn't unpack {}: {e}", archive.display()))
}

/// Debian packages, which are `ar` archives: a short header, then each member's 60-byte
/// header and contents (`debian-binary`, `control.tar.*`, `data.tar.*`).
fn unar(archive: &Path, into: &Path) -> Result<()> {
    let bytes = fs::read(archive).map_err(|e| format!("Couldn't read {}: {e}", archive.display()))?;
    let bad = || format!("{} isn't a readable Debian package.", archive.display());
    let mut rest = bytes.strip_prefix(b"!<arch>\n").ok_or_else(bad)?;
    while rest.len() >= 60 {
        let (header, after) = rest.split_at(60);
        if &header[58..60] != b"`\n" {
            return Err(bad());
        }
        let name = String::from_utf8_lossy(&header[..16]).trim_end().trim_end_matches('/').to_string();
        let size: usize = String::from_utf8_lossy(&header[48..58]).trim().parse().map_err(|_| bad())?;
        let contents = after.get(..size).ok_or_else(bad)?;
        if name.is_empty() || name.contains(['/', '\\']) || name == ".." {
            return Err(format!("{} contains an unsafe name, so it wasn't unpacked.", archive.display()));
        }
        let target = into.join(&name);
        fs::write(&target, contents).map_err(|e| format!("Couldn't write {}: {e}", target.display()))?;
        // Members start on even offsets.
        rest = after.get(size + size % 2..).unwrap_or_default();
    }
    Ok(())
}

fn untar(archive: &Path, into: &Path) -> Result<()> {
    let file = File::open(archive).map_err(|e| format!("Couldn't open {}: {e}", archive.display()))?;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(file));
    tar.set_preserve_permissions(true);
    tar.unpack(into).map_err(|e| format!("Couldn't unpack {}: {e}", archive.display()))
}

fn unzip(archive: &Path, into: &Path) -> Result<()> {
    let file = File::open(archive).map_err(|e| format!("Couldn't open {}: {e}", archive.display()))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("{} isn't a readable zip: {e}", archive.display()))?;
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index).map_err(|e| format!("Couldn't read {}: {e}", archive.display()))?;
        let Some(relative) = entry.enclosed_name() else {
            return Err(format!("{} contains an unsafe path, so it wasn't unpacked.", archive.display()));
        };
        let target = into.join(relative);
        let mode = entry.unix_mode();
        if entry.is_dir() {
            fs::create_dir_all(&target).map_err(|e| format!("Couldn't create {}: {e}", target.display()))?;
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("Couldn't create {}: {e}", parent.display()))?;
        }
        let is_link = mode.is_some_and(|m| m & 0o170000 == 0o120000);
        if is_link {
            let mut link = String::new();
            entry.read_to_string(&mut link).map_err(|e| format!("Couldn't read {}: {e}", archive.display()))?;
            make_symlink(&link, &target)?;
            continue;
        }
        let mut out = File::create(&target).map_err(|e| format!("Couldn't create {}: {e}", target.display()))?;
        io::copy(&mut entry, &mut out).map_err(|e| format!("Couldn't unpack {}: {e}", target.display()))?;
        #[cfg(unix)]
        if let Some(mode) = mode {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&target, fs::Permissions::from_mode(mode & 0o777));
        }
    }
    Ok(())
}

#[cfg(unix)]
fn make_symlink(link: &str, at: &Path) -> Result<()> {
    std::os::unix::fs::symlink(link, at).map_err(|e| format!("Couldn't create link {}: {e}", at.display()))
}

#[cfg(not(unix))]
fn make_symlink(link: &str, at: &Path) -> Result<()> {
    // Windows needs special rights for links; copy what the link points at instead.
    let source = at.parent().map(|dir| dir.join(link)).unwrap_or_default();
    fs::copy(&source, at).map(|_| ()).map_err(|e| format!("Couldn't create {}: {e}", at.display()))
}

/// The folder z3d keeps its own tools in: `Z3D_HOME`, otherwise `.z3d` in the home folder.
pub fn z3d_home() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os("Z3D_HOME") {
        return Ok(PathBuf::from(dir));
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .ok_or("Couldn't find your home folder (HOME isn't set), so z3d has nowhere to keep its tools.")?;
    Ok(PathBuf::from(home).join(".z3d"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unpacks_debian_packages() {
        fn member(name: &str, contents: &[u8]) -> Vec<u8> {
            let mut bytes = format!("{name:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n", 0, 0, 0, 100644, contents.len()).into_bytes();
            bytes.extend_from_slice(contents);
            if contents.len() % 2 == 1 {
                bytes.push(b'\n');
            }
            bytes
        }
        let dir = std::env::temp_dir().join(format!("z3d-unar-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let deb = dir.join("test.deb");
        let mut bytes = b"!<arch>\n".to_vec();
        bytes.extend(member("debian-binary", b"2.0\n"));
        bytes.extend(member("control.tar.xz/", b"odd"));
        bytes.extend(member("data.tar.xz/", b"data!"));
        fs::write(&deb, bytes).unwrap();
        let out = dir.join("out");
        unpack(&deb, &out).unwrap();
        assert_eq!(fs::read(out.join("debian-binary")).unwrap(), b"2.0\n");
        assert_eq!(fs::read(out.join("control.tar.xz")).unwrap(), b"odd");
        assert_eq!(fs::read(out.join("data.tar.xz")).unwrap(), b"data!");

        // A member trying to leave the folder is refused.
        let mut bad = b"!<arch>\n".to_vec();
        bad.extend(member("../evil/", b"x"));
        fs::write(&deb, bad).unwrap();
        assert!(unpack(&deb, &dir.join("bad")).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    /// Serves `body` over HTTP, honouring `Range` requests, and reports the ranges asked for.
    fn serve(body: &'static [u8]) -> (String, std::sync::mpsc::Receiver<Option<u64>>) {
        use std::io::{BufRead, BufReader};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/file.bin", listener.local_addr().unwrap());
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming().take(1) {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut start = None;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line.trim().is_empty() {
                        break;
                    }
                    if let Some(range) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                        start = range.trim().trim_end_matches('-').parse().ok();
                    }
                }
                sender.send(start).unwrap();
                let from = start.unwrap_or(0) as usize;
                let status = if start.is_some() { "206 Partial Content" } else { "200 OK" };
                let rest = &body[from..];
                let _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", rest.len());
                let _ = stream.write_all(rest);
            }
        });
        (url, receiver)
    }

    #[test]
    fn continues_an_interrupted_download() {
        let dir = std::env::temp_dir().join(format!("z3d-resume-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let body: &'static [u8] = b"hello, resumable world\n";
        // An earlier attempt stopped after the first six bytes.
        fs::write(dir.join("file.bin.part"), &body[..6]).unwrap();
        let (url, asked) = serve(body);
        let sha256 = {
            let mut hasher = sha2::Sha256::new();
            hasher.update(body);
            hex(&hasher.finalize())
        };
        let download = Download { url, checksum: Checksum::Sha256(sha256) };
        let path = fetch(&download, &dir, "test file", true).unwrap();
        assert_eq!(asked.recv().unwrap(), Some(6), "only the rest was asked for");
        assert_eq!(fs::read(&path).unwrap(), body);
        assert!(!dir.join("file.bin.part").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn one_install_at_a_time() {
        let dir = std::env::temp_dir().join(format!("z3d-lock-{}", std::process::id()));
        let held = lock(&dir, true).unwrap();
        let other = File::create(dir.join(".install.lock")).unwrap();
        assert!(other.try_lock().is_err(), "a second install waits while the first holds the lock");
        drop(held);
        assert!(other.try_lock().is_ok());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn checks_checksums() {
        let dir = std::env::temp_dir().join(format!("z3d-checksum-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("hello.txt");
        fs::write(&file, "hello\n").unwrap();
        let sha1 = |h: &str| Checksum::Sha1(h.to_string());
        assert!(matches_checksum(&file, &sha1("f572d396fae9206628714fb2ce00f72e94f2258f")).unwrap());
        let sha256 = Checksum::Sha256("5891b5b522d5df086d0ff0b110fbd9d21bb4fc7163af34d08286a2e846f6be03".into());
        assert!(matches_checksum(&file, &sha256).unwrap());
        assert!(!matches_checksum(&file, &sha1("0000000000000000000000000000000000000000")).unwrap());
        let _ = fs::remove_dir_all(&dir);
    }
}
