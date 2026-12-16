# Fractal Oxide

## Detailed Features and  Specification

### [Key Features](README.md#key-features)

### [Fractal Types](README.md#fractal-types)

### Display Features
- **Mouse Coordinates** - Shows fractal coordinates under cursor
- **Zoom Preview** - Preview when zooming for instant feedback
- **Progress Bar** - Shows rendering progress for large images, with detailed render status
- **Supersampling** - 2x supersampling for smoother edges
- **Mini-map** - Overview showing current view rectangle within larger fractal set
- **Pan Optimization** - Pre-calculated pixels are cached for higher performance panning
- **Texture Caching** - GPU texture only recreated on image changes
- **About Dialog** - Shows App info with cached image and copyright

### Smart Features
- **Adaptive Iterations** - Varied iteration limits while zooming to preserve detail
- **Anti-Aliasing** - Supersampling option for smoother edges
- **Efficient Panning** - Arrow key panning reuses existing pixel data, only rendering new edge regions
- **Power=2 Fast Path** - All De Moivre-based fractals use direct algebraic formula when power=2 (3-5x faster)

### Color Palettes
Choose **Color Palette → Violet** to render the view and [export PNGs](#export-options) in violet.
Points inside the set stay black. The color processor determines how other points map to the gradient.

If you switch palettes during rendering, the app finishes the current pass. It automatically
redraws the view if your final selection differs from the palette used for that pass.
Wait for the redraw to finish before saving.

- **Classic** (default) - Rainbow gradient (black -> blue -> cyan -> green -> yellow -> red -> white)
- **Fire** - Heat map (black -> red -> orange -> yellow -> white)
- **Ice** - Cold tones (black -> blue -> cyan -> white)
- **Grayscale** - Black to white gradient
- **Psychedelic** - HSV cycling with adjustable offset
- **Violet** - Linear RGB gradient from black (0, 0, 0) through (80, 40, 120) at the midpoint to (160, 80, 240)

### Color Processors
Color processors transform fractal iteration data into colors using different algorithms.
All processors receive full orbit data (final_z, orbit distances) via `compute_full()`:
- **Standard Palette** - Direct palette mapping based on iteration count
- **Smooth Coloring** - Continuous coloring using logarithmic smoothing for gradient bands
- **Orbit Trap (Real Axis)** - Traps orbits near the real axis (y=0) for stalk-like patterns
- **Orbit Trap (Imaginary Axis)** - Traps orbits near the imaginary axis (x=0) for organic patterns
- **Orbit Trap (Origin)** - Traps orbits near the origin for center-focused patterns


### State Management
- **Per-Fractal State** - Each fractal remembers its view position, zoom, iterations, palette, color processor, and parameters
- **Per-Fractal Undo/Redo** - Separate 50-step command history for each fractal type
- **[Bookmarks](#bookmarks)** - Save views and find them by name
- **[Configuration File](#configuration)** - Stores window size, defaults, bookmarks, and settings

### Interactive Controls
- **Click + Drag** - Select zoom region
- **Mouse Wheel** - Zoom in/out at cursor position (focus-preserving)
- **Arrow Keys** - Pan view with pixel reuse optimization (reuses rendered pixels)
- **+ / -** - Zoom in/out by 1.5x
- **R** - Reset view to defaults
- **Reset All** button - Reset the current fractal's view and parameters. The view and PNG exports
  use the **Classic** palette and **Standard Palette** color processor again.
- **S** - [Save a PNG](#export-options) at 1x regardless of the selected scale
- **Ctrl+Z** - Undo last view change
- **Ctrl+Y** - Redo view change

App shortcuts pause while you name a bookmark or **Search bookmarks** has focus.
After you leave the search field, shortcuts resume on the next frame.

### Export Options
- Press **S** for a 1x PNG.
- Select **1x**, **2x**, or **4x** and click **Save (S)** to scale both dimensions.
  If both actions occur in the same frame, **S** takes priority and saves just one 1x PNG.

Saving renders the image again with the current view, parameters, palette, and color processor.
The app waits for this render to finish. At 1x, it also applies supersampling if enabled.

After a successful save, the sidebar briefly shows the scale and file path. The message
may be out of view in a short window, and long paths may be cut off. Making the window
taller can help. Check the output folder to confirm that the PNG was saved.

By default, PNGs go in the `images` folder beside [config.json](#configuration).
On Windows this is `%APPDATA%\fractal-oxide\images`.
Both controls use the first free name, starting with `image.png`, `image_001.png`, and `image_002.png`.
Numbering continues from `image_999.png` to `image_1000.png`. Each save reserves its name exclusively.
If another save takes that name first, the app tries the next one without overwriting any file.

If the app cannot save, a separate **PNG export failed** window opens. Long messages wrap
automatically. Scroll down to read more. The message stays until you click **×** in the
title bar or a new status message replaces it.

- **Wait for rendering to finish before saving** means the app created no file.
  Try again when rendering finishes.
- For directory or file creation, PNG encoding, write, or flush errors, the window shows the
  failed step, path, and cause. An empty or incomplete file may remain. The next save skips it.

## UI Layout

### Control Panel (Left Side)
- **Fractal Type** | **Render Status** - Side by side with vertical separator
  - Fractal dropdown on left
  - Thread count and render time on right
- **Color Palette** | **Color Processor** - Side by side with vertical separator
  - [Six palettes](#color-palettes) on the left
  - Color processor dropdown on right
- **Iterations** - Slider for max iterations
- **Fractal Parameters** - Dynamic controls based on fractal type
- **Reset View (R)** | **Reset All** - Reset the view or the current fractal's settings
- **Undo (^Z)** | **Redo (^Y)** - Side by side
- **[Save (S)](#export-options)** - Button with 1x/2x/4x scale options
- **Settings** - Supersampling (2x), Adaptive Iterations, and Show Minimap
- **[Bookmarks](#bookmarks)** - Add, search, load, or delete saved views and check status messages
- **Mouse** | **Keyboard** - Input reference
- **About** - Opens About dialog with image and copyright

### Display Panel (Center)
- Main fractal view
- Minimap overlay (top-right, when enabled)
- Selection rectangle (when dragging)

## Parameters

### Fractal-Specific
- **Power** (Mandelbrot, Burning Ship, Tricorn, Celtic, Multibrot) - Exponent value (1.0-10.0)
- **c_real / c_imag** (Julia, Phoenix) - Fractal constant (-2.0 to 2.0)
- **Memory** (Phoenix) - Memory coefficient creating phoenix patterns (-1.0 to 1.0), default -0.5
- **Default Phoenix**: c_real=0.5667, c_imag=0.0, memory=-0.5 (classic Ushiki Phoenix)
- **Power / Escape Radius** (Biomorph) - Power (2.0-8.0, default 3.0) and biomorph escape test radius (2.0-100.0, default 10.0)
- **Tolerance** (Newton) - Root detection sensitivity (0.0001-0.1)
- **trap_x / trap_y** (Orbit Trap) - Trap point coordinates (-2.0 to 2.0), default origin (0, 0)
- **thickness / intensity** (Pickover Stalk) - Stalk thickness (0.01-1.0) and intensity (1.0-100.0)
- **Spider** - No parameters (uses classical z=z^2+c, c=c/2+z algorithm)

### Global
- **Iterations** - Maximum iteration count (16-2000)
- **Color Offset** (Psychedelic palette) - Color rotation (0.0-1.0)
- **Supersampling** - Enable 2x supersampling for smoother edges
- **Adaptive Iterations** - Auto-adjust iterations based on zoom level

## Bookmarks

1. Under **Bookmarks**, click **Add**, enter a name, and click **Save**. The bookmark keeps the
   fractal type, position, zoom, iterations, palette, color processor, and fractal parameters.
2. Type any part of the name in **Search bookmarks**. Capitalization and spaces matter.
   For example, `a St` matches `Sea Star`, but `star` does not. If no names match, the list
   shows **No matching bookmarks**.
3. Left-click a name to restore its view or click **×** on that row to delete it. Matches keep their
   original order. If two results are named `Sea Star`, clicking **×** on the second
   deletes only the second bookmark, even when the filter hides earlier rows.
4. Click **Clear search** or erase the text to see all remaining bookmarks.

Each row leaves room for **×** to the right of the name. Short names appear in full.
Long names are shortened to fit the row. You can still search for any part of the full name,
including the hidden ending.

Hover over a shortened name to see the full name wrapped across lines. If the text is
too tall to fit, the preview says **Right-click to read the full name** instead.
Move the pointer away to dismiss the preview.

Right-click a shortened name to open a pop-up. Move the pointer into the pop-up and
use the mouse wheel to scroll. Press **Esc** or click outside to close it.
Reopening the pop-up takes you back to the top.

Bookmarks from earlier versions are searchable. Bookmarks persist across sessions, but the
search text resets when you restart the app.

## Configuration

Settings are automatically saved to:
- **Linux**: `~/.config/fractal-oxide/config.json`
- **macOS**: `~/Library/Application Support/fractal-oxide/config.json`
- **Windows**: `%APPDATA%\fractal-oxide\config.json`

Saved settings include:
- Actual window size (tracked each frame, saved on exit)
- Default fractal type and palette (`default_palette`)
- Default iteration count
- Supersampling preference
- Adaptive iterations setting
- All bookmarks, each with its own palette (`palette_type`) and full fractal state

Both palette fields accept `"Violet"`. Existing configurations and bookmarks keep their
saved palette names. New configurations default to `"Classic"`.

## Project Layout

```
src/
├── main.rs              # Application entry, FractalApp with RenderState + InteractionState
├── ui/mod.rs            # Control panel UI components
├── fractal/mod.rs       # Fractal trait, compute_full(), & 12 implementations
├── fractal/registry.rs  # Fractal factory and registry
├── palette/mod.rs       # Color palette system (6 palettes)
├── png_export.rs        # Exclusive file creation and PNG encoding
├── color_pipeline.rs    # Color processor system (5 processors, FractalResult, OrbitData)
├── command.rs           # Command pattern for undo/redo (uses FractalViewState)
├── renderer/mod.rs      # Rendering engine with pan optimization
└── viewport.rs          # Viewport and coordinate transforms
```

### Key Components

**FractalApp**: Main application state composed of:
- `RenderState` - Rendering engine, config, progress, caches, texture handles
- `InteractionState` - Drag state, zoom preview, mouse position, status messages
- Per-fractal views, command histories, bookmarks, viewport

**Fractal trait**: Provides `compute()` for iteration count and `compute_full()` for rich `FractalResult` with orbit data and final_z, used by all color processors.

**Multibrot**: Delegates to Mandelbrot's compute methods (same formula, different default power/range).

**Named constants**: All magic numbers extracted to `const` declarations at module level (`BAILOUT_R2`, `POWER2_EPSILON`, `UNDO_HISTORY_CAPACITY`, `MINIMAP_SIZE`, etc.).

## Test Coverage

| Module | Coverage |
|---|---|
| `fractal/mod.rs` | All fractal types, compute_full, edge cases, parameter clamping |
| `main.rs` | Bookmark filtering, duplicate names, loading, deletion, older bookmarks, shortcut handling |
| `ui/mod.rs` | Violet selection and render request |
| `palette/mod.rs` | All palettes, HSV conversion, interpolation, offsets, configuration compatibility, Violet rendering and PNG colors |
| `png_export.rs` | Naming, concurrent saves, export scales, render readiness, file and encoding errors |
| `command.rs` | View/parameter commands, history, undo/redo, limits |
| `color_pipeline.rs` | All processors, orbit data, smooth coloring |
| `renderer/mod.rs` | Screen-to-fractal mapping, pan regions, downsampling |
| `viewport.rs` | Screen-to-world, pan, zoom, roundtrip |
| `fractal/registry.rs` | Registry, factory, metadata |

## License

- [MIT License](LICENSE)
