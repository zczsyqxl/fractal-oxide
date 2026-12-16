use eframe::egui;
use image::{ImageBuffer, Rgb};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

mod color_pipeline;
mod command;
mod fractal;
mod palette;
mod png_export;
mod renderer;
mod ui;
mod viewport;

use command::{AppState, CommandHistory, ViewCommand};
use fractal::{registry::FractalRegistry, Fractal, FractalType};
use palette::PaletteType;
use renderer::{RenderConfig, RenderEngine, RenderRegion};
use ui::{FractalControls, RenderStatus};
use viewport::Viewport;

// Application-wide constants
const DEFAULT_WINDOW_WIDTH: f32 = 1200.0;
const DEFAULT_WINDOW_HEIGHT: f32 = 800.0;
const DEFAULT_ITERATIONS: u32 = 200;
const MAX_ITERATIONS_CAP: u32 = 2000;
const ADAPTIVE_ITER_COEFFICIENT: f64 = 50.0;
const UNDO_HISTORY_CAPACITY: usize = 50;
const STATUS_TIMEOUT_SECS: f64 = 3.0;
const DRAG_THRESHOLD_PX: f32 = 10.0;
const RENDER_DELAY_FRAMES: u32 = 2;
const MINIMAP_SIZE: usize = 150;
const MINIMAP_MAX_ITER: u32 = 50;
const MINIMAP_MAP_RANGE: f64 = 4.0;
const CONTROL_PANEL_WIDTH: f32 = 280.0;
const BOOKMARK_SCROLL_HEIGHT: f32 = 150.0;
const SAVE_ERROR_SCROLL_HEIGHT: f32 = 160.0;
const ZOOM_KEYBOARD_FACTOR: f64 = 1.5;
const PAN_AMOUNT_BASE: f64 = 0.5;
const SCROLL_ZOOM_SENSITIVITY: f64 = 0.01;
const SCROLL_DEADZONE: f32 = 0.1;
const ABOUT_IMAGE_PATH: &str = "resources/orbit_trap_grayscale.png";
const ABOUT_IMAGE_DISPLAY_WIDTH: f32 = 452.0;
const ABOUT_IMAGE_DISPLAY_HEIGHT: f32 = 392.0;

/// Application configuration for persistence
#[derive(Serialize, Deserialize, Clone)]
struct AppConfig {
    window_width: f32,
    window_height: f32,
    default_iterations: u32,
    default_fractal: FractalType,
    default_palette: PaletteType,
    supersampling_enabled: bool,
    adaptive_iterations: bool,
    bookmarks: Vec<Bookmark>,
}

impl Default for AppConfig {
    fn default() -> Self {
        AppConfig {
            window_width: DEFAULT_WINDOW_WIDTH,
            window_height: DEFAULT_WINDOW_HEIGHT,
            default_iterations: DEFAULT_ITERATIONS,
            default_fractal: FractalType::Mandelbrot,
            default_palette: PaletteType::Classic,
            supersampling_enabled: false,
            adaptive_iterations: false,
            bookmarks: Vec::new(),
        }
    }
}

impl AppConfig {
    fn config_path() -> Option<PathBuf> {
        dirs::config_dir().map(|dir| dir.join("fractal-oxide").join("config.json"))
    }

    fn images_dir() -> Option<PathBuf> {
        dirs::config_dir().map(|dir| dir.join("fractal-oxide").join("images"))
    }

    fn images_dir_fallback() -> PathBuf {
        dirs::picture_dir()
            .unwrap_or_else(|| dirs::home_dir().unwrap_or_else(|| PathBuf::from(".")))
            .join("FractalOxide")
    }

    fn load() -> Self {
        if let Some(path) = Self::config_path() {
            if let Ok(contents) = std::fs::read_to_string(&path) {
                if let Ok(config) = serde_json::from_str(&contents) {
                    return config;
                }
            }
        }
        Self::default()
    }

    fn save(&self) -> Result<(), String> {
        let path = Self::config_path().ok_or("Could not determine config directory")?;
        std::fs::create_dir_all(path.parent().unwrap())
            .map_err(|e| format!("Failed to create config directory: {}", e))?;
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("Failed to serialize config: {}", e))?;
        std::fs::write(&path, json).map_err(|e| format!("Failed to write config: {}", e))?;
        Ok(())
    }
}

/// Bookmark for saving interesting locations
#[derive(Serialize, Deserialize, Clone, Debug)]
struct Bookmark {
    name: String,
    fractal_type: FractalType,
    center_x: f64,
    center_y: f64,
    zoom: f64,
    max_iterations: u32,
    palette_type: PaletteType,
    #[serde(default)]
    color_processor_type: color_pipeline::ColorProcessorType,
    #[serde(default)]
    fractal_params: HashMap<String, f64>,
}

#[derive(Debug, Clone, Default)]
pub struct FractalViewState {
    pub center_x: f64,
    pub center_y: f64,
    pub zoom: f64,
    pub max_iterations: u32,
    pub fractal_params: HashMap<String, f64>,
    pub palette_type: PaletteType,
    pub color_processor_type: color_pipeline::ColorProcessorType,
}

/// State related to fractal rendering (engine, config, progress, caches)
struct RenderState {
    engine: RenderEngine,
    config: Option<RenderConfig>,
    needs_render: bool,
    is_rendering: bool,
    render_progress: f32,
    render_start_time: Option<Instant>,
    last_render_time: Option<f64>,
    render_chunk_start: u32,
    /// Partial render regions for pan optimization
    partial_render_regions: Vec<RenderRegion>,
    current_region_index: usize,
    /// Delay rendering by N frames (for zoom preview)
    render_delay: u32,
    /// Cached fractal image pixels
    cached_image: Option<egui::ColorImage>,
    /// GPU texture handle (only recreated when dirty)
    cached_texture: Option<egui::TextureHandle>,
    texture_dirty: bool,
    /// Previous image for zoom preview blitting
    prev_image: Option<egui::ColorImage>,
    cached_width: u32,
    cached_height: u32,
    supersampling_enabled: bool,
    adaptive_iterations: bool,
}

impl Default for RenderState {
    fn default() -> Self {
        Self {
            engine: RenderEngine::default(),
            config: None,
            needs_render: true,
            is_rendering: false,
            render_progress: 0.0,
            render_start_time: None,
            last_render_time: None,
            render_chunk_start: 0,
            partial_render_regions: Vec::new(),
            current_region_index: 0,
            render_delay: 0,
            cached_image: None,
            cached_texture: None,
            texture_dirty: false,
            prev_image: None,
            cached_width: 0,
            cached_height: 0,
            supersampling_enabled: false,
            adaptive_iterations: false,
        }
    }
}

/// State related to mouse/keyboard interaction
#[derive(Default)]
struct InteractionState {
    bookmark_reader_active: bool,
    discard_reader_scroll: bool,
    drag_start: Option<egui::Pos2>,
    drag_current: Option<egui::Pos2>,
    zoom_preview: Option<ZoomPreview>,
    mouse_fractal_pos: Option<(f64, f64)>,
    status_message: Option<(String, Instant)>,
    show_save_error: bool,
}

struct FractalApp {
    fractal: Box<dyn Fractal>,
    controls: FractalControls,
    views: HashMap<FractalType, FractalViewState>,
    command_histories: HashMap<FractalType, CommandHistory>,
    render: RenderState,
    interaction: InteractionState,
    bookmarks: Vec<Bookmark>,
    bookmark_search: String,
    show_bookmark_dialog: bool,
    bookmark_name_input: String,
    minimap_enabled: bool,
    cached_minimap_texture: Option<egui::TextureHandle>,
    minimap_dirty: bool,
    export_scale: u32,
    show_about_dialog: bool,
    cached_about_texture: Option<egui::TextureHandle>,
    fractal_registry: FractalRegistry,
    viewport: Viewport,
    actual_window_width: f32,
    actual_window_height: f32,
}

struct ZoomPreview {
    sel_min: egui::Pos2,
    sel_max: egui::Pos2,
}

impl FractalApp {
    fn new(config: &AppConfig) -> Self {
        let registry = FractalRegistry::default();
        let mut views = HashMap::new();

        // Initialize views from registry metadata
        for ft in registry.all_types() {
            if let Some(metadata) = registry.metadata(ft) {
                // Phoenix has different default iterations
                let max_iter = if ft == FractalType::Phoenix {
                    100
                } else {
                    config.default_iterations
                };
                views.insert(
                    ft,
                    FractalViewState {
                        center_x: metadata.default_center.0,
                        center_y: metadata.default_center.1,
                        zoom: metadata.default_zoom,
                        max_iterations: max_iter,
                        fractal_params: HashMap::new(),
                        palette_type: config.default_palette,
                        color_processor_type: color_pipeline::ColorProcessorType::default(),
                    },
                );
            }
        }

        // Phoenix has different default iterations
        let initial_iterations = if config.default_fractal == FractalType::Phoenix {
            100
        } else {
            config.default_iterations
        };

        let controls = FractalControls {
            fractal_type: config.default_fractal,
            max_iterations: initial_iterations,
            pending_max_iterations: initial_iterations,
            palette_type: config.default_palette,
            ..Default::default()
        };

        let fractal = registry
            .create(config.default_fractal)
            .expect("Default fractal should be registered");

        let render = RenderState {
            supersampling_enabled: config.supersampling_enabled,
            adaptive_iterations: config.adaptive_iterations,
            ..Default::default()
        };

        FractalApp {
            fractal,
            controls,
            views,
            command_histories: registry
                .all_types()
                .into_iter()
                .map(|ft| (ft, CommandHistory::new(UNDO_HISTORY_CAPACITY)))
                .collect(),
            render,
            interaction: InteractionState::default(),
            bookmarks: config.bookmarks.clone(),
            bookmark_search: String::new(),
            show_bookmark_dialog: false,
            bookmark_name_input: String::new(),
            minimap_enabled: false,
            cached_minimap_texture: None,
            minimap_dirty: true,
            export_scale: 1,
            show_about_dialog: false,
            cached_about_texture: None,
            fractal_registry: registry,
            viewport: Viewport::new(
                config.default_fractal.default_center().0,
                config.default_fractal.default_center().1,
                1.0,
            ),
            actual_window_width: config.window_width,
            actual_window_height: config.window_height,
        }
    }

    /// Helper method to create a fractal using the registry
    fn create_fractal(&self, fractal_type: FractalType) -> Box<dyn Fractal> {
        self.fractal_registry
            .create(fractal_type)
            .expect("Fractal should be registered")
    }

    fn get_view(&self) -> FractalViewState {
        self.views
            .get(&self.controls.fractal_type)
            .cloned()
            .unwrap_or_default()
    }

    fn get_command_history(&mut self) -> &mut CommandHistory {
        self.command_histories
            .entry(self.controls.fractal_type)
            .or_insert_with(|| CommandHistory::new(UNDO_HISTORY_CAPACITY))
    }

    fn set_view(&mut self, view: FractalViewState) {
        self.views.insert(self.controls.fractal_type, view.clone());
        self.viewport = Viewport::from_view(
            view.center_x,
            view.center_y,
            view.zoom,
            self.render.cached_width.max(1),
            self.render.cached_height.max(1),
        );
    }

    fn update_viewport_dimensions(&mut self, width: u32, height: u32) {
        self.viewport.set_dimensions(width, height);
    }

    fn invalidate_cache(&mut self) {
        self.render.needs_render = true;
        self.render.texture_dirty = true;
        self.minimap_dirty = true;
        self.render.partial_render_regions.clear();
        self.render.current_region_index = 0;
    }

    fn calculate_adaptive_iterations(&self, zoom: f64) -> u32 {
        let base_iter = self.controls.max_iterations;
        let zoom_factor = if zoom > 1.0 { zoom.log2() } else { 0.0 };
        let additional = (ADAPTIVE_ITER_COEFFICIENT * zoom_factor) as u32;
        (base_iter + additional).min(MAX_ITERATIONS_CAP)
    }

