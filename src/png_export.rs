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

    // Drive the same controls, paint passes and renderer used by eframe. Only
    // the destination is injected, so tests never resolve a user's images path.
    struct TestUi {
        ctx: egui::Context,
        app: FractalApp,
        screen: egui::Rect,
        directory: PathBuf,
    }

    impl TestUi {
        fn new(directory: PathBuf, width: f32, height: f32) -> Self {
            Self {
                ctx: egui::Context::default(),
                app: FractalApp::new(&AppConfig::default()),
                screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, height)),
                directory,
            }
        }

        fn frame(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
            let input = egui::RawInput {
                screen_rect: Some(self.screen),
                events,
                ..Default::default()
            };
            self.ctx.run(input, |ctx| {
                self.app.update_ui(ctx, || self.directory.clone())
            })
        }

        fn click(&mut self, label: &str) {
            let frame = self.frame(vec![]);
            let pos = frame
                .shapes
                .iter()
                .find_map(|shape| {
                    if let egui::Shape::Text(text) = &shape.shape {
                        let rect = text.visual_bounding_rect();
                        if text.galley.text() == label && shape.clip_rect.contains(rect.center()) {
                            return Some(rect.center());
                        }
                    }
                    None
                })
                .unwrap_or_else(|| panic!("Missing visible button {label}"));
            self.frame(vec![egui::Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                self.frame(vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }]);
            }
        }

        fn save(&mut self, shortcut: bool) {
            if shortcut {
                for pressed in [true, false] {
                    self.frame(vec![egui::Event::Key {
                        key: egui::Key::S,
                        physical_key: None,
                        pressed,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    }]);
                }
            } else {
                self.click("Save (S)");
            }
        }

        fn settle(&mut self) -> egui::FullOutput {
            for _ in 0..150 {
                let output = self.frame(vec![]);
                let render = &self.app.render;
                if !render.needs_render && !render.is_rendering && !render.texture_dirty {
                    return output;
                }
            }
            panic!("Renderer did not settle");
        }
    }

    #[test]
    fn save_errors_are_readable_in_short_windows() {
        let dir = TestDir::new();
        let mut long = dir.0.clone();
        for _ in 0..6 {
            long.push("long-directory-".repeat(8));
        }
        fs::create_dir_all(&long).unwrap();
        let mut unreadable = Vec::new();
        for parent in [&dir.0, &long] {
            let path = parent.join("images");
            fs::write(&path, b"keep").unwrap();
            let cause = fs::create_dir_all(&path).unwrap_err();
            let message = format!("Error: Cannot create directory {}: {cause}", path.display());
            for (width, height) in [(400.0, 550.0), (400.0, 600.0), (320.0, 460.0)] {
                for shortcut in [true, false] {
                    let mut ui = TestUi::new(path.clone(), width, height);
                    for index in 0..12 {
                        ui.app.add_bookmark(format!("Bookmark {index}"));
                    }
                    ui.settle();
                    ui.save(shortcut);
                    if width == 320.0 {
                        // Also read the error after ordinary status messages would expire.
                        let (_, time) = ui.app.interaction.status_message.as_mut().unwrap();
                        *time -= std::time::Duration::from_secs_f64(crate::STATUS_TIMEOUT_SECS);
                    }
                    ui.frame(vec![]);
                    let mut events = vec![];
                    let mut seen = Vec::new();
                    let mut first_y = None;
                    let mut scrolled = false;
                    for _ in 0..40 {
                        let frame = ui.frame(events);
                        let Some((text, clip)) = frame.shapes.iter().find_map(|shape| {
                            if let egui::Shape::Text(text) = &shape.shape {
                                if text.galley.text() == message {
                                    return Some((text, shape.clip_rect.intersect(ui.screen)));
                                }
                            }
                            None
                        }) else {
                            break;
                        };
                        let rows = &text.galley.rows;
                        if seen.is_empty() {
                            seen.resize(rows.len(), false);
                            first_y = Some(text.pos.y);
                            println!(
                                "UI height={height} shortcut={shortcut} bytes={} cause={cause} \
                                 bounds={:?} clip={clip:?}",
                                message.len(),
                                text.visual_bounding_rect()
                            );
                        }
                        scrolled |= text.pos.y < first_y.unwrap();
                        for (row, visible) in rows.iter().zip(&mut seen) {
                            let bounds = row.visuals.mesh_bounds.translate(text.pos.to_vec2());
                            *visible |= clip.contains_rect(bounds);
                        }
                        if seen.iter().all(|v| *v) {
                            break;
                        }
                        events = vec![
                            egui::Event::PointerMoved(clip.center()),
                            egui::Event::MouseWheel {
                                unit: egui::MouseWheelUnit::Point,
                                delta: egui::vec2(0.0, -36.0),
                                modifiers: egui::Modifiers::NONE,
                            },
                        ];
                    }
                    let count = seen.iter().filter(|v| **v).count();
                    println!(
                        "UI height={height} shortcut={shortcut} bytes={} \
                         rows={count}/{} scrolled={scrolled}",
                        message.len(),
                        seen.len()
                    );
                    if seen.is_empty() || count != seen.len() {
                        unreadable.push((height, shortcut, message.len(), count, seen.len()));
                    }
                    assert_eq!(ui.app.bookmarks.len(), 12);
                    assert_eq!(fs::read(&path).unwrap(), b"keep");
                }
            }
        }
        assert!(
            unreadable.is_empty(),
            "unreadable (height, shortcut, bytes, visible, total): {unreadable:?}"
        );
    }

    fn expected_pixels(
        app: &FractalApp,
        processor: crate::color_pipeline::ColorProcessorType,
        width: u32,
        height: u32,
    ) -> Vec<egui::Color32> {
        let config = crate::RenderConfig {
            width,
            height,
            supersampling: false,
            max_iterations: crate::DEFAULT_ITERATIONS,
            palette_type: PaletteType::Classic,
            palette_offset: 0.0,
            color_pipeline: crate::color_pipeline::ColorPipeline::from_type(processor),
        };
        let mut engine = crate::RenderEngine::default();
        engine.start_render(&config);
        engine.render_full_chunk(app.fractal.as_ref(), &app.get_view(), &config, 0, height);
        engine.finalize(&config).unwrap()
    }

    #[test]
    fn reset_and_normal_exports_match_processor_canvas_and_cache() {
        use crate::color_pipeline::ColorProcessorType::{OrbitTrapOrigin, Palette, Smooth};

        let mut failures = Vec::new();
        for selected in [Smooth, OrbitTrapOrigin] {
            let dir = TestDir::new();
            let mut ui = TestUi::new(dir.0.clone(), 360.0, 400.0);
            let mut files = std::collections::HashSet::new();
            ui.settle();
            ui.click(Palette.display_name());
            ui.click(selected.display_name());

            for reset in [false, true] {
                if reset {
                    ui.click("Reset All");
                }
                let expected = if reset { Palette } else { selected };
                let frame = ui.settle();
                let render = &ui.app.render;
                let id = render.cached_texture.as_ref().unwrap().id();
                assert!(frame.shapes.iter().any(|s| s.shape.texture_id() == id
                    && s.clip_rect.intersects(s.shape.visual_bounding_rect())));
                let (_, delta) = frame
                    .textures_delta
                    .set
                    .iter()
                    .find(|(key, _)| *key == id)
                    .expect("Stable canvas must upload the completed texture");
                let egui::ImageData::Color(texture) = &delta.image else {
                    panic!("Expected a color canvas");
                };
                let cache = render.cached_image.clone().unwrap();
                assert_eq!(texture.as_ref(), &cache);
                let (w, h) = (cache.width() as u32, cache.height() as u32);
                let controls = ui.app.controls.color_processor_type;
                let view = ui.app.get_view().color_processor_type;
                println!(
                    "Canvas selected={selected:?} reset={reset} controls={controls:?} \
                     view={view:?} expected={expected:?} texture=cache {w}x{h}"
                );
                assert_eq!(view, expected);
                assert_eq!(cache.pixels, expected_pixels(&ui.app, expected, w, h));
                if controls != expected {
                    failures.push(format!("controls {controls:?} != {expected:?}"));
                }

                for (shortcut, scale) in [(true, 1), (false, 1), (false, 2), (false, 4)] {
                    if !shortcut {
                        ui.click(&format!("{scale}x"));
                    }
                    ui.save(shortcut);
                    let status = &ui.app.interaction.status_message.as_ref().unwrap().0;
                    let file = status
                        .strip_prefix(&format!("Saved {scale}x: "))
                        .unwrap_or_else(|| panic!("Unexpected save status: {status}"));
                    assert_eq!(Path::new(file).parent(), Some(dir.0.as_path()));
                    assert!(files.insert(file.to_owned()), "Reused export {file}");
                    let png = image::open(file).unwrap().to_rgb8();
                    assert_eq!(png.dimensions(), (w * scale, h * scale));
                    let reference = if scale == 1 {
                        &texture.pixels
                    } else {
                        &expected_pixels(&ui.app, expected, w * scale, h * scale)
                    };
                    let different = png
                        .pixels()
                        .zip(reference)
                        .filter(|(pixel, color)| pixel.0 != [color.r(), color.g(), color.b()])
                        .count();
                    println!(
                        "PNG selected={selected:?} reset={reset} shortcut={shortcut} \
                         scale={scale} size={:?} different={different}/{}",
                        png.dimensions(),
                        reference.len()
                    );
                    if different != 0 {
                        failures.push(format!(
                            "{selected:?} reset={reset} shortcut={shortcut} \
                             scale={scale} differences={different}"
                        ));
                    }
                }
            }
        }
        assert!(failures.is_empty(), "Processor mismatches: {failures:?}");
    }
}
