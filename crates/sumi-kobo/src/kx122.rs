//! KX122 accelerometer interrupt-latch recovery for Kobo Libra Colour (`Monza`).
//!
//! Hardware root cause (documented in Cadmus #440 / FBInk #95 / KOReader #16050):
//! Kobo's Linux 4.9.77 `kx122.c` kernel driver patches a `"skip first interrupt after power on"`
//! branch that returns *without* reading `INT_REL` (`0x17`). Whenever a tilt occurs across a
//! suspend/resume boundary (either in Nickel before launching Sumi, or inside Sumi), the sensor's
//! active-low `INT1` line (`gpio-413`, edge-triggered) stays asserted forever with `STAT.INT`
//! (`0x15` bit 4) and `INS2.TPS` (`0x13` bit 0) set — stopping all `EV_MSC:MSC_RAW` rotation
//! events on `/dev/input/event0` until reboot OR until userspace reads `INT_REL` (`0x17`) over I²C.
//!
//! Zero background polling threads: we inspect/unlatch cleanly on startup, after every wake from
//! sleep, and when opening the Buttons/Rotation settings screen.

use crate::fbink::i2c_read_byte;
use std::fs;
use std::path::Path;
use std::thread;
use std::time::Duration;
use sumi_core::layout::Orientation;

const I2C_DEVICES_ROOT: &str = "/sys/bus/i2c/devices";
const I2C_DRIVER_ROOT: &str = "/sys/bus/i2c/drivers/kx122";
const PROC_INTERRUPTS: &str = "/proc/interrupts";

const REG_WHO_AM_I: u8 = 0x0F;
const REG_TSCP: u8 = 0x10;
const REG_TSPP: u8 = 0x11;
const REG_INS2: u8 = 0x13;
const REG_STAT: u8 = 0x15;
const REG_INT_REL: u8 = 0x17;
const REG_CNTL1: u8 = 0x18;

const STAT_INT: u8 = 1 << 4;
const INS2_TPS: u8 = 1 << 0;
const CNTL1_PC1: u8 = 1 << 7;
const CNTL1_TPE: u8 = 1 << 0;