    fn execute_view_command(&mut self, old_view: &FractalViewState, new_view: &FractalViewState) {
        if (old_view.center_x - new_view.center_x).abs() < 1e-15
            && (old_view.center_y - new_view.center_y).abs() < 1e-15
            && (old_view.zoom - new_view.zoom).abs() < 1e-15
        {
            return;
        }

        let command = Box::new(ViewCommand::from_views(old_view, new_view));
        let mut state = self.to_app_state();
        self.get_command_history().execute(command, &mut state);
        self.apply_app_state(&state);
    }

    fn to_app_state(&self) -> AppState {
        AppState {
            fractal_type: self.controls.fractal_type,
            view: self.get_view(),
            palette_offset: self.controls.palette_offset,
        }
    }

    fn apply_app_state(&mut self, state: &AppState) {
        self.controls.fractal_type = state.fractal_type;
        self.controls.max_iterations = state.view.max_iterations;
        self.controls.pending_max_iterations = state.view.max_iterations;
        self.controls.palette_type = state.view.palette_type;
        self.controls.palette_offset = state.palette_offset;
        self.controls.color_processor_type = state.view.color_processor_type;

        // Update the view and viewport in one place
        self.set_view(state.view.clone());
    }

    fn save_image(&self, directory: &Path, scale_factor: u32) -> Result<PathBuf, String> {
        if self.render.needs_render || self.render.is_rendering || self.render.render_delay > 0 {
            return Err("Wait for rendering to finish before saving".into());
        }
        let frame = self
            .render
            .cached_image
            .as_ref()
            .ok_or("No image to save - wait for rendering to finish")?;
        let scaled = |size: usize| {
            u32::try_from(size)
                .ok()
                .and_then(|size| size.checked_mul(scale_factor))
                .filter(|&size| size > 0)
                .ok_or("Invalid PNG dimensions")
        };
        let width = scaled(frame.width())?;
        let height = scaled(frame.height())?;
        let mut image = ImageBuffer::new(width, height);

        // A render that finished after a palette change can have stale pixels
        // even when idle. Use the frame only for dimensions and render afresh.
        if scale_factor == 1 && self.render.supersampling_enabled {
            let view = self.get_view();
            let config = RenderConfig {
                width,
                height,
                supersampling: true,
                max_iterations: if self.render.adaptive_iterations {
                    self.calculate_adaptive_iterations(view.zoom)
                } else {
                    self.controls.max_iterations
                },
                palette_type: self.controls.palette_type,
                palette_offset: self.controls.palette_offset,
                color_pipeline: color_pipeline::ColorPipeline::from_type(
                    self.controls.color_processor_type,
                ),
            };
            let region = RenderRegion {
                x: 0,
                y: 0,
                width,
                height,
            };
            let chunk = self
                .render
                .engine
                .render_region(&region, self.fractal.as_ref(), &view, &config, 0, height)
                .ok_or("Could not render supersampled PNG")?;
            for (pixel, color) in image.pixels_mut().zip(chunk.pixels) {
                *pixel = Rgb([color.r(), color.g(), color.b()]);
            }
        } else {
            self.render_high_res(&mut image, width, height)?;
        }
        png_export::save(directory, &image)
    }

    fn save_and_report(&mut self, directory: &Path, shortcut: bool) {
        let scale = if shortcut { 1 } else { self.export_scale };
        match self.save_image(directory, scale) {
            Ok(path) => self.set_status(format!("Saved {scale}x: {}", path.display())),
            Err(error) => {
                self.set_status(format!("Error: {error}"));
                self.interaction.show_save_error = true;
            }
        }
    }

    fn render_high_res(
        &self,
        buffer: &mut ImageBuffer<Rgb<u8>, Vec<u8>>,
        width: u32,
        height: u32,
    ) -> Result<(), String> {
        let view = self.get_view();
        let max_iter = if self.render.adaptive_iterations {
            self.calculate_adaptive_iterations(view.zoom)
        } else {
            self.controls.max_iterations
        };

        let pixels = self.render.engine.render_high_res(
            self.fractal.as_ref(),
            &view,
            width,
            height,
            max_iter,
            self.controls.palette_type,
            self.controls.palette_offset,
            color_pipeline::ColorPipeline::from_type(self.controls.color_processor_type),
        );

        for (i, color) in pixels.iter().enumerate() {
            let x = (i % width as usize) as u32;
            let y = (i / width as usize) as u32;
            buffer.put_pixel(x, y, Rgb([color.r(), color.g(), color.b()]));
        }

        Ok(())
    }

    fn reset_view(&mut self) {
        let (center_x, center_y) = self.controls.fractal_type.default_center();
        let current_max_iter = self.controls.max_iterations;
        let current_palette = self.controls.palette_type;
        let current_params = self
            .views
            .get(&self.controls.fractal_type)
            .map(|v| v.fractal_params.clone())
            .unwrap_or_default();
        let default_view = FractalViewState {
            center_x,
            center_y,
            zoom: 1.0,
            max_iterations: current_max_iter,
            fractal_params: current_params,
            palette_type: current_palette,
            color_processor_type: self.controls.color_processor_type,
        };
        self.set_view(default_view);
    }

    fn reset_settings(&mut self) {
        // Reset everything for current fractal to factory defaults
        let (center_x, center_y) = self.controls.fractal_type.default_center();
        let default_view = FractalViewState {
            center_x,
            center_y,
            zoom: 1.0,
            max_iterations: DEFAULT_ITERATIONS,
            fractal_params: HashMap::new(),
            palette_type: PaletteType::Classic,
            color_processor_type: color_pipeline::ColorProcessorType::default(),
        };
        self.controls.color_processor_type = default_view.color_processor_type;
        self.set_view(default_view);

        // Reset controls
        self.controls.max_iterations = DEFAULT_ITERATIONS;
        self.controls.pending_max_iterations = DEFAULT_ITERATIONS;
        self.controls.palette_type = PaletteType::Classic;
        self.controls.pending_palette_offset = 0.0;
        self.controls.palette_offset = 0.0;

        // Reset fractal parameters to defaults
        self.fractal = self.create_fractal(self.controls.fractal_type);
        self.controls.pending_fractal_params.clear();

        self.invalidate_cache();
        self.set_status("Settings reset".to_string());
    }

    /// Zoom centered on a specific screen point (for scroll-wheel zoom)
    fn zoom_at_point(
        &mut self,
        factor: f64,
        screen_x: u32,
        screen_y: u32,
        width: u32,
        height: u32,
    ) {
        let old_view = self.get_view();

        // Convert the focus point to fractal coordinates before zoom
        let focus = self
            .viewport
            .screen_to_world(screen_x, screen_y, width, height);

        let mut view = old_view.clone();
        view.zoom *= factor;

        // Adjust center so the focus point stays under the cursor
        // Before zoom: focus_world = center + offset/zoom_old
        // After zoom: we want focus_world at the same screen position
        // new_center = focus_world - offset/zoom_new = focus_world - (focus_world - old_center)*(zoom_old/zoom_new)
        let ratio = 1.0 / factor;
        view.center_x = focus.re - (focus.re - old_view.center_x) * ratio;
        view.center_y = focus.im - (focus.im - old_view.center_y) * ratio;

        if self.render.adaptive_iterations {
            let new_iter = self.calculate_adaptive_iterations(view.zoom);
            view.max_iterations = new_iter;
            self.controls.max_iterations = new_iter;
            self.controls.pending_max_iterations = new_iter;
        }

        self.set_view(view.clone());
        self.execute_view_command(&old_view, &view);
        self.invalidate_cache();
    }

    fn zoom_view(&mut self, factor: f64) {
        let old_view = self.get_view();
        let mut view = old_view.clone();
        view.zoom *= factor;

        if self.render.adaptive_iterations {
            let new_iter = self.calculate_adaptive_iterations(view.zoom);
            view.max_iterations = new_iter;
            self.controls.max_iterations = new_iter;
            self.controls.pending_max_iterations = new_iter;
        }

        self.set_view(view.clone());

        // Execute command for history
        self.execute_view_command(&old_view, &view);

        self.invalidate_cache();
    }

    fn pan_view(&mut self, dx: f64, dy: f64) {
        let old_view = self.get_view();
        let mut view = old_view.clone();
        let pan_amount = PAN_AMOUNT_BASE / view.zoom;
        view.center_x += dx * pan_amount;
        view.center_y += dy * pan_amount;
        self.set_view(view.clone());

        // Execute command for history
        self.execute_view_command(&old_view, &view);

        // Try to optimize pan by shifting existing pixels
        if let Some(ref mut cached) = self.render.cached_image {
            let regions = self
                .render
                .engine
                .calculate_pan_regions(cached, dx, dy, view.zoom);

            if !regions.is_empty() {
                self.render.partial_render_regions = regions;
                self.render.current_region_index = 0;
                self.render.needs_render = true;
                return;
            }
        }

        self.render.needs_render = true;
    }

    fn undo(&mut self) {
        let mut state = self.to_app_state();
        if let Some(description) = self.get_command_history().undo(&mut state) {
            self.apply_app_state(&state);
            self.fractal = self.create_fractal(state.fractal_type);
            self.invalidate_cache();
            self.set_status(format!("Undo: {}", description));
        }
    }

    fn redo(&mut self) {
        let mut state = self.to_app_state();
        if let Some(description) = self.get_command_history().redo(&mut state) {
            self.apply_app_state(&state);
            self.fractal = self.create_fractal(state.fractal_type);
            self.invalidate_cache();
            self.set_status(format!("Redo: {}", description));
        }
    }

    fn add_bookmark(&mut self, name: String) {
        let view = self.get_view();
        let bookmark = Bookmark {
            name,
            fractal_type: self.controls.fractal_type,
            center_x: view.center_x,
            center_y: view.center_y,
            zoom: view.zoom,
            max_iterations: view.max_iterations,
            palette_type: view.palette_type,
            color_processor_type: view.color_processor_type,
            fractal_params: view.fractal_params.clone(),
        };
        self.bookmarks.push(bookmark);
        self.set_status("Bookmark saved".to_string());
    }

    fn delete_bookmark(&mut self, index: usize) {
        if index < self.bookmarks.len() {
            self.bookmarks.remove(index);
            self.set_status("Bookmark deleted".to_string());
        }
    }

    fn load_bookmark(&mut self, index: usize) {
        if let Some(bookmark) = self.bookmarks.get(index).cloned() {
            self.controls.fractal_type = bookmark.fractal_type;
            self.fractal = self.create_fractal(bookmark.fractal_type);

            // Restore fractal parameters
            for (name, value) in &bookmark.fractal_params {
                self.fractal.set_parameter(name, *value);
            }

            let view = FractalViewState {
                center_x: bookmark.center_x,
                center_y: bookmark.center_y,
                zoom: bookmark.zoom,
                max_iterations: bookmark.max_iterations,
                fractal_params: bookmark.fractal_params.clone(),
                palette_type: bookmark.palette_type,
                color_processor_type: bookmark.color_processor_type,
            };
            self.set_view(view);

            self.controls.max_iterations = bookmark.max_iterations;
            self.controls.pending_max_iterations = bookmark.max_iterations;
            self.controls.palette_type = bookmark.palette_type;
            self.controls.color_processor_type = bookmark.color_processor_type;
            self.controls.pending_fractal_params = bookmark.fractal_params.clone();

            self.invalidate_cache();
            self.set_status(format!("Loaded: {}", bookmark.name));
        }
    }

    fn set_status(&mut self, message: String) {
        self.interaction.show_save_error = false;
        self.interaction.status_message = Some((message, Instant::now()));
    }

    fn check_status_timeout(&mut self) {
        if self.interaction.show_save_error {
            return;
        }
        if let Some((_, timestamp)) = self.interaction.status_message {
            if timestamp.elapsed().as_secs_f64() > STATUS_TIMEOUT_SECS {
                self.interaction.status_message = None;
            }
        }
    }

    fn update_mouse_position(&mut self, pos: egui::Pos2, rect: &egui::Rect) {
        let width = rect.width() as u32;
        let height = rect.height() as u32;

        let x = (pos.x - rect.min.x) as u32;
        let y = (pos.y - rect.min.y) as u32;

        if x < width && y < height {
            let world = self.viewport.screen_to_world(x, y, width, height);
            self.interaction.mouse_fractal_pos = Some((world.re, world.im));
        } else {
            self.interaction.mouse_fractal_pos = None;
        }
    }

