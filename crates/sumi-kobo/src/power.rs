//! Kobo Libra Colour (`Monza` / MT8113T) safe sleep, frontlight, battery telemetry,
//! thermal power-saving, and on-demand Wi-Fi controller.
//!
//! Hardware & safety notes verified against KOReader's Kobo MTK backend (`KoboMonza`):
//! 1. Always flushes puzzle state + library metadata + `sync()` before suspending.
//! 2. Renders the configured E-Ink Sleep Screen and waits for EPDC completion before suspend.
//! 3. **Monza Frontlight Restore:** uses `/dev/ntx_io` ioctl `241` + sysfs AFTER the wake EPDC
//!    refresh finishes (honoring Monza's `lm3630a_led` no-interleave quirk).
//! 4. **Wi-Fi Thermal & Suspend Guard:** Leaving `wlan_drv_gen4m` powered on heats the back of the
//!    device, drains battery fast, and blocks MTK kernel `"mem"` suspend. Sumi powers Wi-Fi down
//!    at startup and before sleep, and brings it up on-demand when Browse Online opens.
//! 5. **Battery Telemetry:** Reads `/sys/class/power_supply/bd71827_bat` (Monza FW 4.x),
//!    `/sys/class/power_supply/battery` (FW 5.x/6.x), or any `type == Battery` sysfs node.

use crate::fbink::{set_bluetooth_ioctl, set_frontlight_ioctl, sync_filesystem, KoboDisplay};
use crate::input::KoboInput;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use sumi_core::app::SumiApp;
use sumi_core::prefs::{ColorTheme, FrontlightState};
use sumi_core::render::Renderer;
use sumi_core::stats::BatteryStatus;

const PRIMARY_BACKLIGHT_DIR: &str = "/sys/class/backlight/mxc_msp430.0";
const WARMTH_SYSFS_PATH: &str = "/sys/class/backlight/lm3630a_led/color";
const KOBO_CONF_PATH: &str = "/mnt/onboard/.kobo/Kobo/Kobo eReader.conf";
const STATE_EXTENDED: &str = "/sys/power/state-extended";
const POWER_STATE: &str = "/sys/power/state";

/// Maps UI warmth (`0%` cool white .. `100%` warmest amber) to Kobo Libra Colour (`Monza`)'s
/// inverted `lm3630a_led/color` register (`10` cool .. `0` warmest).
pub fn warmth_pct_to_monza_hw(pct: u8) -> i32 {
    10 - ((pct.min(100) as i32 * 10 + 50) / 100).clamp(0, 10)
}

/// Maps Kobo Libra Colour (`Monza`)'s inverted `lm3630a_led/color` register (`0..=10`)
/// back to UI warmth (`0%` cool .. `100%` warmest).
pub fn monza_hw_to_warmth_pct(hw: i32) -> u8 {
    ((10 - hw.clamp(0, 10)) * 10) as u8
}

pub struct KoboPower {
    backlight_dir: Option<PathBuf>,
    warmth_path: Option<PathBuf>,
    battery_dir: Option<PathBuf>,
    /// Remembered frontlight level (`0..=100`) so wake ALWAYS restores the user's light.
    saved_level: Option<i32>,
    /// Remembered ComfortLight PRO warmth (`0..=100%`).
    saved_warmth: u8,
    wifi_active: bool,
    wifi_rx: Option<Receiver<bool>>,
    wifi_cancel: Option<Arc<AtomicBool>>,
    wifi_lock: Arc<Mutex<()>>,
}

impl KoboPower {
    pub fn init() -> Self {
        let backlight_dir = find_backlight_dir();
        let warmth_path = find_warmth_path();
        let battery_dir = find_battery_dir();
        let saved_level = probe_current_frontlight(backlight_dir.as_deref());
        let saved_warmth = warmth_path
            .as_deref()
            .and_then(read_int_file)
            .map(monza_hw_to_warmth_pct)
            .unwrap_or(0);
        // Disable Bluetooth radio cleanly (matches KOReader koreader.sh)
        let _ = set_bluetooth_ioctl(false);
        let bat = read_battery_from(battery_dir.as_deref());
        eprintln!(
            "sumi-kobo power: backlight={:?} warmth={:?} ({}%) battery={:?} ({:?}) initial_fl={:?}",
            backlight_dir, warmth_path, saved_warmth, battery_dir, bat, saved_level
        );
        Self {
            backlight_dir,
            warmth_path,
            battery_dir,
            saved_level,
            saved_warmth,
            wifi_active: false,
            wifi_rx: None,
            wifi_cancel: None,
            wifi_lock: Arc::new(Mutex::new(())),
        }
    }

