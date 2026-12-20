//! Safe Rust wrapper around our static C shim (`csrc/fbink_shim.c`) and NiLuJe's `libfbink.a`.
//!
//! Compiles with real static FFI symbols on `armv7-unknown-linux-musleabihf` (Kobo Libra Colour)
//! and provides zero-warning stubs on desktop hosts so `cargo test --workspace` stays green.

use sumi_core::layout::Orientation;
use sumi_core::render::{RefreshKind, RefreshRequest, Renderer};
use sumi_core::stats::LocalDateTime;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct SumiFbInfo {
    pub fbfd: i32,
    pub view_width: i32,
    pub view_height: i32,
    pub has_color_panel: i32,
    pub is_mtk: i32,
    pub current_rota: i32,
    pub rota_ur: i32,
    pub rota_cw: i32,
    pub rota_ud: i32,
    pub rota_ccw: i32,
    pub touch_swap_axes: i32,
    pub touch_mirror_x: i32,
    pub touch_mirror_y: i32,
}

impl SumiFbInfo {
    pub fn canonical_orientation(&self) -> Orientation {
        if self.current_rota == self.rota_cw {
            Orientation::Cw
        } else if self.current_rota == self.rota_ud {
            Orientation::Ud
        } else if self.current_rota == self.rota_ccw {
            Orientation::Ccw
        } else {
            Orientation::Ur
        }
    }