const CONFIRM_DELAY: Duration = Duration::from_millis(150);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Kx122Addr {
    pub bus: u8,
    pub addr: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kx122Status {
    NotPresent,
    Healthy,
    Unlatched,
    StandbyOrTiltDisabled(u8),
    ReadError(i32),
}

pub struct Kx122Guard {
    addr: Option<Kx122Addr>,
    status: Kx122Status,
    unlatch_count: u32,
    last_cntl1: Option<u8>,
    last_tscp: Option<u8>,
}

impl Kx122Guard {
    pub fn discover() -> Self {
        let addr = discover_kx122(Path::new(I2C_DEVICES_ROOT), Path::new(I2C_DRIVER_ROOT));
        if let Some(a) = addr {
            eprintln!("sumi-kobo kx122: discovered at {}-{:04x}", a.bus, a.addr);
        } else {
            eprintln!("sumi-kobo kx122: not present on I2C bus");
        }
        Self {
            addr,
            status: if addr.is_some() {
                Kx122Status::Healthy
            } else {
                Kx122Status::NotPresent
            },
            unlatch_count: 0,
            last_cntl1: None,
            last_tscp: None,
        }
    }

    pub fn is_present(&self) -> bool {
        self.addr.is_some()
    }

    /// Inspects KX122 status registers and releases a confirmed stuck `INT_REL` latch (zero-cost if healthy).
    /// Returns `true` if a stuck interrupt latch was cleared.
    pub fn check_and_unlatch(&mut self, reason: &str) -> bool {
        let Some(a) = self.addr else {
            self.status = Kx122Status::NotPresent;
            return false;
        };

        let who = i2c_read_byte(a.bus, a.addr, REG_WHO_AM_I).ok();
        let cntl1 = i2c_read_byte(a.bus, a.addr, REG_CNTL1).ok();
        let tscp = i2c_read_byte(a.bus, a.addr, REG_TSCP).ok();
        let tspp = i2c_read_byte(a.bus, a.addr, REG_TSPP).ok();
        let ins2 = i2c_read_byte(a.bus, a.addr, REG_INS2).ok();
        let stat = match i2c_read_byte(a.bus, a.addr, REG_STAT) {
            Ok(v) => v,
            Err(e) => {
                eprintln!(
                    "sumi-kobo kx122 [{}]: {}-{:04x} STAT read err={}",
                    reason, a.bus, a.addr, e
                );
                self.status = Kx122Status::ReadError(e);
                return false;
            }
        };

        self.last_cntl1 = cntl1;
        self.last_tscp = tscp;

        eprintln!(
            "sumi-kobo kx122 [{}]: {}-{:04x} who={:#x} cntl1={:#x} stat={:#x} ins2={:#x} tscp={:#x} tspp={:#x}",
            reason,
            a.bus,
            a.addr,
            who.unwrap_or(0),
            cntl1.unwrap_or(0),
            stat,
            ins2.unwrap_or(0),
            tscp.unwrap_or(0),
            tspp.unwrap_or(0),
        );

        if let Some(c1) = cntl1 {
            if (c1 & (CNTL1_PC1 | CNTL1_TPE)) != (CNTL1_PC1 | CNTL1_TPE) {
                self.status = Kx122Status::StandbyOrTiltDisabled(c1);
            } else {
                self.status = Kx122Status::Healthy;
            }
        } else {
            self.status = Kx122Status::Healthy;
        }

        if (stat & STAT_INT) == 0 {
            return false;
        }

        // Confirm the kernel driver isn't actively handling this interrupt before clearing INT_REL
        // (mirrors Cadmus PR #1266's race-free 150 ms IRQ count verification).
        let irq_before = read_kx122_irq_count(Path::new(PROC_INTERRUPTS));
        thread::sleep(CONFIRM_DELAY);
        let stat_after = match i2c_read_byte(a.bus, a.addr, REG_STAT) {
            Ok(v) => v,
            Err(e) => {
                self.status = Kx122Status::ReadError(e);
                return false;
            }
        };
        let irq_after = read_kx122_irq_count(Path::new(PROC_INTERRUPTS));

        if !should_release_latch(stat_after, irq_before, irq_after) {
            eprintln!(
                "sumi-kobo kx122 [{}]: interrupt handled by kernel (stat={:#x}, irq {:?} -> {:?})",
                reason, stat_after, irq_before, irq_after
            );
            return false;
        }

        let ins2_stuck = i2c_read_byte(a.bus, a.addr, REG_INS2).unwrap_or(0);
        match i2c_read_byte(a.bus, a.addr, REG_INT_REL) {
            Ok(rel) => {
                let stat_cleared = i2c_read_byte(a.bus, a.addr, REG_STAT).unwrap_or(0xFF);
                self.unlatch_count = self.unlatch_count.saturating_add(1);
                self.status = Kx122Status::Unlatched;
                eprintln!(
                    "sumi-kobo kx122 [{}]: RELEASED STUCK LATCH! ins2={:#x} (tps={}) int_rel={:#x} stat_after={:#x} total_unlatches={}",
                    reason,
                    ins2_stuck,
                    (ins2_stuck & INS2_TPS) != 0,
                    rel,
                    stat_cleared,
                    self.unlatch_count
                );
                true
            }
            Err(e) => {
                eprintln!("sumi-kobo kx122 [{}]: INT_REL read failed err={}", reason, e);
                self.status = Kx122Status::ReadError(e);
                false
            }
        }
    }

    /// Concise hardware status note displayed quietly under Settings -> Buttons -> Screen Rotation.
    pub fn status_note(&self, ori: Orientation, gyro_events: u32) -> String {
        let ori_str = match ori {
            Orientation::Ur => "Portrait UR",
            Orientation::Cw => "Landscape CW",
            Orientation::Ud => "Portrait UD",
            Orientation::Ccw => "Landscape CCW",
        };
        let sensor_part = match (self.addr, self.status) {
            (Some(a), Kx122Status::Healthy) => {
                if self.unlatch_count > 0 {
                    format!("KX122 {}-{:04x} OK (unlatched {}×)", a.bus, a.addr, self.unlatch_count)
                } else {
                    format!("KX122 {}-{:04x} OK", a.bus, a.addr)
                }
            }
            (Some(a), Kx122Status::Unlatched) => {
                format!("KX122 {}-{:04x} unlatched ({}×)", a.bus, a.addr, self.unlatch_count)
            }
            (Some(a), Kx122Status::StandbyOrTiltDisabled(c1)) => {
                format!("KX122 {}-{:04x} tilt off (CNTL1={:#04x})", a.bus, a.addr, c1)
            }
            (Some(a), Kx122Status::ReadError(e)) => {
                format!("KX122 {}-{:04x} I2C err {}", a.bus, a.addr, e)
            }
            (None, _) | (_, Kx122Status::NotPresent) => "Sensor: evdev only".to_string(),
        };
        format!(
            "Hardware: {}  ·  {} tilt event{}  ·  Current: {}",
            sensor_part,
            gyro_events,
            if gyro_events == 1 { "" } else { "s" },
            ori_str
        )
    }
}

fn should_release_latch(stat_after: u8, irq_before: Option<u64>, irq_after: Option<u64>) -> bool {
    if (stat_after & STAT_INT) == 0 {
        return false;
    }
    match (irq_before, irq_after) {
        (Some(b), Some(a)) => b == a,
        // If `/proc/interrupts` doesn't list a named kx122 line, still unlatch after the 150 ms confirm window.
        _ => true,
    }
}

fn parse_i2c_dir_name(name: &str) -> Option<Kx122Addr> {
    let (bus, addr) = name.split_once('-')?;
    let bus = bus.parse::<u8>().ok()?;
    let addr = u16::from_str_radix(addr, 16).ok()?;
    (0x03..=0x77).contains(&addr).then_some(Kx122Addr { bus, addr })
}

fn discover_kx122(devices_root: &Path, driver_root: &Path) -> Option<Kx122Addr> {
    if let Ok(entries) = fs::read_dir(devices_root) {
        for entry in entries.flatten() {
            let name_path = entry.path().join("name");
            if let Ok(name) = fs::read_to_string(&name_path) {
                if name.trim().eq_ignore_ascii_case("kx122") {
                    if let Some(dir_name) = entry.file_name().to_str() {
                        if let Some(addr) = parse_i2c_dir_name(dir_name) {
                            return Some(addr);
                        }
                    }
                }
            }
        }
    }
    if let Ok(entries) = fs::read_dir(driver_root) {
        for entry in entries.flatten() {
            if let Some(dir_name) = entry.file_name().to_str() {
                if let Some(addr) = parse_i2c_dir_name(dir_name) {
                    return Some(addr);
                }
            }
        }
    }
    None
}

fn parse_kx122_irq_count(contents: &str) -> Option<u64> {
    for line in contents.lines() {
        if !line.to_ascii_lowercase().contains("kx122") {
            continue;
        }
        let Some((_, rest)) = line.split_once(':') else {
            continue;
        };
        let mut sum: u64 = 0;
        let mut saw_num = false;
        for tok in rest.split_whitespace() {
            if let Ok(n) = tok.parse::<u64>() {
                sum = sum.saturating_add(n);
                saw_num = true;
            } else if saw_num {
                break;
            }
        }
        if saw_num {
            return Some(sum);
        }
    }
    None
}

fn read_kx122_irq_count(path: &Path) -> Option<u64> {
    let text = fs::read_to_string(path).ok()?;
    parse_kx122_irq_count(&text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_i2c_kx122_bus_address() {
        assert_eq!(
            parse_i2c_dir_name("2-001e"),
            Some(Kx122Addr { bus: 2, addr: 0x1e })
        );
        assert_eq!(
            parse_i2c_dir_name("1-001f"),
            Some(Kx122Addr { bus: 1, addr: 0x1f })
        );
        assert_eq!(parse_i2c_dir_name("i2c-2"), None);
        assert_eq!(parse_i2c_dir_name("2-00ff"), None);
    }

    #[test]
    fn parses_smp_proc_interrupts_for_kx122() {
        let sample = "\
           CPU0       CPU1
 44:        120          5  mtk-eint   12 Edge      elan_ts
 45:         42          3  mtk-eint   13 Edge      kx122_int1
 46:          0          0  mtk-eint   14 Edge      bd71828
";
        assert_eq!(parse_kx122_irq_count(sample), Some(45));
    }

    #[test]
    fn latch_decision_only_fires_when_stuck() {
        // Healthy (STAT.INT == 0) -> never release
        assert!(!should_release_latch(0x00, Some(42), Some(42)));
        // Kernel moved IRQ counter while we waited -> driver handled it -> do not interfere
        assert!(!should_release_latch(STAT_INT, Some(42), Some(43)));
        // STAT.INT stayed set AND IRQ counter frozen -> STUCK LATCH -> release!
        assert!(should_release_latch(STAT_INT, Some(42), Some(42)));
    }
}
