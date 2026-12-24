//! Prefer the owner's installed Spotify Mix faces. Keep Inter as fallback
//! for missing files, other alphabets and older versions of DirectWrite.
use egui::{FontData, FontDefinitions};
use fastframe_fonts::Weight;
use std::sync::Arc;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_CONTAINER_TYPE_WOFF2, DWRITE_FACTORY_TYPE_SHARED, DWriteCreateFactory, IDWriteFactory5,
};

fn unpack(factory: &IDWriteFactory5, data: &[u8]) -> Option<Vec<u8>> {
    if !data.starts_with(b"wOF2") || data.len() > 2_000_000 {
        return None;
    }
    // SAFETY: DirectWrite borrows the entire input until the stream is dropped.
    // Copy the read-only fragment while its stream and context are still live.
    unsafe {
        let stream = factory
            .UnpackFontFile(
                DWRITE_CONTAINER_TYPE_WOFF2,
                data.as_ptr().cast(),
                data.len() as u32,
            )
            .ok()?;
        let n = stream.GetFileSize().ok()?;
        if !(12..=8_000_000).contains(&n) {
            return None;
        }
        let mut bytes = std::ptr::null_mut();
        let mut cookie = std::ptr::null_mut();
        stream
            .ReadFileFragment(&mut bytes, 0, n, &mut cookie)
            .ok()?;
        let copy = (!bytes.is_null())
            .then(|| std::slice::from_raw_parts(bytes.cast::<u8>(), n as usize).to_vec());
        stream.ReleaseFileFragment(cookie);
        copy
    }
}

pub(super) fn install(fonts: &mut FontDefinitions) {
    let Some(base) = std::env::var_os("APPDATA") else {
        return;
    };
    let folder = std::path::PathBuf::from(base).join("Spotify/Apps/xpui/fonts");
    // SAFETY: requesting a shared factory requires no caller-supplied pointers.
    let Ok(factory) =
        (unsafe { DWriteCreateFactory::<IDWriteFactory5>(DWRITE_FACTORY_TYPE_SHARED) })
    else {
        return;
    };
    let mut count = 0;
    for (weight, face, suffix) in [
        (Weight::Regular, "SpotifyMixUI", "Regular"),
        (Weight::Medium, "SpotifyMixUI", "Regular"),
        (Weight::SemiBold, "SpotifyMixUI", "Bold"),
        (Weight::Bold, "SpotifyMixUITitle", "Bold"),
    ] {
        for script in ["-Cyrl", ""] {
            let name = format!("{face}{script}-{suffix}");
            if !fonts.font_data.contains_key(&name) {
                let Some(bytes) = std::fs::read(folder.join(format!("{name}.woff2")))
                    .ok()
                    .and_then(|bytes| unpack(&factory, &bytes))
                else {
                    continue;
                };
                fonts
                    .font_data
                    .insert(name.clone(), Arc::new(FontData::from_owned(bytes)));
                count += 1;
            }
            fonts
                .families
                .entry(weight.family())
                .or_default()
                .insert(0, name);
        }
    }
    log::info!("Blackout: {count} local Spotify Mix font faces available");
}
