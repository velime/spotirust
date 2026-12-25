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

/// Spotify's own package, or the folder a customised Spotify unpacks it to.
struct Faces {
    folder: std::path::PathBuf,
    package: Option<zip::ZipArchive<std::fs::File>>,
}

impl Faces {
    fn new(apps: &std::path::Path) -> Self {
        Self {
            folder: apps.join("xpui/fonts"),
            package: std::fs::File::open(apps.join("xpui.spa"))
                .ok()
                .and_then(|file| zip::ZipArchive::new(file).ok()),
        }
    }

    fn read(&mut self, name: &str) -> Option<Vec<u8>> {
        use std::io::Read as _;
        if let Ok(bytes) = std::fs::read(self.folder.join(format!("{name}.woff2"))) {
            return Some(bytes);
        }
        let package = self.package.as_mut()?;
        let file = package.by_name(&format!("fonts/{name}.woff2")).ok()?;
        let mut bytes = Vec::new();
        // One byte past what `unpack` takes, so a larger file is refused.
        file.take(2_000_001).read_to_end(&mut bytes).ok()?;
        Some(bytes)
    }
}

pub(super) fn install(fonts: &mut FontDefinitions) {
    // Tests measure text, and must not depend on what this machine has.
    if cfg!(test) {
        return;
    }
    let Some(base) = std::env::var_os("APPDATA") else {
        return;
    };
    let mut faces = Faces::new(&std::path::PathBuf::from(base).join("Spotify/Apps"));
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
                let Some(bytes) = faces.read(&name).and_then(|bytes| unpack(&factory, &bytes))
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

#[cfg(test)]
mod tests {
    use super::Faces;
    use std::io::Write as _;

    #[test]
    fn faces_come_from_the_package_or_the_unpacked_folder() {
        let apps = std::env::temp_dir().join(format!("spotifast-mix-{}", std::process::id()));
        std::fs::create_dir_all(apps.join("xpui/fonts")).unwrap();
        let file = std::fs::File::create(apps.join("xpui.spa")).unwrap();
        let mut package = zip::ZipWriter::new(file);
        for name in ["A", "B"] {
            let options = zip::write::SimpleFileOptions::default();
            package
                .start_file(format!("fonts/{name}.woff2"), options)
                .unwrap();
            package.write_all(b"packed").unwrap();
        }
        package.finish().unwrap();
        std::fs::write(apps.join("xpui/fonts/B.woff2"), b"unpacked").unwrap();
        let mut faces = Faces::new(&apps);
        assert_eq!(faces.read("A").unwrap(), b"packed");
        assert_eq!(faces.read("B").unwrap(), b"unpacked");
        assert!(faces.read("C").is_none());
        drop(faces);
        std::fs::remove_dir_all(apps).unwrap();
    }
}
