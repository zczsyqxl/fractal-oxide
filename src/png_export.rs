//! Exclusive PNG export shared by the shortcut and the Save button.

use image::{codecs::png::PngEncoder, ExtendedColorType, ImageEncoder, RgbImage};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Reserve the first available name and encode directly to the reserved file.
pub(super) fn save(directory: &Path, image: &RgbImage) -> Result<PathBuf, String> {
    fs::create_dir_all(directory)
        .map_err(|e| format!("Cannot create directory {}: {e}", directory.display()))?;
    save_with(directory, image, |path| File::create_new(path))
}

fn save_with<W: Write>(
    directory: &Path,
    image: &RgbImage,
    mut create: impl FnMut(&Path) -> io::Result<W>,
) -> Result<PathBuf, String> {
    for index in 0..=u64::MAX {
        let path = if index == 0 {
            directory.join("image.png")
        } else {
            directory.join(format!("image_{index:03}.png"))
        };
        let file = match create(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("Cannot create {}: {e}", path.display())),
        };

        // A failed file may be partial. Its name could already refer to a different
        // file, so never reopen or unlink it by path.
        encode(file, image).map_err(|e| format!("Cannot save {}: {e}", path.display()))?;
        return Ok(path);
    }
    Err(format!("No available PNG name in {}", directory.display()))
}

// The image crate's PNG writer emits IEND on drop and discards that write's
// result. Retain the first I/O error even when the encoder reports success.
struct CheckedWriter<W> {
    inner: W,
    failure: Option<io::Error>,
}

impl<W: Write> Write for CheckedWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if let Some(error) = &self.failure {
            return Err(error.kind().into());
        }
        self.inner.write_all(bytes).map_err(|error| {
            let kind = error.kind();
            self.failure = Some(error);
            io::Error::from(kind)
        })?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