    pub fn current_frontlight(&self) -> FrontlightState {
        FrontlightState {
            brightness: self.saved_level.unwrap_or(0).clamp(0, 100) as u8,
            warmth: self.saved_warmth,
            has_warmth: self.warmth_path.is_some(),
        }
    }

    /// Updates hardware frontlight brightness (`0..=100%`) and ComfortLight PRO warmth (`0..=100%`),
    /// remembering both so sleep/wake restores them reliably.
    pub fn set_frontlight(&mut self, brightness: u8, warmth: u8) {
        let b = brightness.min(100);
        let w = warmth.min(100);
        let prev_b = self.saved_level.unwrap_or(-1);
        let prev_w = self.saved_warmth;
        self.saved_level = Some(b as i32);
        self.saved_warmth = w;
        let wrote_brightness = prev_b != b as i32;
        if wrote_brightness {
            self.apply_frontlight(b as i32);
        }
        if self.warmth_path.is_some() && (prev_w != w || (prev_b <= 0 && b > 0)) {
            if wrote_brightness {
                // Monza's lm3630a_led controller can drop back-to-back brightness + warmth writes.
                thread::sleep(Duration::from_millis(25));
            }
            self.apply_warmth(w);
        }
    }

    /// Forces a fresh non-blocking Wi-Fi bring-up attempt inside Browse Online.
    /// Returns `true` if connecting asynchronously, or `false` if IPv4 is already up.
    pub fn retry_wifi(&mut self) -> bool {
        if self.wifi_rx.is_some() {
            return true;
        }
        self.wifi_active = false;
        self.set_online_mode(true)
    }

    pub fn read_battery(&self) -> Option<BatteryStatus> {
        read_battery_from(self.battery_dir.as_deref())
    }

    pub fn is_wifi_connecting(&self) -> bool {
        self.wifi_rx.is_some()
    }

    /// Ensures Wi-Fi is powered on (non-blocking) when entering Browse Online,
    /// and shuts it cleanly off when leaving Browse Online so the Kobo stays cool!
    pub fn set_online_mode(&mut self, want_online: bool) -> bool {
        if want_online {
            if self.wifi_active || self.wifi_rx.is_some() {
                return false;
            }
            if has_ipv4_address() {
                self.wifi_active = true;
                return false;
            }
            let cancel = Arc::new(AtomicBool::new(false));
            let cancel_bg = Arc::clone(&cancel);
            let lock_bg = Arc::clone(&self.wifi_lock);
            let (tx, rx) = mpsc::channel();
            self.wifi_cancel = Some(cancel);
            self.wifi_rx = Some(rx);
            thread::spawn(move || {
                let ok = wifi_up_blocking(&cancel_bg, &lock_bg);
                let _ = tx.send(ok);
            });
            true
        } else {
            let had_cancel = self
                .wifi_cancel
                .take()
                .map(|c| c.store(true, Ordering::SeqCst))
                .is_some();
            let had_connecting = had_cancel || self.wifi_rx.take().is_some();
            let was_active = self.wifi_active;
            self.wifi_active = false;
            if had_connecting {
                wifi_kill_helpers();
            }
            if had_connecting || was_active || has_ipv4_address() {
                let _guard = self.wifi_lock.lock().unwrap_or_else(|e| e.into_inner());
                wifi_down_sync();
            }
            false
        }
    }

    /// Polls non-blocking Wi-Fi bring-up completion; returns `Some(connected)` once finished.
    pub fn poll_wifi_ready(&mut self) -> Option<bool> {
        let rx = self.wifi_rx.as_ref()?;
        match rx.try_recv() {
            Ok(ok) => {
                self.wifi_rx = None;
                self.wifi_cancel = None;
                self.wifi_active = ok;
                Some(ok)
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.wifi_rx = None;
                self.wifi_cancel = None;
                self.wifi_active = false;
                Some(false)
            }
            Err(mpsc::TryRecvError::Empty) => None,
        }
    }

