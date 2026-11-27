//! Sound files (OGG, WAV, MP3, FLAC) as Bevy assets, so they load the same way on every
//! platform (from inside the app on phones). Short ones are decoded when loaded; long ones
//! (music) stay compressed and are decoded as they play.

use std::sync::Arc;

use bevy::asset::{AssetLoader, LoadContext, io::Reader};
use bevy::prelude::*;
use kira::sound::static_sound::StaticSoundData;
#[cfg(not(target_arch = "wasm32"))]
use kira::sound::streaming::StreamingSoundData;

/// Files at most this big are decoded when loaded; bigger ones stream.
const DECODE_UP_TO: usize = 2 * 1024 * 1024;

/// A sound file.
#[derive(Asset, TypePath)]
pub struct SoundFile {
    pub(super) bytes: Arc<[u8]>,
    /// Decoded, for short sounds.
    pub(super) decoded: Option<StaticSoundData>,
    /// Its length in seconds.
    pub duration: f64,
}

impl SoundFile {
    /// Reads a file's bytes (decoding it when short).
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self, String> {
        let bytes: Arc<[u8]> = bytes.into();
        // Long files stream as they play; in a web browser, where kira can't stream, every
        // file is decoded whole.
        #[cfg(not(target_arch = "wasm32"))]
        if bytes.len() > DECODE_UP_TO {
            let streaming = StreamingSoundData::from_cursor(std::io::Cursor::new(bytes.clone())).map_err(|e| e.to_string())?;
            return Ok(SoundFile { duration: streaming.duration().as_secs_f64(), bytes, decoded: None });
        }
        let decoded = StaticSoundData::from_cursor(std::io::Cursor::new(bytes.clone())).map_err(|e| e.to_string())?;
        let duration = decoded.duration().as_secs_f64();
        Ok(SoundFile { bytes, decoded: Some(decoded), duration })
    }

    /// Whether it streams as it plays (long files).
    pub fn streams(&self) -> bool {
        self.decoded.is_none()
    }
}

#[derive(Default, TypePath)]
pub(super) struct SoundFileLoader;

impl AssetLoader for SoundFileLoader {
    type Asset = SoundFile;
    type Settings = ();
    type Error = std::io::Error;

    async fn load(&self, reader: &mut dyn Reader, _: &(), context: &mut LoadContext<'_>) -> Result<SoundFile, Self::Error> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        SoundFile::from_bytes(bytes).map_err(|e| std::io::Error::other(format!("{} isn't a sound file z3d can play: {e}", context.path())))
    }

    fn extensions(&self) -> &[&str] {
        &["ogg", "oga", "wav", "mp3", "flac"]
    }
}
