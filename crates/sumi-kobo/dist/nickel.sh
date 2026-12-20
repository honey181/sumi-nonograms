#!/bin/sh
# Cleanly restarts Kobo Nickel after exiting Sumi Nonograms.
# Supports both Kobo FW 4.x (Libra Colour Monza) and FW 5.x / 6.x without rebooting.

PATH="/sbin:/bin:/usr/sbin:/usr/bin:/usr/lib:"

export LD_LIBRARY_PATH="/usr/local/Kobo"
export QT_GSTREAMER_PLAYBIN_AUDIOSINK=alsasink
export QT_GSTREAMER_PLAYBIN_AUDIOSINK_DEVICE_PARAMETER=bluealsa:DEV=00:00:00:00:00:00

# Reset PWD and clear custom vars so USBMS mounts cleanly after returning to Nickel
cd / || true
unset OLDPWD
unset LC_ALL SUMI_DIR SUMI_DATA_DIR FBINK_FORCE_ROTA

# Boot/return animation on FW 5.x/6.x or FW 4.x
if [ -e "/etc/init.d/display-init.sh" ]; then
    if [ -e "/usr/bin/hwdetect" ] && [ -r "/usr/libexec/platform/utils.sh" ]; then
        # shellcheck disable=SC1091
        . /usr/libexec/platform/utils.sh
        PRODUCT="$(get_product_name)"
    elif [ -x "/usr/bin/hwdetect.sh" ] || command -v hwdetect.sh >/dev/null 2>&1; then
        PRODUCT="$(hwdetect.sh)"
    fi
    export PRODUCT
    if command -v animator.sh >/dev/null 2>&1; then
        animator.sh /etc/images/"${PRODUCT}"-on-*.raw.gz </dev/null >/dev/null 2>&1 &
    fi
elif [ -e "/etc/init.d/on-animator.sh" ]; then
    /etc/init.d/on-animator.sh </dev/null >/dev/null 2>&1 &
fi

# Cleanly wind down Wi-Fi if active so Nickel re-acquires it cleanly on startup (preserving resolv.conf)
IFACE="${INTERFACE:-wlan0}"
if [ -f /etc/resolv.conf ]; then
    cp -a /etc/resolv.conf /tmp/sumi-resolv.bak 2>/dev/null || true
fi
if [ -x "/sbin/dhcpcd" ]; then
    dhcpcd -d -k "${IFACE}" >/dev/null 2>&1 || true
fi
killall -q -TERM udhcpc default.script dhcpcd >/dev/null 2>&1 || true
if [ -f /tmp/sumi-resolv.bak ]; then
    if [ ! -s /etc/resolv.conf ]; then
        mv -f /tmp/sumi-resolv.bak /etc/resolv.conf 2>/dev/null || true
    else
        rm -f /tmp/sumi-resolv.bak 2>/dev/null || true
    fi
fi
wpa_cli -i "${IFACE}" terminate >/dev/null 2>&1 || true
killall -q -TERM wpa_supplicant >/dev/null 2>&1 || true
ifconfig "${IFACE}" down >/dev/null 2>&1 || true
if [ -w "/dev/wmtWifi" ]; then
    echo 0 > /dev/wmtWifi 2>/dev/null || true
fi

wait_for_exit() {
    kill_timeout=0
    while pkill -0 "$1"; do
        if [ "${kill_timeout}" -ge 20 ]; then
            break
        fi
        usleep 100000
        kill_timeout=$((kill_timeout + 1))
    done
}

if [ -e "/etc/init.d/z-nickel-hardware-status" ] || [ -e "/etc/init.d/display-init.sh" ]; then
    # Kobo FW 5.x / 6.x startup sequence
    unset LD_LIBRARY_PATH
    exec </dev/null >/dev/null 2>&1
    if grep -q "pulseaudio" "/etc/rc.local" 2>/dev/null; then
        killall -q pulseaudio
        wait_for_exit pulseaudio
    fi
    if grep -q "speech-dispatcher" "/etc/rc.local" 2>/dev/null; then
        killall -q speech-dispatcher
        wait_for_exit speech-dispatch
    fi
    if grep -q "multilog" "/etc/rc.local" 2>/dev/null; then
        killall -q multilog
        wait_for_exit multilog
    fi
    if [ -e "/etc/init.d/z-nickel-hardware-status" ]; then
        /etc/init.d/z-nickel-hardware-status
    fi
    sync
    /etc/rc.local
else
    # Kobo FW 4.x (including Libra Colour Monza FW 4.39+)
    rm -f "/tmp/nickel-hardware-status"
    mkfifo "/tmp/nickel-hardware-status"
    sync
    /usr/local/Kobo/hindenburg </dev/null >/dev/null 2>&1 &
    LIBC_FATAL_STDERR_=1 /usr/local/Kobo/nickel -platform kobo -skipFontLoad </dev/null >/dev/null 2>&1 &
    [ "${PLATFORM}" != "freescale" ] && udevadm trigger </dev/null >/dev/null 2>&1 &
fi

exit 0