    /// Runs a complete hardware sleep -> wake cycle while preserving puzzle state and frontlight level.
    pub fn enter_sleep_cycle(
        &mut self,
        app: &mut SumiApp,
        renderer: &mut Renderer,
        display: &mut KoboDisplay,
        input: &mut KoboInput,
    ) {
        let is_mono = app.prefs.color_theme == ColorTheme::PureInk;

        // 0. Always power Wi-Fi down BEFORE suspend so MTK kernel deep sleep actually succeeds!
        if let Some(cancel) = self.wifi_cancel.take() {
            cancel.store(true, Ordering::SeqCst);
            wifi_kill_helpers();
        }
        self.wifi_rx = None;
        self.wifi_active = false;
        {
            let _guard = self.wifi_lock.lock().unwrap_or_else(|e| e.into_inner());
            wifi_down_sync();
        }

        // 1. Save active sheet + prefs + library metadata, render Sleep Screen, wait for EPDC completion.
        app.render_sleep_screen(renderer);
        display.blit_full_clean(renderer, is_mono);
        display.wait_complete();
        sync_filesystem();

        // 2. Refresh saved frontlight level from sysfs (respecting explicit 0% if not yet known), then turn light OFF.
        if let Some(live) = read_sysfs_frontlight(self.backlight_dir.as_deref()) {
            if live > 0 || self.saved_level.is_none() {
                self.saved_level = Some(live);
            }
        }
        if self.saved_level.is_none() {
            self.saved_level = read_nickel_conf_frontlight(Path::new(KOBO_CONF_PATH));
        }
        eprintln!(
            "sumi-kobo sleep: turning frontlight off (remembered level={:?})",
            self.saved_level
        );
        self.apply_frontlight(0);

        // 3. Suspend (or safe zero-CPU standby when plugged into USB/charger on MTK).
        let plugged_in = is_external_power_connected();
        let mut deep_slept = false;

        if !plugged_in {
            // Ensure gpio-keys / pagination buttons stay enabled as kernel wakeup sources on Monza!
            enable_button_wakeup_sources();

            let ext = Path::new(STATE_EXTENDED);
            if ext.exists() {
                let _ = fs::write(ext, "1");
                thread::sleep(Duration::from_millis(250));
            }

            // Retry up to 3x on transient EBUSY while Wi-Fi / EPDC / storage finishes quiescing
            // so a momentary kernel busy never silently drops us out of deep sleep into awake standby.
            for attempt in 1..=3 {
                match fs::write(POWER_STATE, "mem") {
                    Ok(()) => {
                        deep_slept = true;
                        eprintln!("sumi-kobo sleep: resumed from kernel mem suspend (attempt {})", attempt);
                        break;
                    }
                    Err(e) => {
                        eprintln!(
                            "sumi-kobo sleep: kernel mem suspend attempt {}/3 failed ({})",
                            attempt, e
                        );
                        if attempt < 3 {
                            thread::sleep(Duration::from_millis(350));
                        }
                    }
                }
            }

            if ext.exists() {
                let _ = fs::write(ext, "0");
            }
        } else {
            eprintln!("sumi-kobo sleep: external power detected; using zero-CPU standby");
        }

        if !deep_slept {
            let _ = input.wait_for_wake(&display.info, app.prefs.sleep_cover_enabled);
        } else {
            thread::sleep(Duration::from_millis(140));
            input.drain_pending();
        }

        // 4. Wake EPDC and repaint the active screen FIRST (Monza's lm3630a_led PWM controller
        //    can drop brightness changes interleaved with full-screen EPDC refreshes).
        display.wakeup_epdc();
        app.set_local_time(crate::fbink::get_local_time());
        app.set_battery_status(self.read_battery());
        app.wake_from_sleep();
        if let Some(req) = app.render_if_needed(renderer) {
            display.blit_renderer(renderer, req, is_mono);
            display.wait_complete();
        }

        // 5. Restore user's frontlight brightness & warmth cleanly after EPDC finishes.
        if let Some(level) = self.saved_level {
            if level > 0 {
                thread::sleep(Duration::from_millis(45));
                eprintln!(
                    "sumi-kobo wake: restoring frontlight to {} (warmth {}%)",
                    level, self.saved_warmth
                );
                self.apply_frontlight(level);
                if self.warmth_path.is_some() {
                    thread::sleep(Duration::from_millis(25));
                    self.apply_warmth(self.saved_warmth);
                }
            }
        }
    }