    fn render_minimap(&mut self, ctx: &egui::Context) {
        if !self.minimap_enabled {
            return;
        }

        if !self.minimap_dirty && self.cached_minimap_texture.is_some() {
            // Just update the view rectangle overlay - reuse the cached fractal rendering
            // We re-render only the view rectangle (cheap) on top of the cached fractal minimap
            return;
        }

        let minimap_size = MINIMAP_SIZE;
        let mut pixels = vec![egui::Color32::BLACK; minimap_size * minimap_size];

        let max_iter = MINIMAP_MAX_ITER;

        let minimap_viewport = Viewport::from_view(
            self.controls.fractal_type.default_center().0,
            self.controls.fractal_type.default_center().1,
            1.0,
            minimap_size as u32,
            minimap_size as u32,
        );

        for y in 0..minimap_size {
            for x in 0..minimap_size {
                let world = minimap_viewport.screen_to_world(
                    x as u32,
                    y as u32,
                    minimap_size as u32,
                    minimap_size as u32,
                );
                let iterations = self.fractal.compute(world.re, world.im, max_iter);
                let color = if iterations >= max_iter {
                    egui::Color32::BLACK
                } else {
                    let t = iterations as f32 / max_iter as f32;
                    palette::get_color(self.controls.palette_type, t, 0.0)
                };
                pixels[y * minimap_size + x] = color;
            }
        }

        // Draw view rectangle
        let default_center = self.controls.fractal_type.default_center();
        let (view_center_x, view_center_y) = self.viewport.center();
        let view_zoom = self.viewport.zoom();
        let view_width = 4.0 / view_zoom;
        let view_height = view_width;

        let map_range = MINIMAP_MAP_RANGE;
        let rel_x = (view_center_x - default_center.0 + map_range / 2.0) / map_range;
        let rel_y = (view_center_y - default_center.1 + map_range / 2.0) / map_range;

        let rect_x = (rel_x * minimap_size as f64) as i32;
        let rect_y = (rel_y * minimap_size as f64) as i32;
        let rect_w = ((view_width / map_range) * minimap_size as f64) as i32;
        let rect_h = ((view_height / map_range) * minimap_size as f64) as i32;

        for dy in -rect_h / 2..=rect_h / 2 {
            for dx in -rect_w / 2..=rect_w / 2 {
                if dx == -rect_w / 2 || dx == rect_w / 2 || dy == -rect_h / 2 || dy == rect_h / 2 {
                    let px = rect_x + dx;
                    let py = rect_y + dy;
                    if px >= 0 && px < minimap_size as i32 && py >= 0 && py < minimap_size as i32 {
                        pixels[py as usize * minimap_size + px as usize] = egui::Color32::YELLOW;
                    }
                }
            }
        }

        let image = egui::ColorImage {
            size: [minimap_size, minimap_size],
            pixels,
        };

        self.cached_minimap_texture =
            Some(ctx.load_texture("minimap", image, egui::TextureOptions::default()));
        self.minimap_dirty = false;
    }

    fn matching_bookmarks(&self) -> impl Iterator<Item = (usize, &Bookmark)> {
        self.bookmarks
            .iter()
            .enumerate()
            .filter(|(_, bookmark)| bookmark.name.contains(&self.bookmark_search))
    }

    fn apply_control_changes(&mut self) {
        let mut palette_only = false;
        if let Some(view) = self.views.get_mut(&self.controls.fractal_type) {
            palette_only = view.palette_type != self.controls.palette_type
                && view.max_iterations == self.controls.max_iterations
                && view.color_processor_type == self.controls.color_processor_type;
            view.max_iterations = self.controls.max_iterations;
            view.fractal_params = self.controls.pending_fractal_params.clone();
            view.palette_type = self.controls.palette_type;
            view.color_processor_type = self.controls.color_processor_type;
        }
        if palette_only && self.render.is_rendering {
            // Compare the final selection at completion without disturbing other pending work.
            self.minimap_dirty = true;
        } else {
            self.invalidate_cache();
        }
    }

