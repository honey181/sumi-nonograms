/*
 * Minimal ABI-stable C shim wrapping NiLuJe's FBInk + Linux EVIOCGABS + signals + localtime_r
 * for Sumi Nonograms on Kobo Libra Colour (Monza / MT8113T / Kaleido 3).
 */
#include "fbink.h"

#include <errno.h>
#include <fcntl.h>
#include <linux/i2c-dev.h>
#include <linux/i2c.h>
#include <linux/input.h>
#include <poll.h>
#include <signal.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <time.h>
#include <unistd.h>

typedef struct {
    int32_t fd;
    uint32_t dev_type;
    int32_t abs_x_min;
    int32_t abs_x_max;
    int32_t abs_y_min;
    int32_t abs_y_max;
    int32_t mt_x_min;
    int32_t mt_x_max;
    int32_t mt_y_min;
    int32_t mt_y_max;
    int32_t pressure_max;
    int32_t mt_pressure_max;
    char path[64];
    char name[64];
} SumiInputDev;

typedef struct {
    int32_t fbfd;
    int32_t view_width;
    int32_t view_height;
    int32_t has_color_panel;
    int32_t is_mtk;
    int32_t current_rota;
    int32_t rota_ur;
    int32_t rota_cw;
    int32_t rota_ud;
    int32_t rota_ccw;
    int32_t touch_swap_axes;
    int32_t touch_mirror_x;
    int32_t touch_mirror_y;
} SumiFbInfo;

typedef struct {
    int32_t year;
    int32_t month;
    int32_t day;
    int32_t hour;
    int32_t minute;
    int32_t second;
    int32_t weekday;
} SumiLocalTime;

static bool g_has_color = false;
static bool g_is_mtk = false;
static volatile sig_atomic_t g_term_requested = 0;

static void sumi_sig_handler(int sig) {
    (void)sig;
    g_term_requested = 1;
}

void sumi_install_signals(void) {
    tzset();
    struct sigaction sa;
    memset(&sa, 0, sizeof(sa));
    sa.sa_handler = sumi_sig_handler;
    sigemptyset(&sa.sa_mask);
    // Intentionally omit SA_RESTART so poll() wakes cleanly with EINTR on SIGTERM/SIGINT.
    sa.sa_flags = 0;
    sigaction(SIGTERM, &sa, NULL);
    sigaction(SIGINT, &sa, NULL);
    sigaction(SIGHUP, &sa, NULL);
}

int32_t sumi_signal_received(void) {
    return g_term_requested ? 1 : 0;
}

void sumi_get_local_time(SumiLocalTime* out) {
    if (!out) {
        return;
    }
    time_t now = time(NULL);
    struct tm lt;
    memset(&lt, 0, sizeof(lt));
    if (localtime_r(&now, &lt) != NULL) {
        out->year = lt.tm_year + 1900;
        out->month = lt.tm_mon + 1;
        out->day = lt.tm_mday;
        out->hour = lt.tm_hour;
        out->minute = lt.tm_min;
        out->second = lt.tm_sec;
        out->weekday = lt.tm_wday;
    } else {
        out->year = 2026;
        out->month = 1;
        out->day = 1;
        out->hour = 0;
        out->minute = 0;
        out->second = 0;
        out->weekday = 4;
    }
}

static void fill_fb_info(int32_t fbfd, const FBInkState* state, SumiFbInfo* out_info) {
    out_info->fbfd = fbfd;
    out_info->view_width = (int32_t)state->view_width;
    out_info->view_height = (int32_t)state->view_height;
    out_info->has_color_panel = state->has_color_panel ? 1 : 0;
    out_info->is_mtk = state->is_mtk ? 1 : 0;
    out_info->current_rota = (int32_t)state->current_rota;

    uint32_t ur = fbink_rota_canonical_to_native(FB_ROTATE_UR);
    uint32_t cw = fbink_rota_canonical_to_native(FB_ROTATE_CW);
    uint32_t ud = fbink_rota_canonical_to_native(FB_ROTATE_UD);
    uint32_t ccw = fbink_rota_canonical_to_native(FB_ROTATE_CCW);
    // Sanity fallback if fbink_rota_canonical_to_native returns an error code (>3)
    out_info->rota_ur = (ur <= 3U) ? (int32_t)ur : (int32_t)state->current_rota;
    out_info->rota_cw = (cw <= 3U) ? (int32_t)cw : ((out_info->rota_ur + 1) & 3);
    out_info->rota_ud = (ud <= 3U) ? (int32_t)ud : ((out_info->rota_ur + 2) & 3);
    out_info->rota_ccw = (ccw <= 3U) ? (int32_t)ccw : ((out_info->rota_ur + 3) & 3);

    out_info->touch_swap_axes = state->touch_swap_axes ? 1 : 0;
    out_info->touch_mirror_x = state->touch_mirror_x ? 1 : 0;
    out_info->touch_mirror_y = state->touch_mirror_y ? 1 : 0;
}