    fn apply_warmth(&self, warmth_pct: u8) {
        if let Some(path) = &self.warmth_path {
            let hw = warmth_pct_to_monza_hw(warmth_pct);
            let _ = fs::write(path, hw.to_string());
        }
    }

    fn apply_frontlight(&self, level: i32) {
        let clamped = level.clamp(0, 100);
        // Prefer /dev/ntx_io ioctl 241 on Kobo; only fall back to sysfs brightness
        // (scaled against max_brightness) when the ioctl fails so we never double-hit
        // Monza's lm3630a_led controller or clobber ioctl with unscaled values.
        if set_frontlight_ioctl(clamped) {
            return;
        }
        if let Some(dir) = &self.backlight_dir {
            let scaled = scale_pct_to_sysfs(clamped, read_max_brightness(dir));
            let _ = fs::write(dir.join("brightness"), scaled.to_string());
        }
        thread::sleep(Duration::from_millis(30));
        if !set_frontlight_ioctl(clamped) {
            if let Some(dir) = &self.backlight_dir {
                let scaled = scale_pct_to_sysfs(clamped, read_max_brightness(dir));
                let _ = fs::write(dir.join("brightness"), scaled.to_string());
            }
        }
    }
}

fn sanitize_shell_ident(raw: &str, fallback: &str) -> String {
    let trimmed = raw.trim();
    if !trimmed.is_empty()
        && trimmed.len() <= 32
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        trimmed.to_string()
    } else {
        fallback.to_string()
    }
}

fn wifi_interface() -> String {
    std::env::var("INTERFACE")
        .ok()
        .map(|s| sanitize_shell_ident(&s, "wlan0"))
        .unwrap_or_else(|| "wlan0".to_string())
}

fn wifi_kill_helpers() {
    let _ = Command::new("sh")
        .arg("-c")
        .arg("killall -q -TERM udhcpc default.script dhcpcd wpa_supplicant >/dev/null 2>&1 || true")
        .status();
}

fn has_ipv4_address() -> bool {
    let iface = wifi_interface();
    let Ok(out) = Command::new("ifconfig").arg(&iface).output() else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    let txt = String::from_utf8_lossy(&out.stdout);
    txt.contains("inet addr:") || txt.contains("inet ")
}

/// Cleanly powers down Kobo Wi-Fi radio without unloading `wlan_drv_gen4m` (safe for Monza MTK),
/// preserving `/etc/resolv.conf` across DHCP release (matches KOReader disable-wifi.sh).
pub fn wifi_down_sync() {
    let iface = wifi_interface();
    let _ = Command::new("sh")
        .arg("-c")
        .arg(format!(
            "if [ -f /etc/resolv.conf ]; then cp -a /etc/resolv.conf /tmp/sumi-resolv.bak 2>/dev/null || true; fi; \
             if [ -x /sbin/dhcpcd ]; then dhcpcd -d -k '{i}' >/dev/null 2>&1 || true; fi; \
             killall -q -TERM udhcpc default.script dhcpcd >/dev/null 2>&1 || true; \
             if [ -f /tmp/sumi-resolv.bak ]; then \
               if [ ! -s /etc/resolv.conf ]; then mv -f /tmp/sumi-resolv.bak /etc/resolv.conf 2>/dev/null || true; \
               else rm -f /tmp/sumi-resolv.bak 2>/dev/null || true; fi; \
             fi; \
             wpa_cli -i '{i}' terminate >/dev/null 2>&1 || true; \
             killall -q -TERM wpa_supplicant >/dev/null 2>&1 || true; \
             ifconfig '{i}' down >/dev/null 2>&1 || true; \
             if [ -w /dev/wmtWifi ]; then echo 0 > /dev/wmtWifi 2>/dev/null || true; fi",
            i = iface
        ))
        .status();
}