fn encode(file: impl Write, image: &RgbImage) -> Result<(), String> {
    let mut writer = CheckedWriter {
        inner: file,
        failure: None,
    };
    let result = PngEncoder::new(&mut writer).write_image(
        image.as_raw(),
        image.width(),
        image.height(),
        ExtendedColorType::Rgb8,
    );
    if let Some(error) = writer.failure {
        return Err(format!("PNG write failed: {error}"));
    }
    result.map_err(|e| format!("PNG encoding failed: {e}"))?;
    writer.flush().map_err(|e| format!("PNG flush failed: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{egui, AppConfig, FractalApp, PaletteType};
    use image::Rgb;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Barrier;

    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::current_exe()
                .unwrap()
                .with_file_name(format!("png-test-{}-{id}", std::process::id()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn sample(value: u8) -> RgbImage {
        RgbImage::from_pixel(2, 1, Rgb([value, 0, 0]))
    }

    #[test]
    fn fills_the_first_gap_and_skips_consecutive_conflicts() {
        let dir = TestDir::new();
        let folder = dir.0.join("images");
        assert_eq!(save(&folder, &sample(0)).unwrap(), folder.join("image.png"));
        for index in [1, 2, 4] {
            fs::write(folder.join(format!("image_{index:03}.png")), [index]).unwrap();
        }
        for index in [3, 5] {
            let path = save(&folder, &sample(index)).unwrap();
            assert_eq!(path, folder.join(format!("image_{index:03}.png")));
            assert_eq!(image::open(path).unwrap().to_rgb8(), sample(index));
        }
        for index in [1, 2, 4] {
            let path = folder.join(format!("image_{index:03}.png"));
            assert_eq!(fs::read(path).unwrap(), [index]);
        }
        assert_eq!(
            image::open(folder.join("image.png")).unwrap().to_rgb8(),
            sample(0)
        );
    }

    #[test]
    fn concurrent_exports_keep_each_writers_own_pixels() {
        const WRITERS: u8 = 8;
        let dir = TestDir::new();
        let folder = &dir.0;
        let barrier = &Barrier::new(WRITERS.into());
        std::thread::scope(|scope| {
            let workers: Vec<_> = (0..WRITERS)
                .map(|id| {
                    scope.spawn(move || {
                        barrier.wait();
                        save(folder, &sample(id)).unwrap()
                    })
                })
                .collect();
            for (id, worker) in workers.into_iter().enumerate() {
                let path = worker.join().unwrap();
                assert_eq!(image::open(path).unwrap().to_rgb8(), sample(id as u8));
            }
        });
        assert_eq!(fs::read_dir(folder).unwrap().count(), usize::from(WRITERS));
        assert!(folder.join("image.png").is_file());
        for index in 1..WRITERS {
            assert!(folder.join(format!("image_{index:03}.png")).is_file());
        }
    }

    #[test]
    fn numbering_continues_past_three_digits() {
        let mut attempts = 0;
        let path = save_with(Path::new("images"), &sample(0), |path| {
            attempts += 1;
            if attempts <= 1000 {
                if attempts == 1000 {
                    assert!(path.ends_with("image_999.png"));
                }
                Err(io::ErrorKind::AlreadyExists.into())
            } else {
                Ok(io::sink())
            }
        })
        .unwrap();
        assert!(path.ends_with("image_1000.png"));
    }

    #[test]
    fn creation_stops_on_permission_failure_after_collision() {
        let mut attempts = 0;
        let error = save_with(Path::new("images"), &sample(0), |_| {
            attempts += 1;
            match attempts {
                1 => Err(io::ErrorKind::AlreadyExists.into()),
                2 => Err(io::Error::new(io::ErrorKind::PermissionDenied, "denied")),
                _ => Ok(io::sink()),
            }
        })
        .unwrap_err();
        assert_eq!(attempts, 2);
        assert!(
            error.contains("image_001.png") && error.contains("denied"),
            "{error}"
        );
    }

    #[test]
    fn encoding_failure_preserves_the_reserved_name() {
        let dir = TestDir::new();
        let error = save(&dir.0, &RgbImage::new(0, 1)).unwrap_err();
        assert!(
            error.contains("image.png") && error.contains("encoding failed"),
            "{error}"
        );
        assert!(dir.0.join("image.png").is_file());
        assert_eq!(
            save(&dir.0, &sample(2)).unwrap(),
            dir.0.join("image_001.png")
        );
    }

    struct FailingWriter<W> {
        inner: W,
        remaining: usize,
    }

    impl<W: Write> Write for FailingWriter<W> {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if self.remaining == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "write rejected",
                ));
            }
            let written = self.inner.write(&buf[..buf.len().min(self.remaining)])?;
            self.remaining -= written;
            Ok(written)
        }

        fn flush(&mut self) -> io::Result<()> {
            Err(io::Error::other("flush rejected"))
        }
    }

    #[test]
    fn write_errors_including_the_last_iend_byte_do_not_retry() {
        let image = sample(1);
        let mut bytes = Vec::new();
        encode(&mut bytes, &image).unwrap();
        assert!(bytes.ends_with(b"\0\0\0\0IEND\xaeB\x60\x82"));
        for remaining in [0, bytes.len() - 1] {
            let error = save_with(Path::new("images"), &image, |path| {
                assert!(path.ends_with("image.png"));
                Ok(FailingWriter {
                    inner: io::sink(),
                    remaining,
                })
            })
            .unwrap_err();
            assert!(
                error.contains("image.png") && error.contains("write rejected"),
                "{error}"
            );
        }
    }

    #[test]
    fn flush_failure_never_removes_a_replacement_file() {
        let dir = TestDir::new();
        let error = save_with(&dir.0, &sample(1), |path| {
            let file = File::create_new(path)?;
            fs::rename(path, dir.0.join("moved.png"))?;
            let mut replacement = File::create_new(path)?;
            replacement.write_all(b"replacement")?;
            Ok(FailingWriter {
                inner: file,
                remaining: usize::MAX,
            })
        })
        .unwrap_err();
        assert!(
            error.contains("image.png") && error.contains("flush rejected"),
            "{error}"
        );
        assert_eq!(fs::read(dir.0.join("image.png")).unwrap(), b"replacement");
        assert_eq!(
            image::open(dir.0.join("moved.png")).unwrap().to_rgb8(),
            sample(1)
        );
    }

    fn ready_app() -> FractalApp {
        let mut app = FractalApp::new(&AppConfig::default());
        app.render.cached_image = Some(egui::ColorImage::new([8, 6], egui::Color32::GREEN));
        app.render.needs_render = false;
        app
    }

    #[test]
    fn shortcut_and_button_share_names_but_keep_their_scales() {
        let dir = TestDir::new();
        let mut app = ready_app();
        app.export_scale = 4;
        app.save_and_report(&dir.0, true);
        app.save_and_report(&dir.0, false);
        app.export_scale = 2;
        app.save_and_report(&dir.0, false);
        for (name, scale) in [("image.png", 1), ("image_001.png", 4), ("image_002.png", 2)] {
            assert_eq!(
                image::image_dimensions(dir.0.join(name)).unwrap(),
                (8 * scale, 6 * scale)
            );
        }
        assert!(app
            .interaction
            .status_message
            .unwrap()
            .0
            .contains("Saved 2x"));
    }

    #[test]
    fn directory_errors_reach_the_status_message() {
        let dir = TestDir::new();
        let path = dir.0.join("blocked");
        fs::write(&path, b"keep").unwrap();
        let mut app = ready_app();
        app.save_and_report(&path, true);
        let status = app.interaction.status_message.unwrap().0;
        assert!(
            status.contains("Error:") && status.contains("blocked"),
            "{status}"
        );
        assert_eq!(fs::read(path).unwrap(), b"keep");
    }

    #[test]
    fn missing_or_invalid_frames_create_no_files() {
        let dir = TestDir::new();
        let mut app = ready_app();
        assert!(app.save_image(&dir.0, u32::MAX).is_err());
        app.render.cached_image = None;
        assert!(app.save_image(&dir.0, 1).unwrap_err().contains("No image"));
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);
    }

    #[test]
    fn pending_active_and_delayed_renders_reject_saves_until_ready() {
        let dir = TestDir::new();
        let mut app = ready_app();
        app.controls.palette_type = PaletteType::Fire;
        app.invalidate_cache();
        app.save_and_report(&dir.0, true);
        assert!(app
            .interaction
            .status_message
            .as_ref()
            .unwrap()
            .0
            .contains("Wait"));
        app.render.needs_render = false;
        app.render.is_rendering = true;
        assert!(app.save_image(&dir.0, 2).is_err());
        app.render.is_rendering = false;
        app.render.render_delay = 1;
        assert!(app.save_image(&dir.0, 1).is_err());
        app.render.render_delay = 0;
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);
        let fire = image::open(app.save_image(&dir.0, 1).unwrap())
            .unwrap()
            .to_rgb8();
        assert_ne!(fire, RgbImage::from_pixel(8, 6, Rgb([0, 255, 0])));
        app.controls.palette_type = PaletteType::Grayscale;
        for supersampling in [false, true] {
            app.render.supersampling_enabled = supersampling;
            let gray = image::open(app.save_image(&dir.0, 1).unwrap())
                .unwrap()
                .to_rgb8();
            assert_ne!(gray, fire);
            assert!(gray.pixels().all(|p| p[0] == p[1] && p[1] == p[2]));
        }
    }
}
