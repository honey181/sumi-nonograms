# sumi-kobo

Native Kobo Libra Colour (`Monza`, MT8113T, 1264x1680 Kaleido 3) binary.

## Implementation notes

- **Display (`csrc/fbink_shim.c`, `src/fbink.rs`):** Statically links `libfbink.a` for `armv7-unknown-linux-musleabihf`.
  - `FastMono` uses `WFM_DU` (or `WFM_A2` on `Pure Ink`) for live stylus trails, hover border ticks, and live timer updates.
  - `CleanPartial` uses non-flashing `WFM_GC16` with 16 px outward alignment and up to two disjoint dirty rectangles.
  - `FullClean` uses `WFM_GCC16` (or `WFM_GC16` on `Pure Ink`) on page switches, rotations, and sleep/wake, waiting on `fbink_wait_for_complete(fbfd, LAST_MARKER)`.
  - Rotating `/dev/fb0` closes and reopens FBInk so the new scanline stride is mapped cleanly.
- **Input (`src/input.rs`, `src/kx122.rs`):**
  - Reads 16-byte ARM32 kernel `input_event` packets from `evdev` (MT Protocol B for combined Elan finger + MPP stylus, 350 ms palm rejection, pinch-zoom/pan, page-turn buttons, power button, SleepCover hall sensor).
  - Handles 4-way `EV_MSC:MSC_RAW` rotation events and checks the `kx122` accelerometer over I2C (`STAT`/`INS2`/`INT_REL`) on startup, wake, and in Button settings to clear the Kobo kernel's stuck post-suspend interrupt latch.
- **Power & launch (`src/power.rs`, `dist/sumi.sh`, `dist/nickel.sh`, `dist/nm_sumi`):**
  - Stops Nickel cleanly via NickelMenu, lowers the CPUFreq governor, parks secondary CPU cores, turns off Bluetooth and idle Wi-Fi, brings Wi-Fi up only when Browse Online is opened, handles Auto-Sleep and kernel `"mem"` suspend (with frontlight restore after EPDC wake), and restarts Nickel on exit without rebooting.