/// Powers up Kobo Monza (`wlan_drv_gen4m`) or standard Kobo Wi-Fi and obtains a DHCP lease.
fn wifi_up_blocking(cancel: &AtomicBool, lock: &Mutex<()>) -> bool {
    if cancel.load(Ordering::SeqCst) {
        return false;
    }
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    if cancel.load(Ordering::SeqCst) {
        return false;
    }
    let iface = wifi_interface();
    let wifi_mod = std::env::var("WIFI_MODULE")
        .ok()
        .map(|s| sanitize_shell_ident(&s, "wlan_drv_gen4m"))
        .unwrap_or_else(|| "wlan_drv_gen4m".to_string());
    let driver = if wifi_mod == "wlan_drv_gen4m" || wifi_mod == "moal" {
        "nl80211"
    } else {
        "wext"
    };
    let script = format!(
        "if [ -w /dev/wmtWifi ]; then \
           if [ -w /proc/driver/wmt_dbg ]; then \
             echo '0xDB9DB9' > /proc/driver/wmt_dbg 2>/dev/null || true; \
             echo '7 9 0' > /proc/driver/wmt_dbg 2>/dev/null || true; \
             usleep 500000; \
             echo '0xDB9DB9' > /proc/driver/wmt_dbg 2>/dev/null || true; \
             echo '7 9 1' > /proc/driver/wmt_dbg 2>/dev/null || true; \
           fi; \
           echo 1 > /dev/wmtWifi 2>/dev/null || true; \
           sleep 1; \
         fi; \
         ifconfig '{i}' up >/dev/null 2>&1 || true; \
         if [ -f /mnt/onboard/.kobo/wpa_supplicant.conf ]; then \
           WPA_CONF=/mnt/onboard/.kobo/wpa_supplicant.conf; WPA_EXTRA=''; \
         else \
           WPA_CONF=/etc/wpa_supplicant/wpa_supplicant.conf; WPA_EXTRA='-s'; \
         fi; \
         pkill -0 wpa_supplicant || wpa_supplicant -D '{drv}' $WPA_EXTRA -i '{i}' -c \"$WPA_CONF\" -C /var/run/wpa_supplicant -B >/dev/null 2>&1 || true; \
         if [ -x /sbin/dhcpcd ]; then \
           dhcpcd -d -t 15 -w '{i}' >/dev/null 2>&1 || true; \
         else \
           udhcpc -S -i '{i}' -s /etc/udhcpc.d/default.script -n -q -t 6 >/dev/null 2>&1 || true; \
         fi",
        i = iface,
        drv = driver
    );
    let _ = Command::new("sh").arg("-c").arg(script).status();
    if cancel.load(Ordering::SeqCst) {
        wifi_down_sync();
        return false;
    }
    let ok = has_ipv4_address();
    eprintln!("sumi-kobo wifi: bring-up iface={} ok={}", iface, ok);
    ok
}

fn find_battery_dir() -> Option<PathBuf> {
    for candidate in [
        "/sys/class/power_supply/bd71827_bat",
        "/sys/class/power_supply/battery",
        "/sys/class/power_supply/mc13892_bat",
        "/sys/class/power_supply/ntx_bat",
    ] {
        let p = Path::new(candidate);
        if p.join("capacity").exists() {
            return Some(p.to_path_buf());
        }
    }
    let dir = fs::read_dir("/sys/class/power_supply").ok()?;
    for entry in dir.flatten() {
        let p = entry.path();
        if !p.join("capacity").exists() {
            continue;
        }
        let kind = fs::read_to_string(p.join("type"))
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if kind == "battery" || name.contains("bat") {
            return Some(p);
        }
    }
    None
}

fn read_battery_from(dir: Option<&Path>) -> Option<BatteryStatus> {
    let d = dir?;
    let cap = read_int_file(&d.join("capacity"))?;
    let status = fs::read_to_string(d.join("status"))
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let charging = status == "charging" || (status == "full" && is_external_power_connected());
    Some(BatteryStatus {
        percent: cap.clamp(0, 100) as u8,
        charging,
    })
}

fn find_warmth_path() -> Option<PathBuf> {
    let p = Path::new(WARMTH_SYSFS_PATH);
    p.exists().then(|| p.to_path_buf())
}