    pub fn native_rota_for(&self, ori: Orientation) -> i32 {
        match ori {
            Orientation::Ur => self.rota_ur,
            Orientation::Cw => self.rota_cw,
            Orientation::Ud => self.rota_ud,
            Orientation::Ccw => self.rota_ccw,
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct SumiLocalTime {
    pub year: i32,
    pub month: i32,
    pub day: i32,
    pub hour: i32,
    pub minute: i32,
    pub second: i32,
    pub weekday: i32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct SumiInputDev {
    pub fd: i32,
    pub dev_type: u32,
    pub abs_x_min: i32,
    pub abs_x_max: i32,
    pub abs_y_min: i32,
    pub abs_y_max: i32,
    pub mt_x_min: i32,
    pub mt_x_max: i32,
    pub mt_y_min: i32,
    pub mt_y_max: i32,
    pub pressure_max: i32,
    pub mt_pressure_max: i32,
    pub path: [u8; 64],
    pub name: [u8; 64],
}

impl Default for SumiInputDev {
    fn default() -> Self {
        Self {
            fd: -1,
            dev_type: 0,
            abs_x_min: 0,
            abs_x_max: 0,
            abs_y_min: 0,
            abs_y_max: 0,
            mt_x_min: 0,
            mt_x_max: 0,
            mt_y_min: 0,
            mt_y_max: 0,
            pressure_max: 0,
            mt_pressure_max: 0,
            path: [0; 64],
            name: [0; 64],
        }
    }
}

impl SumiInputDev {
    pub fn name_str(&self) -> &str {
        let len = self.name.iter().position(|&b| b == 0).unwrap_or(self.name.len());
        std::str::from_utf8(&self.name[..len]).unwrap_or("")
    }

    pub fn path_str(&self) -> &str {
        let len = self.path.iter().position(|&b| b == 0).unwrap_or(self.path.len());
        std::str::from_utf8(&self.path[..len]).unwrap_or("")
    }
}

#[cfg(all(target_os = "linux", target_arch = "arm"))]
extern "C" {
    pub fn sumi_install_signals();
    pub fn sumi_signal_received() -> i32;
    pub fn sumi_get_local_time(out: *mut SumiLocalTime);
    pub fn sumi_fb_open(out_info: *mut SumiFbInfo) -> i32;
    pub fn sumi_fb_set_rotation(fbfd: i32, native_rota: i32, out_info: *mut SumiFbInfo) -> i32;
    pub fn sumi_fb_blit_rgb24(
        fbfd: i32,
        rgb: *const u8,
        w: i32,
        h: i32,
        x: i32,
        y: i32,
        refresh_kind: i32,
        is_mono_theme: i32,
    ) -> i32;
    pub fn sumi_fb_wakeup_epdc();
    pub fn sumi_fb_wait_complete(fbfd: i32);
    pub fn sumi_fb_close(fbfd: i32);
    pub fn sumi_input_open_devices(out_devs: *mut SumiInputDev, max_devs: i32) -> i32;
    pub fn sumi_poll_fds(
        fds: *const i32,
        count: i32,
        timeout_ms: i32,
        out_ready_mask: *mut u32,
        out_err_mask: *mut u32,
    ) -> i32;
    pub fn sumi_read_bytes(fd: i32, buf: *mut u8, max_len: i32) -> i32;
    pub fn sumi_close_fd(fd: i32);
    pub fn sumi_sync_fs();
    pub fn sumi_set_frontlight_ioctl(level: i32) -> i32;
    pub fn sumi_set_bluetooth_ioctl(enable: i32) -> i32;
    pub fn sumi_i2c_read_byte(bus: i32, addr: i32, reg: u8) -> i32;
}

#[cfg(not(all(target_os = "linux", target_arch = "arm")))]
#[allow(dead_code)]
pub unsafe fn sumi_install_signals() {}

#[cfg(not(all(target_os = "linux", target_arch = "arm")))]
#[allow(dead_code)]
pub unsafe fn sumi_signal_received() -> i32 {
    0
}

#[cfg(not(all(target_os = "linux", target_arch = "arm")))]
#[allow(dead_code)]
pub unsafe fn sumi_get_local_time(out: *mut SumiLocalTime) {
    if !out.is_null() {
        let dt = LocalDateTime::now();
        (*out).year = dt.year;
        (*out).month = dt.month as i32;
        (*out).day = dt.day as i32;
        (*out).hour = dt.hour as i32;
        (*out).minute = dt.minute as i32;
        (*out).second = dt.second as i32;
        (*out).weekday = dt.weekday as i32;
    }
}

#[cfg(not(all(target_os = "linux", target_arch = "arm")))]
#[allow(dead_code)]
pub unsafe fn sumi_fb_open(_out_info: *mut SumiFbInfo) -> i32 {
    -1
}

#[cfg(not(all(target_os = "linux", target_arch = "arm")))]
#[allow(dead_code)]
pub unsafe fn sumi_fb_set_rotation(_fbfd: i32, _native_rota: i32, _out_info: *mut SumiFbInfo) -> i32 {
    -1
}

#[cfg(not(all(target_os = "linux", target_arch = "arm")))]
#[allow(dead_code, clippy::too_many_arguments)]
pub unsafe fn sumi_fb_blit_rgb24(
    _fbfd: i32,
    _rgb: *const u8,
    _w: i32,
    _h: i32,
    _x: i32,
    _y: i32,
    _refresh_kind: i32,
    _is_mono_theme: i32,
) -> i32 {
    -1
}

#[cfg(not(all(target_os = "linux", target_arch = "arm")))]
#[allow(dead_code)]
pub unsafe fn sumi_fb_wakeup_epdc() {}

#[cfg(not(all(target_os = "linux", target_arch = "arm")))]
#[allow(dead_code)]
pub unsafe fn sumi_fb_wait_complete(_fbfd: i32) {}

#[cfg(not(all(target_os = "linux", target_arch = "arm")))]
#[allow(dead_code)]
pub unsafe fn sumi_fb_close(_fbfd: i32) {}

#[cfg(not(all(target_os = "linux", target_arch = "arm")))]
#[allow(dead_code)]
pub unsafe fn sumi_input_open_devices(_out_devs: *mut SumiInputDev, _max_devs: i32) -> i32 {
    0
}

#[cfg(not(all(target_os = "linux", target_arch = "arm")))]
#[allow(dead_code)]
pub unsafe fn sumi_poll_fds(
    _fds: *const i32,
    _count: i32,
    _timeout_ms: i32,
    _out_ready_mask: *mut u32,
    _out_err_mask: *mut u32,
) -> i32 {
    0
}

#[cfg(not(all(target_os = "linux", target_arch = "arm")))]
#[allow(dead_code)]
pub unsafe fn sumi_read_bytes(_fd: i32, _buf: *mut u8, _max_len: i32) -> i32 {
    -1
}

#[cfg(not(all(target_os = "linux", target_arch = "arm")))]
#[allow(dead_code)]
pub unsafe fn sumi_close_fd(_fd: i32) {}

#[cfg(not(all(target_os = "linux", target_arch = "arm")))]
#[allow(dead_code)]
pub unsafe fn sumi_sync_fs() {}

#[cfg(not(all(target_os = "linux", target_arch = "arm")))]
#[allow(dead_code)]
pub unsafe fn sumi_set_frontlight_ioctl(_level: i32) -> i32 {
    -1
}

#[cfg(not(all(target_os = "linux", target_arch = "arm")))]
#[allow(dead_code)]
pub unsafe fn sumi_set_bluetooth_ioctl(_enable: i32) -> i32 {
    -1
}

#[cfg(not(all(target_os = "linux", target_arch = "arm")))]
#[allow(dead_code)]
pub unsafe fn sumi_i2c_read_byte(_bus: i32, _addr: i32, _reg: u8) -> i32 {
    -1
}

pub fn install_signal_handlers() {
    unsafe { sumi_install_signals() };
}

pub fn termination_signal_received() -> bool {
    unsafe { sumi_signal_received() != 0 }
}

pub fn get_local_time() -> LocalDateTime {
    let mut raw = SumiLocalTime::default();
    unsafe { sumi_get_local_time(&mut raw) };
    LocalDateTime {
        year: raw.year,
        month: raw.month.clamp(1, 12) as u8,
        day: raw.day.clamp(1, 31) as u8,
        hour: raw.hour.clamp(0, 23) as u8,
        minute: raw.minute.clamp(0, 59) as u8,
        second: raw.second.clamp(0, 59) as u8,
        weekday: raw.weekday.clamp(0, 6) as u8,
    }
}

pub fn sync_filesystem() {
    unsafe { sumi_sync_fs() };
}

pub fn set_frontlight_ioctl(level: i32) -> bool {
    unsafe { sumi_set_frontlight_ioctl(level) == 0 }
}

pub fn set_bluetooth_ioctl(enable: bool) -> bool {
    unsafe { sumi_set_bluetooth_ioctl(if enable { 1 } else { 0 }) == 0 }
}

pub fn i2c_read_byte(bus: u8, addr: u16, reg: u8) -> Result<u8, i32> {
    let rc = unsafe { sumi_i2c_read_byte(bus as i32, addr as i32, reg) };
    if (0..=255).contains(&rc) {
        Ok(rc as u8)
    } else {
        Err(rc)
    }
}

pub struct KoboDisplay {
    pub info: SumiFbInfo,
    scratch_rgb: Vec<u8>,
}

impl KoboDisplay {
    pub fn open() -> Result<Self, String> {
        let mut info = SumiFbInfo::default();
        let rc = unsafe { sumi_fb_open(&mut info) };
        if rc < 0 || info.fbfd < 0 {
            return Err(format!("fbink open/init failed (rc={})", rc));
        }
        Ok(Self {
            info,
            scratch_rgb: Vec::with_capacity(256 * 256 * 3),
        })
    }

    pub fn orientation(&self) -> Orientation {
        self.info.canonical_orientation()
    }

    pub fn set_orientation(&mut self, ori: Orientation) -> bool {
        let target = self.info.native_rota_for(ori);
        if target == self.info.current_rota {
            return false;
        }
        let mut next = self.info;
        let rc = unsafe { sumi_fb_set_rotation(self.info.fbfd, target, &mut next) };
        if rc >= 0 && next.fbfd >= 0 {
            self.info = next;
            true
        } else {
            if next.fbfd < 0 {
                self.info.fbfd = -1;
            }
            eprintln!(
                "sumi-kobo rotate: sumi_fb_set_rotation(target={}) failed rc={} fd={}",
                target, rc, next.fbfd
            );
            false
        }
    }

    pub fn wakeup_epdc(&self) {
        unsafe { sumi_fb_wakeup_epdc() };
    }

    pub fn wait_complete(&self) {
        unsafe { sumi_fb_wait_complete(self.info.fbfd) };
    }

    /// Blits the requested dirty rectangle of `renderer.pixels` (RGB24) directly to the Kobo EPDC.
    /// Aligns partial rectangles outward to 16-pixel boundaries to avoid MTK's 1-pixel clip quirk.
    pub fn blit_renderer(
        &mut self,
        renderer: &Renderer,
        req: RefreshRequest,
        is_mono_theme: bool,
    ) {
        let rw = renderer.width;
        let rh = renderer.height;
        let kind_code = match req.kind {
            RefreshKind::FastMono => 0,
            RefreshKind::CleanPartial => 1,
            RefreshKind::FullClean => 2,
        };
        let mono_flag = if is_mono_theme { 1 } else { 0 };

        // CRITICAL MONZA HWTCON FIX:
        // Wait for any in-flight WFM_DU live pen trails to complete BEFORE submitting WFM_GC16/GCC16,
        // preventing waveform collisions that can drop X marks or leave white cutouts.
        if req.kind != RefreshKind::FastMono {
            self.wait_complete();
        }

        // Full-page blit (zero-copy directly from renderer.pixels)
        if req.kind == RefreshKind::FullClean
            || (req.rect.x0 <= 0
                && req.rect.y0 <= 0
                && req.rect.x1 >= rw as i32
                && req.rect.y1 >= rh as i32)
        {
            let blit_w = (rw as i32).min(self.info.view_width.max(1));
            let blit_h = (rh as i32).min(self.info.view_height.max(1));
            if blit_w as u32 == rw && blit_h as u32 == rh {
                unsafe {
                    sumi_fb_blit_rgb24(
                        self.info.fbfd,
                        renderer.pixels.as_ptr(),
                        blit_w,
                        blit_h,
                        0,
                        0,
                        kind_code,
                        mono_flag,
                    );
                }
                if req.kind == RefreshKind::FullClean {
                    self.wait_complete();
                }
                return;
            }
        }

        if let Some(extra) = req.extra_rect {
            let max_w = (rw as i32).min(self.info.view_width.max(1));
            let max_h = (rh as i32).min(self.info.view_height.max(1));
            let align = |r: sumi_core::layout::PixelRect| {
                let x0 = (r.x0.max(0) & !15).min(max_w);
                let y0 = (r.y0.max(0) & !15).min(max_h);
                let x1 = ((r.x1.min(max_w) + 15) & !15).min(max_w);
                let y1 = ((r.y1.min(max_h) + 15) & !15).min(max_h);
                sumi_core::layout::PixelRect::new(x0, y0, x1, y1)
            };
            let a = align(req.rect);
            let b = align(extra);
            if a.is_empty() {
                self.blit_single_rect(renderer, b, kind_code, mono_flag);
            } else if b.is_empty() {
                self.blit_single_rect(renderer, a, kind_code, mono_flag);
            } else if a.x0 <= b.x1 && b.x0 <= a.x1 && a.y0 <= b.y1 && b.y0 <= a.y1 {
                let merged = sumi_core::layout::PixelRect::new(
                    a.x0.min(b.x0),
                    a.y0.min(b.y0),
                    a.x1.max(b.x1),
                    a.y1.max(b.y1),
                );
                self.blit_single_rect(renderer, merged, kind_code, mono_flag);
            } else {
                self.blit_single_rect(renderer, a, kind_code, mono_flag);
                self.blit_single_rect(renderer, b, kind_code, mono_flag);
            }
        } else {
            self.blit_single_rect(renderer, req.rect, kind_code, mono_flag);
        }
        if req.kind == RefreshKind::FullClean {
            self.wait_complete();
        }
    }

    fn blit_single_rect(
        &mut self,
        renderer: &Renderer,
        rect: sumi_core::layout::PixelRect,
        kind_code: i32,
        mono_flag: i32,
    ) {
        let rw = renderer.width;
        let rh = renderer.height;
        // Align dirty rectangle outward to 16-px multiples (KOReader verified Monza MTK hwtcon quirk)
        let max_w = (rw as i32).min(self.info.view_width.max(1));
        let max_h = (rh as i32).min(self.info.view_height.max(1));

        let x0 = (rect.x0.max(0) & !15).min(max_w);
        let y0 = (rect.y0.max(0) & !15).min(max_h);
        let x1 = ((rect.x1.min(max_w) + 15) & !15).min(max_w);
        let y1 = ((rect.y1.min(max_h) + 15) & !15).min(max_h);

        let bw = x1 - x0;
        let bh = y1 - y0;
        if bw <= 0 || bh <= 0 {
            return;
        }

        if x0 == 0 && y0 == 0 && bw as u32 == rw && bh as u32 == rh {
            unsafe {
                sumi_fb_blit_rgb24(
                    self.info.fbfd,
                    renderer.pixels.as_ptr(),
                    bw,
                    bh,
                    0,
                    0,
                    kind_code,
                    mono_flag,
                );
            }
            return;
        }

        let needed = (bw as usize) * (bh as usize) * 3;
        self.scratch_rgb.clear();
        self.scratch_rgb.reserve(needed);

        let src_stride = (rw as usize) * 3;
        let row_bytes = (bw as usize) * 3;
        let x_off = (x0 as usize) * 3;
        for row in y0..y1 {
            let start = (row as usize) * src_stride + x_off;
            self.scratch_rgb
                .extend_from_slice(&renderer.pixels[start..start + row_bytes]);
        }

        unsafe {
            sumi_fb_blit_rgb24(
                self.info.fbfd,
                self.scratch_rgb.as_ptr(),
                bw,
                bh,
                x0,
                y0,
                kind_code,
                mono_flag,
            );
        }
    }

    pub fn blit_full_clean(&mut self, renderer: &Renderer, is_mono_theme: bool) {
        self.blit_renderer(
            renderer,
            RefreshRequest::new(renderer.full_rect(), RefreshKind::FullClean),
            is_mono_theme,
        );
    }
}

impl Drop for KoboDisplay {
    fn drop(&mut self) {
        if self.info.fbfd >= 0 {
            unsafe { sumi_fb_close(self.info.fbfd) };
            self.info.fbfd = -1;
        }
    }
}