int32_t sumi_fb_open(SumiFbInfo* out_info) {
    if (!out_info) {
        return -1;
    }
    memset(out_info, 0, sizeof(*out_info));
    out_info->fbfd = -1;

    int fbfd = fbink_open();
    if (fbfd < 0) {
        return -1;
    }

    FBInkConfig cfg = { 0 };
    cfg.is_quiet = true;
    cfg.ignore_alpha = true;

    if (fbink_init(fbfd, &cfg) < 0) {
        fbink_close(fbfd);
        return -2;
    }

    FBInkState state = { 0 };
    fbink_get_state(&cfg, &state);

    g_has_color = state.has_color_panel;
    g_is_mtk = state.is_mtk;

    fill_fb_info(fbfd, &state, out_info);
    return 0;
}

int32_t sumi_fb_set_rotation(int32_t fbfd, int32_t native_rota, SumiFbInfo* out_info) {
    if (fbfd < 0 || native_rota < 0 || native_rota > 3) {
        return -1;
    }
    FBInkConfig cfg = { 0 };
    cfg.is_quiet = true;
    cfg.ignore_alpha = true;

    int rc = fbink_set_fb_info(
        fbfd, (uint32_t)native_rota, KEEP_CURRENT_BITDEPTH, KEEP_CURRENT_GRAYSCALE, &cfg);
    if (rc < 0) {
        fprintf(stderr, "sumi-fb: fbink_set_fb_info(rota=%d) failed rc=%d\n", native_rota, rc);
        if (out_info) {
            FBInkState state = { 0 };
            fbink_get_state(&cfg, &state);
            fill_fb_info(fbfd, &state, out_info);
        }
        return rc;
    }

    // Re-open /dev/fb0 cleanly so FBInk unmaps the previous orientation's mmap() and maps
    // the freshly rotated scanline stride & geometry (critical on Linux/MTK fbdev drivers).
    fbink_close(fbfd);
    if (out_info) {
        out_info->fbfd = -1;
    }
    int new_fd = fbink_open();
    if (new_fd < 0) {
        fprintf(stderr, "sumi-fb: fbink_open after rotate failed\n");
        return -3;
    }
    if (fbink_init(new_fd, &cfg) < 0) {
        fprintf(stderr, "sumi-fb: fbink_init after rotate failed\n");
        fbink_close(new_fd);
        return -4;
    }

    FBInkState state = { 0 };
    fbink_get_state(&cfg, &state);
    g_has_color = state.has_color_panel;
    g_is_mtk = state.is_mtk;
    fprintf(
        stderr,
        "sumi-fb: rotated -> target=%d actual_rota=%u dims=%ux%u stride=%u\n",
        native_rota,
        (unsigned)state.current_rota,
        (unsigned)state.view_width,
        (unsigned)state.view_height,
        (unsigned)state.scanline_stride
    );
    if (out_info) {
        fill_fb_info(new_fd, &state, out_info);
    }
    return 0;
}

/*
 * Blits a tightly packed RGB24 rectangle (w * h * 3 bytes) to screen coordinates (x, y).
 * refresh_kind:
 *   0 = FastMono     (live stylus trail -> fast non-flashing WFM_DU / WFM_A2)
 *   1 = CleanPartial (snapped ink / UI tap -> crisp non-flashing WFM_GC16; CFA runs on 32bpp Kaleido 3)
 *   2 = FullClean    (page turn / sleep / wake / rotate -> flashing WFM_GCC16 on Kaleido 3, WFM_GC16 on mono)
 */
int32_t sumi_fb_blit_rgb24(
    int32_t fbfd,
    const uint8_t* rgb,
    int32_t w,
    int32_t h,
    int32_t x,
    int32_t y,
    int32_t refresh_kind,
    int32_t is_mono_theme
) {
    if (fbfd < 0 || !rgb || w <= 0 || h <= 0) {
        return -1;
    }

    FBInkConfig cfg = { 0 };
    cfg.is_quiet = true;
    cfg.ignore_alpha = true;
    cfg.no_viewport = true;

    const bool use_color_wfm = g_has_color && !is_mono_theme;

    if (refresh_kind == 0) {
        cfg.wfm_mode = is_mono_theme ? WFM_A2 : WFM_DU;
        cfg.is_flashing = false;
    } else if (refresh_kind == 1) {
        cfg.wfm_mode = WFM_GC16;
        cfg.is_flashing = false;
    } else {
        cfg.wfm_mode = use_color_wfm ? WFM_GCC16 : WFM_GC16;
        cfg.is_flashing = true;
    }

    size_t len = (size_t)w * (size_t)h * 3U;
    return fbink_print_raw_data(fbfd, rgb, w, h, len, (short int)x, (short int)y, &cfg);
}