fn find_backlight_dir() -> Option<PathBuf> {
    let primary = Path::new(PRIMARY_BACKLIGHT_DIR);
    if primary.exists() {
        return Some(primary.to_path_buf());
    }
    let dir = fs::read_dir("/sys/class/backlight").ok()?;
    for entry in dir.flatten() {
        let p = entry.path();
        if p.join("brightness").exists() {
            return Some(p);
        }
    }
    None
}

fn read_int_file(path: &Path) -> Option<i32> {
    fs::read_to_string(path).ok()?.trim().parse::<i32>().ok()
}

fn read_max_brightness(dir: &Path) -> i32 {
    read_int_file(&dir.join("max_brightness"))
        .filter(|&m| m > 0)
        .unwrap_or(100)
}

fn scale_sysfs_to_pct(raw: i32, max_brightness: i32) -> i32 {
    if max_brightness <= 0 {
        return raw.clamp(0, 100);
    }
    let clamped = raw.clamp(0, max_brightness) as i64;
    let max_b = max_brightness as i64;
    ((clamped * 100 + max_b / 2) / max_b).clamp(0, 100) as i32
}

fn scale_pct_to_sysfs(pct: i32, max_brightness: i32) -> i32 {
    let p = pct.clamp(0, 100) as i64;
    if max_brightness <= 0 || max_brightness == 100 {
        return p as i32;
    }
    let max_b = max_brightness as i64;
    ((p * max_b + 50) / 100).clamp(0, max_b) as i32
}

fn read_sysfs_frontlight(dir: Option<&Path>) -> Option<i32> {
    let d = dir?;
    let max_b = read_max_brightness(d);
    let actual = read_int_file(&d.join("actual_brightness"));
    let bright = read_int_file(&d.join("brightness"));
    if let Some(v) = actual.filter(|&v| v > 0) {
        return Some(scale_sysfs_to_pct(v, max_b));
    }
    if let Some(v) = bright.filter(|&v| v > 0) {
        return Some(scale_sysfs_to_pct(v, max_b));
    }
    // If either sysfs backlight file was readable and reported 0, respect 0% (off)
    // instead of falling back to Kobo eReader.conf's stale last non-zero level.
    if actual.is_some() || bright.is_some() {
        return Some(0);
    }
    None
}

fn probe_current_frontlight(dir: Option<&Path>) -> Option<i32> {
    if let Some(v) = read_sysfs_frontlight(dir) {
        return Some(v);
    }
    read_nickel_conf_frontlight(Path::new(KOBO_CONF_PATH))
}

/// Parses Kobo Nickel's `Kobo eReader.conf` (`[PowerOptions]` `FrontLightLevel` / `FrontLightState`).
pub fn read_nickel_conf_frontlight(path: &Path) -> Option<i32> {
    let text = fs::read_to_string(path).ok()?;
    parse_nickel_conf_frontlight(&text)
}

fn parse_nickel_conf_frontlight(text: &str) -> Option<i32> {
    let mut in_power = false;
    let mut level: Option<i32> = None;
    let mut state: Option<bool> = None;

    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with('[') && line.ends_with(']') {
            in_power = line.eq_ignore_ascii_case("[PowerOptions]");
            continue;
        }
        if !in_power {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let key = k.trim();
            let val = v.trim();
            if key.eq_ignore_ascii_case("FrontLightLevel") {
                if let Ok(n) = val.parse::<i32>() {
                    level = Some(n.clamp(0, 100));
                }
            } else if key.eq_ignore_ascii_case("FrontLightState") {
                state = Some(val.eq_ignore_ascii_case("true") || val == "1");
            }
        }
    }

    if state == Some(false) {
        return Some(0);
    }
    level
}

