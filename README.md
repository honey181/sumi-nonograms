# Sumi Nonograms

A native nonogram app for the Kobo Libra Colour (`Monza`, MT8113T, 1264x1680 Kaleido 3) written in Rust, designed around an active stylus (Kobo Stylus 2 or Metapen M2) and paper-style solving. Includes a desktop simulator for development and testing.

| <img src="docs/screenshots/puzzle-portrait.png" alt="Portrait puzzle solving view with trial mode and pencil clue strikethroughs" width="100%"> | <img src="docs/screenshots/library.png" alt="Library folder view showing solved and in-progress puzzles" width="100%"> |
| :---: | :---: |
| *Instrument layout — 15×15 Shrine Torii with trial branch & clue strikethroughs* | *Library folder view — solved artwork previews & in-progress sheets* |

## How it works

Everything on the puzzle page is freehand pencil drawing by default, with automatic snapping only for repetitive marks:

- Draw anywhere in graphite (`0.10–1.00 mm` width slider) to cross out clues, jot counts, or sketch notes.
- Fill cells solid black by drawing a line through square(s) and back, or by manually coloring a square past your configured `%` (`5%–100%`) — both can be toggled independently in `Settings -> Pen`.
- Draw a straight line through the middle of two or more empty cells in a row or column to place `×` marks. Lines drawn along gridlines stay pencil notes.
- Draw two crossing diagonals inside one empty cell to snap to a single `×`.
- Undo reverts an auto-snap back to the original pencil stroke first; pressing Undo again removes the stroke.
- Trial mode lets you sketch a branch in red/accent pencil, then commit or discard it.

## Features

- **Stylus & buttons:** Configurable nib width, pressure sensitivity, thumb button, and tail/eraser actions (`Settings -> Pen`), including a `Metapen M2` option for its swapped side button and tail inputs. Physical page-turn buttons support short tap, double-tap, and hold actions (`Settings -> Buttons`), alongside toggles for SleepCover auto-sleep and optional left-edge frontlight swiping (off by default). Settings can be reset per tab or all at once, and `Reset...` also includes a confirmed **Factory Reset App** option (with an unchecked-by-default checkbox for wiping stats & solved history).
- **4-way rotation:** Portrait (`1264x1680`) and Landscape (`1680x1264`) layouts across all four orientations, with orientation-independent strokes, remapped touch/button input, and `kx122` I2C interrupt-latch recovery on Kobo Libra Colour.
- **Online puzzle browser:** Search and download monochrome nonograms directly on the device from WebPBN, Hanjie-Star, and Nonogram-DB, or import by puzzle ID / URL / `@author`. Filter by **`Solved: Any / Unsolved / Solved Only`** (full-catalog filtering on Nonogram-DB; per-page on WebPBN and Hanjie-Star).
- **Library & folders:** Built-in puzzles start inside a `Starter Folio` folder. Create/rename/delete folders, filter and sort locally, long-press to multi-select puzzles or folders, or drop `.non` files (and subfolders) into `.adds/sumi/data/library/`. Solved puzzle IDs are remembered even if a puzzle is deleted from the library.
- **Timer, clock & stats:** Optional live (`00:00`) or minute (`1m`) solve timer (pauses after 90 s idle), wall clock, battery indicator, personal bests by grid size, streaks, an 84-day activity grid, and a browsable **`Stats -> History`** tab to open, restore deleted starters, or re-download previously solved online puzzles.
- **Layouts & palettes:** Three layouts (`Instrument`, `Paperback`, `Pocket`) and five palettes (`Vermilion`, `Blueprint`, `Risograph`, `Hanko`, `Pure Ink`).
- **Frontlight, power & storage on Kobo:** Built-in frontlight brightness and ComfortLight PRO warmth controls (`Light` in the Library header or `Menu -> Frontlight & Sleep`), quick `Sleep Now`, optional SleepCover disable, automatic low-battery flush and alert at `<= 10%`, `.bak` automatic recovery for saved sheets and settings, idle Wi-Fi and Bluetooth shutoff (Wi-Fi turns on only in Browse Online and retries automatically on search), lowered CPU frequency / parked secondary cores, configurable Auto-Sleep, custom sleep screens, and clean return to Nickel on exit without rebooting.

## Screenshots

*Rendered directly from the built-in renderer at Kobo Libra Colour resolution.*

| <img src="docs/screenshots/puzzle-landscape.png" alt="Landscape Paperback layout with half-solved 20x20 Fuji at Dawn puzzle" width="100%"> | <img src="docs/screenshots/browse-online.png" alt="Online puzzle browser with filters in Blueprint palette" width="100%"> |
| :---: | :---: |
| *Landscape Paperback — 20×20 Fuji at Dawn* | *Browse Online — Hanjie-Star filters (Blueprint palette)* |
| <img src="docs/screenshots/settings-pen.png" alt="Pen settings with independent fill toggles and 5-100% slider" width="100%"> | <img src="docs/screenshots/settings-style.png" alt="Style settings with 5 color palettes and 3 layouts" width="100%"> |
| *Settings → Pen — independent fill toggles & 5%–100% slider* | *Settings → Style — 5 palettes & 3 layouts* |
| <img src="docs/screenshots/statistics.png" alt="Statistics screen with solve times, pure rate, and 12-week activity grid" width="100%"> | <img src="docs/screenshots/sleep-poster.png" alt="Custom sleep poster displaying solved Fuji at Dawn artwork" width="100%"> |
| *Statistics — grid-size bests, streaks & 12-week activity* | *Sleep Poster — solved gallery artwork* |

## Workspace

- `crates/sumi-core` — puzzle parser/line-solver, stroke/gesture recognizer, library and stats storage, online clients, and software renderer.
- `crates/sumi-kobo` — Kobo Libra Colour binary (`FBInk` C shim, 16-byte ARM32 `evdev` input, `kx122` latch recovery, power/Wi-Fi/frontlight handling, NickelMenu scripts).
- `crates/sumi-sim` — desktop simulator (`minifb`) and headless snapshot generator.
- `scripts/build-kobo.ps1` — Windows cross-compile script for `armv7-unknown-linux-musleabihf` (expects Zig and static `libfbink.a` under `.toolchain/`).

## Build & desktop simulator

```bash
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo run --release -p sumi-sim
```

### Simulator controls

| Input | Action |
| :--- | :--- |
| Left click + drag | Stylus tip (Smart Pencil) |
| Right click + drag | Thumb button (default: Erase) |
| Shift + left drag | Tail / eraser end (default: Fill Black) |
| `Q` / `Z` | Top physical button (tap: Undo, double-tap: Refresh, hold: Raw Pencil) |
| `W` / `Y` | Bottom physical button (tap: Redo, double-tap: Reset Zoom, hold: Full Peek) |
| Mouse wheel | Zoom (`100%`–`450%`) |
| Middle drag / Space + drag | Pan while zoomed (`R` resets zoom) |
| `1` / `2` / `3` | Switch layout (Instrument / Paperback / Pocket) |
| `C` | Cycle color palette |
| `T` / `F2` | Toggle Portrait / Landscape |
| `Esc` | Back / close modal / quit |

## Installing on Kobo Libra Colour

See [`crates/sumi-kobo/dist/INSTALL_KOBO.txt`](crates/sumi-kobo/dist/INSTALL_KOBO.txt).

## License

MIT