void sumi_fb_wakeup_epdc(void) {
    tzset();
    (void)fbink_wakeup_epdc();
}

void sumi_fb_wait_complete(int32_t fbfd) {
    if (fbfd >= 0) {
        (void)fbink_wait_for_complete(fbfd, LAST_MARKER);
    }
}

void sumi_fb_close(int32_t fbfd) {
    if (fbfd >= 0) {
        fbink_close(fbfd);
    }
}

static void query_abs(int fd, unsigned int axis, int32_t* out_min, int32_t* out_max) {
    struct input_absinfo info;
    memset(&info, 0, sizeof(info));
    if (ioctl(fd, EVIOCGABS(axis), &info) == 0) {
        *out_min = info.minimum;
        *out_max = info.maximum;
    }
}

int32_t sumi_input_open_devices(SumiInputDev* out_devs, int32_t max_devs) {
    if (!out_devs || max_devs <= 0) {
        return 0;
    }

    // Match touchscreen, stylus, buttons, power, sleep cover, AND NTX rotation events (EV_MSC:MSC_RAW).
    // Only exclude keyboards at the FBInk scan level (matching KOReader); below we filter out pure
    // raw-XYZ accelerometers while keeping any node that also carries INPUT_ROTATION_EVENT!
    INPUT_DEVICE_TYPE_T match =
        INPUT_TOUCHSCREEN |
        INPUT_TABLET |
        INPUT_PAGINATION_BUTTONS |
        INPUT_POWER_BUTTON |
        INPUT_SLEEP_COVER |
        INPUT_ROTATION_EVENT;
    INPUT_DEVICE_TYPE_T exclude = INPUT_KEYBOARD;

    size_t count = 0;
    FBInkInputDevice* scanned = fbink_input_scan(match, exclude, NO_RECAP, &count);
    if (!scanned) {
        return 0;
    }

    int32_t written = 0;
    bool have_event0 = false;
    for (size_t i = 0; i < count; i++) {
        uint32_t t = (uint32_t)scanned[i].type;
        bool pure_raw_accel =
            (t & INPUT_ACCELEROMETER) &&
            !(t & (INPUT_ROTATION_EVENT | INPUT_PAGINATION_BUTTONS | INPUT_SLEEP_COVER | INPUT_POWER_BUTTON));

        fprintf(
            stderr,
            "sumi-scan: %s (%s) type=0x%x matched=%d%s\n",
            scanned[i].path,
            scanned[i].name,
            t,
            scanned[i].matched ? 1 : 0,
            pure_raw_accel ? " [skip raw-accel]" : ""
        );

        if (!scanned[i].matched || scanned[i].fd < 0) {
            continue;
        }
        if (pure_raw_accel) {
            close(scanned[i].fd);
            continue;
        }
        if (written >= max_devs) {
            close(scanned[i].fd);
            continue;
        }
        if (strcmp(scanned[i].path, "/dev/input/event0") == 0) {
            have_event0 = true;
        }
        SumiInputDev* d = &out_devs[written++];
        memset(d, 0, sizeof(*d));
        d->fd = scanned[i].fd;
        d->dev_type = t;
        strncpy(d->path, scanned[i].path, sizeof(d->path) - 1);
        strncpy(d->name, scanned[i].name, sizeof(d->name) - 1);

        query_abs(d->fd, ABS_X, &d->abs_x_min, &d->abs_x_max);
        query_abs(d->fd, ABS_Y, &d->abs_y_min, &d->abs_y_max);
        query_abs(d->fd, ABS_MT_POSITION_X, &d->mt_x_min, &d->mt_x_max);
        query_abs(d->fd, ABS_MT_POSITION_Y, &d->mt_y_min, &d->mt_y_max);
        int32_t pmin = 0;
        query_abs(d->fd, ABS_PRESSURE, &pmin, &d->pressure_max);
        pmin = 0;
        query_abs(d->fd, ABS_MT_PRESSURE, &pmin, &d->mt_pressure_max);
    }

    free(scanned);

    // Safety fallback: ensure NTX gpio-keys / event0 (which emits EV_MSC:MSC_RAW on Monza) is always open.
    if (!have_event0 && written < max_devs) {
        int fd0 = open("/dev/input/event0", O_RDONLY | O_NONBLOCK | O_CLOEXEC);
        if (fd0 >= 0) {
            SumiInputDev* d = &out_devs[written++];
            memset(d, 0, sizeof(*d));
            d->fd = fd0;
            d->dev_type = (uint32_t)(INPUT_PAGINATION_BUTTONS | INPUT_SLEEP_COVER | INPUT_ROTATION_EVENT);
            strncpy(d->path, "/dev/input/event0", sizeof(d->path) - 1);
            char name_buf[64] = { 0 };
            if (ioctl(fd0, EVIOCGNAME(sizeof(name_buf) - 1), name_buf) >= 0) {
                strncpy(d->name, name_buf, sizeof(d->name) - 1);
            } else {
                strncpy(d->name, "event0-fallback", sizeof(d->name) - 1);
            }
            fprintf(stderr, "sumi-scan: opened fallback /dev/input/event0 (%s)\n", d->name);
        }
    }

    return written;
}