    fn bookmark_name_preview(
        ui: &mut egui::Ui,
        load: egui::Response,
        index: usize,
        name: &str,
    ) -> bool {
        let id = ui.make_persistent_id(("bookmark_name", index, name));
        let opening = load.secondary_clicked();
        if opening {
            ui.memory_mut(|mem| mem.open_popup(id));
        }

        let open = ui.memory(|mem| mem.is_popup_open(id));
        if !open && !load.hovered() {
            return false;
        }
        let screen = ui.ctx().screen_rect();
        let margin =
            egui::Frame::popup(ui.style()).total_margin().sum() + 2.0 * ui.spacing().item_spacing;
        let width = (screen.width() - margin.x).clamp(0.0, ui.spacing().tooltip_width);
        let above = load.rect.top() - screen.top();
        let below = screen.bottom() - load.rect.bottom();
        let height = (above.max(below) - margin.y).max(0.0);

        if !open {
            load.on_hover_ui(|ui| {
                ui.set_max_width(width);
                let text = egui::WidgetText::from(name).into_galley(
                    ui,
                    Some(egui::TextWrapMode::Wrap),
                    width,
                    egui::TextStyle::Body,
                );
                if text.size().y <= height {
                    ui.label(text);
                } else {
                    ui.add(egui::Label::new("Right-click to read the full name").wrap());
                }
            });
            return false;
        }

        // egui hit-tests the previous frame. Remove both layers on dismissal so
        // the next press can reach the controls, even with no idle frame.
        let bounds = ui.memory(|mem| mem.area_rect(id));
        let dismiss = ui.input(|input| {
            input.key_pressed(egui::Key::Escape)
                || input.events.iter().any(|event| {
                    matches!(event, egui::Event::PointerButton { pos, pressed: true, .. }
                        if !bounds.is_some_and(|rect| rect.contains(*pos)))
                })
        });
        if !opening && dismiss {
            ui.memory_mut(|mem| mem.close_popup());
            return false;
        }

        // Capture clicks and drags below the foreground reader, including its source button.
        egui::Area::new(id.with("backdrop"))
            .order(egui::Order::Middle)
            .fixed_pos(screen.min)
            .default_size(screen.size())
            .sense(egui::Sense::click_and_drag())
            .show(ui.ctx(), |ui| ui.set_min_size(screen.size()));

        let side = if above > below {
            egui::AboveOrBelow::Above
        } else {
            egui::AboveOrBelow::Below
        };
        egui::popup::popup_above_or_below_widget(
            ui,
            id,
            &load,
            side,
            egui::popup::PopupCloseBehavior::IgnoreClicks,
            |ui| {
                ui.set_width(width);
                ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
                let mut scroll = egui::ScrollArea::vertical().max_height(height);
                if opening {
                    scroll = scroll.vertical_scroll_offset(0.0);
                }
                scroll.show(ui, |ui| {
                    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                        ui.add(egui::Label::new(name).wrap());
                    });
                });
                // At either end, keep unused wheel input out of the list and canvas.
                if ui.rect_contains_pointer(ui.min_rect()) {
                    ui.input_mut(|input| input.smooth_scroll_delta = egui::Vec2::ZERO);
                }
            },
        );
        true
    }

    fn bookmark_list_ui(&mut self, ui: &mut egui::Ui) {
        let mut reader_open = false;
        let mut load_index = None;
        let mut delete_index = None;
        egui::ScrollArea::vertical()
            .max_height(BOOKMARK_SCROLL_HEIGHT)
            .show(ui, |ui| {
                let mut matches = self.matching_bookmarks().peekable();
                if matches.peek().is_none() {
                    ui.label("No matching bookmarks");
                }
                for (i, bookmark) in matches {
                    ui.horizontal(|ui| {
                        // Reserve one control and a gap before laying out the name.
                        let spacing = ui.spacing();
                        let text_width = ui.available_width()
                            - spacing.interact_size.x
                            - spacing.item_spacing.x
                            - 2.0 * spacing.button_padding.x;
                        let label = egui::WidgetText::from(&bookmark.name).into_galley(
                            ui,
                            Some(egui::TextWrapMode::Truncate),
                            text_width.max(0.0),
                            egui::TextStyle::Button,
                        );
                        let truncated = label.elided;
                        let load = ui.button(label);
                        if load.clicked() {
                            load_index = Some(i);
                        }
                        if truncated {
                            reader_open |= Self::bookmark_name_preview(ui, load, i, &bookmark.name);
                        }
                        if ui.button("×").clicked() {
                            delete_index = Some(i);
                        }
                    });
                }
            });
        // A press outside closes the reader before its matching release arrives.
        self.interaction.discard_reader_scroll |=
            self.interaction.bookmark_reader_active && !reader_open;
        self.interaction.bookmark_reader_active = reader_open
            || (self.interaction.bookmark_reader_active && ui.input(|i| i.pointer.any_down()));
        if let Some(i) = load_index {
            self.load_bookmark(i);
        }
        if let Some(i) = delete_index {
            self.delete_bookmark(i);
        }
    }

    fn bookmark_search_ui(&mut self, ui: &mut egui::Ui) -> bool {
        let search = ui.add(
            egui::TextEdit::singleline(&mut self.bookmark_search)
                .id(egui::Id::new("bookmark_search"))
                .hint_text("Search bookmarks"),
        );
        search.has_focus() || search.lost_focus() || search.changed()
    }

    /// Return whether the keyboard requested a 1x save after controls are applied.
    fn handle_shortcuts(&mut self, ctx: &egui::Context, editing_bookmarks: bool) -> bool {
        if !editing_bookmarks && !self.show_bookmark_dialog {
            ctx.input(|i| {
                // Zoom controls: +/- keys
                if i.key_pressed(egui::Key::Plus) || i.key_pressed(egui::Key::Equals) {
                    self.zoom_view(ZOOM_KEYBOARD_FACTOR);
                }
                if i.key_pressed(egui::Key::Minus) {
                    self.zoom_view(1.0 / ZOOM_KEYBOARD_FACTOR);
                }

                // Pan controls: arrow keys
                if i.key_pressed(egui::Key::ArrowLeft) {
                    self.pan_view(-1.0, 0.0);
                }
                if i.key_pressed(egui::Key::ArrowRight) {
                    self.pan_view(1.0, 0.0);
                }
                if i.key_pressed(egui::Key::ArrowUp) {
                    self.pan_view(0.0, 1.0);
                }
                if i.key_pressed(egui::Key::ArrowDown) {
                    self.pan_view(0.0, -1.0);
                }

                // Reset view: R key
                if i.key_pressed(egui::Key::R) && !i.modifiers.shift {
                    self.reset_view();
                    self.invalidate_cache();
                }

                // Undo/Redo
                if i.key_pressed(egui::Key::Z) && i.modifiers.ctrl {
                    self.undo();
                }
                if i.key_pressed(egui::Key::Y) && i.modifiers.ctrl {
                    self.redo();
                }

                i.key_pressed(egui::Key::S)
            })
        } else {
            false
        }
    }

    fn update_ui(&mut self, ctx: &egui::Context, images_dir: impl FnOnce() -> PathBuf) {
        self.check_status_timeout();
        let reader_was_active = self.interaction.bookmark_reader_active;
        if reader_was_active {
            ctx.memory_mut(|mem| mem.stop_text_input());
        }
        // egui spreads wheel input across frames. Stop at the next real wheel event.
        if self.interaction.discard_reader_scroll {
            ctx.input_mut(|input| {
                if reader_was_active || input.raw_scroll_delta == egui::Vec2::ZERO {
                    self.interaction.discard_reader_scroll =
                        input.smooth_scroll_delta != egui::Vec2::ZERO;
                    input.smooth_scroll_delta = egui::Vec2::ZERO;
                } else {
                    self.interaction.discard_reader_scroll = false;
                }
            });
        }

        // Track actual window size for saving on exit
        ctx.input(|i| {
            if let Some(size) = i.viewport().inner_rect {
                self.actual_window_width = size.width();
                self.actual_window_height = size.height();
            }
        });

        egui::SidePanel::left("controls")
            .default_width(CONTROL_PANEL_WIDTH)
            .show(ctx, |ui| {
                let prev_fractal = self.controls.fractal_type;
                let mut changed = false;
                let render_status = RenderStatus::new(
                    self.render.is_rendering || self.render.needs_render,
                    self.render.render_progress,
                    self.render.last_render_time,
                    rayon::current_num_threads(),
                );
                self.controls
                    .ui(ui, &mut self.fractal, &mut changed, &render_status);

                if prev_fractal != self.controls.fractal_type {
                    self.fractal = self.create_fractal(self.controls.fractal_type);
                    if let Some(view) = self.views.get(&self.controls.fractal_type) {
                        let view = view.clone();
                        self.controls.max_iterations = view.max_iterations;
                        self.controls.pending_max_iterations = view.max_iterations;
                        self.controls.pending_fractal_params = view.fractal_params.clone();
                        self.controls.palette_type = view.palette_type;
                        self.controls.color_processor_type = view.color_processor_type;
                        self.controls.pending_palette_offset = self.controls.palette_offset;
                        for (name, value) in &view.fractal_params {
                            self.fractal.set_parameter(name, *value);
                        }
                        // Update viewport to match the restored view
                        self.set_view(view);
                    }
                    self.invalidate_cache();
                }

                if changed {
                    self.apply_control_changes();
                }

                ui.separator();

                // View controls
                ui.horizontal(|ui| {
                    if ui.button("Reset View (R)").clicked() {
                        self.reset_view();
                        self.invalidate_cache();
                    }
                    if ui
                        .button("Reset All")
                        .on_hover_text("Reset view, palette, and parameters")
                        .clicked()
                    {
                        self.reset_settings();
                    }
                });

                let can_undo = self.get_command_history().can_undo();
                let can_redo = self.get_command_history().can_redo();
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(can_undo, egui::Button::new("Undo (^Z)"))
                        .clicked()
                    {
                        self.undo();
                    }
                    if ui
                        .add_enabled(can_redo, egui::Button::new("Redo (^Y)"))
                        .clicked()
                    {
                        self.redo();
                    }
                });

                ui.separator();
                let save_clicked = ui
                    .horizontal(|ui| {
                        let clicked = ui.button("Save (S)").clicked();
                        ui.radio_value(&mut self.export_scale, 1, "1x");
                        ui.radio_value(&mut self.export_scale, 2, "2x");
                        ui.radio_value(&mut self.export_scale, 4, "4x");
                        clicked
                    })
                    .inner;

                ui.separator();

                // Settings toggles
                let prev_supersampling = self.render.supersampling_enabled;
                ui.checkbox(&mut self.render.supersampling_enabled, "Supersampling (2x)");
                if self.render.supersampling_enabled != prev_supersampling {
                    self.invalidate_cache();
                }

                let prev_adaptive = self.render.adaptive_iterations;
                ui.checkbox(&mut self.render.adaptive_iterations, "Adaptive Iterations");
                if self.render.adaptive_iterations != prev_adaptive {
                    self.invalidate_cache();
                }
                if self.render.adaptive_iterations {
                    ui.label(format!(
                        "Current: {}",
                        self.calculate_adaptive_iterations(self.get_view().zoom)
                    ));
                }

                let prev_minimap = self.minimap_enabled;
                ui.checkbox(&mut self.minimap_enabled, "Show Minimap");
                if self.minimap_enabled != prev_minimap {
                    self.invalidate_cache();
                }

                // Bookmark dialog
                let mut editing_bookmarks = self.show_bookmark_dialog;
                if self.show_bookmark_dialog {
                    ui.separator();
                    ui.label("Bookmark Name:");
                    ui.text_edit_singleline(&mut self.bookmark_name_input);
                    ui.horizontal(|ui| {
                        if ui.button("Save").clicked() && !self.bookmark_name_input.is_empty() {
                            self.add_bookmark(self.bookmark_name_input.clone());
                            self.show_bookmark_dialog = false;
                        }
                        if ui.button("Cancel").clicked() {
                            self.show_bookmark_dialog = false;
                        }
                    });
                }

                // Bookmarks list
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label("Bookmarks:");
                    if ui.button("Add").clicked() {
                        self.show_bookmark_dialog = true;
                        self.bookmark_name_input.clear();
                    }
                    if !self.bookmark_search.is_empty() && ui.button("Clear search").clicked() {
                        self.bookmark_search.clear();
                    }
                });

                // Dispatch keys only after the field can claim input in this frame.
                let show_bookmarks = !self.bookmarks.is_empty() || !self.bookmark_search.is_empty();
                if show_bookmarks {
                    editing_bookmarks |= self.bookmark_search_ui(ui);
                    self.bookmark_list_ui(ui);
                }
                let reader_active = reader_was_active || self.interaction.bookmark_reader_active;
                if reader_active {
                    // The reader has already handled scrolling. A release after Escape
                    // can be over the canvas even though the reader is no longer drawn.
                    ctx.input_mut(|input| input.smooth_scroll_delta = egui::Vec2::ZERO);
                } else {
                    let save_shortcut = self.handle_shortcuts(ctx, editing_bookmarks);
                    // Apply all controls first and save once, even if both actions fired.
                    if save_clicked || save_shortcut {
                        self.save_and_report(&images_dir(), save_shortcut);
                    }
                }

                if !self.interaction.show_save_error {
                    if let Some((msg, _)) = &self.interaction.status_message {
                        ui.label(egui::RichText::new(msg).color(egui::Color32::YELLOW));
                    }
                }

                if self.interaction.drag_start.is_some() {
                    ui.separator();
                    ui.label("Release to apply zoom");
                }

                ui.separator();
                let view = self.get_view();
                ui.label(format!(
                    "Center: ({:.6}, {:.6}) x {:.2e}",
                    view.center_x, view.center_y, view.zoom
                ));

                // Mouse coordinates display
                if let Some((fx, fy)) = self.interaction.mouse_fractal_pos {
                    ui.separator();
                    ui.label(format!("Cursor: ({:.6}, {:.6})", fx, fy));
                }

                ui.separator();
                ui.label("Mouse:");
                ui.label("Click + Drag: Select zoom region");
                ui.label("Wheel: Zoom in/out at cursor");

                ui.separator();
                ui.label("Keyboard:");
                ui.label("+/- : Zoom in/out");
                ui.label("Arrows : Pan");
                ui.label("R : Reset view");
                ui.label("Shift+R : Reset all");
                ui.label("Ctrl+Z : Undo");
                ui.label("Ctrl+Y : Redo");
                ui.label("S : Save image");

                ui.separator();
                if ui.button("About").clicked() {
                    self.show_about_dialog = true;
                }
            });

        // Keep errors independent of the sidebar height and bookmark list.
        if self.interaction.show_save_error {
            egui::Window::new("PNG export failed")
                .open(&mut self.interaction.show_save_error)
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .collapsible(false)
                .resizable(false)
                .default_width(CONTROL_PANEL_WIDTH)
                .show(ctx, |ui| {
                    if let Some((message, _)) = &self.interaction.status_message {
                        egui::ScrollArea::vertical()
                            .max_height(SAVE_ERROR_SCROLL_HEIGHT)
                            .show(ui, |ui| {
                                ui.add(egui::Label::new(message).wrap());
                            });
                    }
                });
            if !self.interaction.show_save_error {
                self.interaction.status_message = None;
            }
        }

        // About dialog
        if self.show_about_dialog {
            // Load about image once and cache it
            if self.cached_about_texture.is_none() {
                let image_path = ABOUT_IMAGE_PATH;
                if let Ok(image_data) = std::fs::read(image_path) {
                    if let Ok(image) = image::load_from_memory(&image_data) {
                        let rgba = image.to_rgba8();
                        let size = [image.width() as _, image.height() as _];
                        let pixels: Vec<egui::Color32> = rgba
                            .pixels()
                            .map(|p| egui::Color32::from_rgba_premultiplied(p[0], p[1], p[2], p[3]))
                            .collect();
                        let color_image = egui::ColorImage { size, pixels };
                        self.cached_about_texture = Some(ctx.load_texture(
                            "about_image",
                            color_image,
                            egui::TextureOptions::default(),
                        ));
                    }
                }
            }

            egui::Window::new("About")
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    if let Some(ref texture) = self.cached_about_texture {
                        ui.image((
                            texture.id(),
                            egui::vec2(ABOUT_IMAGE_DISPLAY_WIDTH, ABOUT_IMAGE_DISPLAY_HEIGHT),
                        ));
                    } else {
                        ui.label("Image not found");
                    }

                    ui.separator();
                    ui.label("Fractal Oxide\nCopyright © 2026 ultrametrics");

                    if ui.button("Close").clicked() {
                        self.show_about_dialog = false;
                    }
                });
        }

        egui::CentralPanel::default().show(ctx, |ui| {
            let rect = ui.max_rect();
            let width = rect.width() as u32;
            let height = rect.height() as u32;

            if width == 0 || height == 0 {
                return;
            }

            // Update viewport dimensions if changed
            if width != self.render.cached_width || height != self.render.cached_height {
                self.update_viewport_dimensions(width, height);
            }

            let response =
                ui.interact(rect, egui::Id::new("canvas"), egui::Sense::click_and_drag());

            let mut pointer_pos = None;
            ctx.input(|i| {
                pointer_pos = i.pointer.interact_pos();
            });

            // Update mouse position for coordinate display
            if let Some(pos) = pointer_pos {
                self.update_mouse_position(pos, &rect);
            } else {
                self.interaction.mouse_fractal_pos = None;
            }

            // Scroll-wheel zoom at cursor position
            if response.hovered() {
                let scroll_delta = ctx.input(|i| i.smooth_scroll_delta.y);
                if scroll_delta.abs() > SCROLL_DEADZONE {
                    if let Some(pos) = pointer_pos {
                        let sx = (pos.x - rect.min.x) as u32;
                        let sy = (pos.y - rect.min.y) as u32;
                        if sx < width && sy < height {
                            let factor = if scroll_delta > 0.0 {
                                1.0 + scroll_delta as f64 * SCROLL_ZOOM_SENSITIVITY
                            } else {
                                1.0 / (1.0 + (-scroll_delta) as f64 * SCROLL_ZOOM_SENSITIVITY)
                            };
                            self.zoom_at_point(factor, sx, sy, width, height);
                        }
                    }
                }
            }

            if response.drag_started() {
                self.interaction.drag_start = pointer_pos;
                self.interaction.drag_current = pointer_pos;
                self.interaction.zoom_preview = None;
            }

            if response.dragged() {
                if let Some(pos) = pointer_pos {
                    self.interaction.drag_current = Some(pos);
                }
                ctx.request_repaint();
            }

            if response.drag_stopped() {
                if let (Some(start), Some(end)) =
                    (self.interaction.drag_start, self.interaction.drag_current)
                {
                    let dx = (end.x - start.x).abs();
                    let dy = (end.y - start.y).abs();

                    if dx > DRAG_THRESHOLD_PX || dy > DRAG_THRESHOLD_PX {
                        let min_x = start.x.min(end.x) - rect.min.x;
                        let max_x = start.x.max(end.x) - rect.min.x;
                        let min_y = start.y.min(end.y) - rect.min.y;
                        let max_y = start.y.max(end.y) - rect.min.y;

                        self.render.prev_image = self.render.cached_image.clone();

                        self.interaction.zoom_preview = Some(ZoomPreview {
                            sel_min: egui::pos2(min_x, min_y),
                            sel_max: egui::pos2(max_x, max_y),
                        });

                        let view = self.get_view();

                        let tl = self.viewport.screen_to_world(
                            min_x as u32,
                            min_y as u32,
                            width,
                            height,
                        );
                        let br = self.viewport.screen_to_world(
                            max_x as u32,
                            max_y as u32,
                            width,
                            height,
                        );

                        let new_center_x = (tl.re + br.re) / 2.0;
                        let new_center_y = (tl.im + br.im) / 2.0;

                        let sel_height_px = max_y - min_y;
                        let new_zoom = view.zoom * (height as f64 / sel_height_px as f64);

                        // Calculate adaptive iterations if enabled
                        let new_max_iter = if self.render.adaptive_iterations {
                            self.calculate_adaptive_iterations(new_zoom)
                        } else {
                            self.controls.max_iterations
                        };

                        let old_view = self.get_view();

                        let new_view = FractalViewState {
                            center_x: new_center_x,
                            center_y: new_center_y,
                            zoom: new_zoom,
                            max_iterations: new_max_iter,
                            fractal_params: view.fractal_params.clone(),
                            palette_type: self.controls.palette_type,
                            color_processor_type: self.controls.color_processor_type,
                        };
                        self.set_view(new_view.clone());

                        // Execute command for history
                        self.execute_view_command(&old_view, &new_view);

                        // Update controls to reflect new iteration count
                        if self.render.adaptive_iterations {
                            self.controls.max_iterations = new_max_iter;
                            self.controls.pending_max_iterations = new_max_iter;
                        }

                        self.render.render_delay = RENDER_DELAY_FRAMES;
                    }
                }

                self.interaction.drag_start = None;
                self.interaction.drag_current = None;
                ctx.request_repaint();
            }

            // Initial render check (pause when bookmark dialog is open)
            if !self.show_bookmark_dialog {
                if !self.render.is_rendering
                    && (self.render.cached_width == 0 || self.render.cached_height == 0)
                {
                    self.invalidate_cache();
                } else if self.render.render_delay > 0 {
                    self.render.render_delay -= 1;
                    if self.render.render_delay == 0 {
                        self.invalidate_cache();
                    }
                }
            }

            // Main fractal display - update texture only when image changes
            if self.render.texture_dirty {
                if let Some(ref image) = self.render.cached_image {
                    self.render.cached_texture = Some(ctx.load_texture(
                        "fractal",
                        image.clone(),
                        egui::TextureOptions::default(),
                    ));
                    self.render.texture_dirty = false;
                }
            }
            if let Some(ref texture) = self.render.cached_texture {
                ui.put(
                    egui::Rect::from_min_size(rect.min, rect.size()),
                    egui::Image::new((texture.id(), rect.size())).uv(egui::Rect::from_min_max(
                        egui::pos2(0.0, 0.0),
                        egui::pos2(1.0, 1.0),
                    )),
                );
            }

            // Draw minimap if enabled (must be before getting painter)
            self.render_minimap(ctx);
            let minimap_rect = if self.minimap_enabled {
                if let Some(ref minimap_texture) = self.cached_minimap_texture {
                    let minimap_size = MINIMAP_SIZE as f32;
                    let minimap_rect = egui::Rect::from_min_size(
                        egui::pos2(rect.max.x - minimap_size - 10.0, rect.min.y + 10.0),
                        egui::vec2(minimap_size, minimap_size),
                    );
                    ui.put(
                        minimap_rect,
                        egui::Image::new((minimap_texture.id(), minimap_rect.size())),
                    );
                    Some(minimap_rect)
                } else {
                    None
                }
            } else {
                None
            };

            let painter = ui.painter();

            // Draw zoom preview if available
            if let Some(ref preview) = self.interaction.zoom_preview {
                if let Some(ref image) = self.render.prev_image {
                    let texture = ctx.load_texture(
                        "fractal_preview",
                        image.clone(),
                        egui::TextureOptions::default(),
                    );
                    let uv_min = egui::pos2(
                        (preview.sel_min.x / rect.width()).clamp(0.0, 1.0),
                        (preview.sel_min.y / rect.height()).clamp(0.0, 1.0),
                    );
                    let uv_max = egui::pos2(
                        (preview.sel_max.x / rect.width()).clamp(0.0, 1.0),
                        (preview.sel_max.y / rect.height()).clamp(0.0, 1.0),
                    );
                    painter.image(
                        texture.id(),
                        rect,
                        egui::Rect::from_min_max(uv_min, uv_max),
                        egui::Color32::WHITE,
                    );
                }
            }

            // Draw selection rectangle outline
            if self.interaction.zoom_preview.is_none() {
                if let (Some(start), Some(end)) =
                    (self.interaction.drag_start, self.interaction.drag_current)
                {
                    let sel_rect = egui::Rect::from_two_pos(start, end);
                    painter.rect_stroke(sel_rect, 1.0, egui::Stroke::new(2.0, egui::Color32::BLUE));
                }
            }

            // Draw border around minimap
            if let Some(minimap_rect) = minimap_rect {
                painter.rect_stroke(
                    minimap_rect,
                    0.0,
                    egui::Stroke::new(2.0, egui::Color32::WHITE),
                );
            }

            // Rendering logic using the new RenderEngine
            if self.render.is_rendering {
                if let Some(ref config) = self.render.config.clone() {
                    if !self.render.partial_render_regions.is_empty() {
                        // Partial rendering for pan optimization
                        if self.render.current_region_index
                            < self.render.partial_render_regions.len()
                        {
                            let region = &self.render.partial_render_regions
                                [self.render.current_region_index];
                            let chunk_size = ((region.height as f64 / 10.0).ceil() as u32).max(1);

                            if let Some(chunk_result) = self.render.engine.render_region(
                                region,
                                self.fractal.as_ref(),
                                &self.get_view(),
                                config,
                                self.render.render_chunk_start,
                                chunk_size,
                            ) {
                                // Update cached image with rendered pixels
                                if let Some(ref mut cached) = self.render.cached_image {
                                    for dy in 0..chunk_result.height {
                                        let y = chunk_result.y + dy;
                                        for dx in 0..chunk_result.width {
                                            let x = chunk_result.x + dx;
                                            let src_idx = (dy * chunk_result.width + dx) as usize;
                                            let dst_idx = (y * cached.width() as u32 + x) as usize;
                                            if dst_idx < cached.pixels.len() {
                                                cached.pixels[dst_idx] =
                                                    chunk_result.pixels[src_idx];
                                            }
                                        }
                                    }
                                }

                                self.render.render_chunk_start += chunk_result.height;
                                if self.render.render_chunk_start >= region.height {
                                    self.render.current_region_index += 1;
                                    self.render.render_chunk_start = 0;
                                }

                                self.render.texture_dirty = true;
                                self.render.render_progress = (self.render.current_region_index
                                    as f32
                                    + self.render.render_chunk_start as f32 / region.height as f32)
                                    / self.render.partial_render_regions.len() as f32;
                                ctx.request_repaint();
                            } else {
                                // Region complete
                                self.render.current_region_index += 1;
                                self.render.render_chunk_start = 0;
                                ctx.request_repaint();
                            }
                        } else {
                            // All regions complete
                            self.render.is_rendering = false;
                            self.render.render_progress = 0.0;
                            self.render.partial_render_regions.clear();
                            self.render.current_region_index = 0;
                            self.render.render_chunk_start = 0;
                            self.render.config = None;

                            if let Some(start_time) = self.render.render_start_time.take() {
                                self.render.last_render_time =
                                    Some(start_time.elapsed().as_secs_f64());
                            }
                            ctx.request_repaint();
                        }
                    } else {
                        // Full canvas rendering
                        let (_render_width, render_height) = config.render_dimensions();
                        let chunk_size = ((render_height as f64 / 60.0).ceil() as u32).max(1);

                        let has_more = self.render.engine.render_full_chunk(
                            self.fractal.as_ref(),
                            &self.get_view(),
                            config,
                            self.render.render_chunk_start,
                            chunk_size,
                        );

                        if has_more {
                            self.render.render_chunk_start +=
                                chunk_size.min(render_height - self.render.render_chunk_start);
                            self.render.render_progress =
                                self.render.render_chunk_start as f32 / render_height as f32;
                            ctx.request_repaint();
                        } else {
                            // Rendering complete
                            if let Some(pixels) = self.render.engine.finalize(config) {
                                self.render.cached_image = Some(egui::ColorImage {
                                    size: [config.width as _, config.height as _],
                                    pixels,
                                });
                                self.render.texture_dirty = true;
                            }

                            self.render.cached_width = config.width;
                            self.render.cached_height = config.height;
                            self.render.is_rendering = false;
                            self.render.render_progress = 0.0;
                            self.interaction.zoom_preview = None;
                            self.render.render_chunk_start = 0;
                            self.render.config = None;

                            if let Some(start_time) = self.render.render_start_time.take() {
                                self.render.last_render_time =
                                    Some(start_time.elapsed().as_secs_f64());
                            }
                            ctx.request_repaint();
                        }
                    }

                    // A full or partial pass uses the palette captured when it started.
                    if !self.render.is_rendering
                        && config.palette_type != self.controls.palette_type
                    {
                        self.render.needs_render = true;
                    }
                }
            }

            // Start new render if needed
            if self.render.needs_render && !self.render.is_rendering && !self.show_bookmark_dialog {
                let view = self.get_view();
                let max_iter = if self.render.adaptive_iterations {
                    self.calculate_adaptive_iterations(view.zoom)
                } else {
                    self.controls.max_iterations
                };

                let config = RenderConfig {
                    width,
                    height,
                    supersampling: self.render.supersampling_enabled,
                    max_iterations: max_iter,
                    palette_type: self.controls.palette_type,
                    palette_offset: self.controls.palette_offset,
                    color_pipeline: color_pipeline::ColorPipeline::from_type(
                        view.color_processor_type,
                    ),
                };

                self.render.engine.start_render(&config);
                self.render.config = Some(config);
                self.render.is_rendering = true;
                self.render.render_start_time = Some(Instant::now());
                self.render.render_progress = 0.0;
                self.render.render_chunk_start = 0;
                self.render.current_region_index = 0;
                self.render.needs_render = false;
                ctx.request_repaint();
            }
        });
    }
}

