//! Pictures straight into Flutter textures.
//!
//! Decrypted pixels go from here to the platform's texture registry (a GPU
//! texture Flutter draws), never through Dart's garbage-collected memory,
//! which Atropos cannot reliably wipe. Each texture keeps one copy of its
//! pixels for the engine to read; that copy and every copy handed to the
//! engine are wiped when dropped. All textures are released when a vault
//! locks.
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use irondash_run_loop::RunLoop;
use irondash_texture::{
    BoxedPixelData, PayloadProvider, PixelData, PixelDataProvider, SendableTexture, Texture,
};
use zeroize::Zeroizing;

use crate::error::{CoreError, CoreResult};
use crate::view::Picture;

struct Frame {
    width: i32,
    height: i32,
    rgba: Zeroizing<Vec<u8>>,
}

impl PixelDataProvider for Frame {
    fn get(&self) -> PixelData<'_> {
        PixelData {
            width: self.width,
            height: self.height,
            data: &self.rgba,
        }
    }
}

struct Source(Mutex<Option<Frame>>);

impl PayloadProvider<BoxedPixelData> for Source {
    fn get_payload(&self) -> BoxedPixelData {
        let g = self.0.lock().unwrap_or_else(|p| p.into_inner());
        match g.as_ref() {
            Some(f) => Box::new(Frame {
                width: f.width,
                height: f.height,
                rgba: f.rgba.clone(),
            }),
            None => Box::new(Frame {
                width: 1,
                height: 1,
                rgba: Zeroizing::new(vec![0; 4]),
            }),
        }
    }
}

struct Entry {
    texture: Arc<SendableTexture<BoxedPixelData>>,
    source: Arc<Source>,
}

static TEXTURES: Mutex<Option<HashMap<i64, Entry>>> = Mutex::new(None);

fn failed(what: impl std::fmt::Display) -> CoreError {
    CoreError::InvalidInput {
        message: format!("could not show the picture as a texture: {what}"),
    }
}

/// Puts `pic` into a new texture of the Flutter engine `engine` and returns
/// its id. `pic`'s pixels are wiped.
pub fn show(engine: i64, mut pic: Picture) -> CoreResult<i64> {
    let frame = Frame {
        width: pic.width as i32,
        height: pic.height as i32,
        rgba: Zeroizing::new(std::mem::take(&mut pic.rgba)),
    };
    let source = Arc::new(Source(Mutex::new(Some(frame))));
    let provider: Arc<dyn PayloadProvider<BoxedPixelData>> = source.clone();
    let sender = RunLoop::sender_for_main_thread().map_err(failed)?;
    let made = sender.send_and_wait(
        move || -> CoreResult<(i64, Arc<SendableTexture<BoxedPixelData>>)> {
            let t = Texture::new_with_provider(engine, provider).map_err(failed)?;
            let id = t.id();
            t.mark_frame_available().map_err(failed)?;
            Ok((id, t.into_sendable_texture()))
        },
    );
    let (id, texture) = made?;
    let mut g = TEXTURES.lock().unwrap_or_else(|p| p.into_inner());
    g.get_or_insert_with(HashMap::new)
        .insert(id, Entry { texture, source });
    Ok(id)
}

fn wipe(e: Entry) {
    *e.source.0.lock().unwrap_or_else(|p| p.into_inner()) = None;
    // A texture may only be dropped (unregistered) on the main thread.
    let texture = e.texture;
    match RunLoop::sender_for_main_thread() {
        Ok(sender) => sender.send(move || drop(texture)),
        // No main thread to send to: keep it rather than crash.
        Err(_) => std::mem::forget(texture),
    }
}

/// Releases one texture and wipes its pixels.
pub fn release(id: i64) {
    let e = TEXTURES
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .as_mut()
        .and_then(|m| m.remove(&id));
    if let Some(e) = e {
        wipe(e);
    }
}

/// Releases every texture (on lock).
pub fn release_all() {
    let all = TEXTURES
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .take()
        .unwrap_or_default();
    for (_, e) in all {
        wipe(e);
    }
}