int32_t sumi_poll_fds(
    const int32_t* fds,
    int32_t count,
    int32_t timeout_ms,
    uint32_t* out_ready_mask,
    uint32_t* out_err_mask
) {
    if (!fds || count <= 0 || count > 32) {
        return 0;
    }
    struct pollfd pfds[32];
    for (int32_t i = 0; i < count; i++) {
        pfds[i].fd = fds[i];
        pfds[i].events = POLLIN;
        pfds[i].revents = 0;
    }
    int rc = poll(pfds, (nfds_t)count, timeout_ms);
    uint32_t mask = 0;
    uint32_t emask = 0;
    if (rc > 0) {
        for (int32_t i = 0; i < count; i++) {
            if (pfds[i].revents & POLLIN) {
                mask |= (1U << (uint32_t)i);
            }
            if (pfds[i].revents & (POLLERR | POLLHUP | POLLNVAL)) {
                emask |= (1U << (uint32_t)i);
            }
        }
    }
    if (out_ready_mask) {
        *out_ready_mask = mask;
    }
    if (out_err_mask) {
        *out_err_mask = emask;
    }
    return rc;
}

int32_t sumi_read_bytes(int32_t fd, uint8_t* buf, int32_t max_len) {
    if (fd < 0 || !buf || max_len <= 0) {
        return -1;
    }
    ssize_t n = read(fd, buf, (size_t)max_len);
    if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK || errno == EINTR)) {
        return 0;
    }
    return (int32_t)n;
}

void sumi_close_fd(int32_t fd) {
    if (fd >= 0) {
        close(fd);
    }
}

void sumi_sync_fs(void) {
    sync();
}

/*
 * Disables/enables Bluetooth via Kobo /dev/ntx_io ioctl 126 (same path as KOReader koreader.sh).
 */
int32_t sumi_set_bluetooth_ioctl(int32_t enable) {
    int fd = open("/dev/ntx_io", O_RDONLY | O_NONBLOCK | O_CLOEXEC);
    if (fd < 0) {
        return -1;
    }
    int rc = ioctl(fd, 126, enable ? 1 : 0);
    close(fd);
    return (rc == 0) ? 0 : -2;
}

/*
 * Controls Kobo frontlight brightness (0..100) using Kobo's native /dev/ntx_io
 * ioctl 241 (same path as Nickel & KOReader kobolight.lua).
 */
int32_t sumi_set_frontlight_ioctl(int32_t level) {
    if (level < 0) level = 0;
    if (level > 100) level = 100;
    int fd = open("/dev/ntx_io", O_RDONLY | O_NONBLOCK | O_CLOEXEC);
    if (fd < 0) {
        return -1;
    }
    int rc = ioctl(fd, 241, (int)level);
    close(fd);
    return (rc == 0) ? 0 : -2;
}

/*
 * Reads a single SMBus register byte over Linux /dev/i2c-<bus> using I2C_SLAVE_FORCE.
 * Used for KX122 accelerometer interrupt-latch recovery (Kobo Libra Colour / Monza).
 * Returns 0..255 on success, or a negative error code on failure.
 */
int32_t sumi_i2c_read_byte(int32_t bus, int32_t addr, uint8_t reg) {
    if (bus < 0 || addr < 0x03 || addr > 0x77) {
        return -EINVAL;
    }
    char path[32];
    snprintf(path, sizeof(path), "/dev/i2c-%d", bus);
    int fd = open(path, O_RDWR | O_CLOEXEC);
    if (fd < 0) {
        fd = open(path, O_RDONLY | O_CLOEXEC);
    }
    if (fd < 0) {
        return -errno;
    }
    if (ioctl(fd, I2C_SLAVE_FORCE, (unsigned long)addr) < 0) {
        int e = errno;
        close(fd);
        return -e;
    }
    union i2c_smbus_data data;
    memset(&data, 0, sizeof(data));
    struct i2c_smbus_ioctl_data req;
    memset(&req, 0, sizeof(req));
    req.read_write = I2C_SMBUS_READ;
    req.command = reg;
    req.size = I2C_SMBUS_BYTE_DATA;
    req.data = &data;
    if (ioctl(fd, I2C_SMBUS, &req) < 0) {
        int e = errno;
        close(fd);
        return -e;
    }
    close(fd);
    return (int32_t)data.byte;
}