/// Best-effort enables Linux sysfs `power/wakeup` on GPIO / button input devices
/// so physical page-turn buttons on Kobo Libra Colour (`Monza`) wake cleanly out of deep sleep.
fn enable_button_wakeup_sources() {
    let direct_candidates = [
        "/sys/devices/platform/gpio-keys/power/wakeup",
        "/sys/devices/platform/gpio_keys/power/wakeup",
        "/sys/devices/platform/mtk-kpd/power/wakeup",
        "/sys/devices/platform/10010000.keypad/power/wakeup",
    ];
    for p in direct_candidates {
        let path = Path::new(p);
        if path.exists() {
            let _ = fs::write(path, "enabled");
        }
    }

    if let Ok(entries) = fs::read_dir("/sys/class/input") {
        for entry in entries.flatten() {
            let dir = entry.path();
            let name = fs::read_to_string(dir.join("name"))
                .or_else(|_| fs::read_to_string(dir.join("device/name")))
                .unwrap_or_default()
                .to_ascii_lowercase();
            if name.contains("gpio")
                || name.contains("key")
                || name.contains("button")
                || name.contains("kpd")
            {
                let wk = dir.join("device/power/wakeup");
                if wk.exists() {
                    let _ = fs::write(&wk, "enabled");
                }
            }
        }
    }
}

/// Returns `true` if USB or an AC charger is currently powering or charging the Kobo.
pub fn is_external_power_connected() -> bool {
    let Ok(entries) = fs::read_dir("/sys/class/power_supply") else {
        return false;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();

        if name.contains("usb")
            || name.contains("ac")
            || name.contains("charger")
            || name.contains("chg")
        {
            if let Ok(online) = fs::read_to_string(p.join("online")) {
                if online.trim() == "1" {
                    return true;
                }
            }
        }

        if let Ok(status) = fs::read_to_string(p.join("status")) {
            if status.trim().eq_ignore_ascii_case("charging") {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_kobo_ereader_conf_frontlight() {
        let conf = "\
[ApplicationPreferences]
CurrentLocale=en_US

[PowerOptions]
FrontLightLevel=37
FrontLightState=true
";
        assert_eq!(parse_nickel_conf_frontlight(conf), Some(37));

        let off_conf = "\
[PowerOptions]
FrontLightLevel=40
FrontLightState=false
";
        assert_eq!(parse_nickel_conf_frontlight(off_conf), Some(0));
    }

    #[test]
    fn monza_warmth_percent_round_trips() {
        assert_eq!(warmth_pct_to_monza_hw(0), 10);
        assert_eq!(warmth_pct_to_monza_hw(50), 5);
        assert_eq!(warmth_pct_to_monza_hw(100), 0);
        for pct in (0..=100u8).step_by(10) {
            let hw = warmth_pct_to_monza_hw(pct);
            assert_eq!(monza_hw_to_warmth_pct(hw), pct);
        }
    }

    #[test]
    fn sysfs_frontlight_respects_zero_and_scales_max_brightness() {
        assert_eq!(scale_sysfs_to_pct(0, 255), 0);
        assert_eq!(scale_sysfs_to_pct(128, 255), 50);
        assert_eq!(scale_sysfs_to_pct(255, 255), 100);
        assert_eq!(scale_pct_to_sysfs(50, 255), 128);
        assert_eq!(scale_pct_to_sysfs(42, 100), 42);

        let dir = std::env::temp_dir().join(format!(
            "sumi_fl_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let _ = fs::create_dir_all(&dir);
        fs::write(dir.join("max_brightness"), "255\n").unwrap();
        fs::write(dir.join("actual_brightness"), "0\n").unwrap();
        fs::write(dir.join("brightness"), "0\n").unwrap();
        assert_eq!(read_sysfs_frontlight(Some(&dir)), Some(0));

        fs::write(dir.join("brightness"), "128\n").unwrap();
        assert_eq!(read_sysfs_frontlight(Some(&dir)), Some(50));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sanitizes_shell_identifiers_safely() {
        assert_eq!(sanitize_shell_ident("wlan0", "fallback"), "wlan0");
        assert_eq!(
            sanitize_shell_ident("wlan_drv_gen4m", "fallback"),
            "wlan_drv_gen4m"
        );
        assert_eq!(sanitize_shell_ident("wl0-sta", "fallback"), "wl0-sta");
        assert_eq!(sanitize_shell_ident("wlan0; rm -rf /", "wlan0"), "wlan0");
        assert_eq!(sanitize_shell_ident("$(id)", "wlan0"), "wlan0");
        assert_eq!(sanitize_shell_ident("", "wlan0"), "wlan0");
    }
}