impl eframe::App for FractalApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.update_ui(ctx, || {
            AppConfig::images_dir().unwrap_or_else(AppConfig::images_dir_fallback)
        });
    }

    fn on_exit(&mut self, _ctx: Option<&eframe::glow::Context>) {
        // Save window size on exit
        let config = AppConfig {
            window_width: self.actual_window_width,
            window_height: self.actual_window_height,
            default_iterations: self.controls.max_iterations,
            default_fractal: self.controls.fractal_type,
            default_palette: self.controls.palette_type,
            supersampling_enabled: self.render.supersampling_enabled,
            adaptive_iterations: self.render.adaptive_iterations,
            bookmarks: self.bookmarks.clone(),
        };
        if let Err(e) = config.save() {
            eprintln!("Failed to save config: {}", e);
        }
    }
}

fn main() -> eframe::Result {
    eprintln!("STARTING Fractal Oxide...");

    let config = AppConfig::load();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([config.window_width, config.window_height])
            .with_title("Fractal Oxide"),
        ..Default::default()
    };

    eframe::run_native(
        "Fractal Oxide",
        options,
        Box::new(|_cc| Ok(Box::new(FractalApp::new(&config)))),
    )
}

#[cfg(test)]
use bookmark_tests::dirs;

#[cfg(test)]
mod bookmark_tests {
    use super::*;

    fn app_with_bookmarks() -> FractalApp {
        let mut app = FractalApp::new(&AppConfig::default());
        for name in ["Start", "Sea Star", "Other", "Sea Star"] {
            app.add_bookmark(name.to_owned());
        }
        app.bookmarks[3].zoom = 8.0;
        app
    }

    fn indices(app: &FractalApp) -> Vec<usize> {
        app.matching_bookmarks().map(|(i, _)| i).collect()
    }

    #[test]
    fn substring_preserves_case_spaces_and_original_order() {
        let mut app = app_with_bookmarks();
        app.bookmark_search = "a St".into();
        assert_eq!(indices(&app), [1, 3]);
        app.bookmark_search = "Star ".into();
        assert!(indices(&app).is_empty());
        app.bookmark_search = "star".into();
        assert!(indices(&app).is_empty());
        app.bookmark_search.clear();
        assert_eq!(indices(&app), [0, 1, 2, 3]);
    }

    #[test]
    fn load_and_delete_target_the_selected_duplicate() {
        let mut app = app_with_bookmarks();
        app.bookmark_search = "Sea".into();
        let selected = indices(&app)[1];
        app.load_bookmark(selected);
        assert_eq!(app.get_view().zoom, 8.0);
        app.delete_bookmark(selected);
        assert_eq!(indices(&app), [1]);
        assert_ne!(app.bookmarks[1].zoom, 8.0);
        assert_eq!(app.bookmarks[0].name, "Start");
        assert_eq!(app.bookmarks[2].name, "Other");
    }

    #[test]
    fn non_first_match_uses_current_index_after_deletion() {
        let mut app = app_with_bookmarks();
        app.bookmark_search = "the".into();
        assert_eq!(indices(&app), [2]);
        app.delete_bookmark(indices(&app)[0]);
        assert!(indices(&app).is_empty());
        app.bookmark_search = "Sea".into();
        assert_eq!(indices(&app), [1, 2]);
        app.load_bookmark(indices(&app)[1]);
        assert_eq!(app.get_view().zoom, 8.0);
    }

    #[test]
    fn legacy_bookmark_loads_without_search_or_optional_fields() {
        let mut json = serde_json::to_value(AppConfig::default()).unwrap();
        json["bookmarks"] = serde_json::json!([{
            "name": "Old view", "fractal_type": "Julia", "center_x": 0.25,
            "center_y": 0.5, "zoom": 4.0, "max_iterations": 300, "palette_type": "Fire"
        }]);
        let config: AppConfig = serde_json::from_value(json).unwrap();
        let mut app = FractalApp::new(&config);
        assert!(app.bookmark_search.is_empty());
        app.bookmark_search = "view".into();
        app.load_bookmark(indices(&app)[0]);
        assert_eq!(app.controls.fractal_type, FractalType::Julia);
        assert_eq!(app.get_view().zoom, 4.0);
        assert!(app.get_view().fractal_params.is_empty());
        assert_eq!(
            app.controls.color_processor_type,
            color_pipeline::ColorProcessorType::default()
        );
    }

    #[test]
    fn search_blocks_shortcuts_until_the_frame_after_focus_loss() {
        let mut app = app_with_bookmarks();
        app.interaction.status_message = None;
        let ctx = egui::Context::default();
        let initial = app.get_view();
        let key = |key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let frame = |app: &mut FractalApp, focus: bool, events| {
            let mut save_shortcut = false;
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                if focus {
                    ctx.memory_mut(|mem| mem.request_focus(egui::Id::new("bookmark_search")));
                }
                egui::CentralPanel::default().show(ctx, |ui| {
                    let editing = app.bookmark_search_ui(ui);
                    save_shortcut = app.handle_shortcuts(ctx, editing);
                });
            });
            save_shortcut
        };

        use egui::Key;
        assert!(!frame(
            &mut app,
            true,
            vec![key(Key::S), egui::Event::Text("s".into())],
        ));
        assert_eq!(app.bookmark_search, "s");
        assert!(app.interaction.status_message.is_none());
        frame(&mut app, false, vec![key(Key::ArrowLeft)]);
        assert_eq!(app.get_view().center_x, initial.center_x);
        assert!(!frame(
            &mut app,
            false,
            vec![key(Key::Plus), key(Key::Enter), key(Key::S)],
        ));
        assert_eq!(app.get_view().zoom, initial.zoom);
        assert!(frame(&mut app, false, vec![key(Key::Minus), key(Key::S)]));
        assert!(app.get_view().zoom < initial.zoom);
        app.show_bookmark_dialog = true;
        assert!(!frame(&mut app, false, vec![key(Key::S)]));
    }

    // Windows known folders can ignore APPDATA. Redirect all test paths before running the UI.
    pub(super) mod dirs {
        use super::*;

        thread_local! {
            static ROOT: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
        }

        pub fn reset() -> PathBuf {
            let base = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .canonicalize()
                .unwrap();
            let tests = base.join("target").join("bookmark-input-tests");
            std::fs::create_dir_all(&tests).unwrap();
            assert_eq!(tests.canonicalize().unwrap(), tests);
            // Concurrent tests can observe identical system timestamps on Windows.
            use std::sync::atomic::{AtomicUsize, Ordering};
            static NEXT_ID: AtomicUsize = AtomicUsize::new(0);
            let root = loop {
                let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
                let path = tests.join(format!("{}-{id}", std::process::id()));
                match std::fs::create_dir(&path) {
                    Ok(()) => break path,
                    Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(err) => panic!("Failed to create test directory: {err}"),
                }
            };
            ROOT.set(Some(root.clone()));
            root
        }

        pub fn config_dir() -> Option<PathBuf> {
            ROOT.with_borrow(Clone::clone)
        }

        pub use config_dir as home_dir;
        pub use config_dir as picture_dir;
    }

    struct ReaderReplay {
        ctx: egui::Context,
        app: FractalApp,
        output: egui::FullOutput,
        name: String,
        images: PathBuf,
        initial: serde_json::Value,
        initial_view: String,
        size: egui::Vec2,
    }

    impl ReaderReplay {
        fn new(length: usize) -> Self {
            let root = dirs::reset();
            let config = AppConfig::config_path().unwrap();
            let images = AppConfig::images_dir().unwrap();
            assert!(config.starts_with(&root) && images.starts_with(&root));
            assert!(!config.exists() && !images.exists());
            let mut app = FractalApp::new(&AppConfig::default());
            let name = "x".repeat(length);
            app.add_bookmark(name.clone());
            app.add_bookmark("Other".into());
            app.add_bookmark("Third".into());
            app.bookmarks[0].zoom = 2.0;
            app.bookmarks[1].zoom = 7.0;
            app.interaction.status_message = None;
            app.render.needs_render = false;
            app.render.cached_width = 1;
            app.render.cached_height = 1;
            app.render.cached_image = Some(egui::ColorImage::new([1, 1], egui::Color32::BLUE));
            let initial = serde_json::to_value(&app.bookmarks).unwrap();
            let mut replay = Self {
                ctx: egui::Context::default(),
                initial_view: format!("{:?}", app.get_view()),
                size: NARROW,
                app,
                output: egui::FullOutput::default(),
                name,
                images,
                initial,
            };
            replay.settle();
            replay
        }

        fn frame(&mut self, events: Vec<egui::Event>) {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, self.size)),
                events,
                ..Default::default()
            };
            self.output = self
                .ctx
                .run(input, |ctx| self.app.update_ui(ctx, || self.images.clone()));
        }

        fn settle(&mut self) {
            for _ in 0..STABLE_FRAMES {
                self.frame(vec![]);
            }
        }

        fn label(&self, name: &str, index: usize) -> egui::Pos2 {
            self.output
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text() == name => {
                        Some(t.visual_bounding_rect().intersect(s.clip_rect).center())
                    }
                    _ => None,
                })
                .nth(index)
                .expect("Missing widget")
        }

        fn open(&mut self) -> egui::Rect {
            let point = self.label(&self.name, 0);
            self.frame(vec![egui::Event::PointerMoved(point)]);
            for pressed in [true, false] {
                self.frame(vec![pointer(
                    point,
                    egui::PointerButton::Secondary,
                    pressed,
                )]);
            }
            self.settle();
            assert!(self.active());
            let text = self.label(&self.name, 1);
            let layer = self.ctx.layer_id_at(text).unwrap();
            assert_eq!(layer.order, egui::Order::Foreground);
            self.ctx.memory(|mem| mem.area_rect(layer.id)).unwrap()
        }

        fn active(&self) -> bool {
            self.ctx.memory(|mem| mem.any_popup_open())
        }

        fn unchanged(&self) -> bool {
            serde_json::to_value(&self.app.bookmarks).unwrap() == self.initial
                && format!("{:?}", self.app.get_view()) == self.initial_view
                && self.app.export_scale == 1
                && !self.app.show_bookmark_dialog
                && self.app.bookmark_search.is_empty()
                && self.app.interaction.status_message.is_none()
                && !self.app.minimap_enabled
                && !self.app.render.supersampling_enabled
                && !self.app.render.adaptive_iterations
                && !self.images.exists()
        }

        fn exit_matches(&mut self) -> bool {
            eframe::App::on_exit(&mut self.app, None);
            let config = AppConfig::load();
            let zooms: Vec<_> = config.bookmarks.iter().map(|b| b.zoom).collect();
            let length = config.bookmarks[0].name.len();
            println!("exit reload zooms={zooms:?} first_name_len={length}");
            serde_json::to_value(&config.bookmarks).unwrap() == self.initial
        }
    }

    fn pointer(pos: egui::Pos2, button: egui::PointerButton, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn reader_dismissal_protects_bookmarks_and_saved_config() {
        let mut failures = Vec::new();
        for length in [REVIEW_LENGTH, TALL_LENGTH] {
            for split in [false, true] {
                for action in [
                    "first", "second", "source", "other", "save", "setting", "scale",
                ] {
                    let mut run = ReaderReplay::new(length);
                    let point = match action {
                        "first" => run.label("×", 0),
                        "second" => run.label("×", 1),
                        "source" => run.label(&run.name, 0),
                        "other" => run.label("Other", 0),
                        "save" => run.label("Save (S)", 0),
                        "scale" => run.label("2x", 0),
                        _ => run.label("Show Minimap", 0),
                    };
                    let popup = run.open();
                    let inside = popup.contains(point);
                    if action == "save" {
                        assert_eq!(inside, length == TALL_LENGTH);
                    }
                    let down = pointer(point, egui::PointerButton::Primary, true);
                    let up = pointer(point, egui::PointerButton::Primary, false);
                    run.frame(vec![egui::Event::PointerMoved(point)]);
                    let mut intact = run.unchanged();
                    if split {
                        run.frame(vec![down]);
                        intact &= run.unchanged();
                        run.frame(vec![]);
                        intact &= run.unchanged();
                        run.frame(vec![up]);
                    } else {
                        run.frame(vec![down, up]);
                    }
                    let count = run.app.bookmarks.len();
                    let zoom = run.app.get_view().zoom;
                    intact &= run.unchanged() && run.active() == inside;
                    run.frame(vec![]);
                    intact &= run.unchanged() && run.active() == inside;
                    let persisted = run.exit_matches();
                    println!(
                        "len={length} split={split} {action} at {point:?} popup={popup:?} \
                         inside={inside} active={} release={count} zoom={zoom} \
                         png={} disk_match={persisted}",
                        run.active(),
                        run.images.exists()
                    );
                    if !intact || !persisted {
                        failures.push((length, split, action));
                        continue;
                    }
                    if !inside {
                        run.frame(vec![
                            pointer(point, egui::PointerButton::Primary, true),
                            pointer(point, egui::PointerButton::Primary, false),
                        ]);
                        match action {
                            "first" | "second" => {
                                let mut expected = run.initial.clone();
                                let index = usize::from(action == "second");
                                expected.as_array_mut().unwrap().remove(index);
                                assert_eq!(
                                    serde_json::to_value(&run.app.bookmarks).unwrap(),
                                    expected
                                );
                            }
                            "source" => assert_eq!(run.app.get_view().zoom, 2.0),
                            "other" => assert_eq!(run.app.get_view().zoom, 7.0),
                            "save" => assert!(run.images.read_dir().unwrap().next().is_some()),
                            "scale" => assert_eq!(run.app.export_scale, 2),
                            _ => assert!(run.app.minimap_enabled),
                        }
                    }
                }
            }
        }
        assert!(failures.is_empty(), "Leaked gestures: {failures:?}");
    }

    fn key_press(key: egui::Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn reader_keys() -> Vec<egui::Event> {
        vec![
            key_press(egui::Key::S),
            key_press(egui::Key::Plus),
            key_press(egui::Key::ArrowRight),
            key_press(egui::Key::Enter),
            egui::Event::Text("s".to_owned()),
        ]
    }

    #[test]
    fn reader_dismissal_blocks_keys_and_drag_until_release() {
        use egui::{Event::PointerMoved, PointerButton::Primary};
        for length in [REVIEW_LENGTH, TALL_LENGTH] {
            let mut run = ReaderReplay::new(length);
            let canvas = run.ctx.read_response(egui::Id::new("canvas")).unwrap().rect;
            let start = canvas.center_bottom() - egui::Vec2::Y * DRAG_THRESHOLD_PX;
            let other = run.label("Other", 0);
            let popup = run.open();
            assert!(!popup.contains(start));
            run.frame(reader_keys());
            assert!(run.unchanged() && run.active());

            let mut press = reader_keys();
            press.extend([PointerMoved(start), pointer(start, Primary, true)]);
            run.frame(press);
            assert!(!run.active() && run.unchanged());
            for point in [popup.center(), canvas.center(), other] {
                let mut drag = reader_keys();
                drag.push(PointerMoved(point));
                drag.push(egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, WHEEL_POINTS),
                    modifiers: egui::Modifiers::NONE,
                });
                run.frame(drag);
                assert!(run.unchanged());
                assert!(run.app.interaction.drag_start.is_none());
            }
            let mut up = reader_keys();
            up.push(pointer(other, Primary, false));
            run.frame(up);
            assert!(run.unchanged());
            run.frame(vec![
                pointer(other, Primary, true),
                pointer(other, Primary, false),
            ]);
            assert_eq!(run.app.get_view().zoom, 7.0);
        }
    }

    #[test]
    fn reader_dismissal_preserves_search_and_next_click() {
        use egui::{Event::PointerMoved, PointerButton::Primary};
        for (length, size) in [
            (REVIEW_LENGTH, NARROW),
            (TALL_LENGTH, NARROW),
            (REVIEW_LENGTH, LARGE),
            (TALL_LENGTH, LARGE),
        ] {
            let mut run = ReaderReplay::new(length);
            run.size = size;
            run.settle();
            let id = egui::Id::new("bookmark_search");
            let search = run.ctx.read_response(id).unwrap().rect.center();
            let popup = run.open();
            assert_eq!(popup.contains(search), size == NARROW);
            let mut click = reader_keys();
            click.extend([
                PointerMoved(search),
                pointer(search, Primary, true),
                pointer(search, Primary, false),
            ]);
            run.frame(click);
            assert_eq!(run.active(), popup.contains(search));
            assert!(run.unchanged());
            assert!(!run.ctx.memory(|mem| mem.has_focus(id)));
            if run.active() {
                let mut esc = reader_keys();
                esc.push(key_press(egui::Key::Escape));
                run.frame(esc);
            }
            assert!(!run.active() && run.unchanged());
            run.frame(vec![
                pointer(search, Primary, true),
                pointer(search, Primary, false),
            ]);
            run.frame(vec![key_press(egui::Key::S), egui::Event::Text("s".into())]);
            assert_eq!(run.app.bookmark_search, "s");
            assert!(!run.images.exists());
        }
    }

    #[test]
    fn reader_dismissal_allows_scrollbar_drag_across_the_boundary() {
        use egui::{Event::PointerMoved, PointerButton::Primary};
        let mut run = ReaderReplay::new(TALL_LENGTH);
        let delete = run.label("×", 0);
        let popup = run.open();
        let bar_width = egui::style::ScrollStyle::solid().bar_width;
        let handle = run
            .output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Rect(rect)
                    if popup.contains_rect(rect.rect) && rect.rect.width() == bar_width =>
                {
                    Some(rect.rect)
                }
                _ => None,
            })
            .min_by(|a, b| a.height().total_cmp(&b.height()))
            .unwrap();
        let start = handle.center();
        run.frame(vec![PointerMoved(start), pointer(start, Primary, true)]);
        run.frame(vec![PointerMoved(popup.right_bottom())]);
        run.frame(vec![PointerMoved(delete)]);
        run.frame(vec![pointer(delete, Primary, false)]);
        run.settle();
        assert!(run.unchanged() && run.active());
        assert!(run.output.shapes.iter().any(|s| {
            let egui::Shape::Text(text) = &s.shape else {
                return false;
            };
            if text.galley.elided || text.galley.text() != run.name {
                return false;
            }
            let last = text.galley.rows.last().unwrap().glyphs.last().unwrap();
            let rect = last.logical_rect().translate(text.pos.to_vec2());
            s.clip_rect.intersect(popup).contains_rect(rect)
        }));
        let mut events = reader_keys();
        events.push(key_press(egui::Key::Escape));
        run.frame(events);
        assert!(run.unchanged() && !run.active());
        run.frame(vec![
            pointer(delete, Primary, true),
            pointer(delete, Primary, false),
        ]);
        assert_eq!(run.app.bookmarks.len(), 2);
    }

    #[test]
    fn reader_dismissal_does_not_consume_the_next_save() {
        use egui::{Event::PointerMoved, PointerButton::Primary};
        let mut run = ReaderReplay::new(REVIEW_LENGTH);
        let save = run.label("Save (S)", 0);
        let popup = run.open();
        assert!(!popup.contains(save));
        let mut outside = reader_keys();
        outside.extend([
            PointerMoved(save),
            pointer(save, Primary, true),
            pointer(save, Primary, false),
        ]);
        run.frame(outside);
        assert!(run.unchanged() && !run.active());
        run.frame(vec![
            pointer(save, Primary, true),
            pointer(save, Primary, false),
        ]);
        assert_eq!(run.images.read_dir().unwrap().count(), 1);
    }

    #[test]
    fn reader_dismissal_keeps_a_held_press_captured_after_escape() {
        use egui::{Event::PointerMoved, PointerButton::Primary};
        for length in [REVIEW_LENGTH, TALL_LENGTH] {
            let mut run = ReaderReplay::new(length);
            let canvas = run.ctx.read_response(egui::Id::new("canvas")).unwrap().rect;
            let outside = canvas.center_bottom() - egui::Vec2::Y * DRAG_THRESHOLD_PX;
            let inside = run.open().center();
            run.frame(vec![PointerMoved(inside), pointer(inside, Primary, true)]);
            run.frame(vec![key_press(egui::Key::Escape), key_press(egui::Key::S)]);
            assert!(!run.active() && run.unchanged());
            run.frame(vec![PointerMoved(outside)]);
            let mut release = reader_keys();
            release.extend([
                pointer(outside, Primary, false),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Line,
                    delta: egui::Vec2::Y,
                    modifiers: egui::Modifiers::NONE,
                },
            ]);
            run.frame(release);
            assert!(run.unchanged());
            run.settle();
            assert!(run.unchanged(), "Wheel momentum reached the canvas");
            run.frame(vec![key_press(egui::Key::S)]);
            assert_eq!(run.images.read_dir().unwrap().count(), 1);
            run.frame(vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: egui::Vec2::Y,
                modifiers: egui::Modifiers::NONE,
            }]);
            assert!(run.app.get_view().zoom > 1.0);
        }
    }

    const NARROW: egui::Vec2 = egui::vec2(400.0, 550.0);
    const LARGE: egui::Vec2 = egui::vec2(900.0, 1200.0);
    const SCALES: [f32; 4] = [1.0, 1.25, 1.5, 2.0];
    const REVIEW_LENGTH: usize = 174;
    const SHORT_LENGTH: usize = 64;

    struct PreviewTest {
        ctx: egui::Context,
        app: FractalApp,
        screen: egui::Rect,
        scale: f32,
        name: String,
        near_bottom: bool,
    }

    impl PreviewTest {
        fn new(scale: f32, size: egui::Vec2, length: usize) -> Self {
            let ctx = egui::Context::default();
            ctx.style_mut(|style| style.interaction.tooltip_delay = 0.0);
            let mut app = FractalApp::new(&AppConfig::default());
            let prefix = "Bookmark ";
            let suffix = " Rare End";
            let word = "x".repeat(length - prefix.len() - suffix.len());
            let name = format!("{prefix}{word}{suffix}");
            app.add_bookmark(name.clone());
            app.bookmark_search = "Rare End".to_owned();
            Self {
                ctx,
                app,
                screen: egui::Rect::from_min_size(egui::Pos2::ZERO, size),
                scale,
                name,
                near_bottom: false,
            }
        }

        fn frame(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
            let mut input = egui::RawInput {
                screen_rect: Some(self.screen),
                events,
                ..Default::default()
            };
            input
                .viewports
                .get_mut(&input.viewport_id)
                .unwrap()
                .native_pixels_per_point = Some(self.scale);
            self.ctx.run(input, |ctx| {
                egui::SidePanel::left("controls")
                    .default_width(CONTROL_PANEL_WIDTH)
                    .show(ctx, |ui| {
                        if self.near_bottom {
                            ui.add_space(self.screen.height() - BOOKMARK_SCROLL_HEIGHT);
                        }
                        self.app.bookmark_search_ui(ui);
                        self.app.bookmark_list_ui(ui);
                    });
                egui::CentralPanel::default().show(ctx, |ui| {
                    assert!(ui.max_rect().is_positive());
                });
            })
        }

        fn hover(&mut self) -> (egui::Pos2, egui::FullOutput) {
            let mut output = self.frame(vec![]);
            let point = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(t) if t.galley.elided && t.galley.text() == self.name => {
                        Some(t.visual_bounding_rect().center())
                    }
                    _ => None,
                })
                .expect("Expected a truncated bookmark button");
            self.frame(vec![egui::Event::PointerMoved(point)]);
            for _ in 0..STABLE_FRAMES {
                output = self.frame(vec![]);
            }
            (point, output)
        }

        fn visible(&self, output: &egui::FullOutput) -> (egui::Rect, Vec<usize>) {
            for shape in &output.shapes {
                let egui::Shape::Text(text) = &shape.shape else {
                    continue;
                };
                if text.galley.elided || text.galley.text() != self.name {
                    continue;
                }
                let clip = self.screen.intersect(shape.clip_rect);
                let glyphs = text.galley.rows.iter().flat_map(|row| &row.glyphs);
                assert_eq!(glyphs.clone().map(|g| g.chr).collect::<String>(), self.name);
                let mut visible = Vec::new();
                for (i, glyph) in glyphs.enumerate() {
                    let uv = glyph.uv_rect;
                    let rect = if uv.is_nothing() {
                        glyph.logical_rect()
                    } else {
                        egui::Rect::from_min_size(glyph.pos + uv.offset, uv.size)
                    };
                    if clip.contains_rect(rect.translate(text.pos.to_vec2())) {
                        visible.push(i);
                    }
                }
                return (text.visual_bounding_rect(), visible);
            }
            panic!("Expected a full bookmark name");
        }
    }

    #[test]
    fn bookmark_preview_fits_review_viewports() {
        let mut failures = 0;
        for scale in SCALES {
            for (size, length) in [
                (LARGE / scale, REVIEW_LENGTH),
                (NARROW, SHORT_LENGTH),
                (NARROW, REVIEW_LENGTH),
            ] {
                let mut test = PreviewTest::new(scale, size, length);
                let (_, output) = test.hover();
                let (bounds, visible) = test.visible(&output);
                println!(
                    "scale={scale} screen={size:?} length={length} bounds={bounds:?} \
                     visible={} first={:?} last={:?}",
                    visible.len(),
                    visible.first(),
                    visible.last()
                );
                if visible.len() != length {
                    failures += 1;
                }
            }
        }
        assert_eq!(failures, 0);
    }

    const TALL_LENGTH: usize = 6000;
    const WHEEL_STEPS: usize = 30;
    const WHEEL_POINTS: f32 = 6.0;
    const MAX_SCROLLS: usize = 20;

    #[test]
    fn bookmark_preview_scrolls_without_losing_glyphs_or_leaking_wheel_input() {
        for scale in SCALES {
            check_scrolling_preview(scale, false);
            check_scrolling_preview(scale, true);
        }
    }

    fn check_scrolling_preview(scale: f32, near_bottom: bool) {
        let mut test = PreviewTest::new(scale, NARROW, TALL_LENGTH);
        test.near_bottom = near_bottom;
        let (point, hover) = test.hover();
        assert!(hover.shapes.iter().any(|shape| matches!(
            &shape.shape, egui::Shape::Text(t)
                if t.galley.text() == "Right-click to read the full name"
        )));
        let open = |test: &mut PreviewTest| {
            for pressed in [true, false] {
                test.frame(vec![
                    egui::Event::PointerMoved(point),
                    egui::Event::PointerButton {
                        pos: point,
                        button: egui::PointerButton::Secondary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ]);
            }
            assert!(test.ctx.memory(|mem| mem.any_popup_open()));
            // Move off the button into the reader, over the underlying canvas.
            let inside = egui::pos2(
                (CONTROL_PANEL_WIDTH + NARROW.x) / 2.0,
                test.screen.center().y,
            );
            test.frame(vec![egui::Event::PointerMoved(inside)]);
            for _ in 0..STABLE_FRAMES {
                test.frame(vec![]);
            }
        };
        open(&mut test);
        let mut read = vec![false; TALL_LENGTH];
        let mut spans = Vec::new();
        for step in 0..MAX_SCROLLS {
            let output = test.frame(vec![]);
            let (_, visible) = test.visible(&output);
            let first = *visible.first().expect("No visible glyphs");
            let last = *visible.last().unwrap();
            spans.push((first, last, visible.len()));
            for index in visible {
                read[index] = true;
            }
            if step == 0 {
                assert_eq!(first, 0);
                assert!(last < TALL_LENGTH - 1);
            }
            let wheel = egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -WHEEL_POINTS),
                modifiers: egui::Modifiers::NONE,
            };
            test.frame(vec![wheel; WHEEL_STEPS]);
            assert_eq!(test.ctx.input(|i| i.smooth_scroll_delta.y), 0.0);
            if last == TALL_LENGTH - 1 {
                break;
            }
        }
        println!("scale={scale} bottom={near_bottom} visible glyph ranges={spans:?}");
        assert_eq!(read.iter().position(|seen| !seen), None);
        test.frame(vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert!(!test.ctx.memory(|mem| mem.any_popup_open()));
        test.frame(vec![]);
        open(&mut test);
        let output = test.frame(vec![]);
        assert_eq!(test.visible(&output).1.first(), Some(&0));
        let outside = test.screen.right_top() + egui::vec2(-1.0, 1.0);
        for pressed in [true, false] {
            test.frame(vec![
                egui::Event::PointerMoved(outside),
                egui::Event::PointerButton {
                    pos: outside,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]);
        }
        assert!(!test.ctx.memory(|mem| mem.any_popup_open()));
        assert_eq!(test.app.bookmark_search, "Rare End");
        assert_eq!(test.app.bookmarks.len(), 1);
    }

    const SCREEN: egui::Vec2 = egui::vec2(900.0, 950.0);
    const PREFIX_LEN: usize = 120;
    const STABLE_FRAMES: usize = 4;

    struct BookmarkFrame {
        names: Vec<egui::Rect>,
        deletes: Vec<egui::Rect>,
        canvas: egui::Rect,
        tooltip: Option<egui::Rect>,
    }

    #[test]
    fn bookmark_row_keeps_long_matches_visible_and_clickable() {
        for scale in [1.0, 1.25, 1.5] {
            check_bookmark_rows(scale);
        }
    }

    fn check_bookmark_rows(scale: f32) {
        let ctx = egui::Context::default();
        ctx.style_mut(|style| style.interaction.tooltip_delay = 0.0);
        let mut app = app_with_bookmarks();
        let name = format!("{}needle", "x".repeat(PREFIX_LEN));
        app.bookmarks[1].name = name.clone();
        app.bookmarks[3].name = name.clone();
        app.bookmarks[2].zoom = 4.0;
        ctx.memory_mut(|mem| mem.request_focus(egui::Id::new("bookmark_search")));
        app.interaction.status_message = None;

        let frame = |app: &mut FractalApp, events| {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, SCREEN / scale);
            let mut input = egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            };
            input
                .viewports
                .get_mut(&input.viewport_id)
                .unwrap()
                .native_pixels_per_point = Some(scale);
            let mut canvas = egui::Rect::NOTHING;
            let output = ctx.run(input, |ctx| {
                egui::SidePanel::left("controls")
                    .default_width(CONTROL_PANEL_WIDTH)
                    .show(ctx, |ui| {
                        app.bookmark_search_ui(ui);
                        if let Some((msg, _)) = &app.interaction.status_message {
                            ui.label(msg);
                        }
                        app.bookmark_list_ui(ui);
                    });
                egui::CentralPanel::default().show(ctx, |ui| {
                    canvas = ui.max_rect().intersect(ui.clip_rect()).intersect(screen);
                });
            });

            // Read painted button bounds, including the scroll area's clipping.
            let mut names = Vec::new();
            let mut deletes = Vec::new();
            let mut tooltip = None;
            for pair in output.shapes.windows(2) {
                let egui::Shape::Text(text) = &pair[1].shape else {
                    continue;
                };
                let label = text.galley.text();
                if label == name && !text.galley.elided {
                    let full: String = text.galley.rows.iter().map(|row| row.text()).collect();
                    assert_eq!(full, name);
                    let rect = text.visual_bounding_rect();
                    assert!(screen.contains_rect(rect) && pair[1].clip_rect.contains_rect(rect));
                    tooltip = Some(rect);
                    continue;
                }
                let egui::Shape::Rect(button) = &pair[0].shape else {
                    continue;
                };
                if label != "×" && label != name && label != "Other" && label != "Start" {
                    continue;
                }
                assert!(pair[0].clip_rect.contains_rect(button.rect));
                assert!(button.rect.right() <= CONTROL_PANEL_WIDTH);
                if label == "×" {
                    deletes.push(button.rect);
                } else {
                    assert_eq!(text.galley.elided, label == name);
                    names.push(button.rect);
                }
            }
            assert!(canvas.width() > CONTROL_PANEL_WIDTH);
            BookmarkFrame {
                names,
                deletes,
                canvas,
                tooltip,
            }
        };

        let BookmarkFrame {
            names,
            deletes,
            canvas,
            tooltip,
        } = frame(&mut app, vec![egui::Event::Text("needle".into())]);
        assert_eq!(app.bookmark_search, "needle");
        assert!(tooltip.is_none());
        assert_eq!((names.len(), deletes.len()), (2, 2));
        let row = names[1].union(deletes[1]);
        println!(
            "scale={scale} row={row:?} delete={:?} canvas={canvas:?}",
            deletes[1]
        );
        for _ in 0..STABLE_FRAMES {
            let next = frame(&mut app, vec![]);
            assert_eq!(next.names, names);
            assert_eq!(next.deletes, deletes);
            assert_eq!(next.canvas, canvas);
        }
        let hover = egui::Event::PointerMoved(names[1].center());
        frame(&mut app, vec![hover]);
        let mut tooltip = None;
        for _ in 0..STABLE_FRAMES {
            tooltip = frame(&mut app, vec![]).tooltip;
        }
        println!("full name tooltip={tooltip:?}");
        assert!(tooltip.is_some());

        let click = |app: &mut FractalApp, rect: egui::Rect| {
            let pos = rect.center();
            for pressed in [true, false] {
                let button = egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                };
                frame(app, vec![egui::Event::PointerMoved(pos), button]);
            }
        };
        click(&mut app, names[1]);
        assert_eq!(app.get_view().zoom, 8.0);
        let deletes = frame(&mut app, vec![]).deletes;
        click(&mut app, deletes[1]);
        assert_eq!(indices(&app), [1]);
        assert_ne!(app.bookmarks[1].zoom, 8.0);

        app.bookmark_search.clear();
        let all = frame(&mut app, vec![]);
        assert_eq!((all.names.len(), all.deletes.len()), (3, 3));
        click(&mut app, all.names[2]);
        assert_eq!(app.get_view().zoom, 4.0);
        let deletes = frame(&mut app, vec![]).deletes;
        click(&mut app, deletes[2]);
        assert_eq!(app.bookmarks.len(), 2);
        assert_eq!(app.bookmarks[0].name, "Start");
        assert_eq!(app.bookmarks[1].name, name);
    }
}

#[cfg(test)]
mod palette_render_tests {
    use super::*;

    const TEST_WINDOW: egui::Vec2 = egui::vec2(CONTROL_PANEL_WIDTH + 64.0, 48.0);

    // Drive the production update loop without a native window or a wall-clock delay.
    fn frame(app: &mut FractalApp, ctx: &egui::Context) -> egui::FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, TEST_WINDOW)),
            ..Default::default()
        };
        ctx.run(input, |ctx| {
            app.update_ui(ctx, || panic!("Unexpected export during palette rendering"))
        })
    }

    fn select(app: &mut FractalApp, palette: PaletteType) {
        app.controls.palette_type = palette;
        app.apply_control_changes();
    }

    // Each frame consumes at least one row. One more frame finalizes the pass.
    fn finish_pass(app: &mut FractalApp, ctx: &egui::Context) {
        let height = app.render.config.as_ref().unwrap().render_dimensions().1;
        for _ in 0..height {
            if app.render.render_chunk_start == height {
                break;
            }
            frame(app, ctx);
        }
        assert_eq!(app.render.render_chunk_start, height);
        frame(app, ctx);
    }

    fn assert_idle_image(app: &mut FractalApp, ctx: &egui::Context) {
        assert!(!app.render.is_rendering && !app.render.needs_render);
        let output = frame(app, ctx);
        let texture = app.render.cached_texture.as_ref().unwrap().id();
        let (_, delta) = output
            .textures_delta
            .set
            .iter()
            .find(|(id, _)| *id == texture)
            .unwrap();
        let egui::ImageData::Color(displayed) = &delta.image else {
            panic!("Expected an RGB canvas texture");
        };
        let (width, height) = (displayed.width() as u32, displayed.height() as u32);
        let mut export = image::RgbImage::new(width, height);
        app.render_high_res(&mut export, width, height).unwrap();
        assert!(displayed.pixels.iter().any(|p| *p != egui::Color32::BLACK));
        for (pixel, expected) in displayed.pixels.iter().zip(export.pixels()) {
            assert_eq!(pixel.to_array()[..3], expected.0);
        }
        frame(app, ctx);
        assert!(!app.render.is_rendering && !app.render.needs_render);
        assert!(app.render.config.is_none());
    }

    #[test]
    fn latest_palette_restarts_render_without_input() {
        let ctx = egui::Context::default();
        let mut app = FractalApp::new(&AppConfig::default());
        frame(&mut app, &ctx);
        finish_pass(&mut app, &ctx);
        app.reset_view();
        app.invalidate_cache();
        frame(&mut app, &ctx);
        frame(&mut app, &ctx);
        assert!(app.render.render_chunk_start > 0);
        select(&mut app, PaletteType::Fire);
        frame(&mut app, &ctx);
        select(&mut app, PaletteType::Violet);
        assert_eq!(
            app.render.config.as_ref().unwrap().palette_type,
            PaletteType::Classic
        );
        finish_pass(&mut app, &ctx);
        assert_eq!(
            app.render.config.as_ref().map(|c| c.palette_type),
            Some(PaletteType::Violet),
            "Completing Classic must start the latest requested palette"
        );
        finish_pass(&mut app, &ctx);
        assert_idle_image(&mut app, &ctx);
    }

    #[test]
    fn switching_palette_during_pan_recolors_the_whole_canvas() {
        let ctx = egui::Context::default();
        let mut app = FractalApp::new(&AppConfig::default());
        frame(&mut app, &ctx);
        finish_pass(&mut app, &ctx);
        app.pan_view(1.0, 0.0);
        frame(&mut app, &ctx);
        let height = app.render.partial_render_regions[0].height;
        select(&mut app, PaletteType::Violet);
        for _ in 0..=height {
            if app.render.partial_render_regions.is_empty() {
                break;
            }
            frame(&mut app, &ctx);
        }
        assert!(app.render.partial_render_regions.is_empty());
        assert_eq!(
            app.render.config.as_ref().map(|c| c.palette_type),
            Some(PaletteType::Violet)
        );
        finish_pass(&mut app, &ctx);
        assert_idle_image(&mut app, &ctx);
    }

    #[test]
    fn returning_to_active_palette_preserves_other_changes() {
        let ctx = egui::Context::default();
        let mut app = FractalApp::new(&AppConfig::default());
        frame(&mut app, &ctx);
        select(&mut app, PaletteType::Violet);
        app.controls.max_iterations *= 2;
        app.apply_control_changes();
        select(&mut app, PaletteType::Classic);
        finish_pass(&mut app, &ctx);
        assert_eq!(
            app.render.config.as_ref().map(|c| c.max_iterations),
            Some(app.controls.max_iterations)
        );
        finish_pass(&mut app, &ctx);
        assert_idle_image(&mut app, &ctx);
    }

    #[test]
    fn returning_to_active_palette_skips_redundant_render() {
        let ctx = egui::Context::default();
        let mut app = FractalApp::new(&AppConfig::default());
        frame(&mut app, &ctx);
        select(&mut app, PaletteType::Violet);
        frame(&mut app, &ctx);
        select(&mut app, PaletteType::Classic);
        finish_pass(&mut app, &ctx);
        assert_idle_image(&mut app, &ctx);

        select(&mut app, PaletteType::Violet);
        frame(&mut app, &ctx);
        finish_pass(&mut app, &ctx);
        assert_idle_image(&mut app, &ctx);
    }
}
