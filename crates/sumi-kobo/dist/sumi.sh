#!/bin/sh
# Sumi Nonograms launcher for Kobo Libra Colour (Monza / MT8113T / Kaleido 3)
# Triggered from NickelMenu:
#   menu_item :main :Sumi Nonograms :cmd_spawn :quiet :exec /mnt/onboard/.adds/sumi/sumi.sh

export LC_ALL="en_US.UTF-8"

SCRIPT_DIR="$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd -P)"
export SUMI_DIR="${SUMI_DIR:-${SCRIPT_DIR}}"
export SUMI_DATA_DIR="${SUMI_DIR}/data"

# Relocalize launcher & Nickel restarter to /tmp so /mnt/onboard is never held busy
if [ "${SCRIPT_DIR}" != "/tmp" ] && [ "${SCRIPT_DIR}" != "/var/volatile/tmp" ]; then
    cp -pf "${SUMI_DIR}/sumi.sh" "/tmp/sumi.sh"
    cp -pf "${SUMI_DIR}/nickel.sh" "/tmp/sumi-nickel.sh"
    chmod 755 "/tmp/sumi.sh" "/tmp/sumi-nickel.sh"
    exec "/tmp/sumi.sh" "$@"
fi

# Give NickelMenu a moment to finish closing its popup before stopping Nickel
usleep 350000

# Detect whether Nickel is running and siphon essential env vars if launched outside Nickel
VIA_NICKEL="false"
if pkill -0 nickel; then
    VIA_NICKEL="true"
fi

if [ "${VIA_NICKEL}" = "true" ]; then
    if [ -z "${NICKEL_HOME}" ]; then
        NICKEL_PID="$(pidof -s nickel)"
        if [ -n "${NICKEL_PID}" ] && [ -r "/proc/${NICKEL_PID}/environ" ]; then
            # shellcheck disable=SC2046
            export $(tr '\0' '\n' < "/proc/${NICKEL_PID}/environ" | grep -E '^(DBUS_SESSION_BUS_ADDRESS|NICKEL_HOME|WIFI_MODULE|LANG|INTERFACE|PRODUCT|PLATFORM)=')
        fi
    fi

    # Flush disks before stopping Nickel to protect Kobo's SQLite database
    sync

    # Stop Nickel, Bluetooth audio, DHCP chatter, & watchdogs (sickel/fickel MUST be stopped so watchdog never reboots)
    killall -q -TERM nickel hindenburg sickel fickel strickel fontickel adobehost foxitpdf iink dhcpcd-dbus dhcpcd bluealsa bluetoothd fmon QtWebEngineProcess

    kill_timeout=0
    while pkill -0 nickel; do
        if [ "${kill_timeout}" -ge 20 ]; then
            killall -q -KILL nickel sickel fickel
            break
        fi
        usleep 200000
        kill_timeout=$((kill_timeout + 1))
    done

    # Remove Nickel's FIFO while Nickel is stopped so udev never stalls writing to it
    rm -f /tmp/nickel-hardware-status /run/kobo/udev/fifo
fi

# Populate PRODUCT / PLATFORM / INTERFACE if missing
if [ -z "${PRODUCT}" ] && [ -x "/bin/kobo_config.sh" ]; then
    PRODUCT="$(/bin/kobo_config.sh 2>/dev/null)"
    export PRODUCT
fi
if [ -z "${PLATFORM}" ]; then
    UDEV_PID="$(pidof -s udevd)"
    if [ -n "${UDEV_PID}" ] && [ -r "/proc/${UDEV_PID}/environ" ]; then
        # shellcheck disable=SC2046
        export $(tr '\0' '\n' < "/proc/${UDEV_PID}/environ" | grep -E '^(PLATFORM|PRODUCT|WIFI_MODULE|INTERFACE)=')
    fi
fi
export PLATFORM="${PLATFORM:-mt8113t-ntx}"
export INTERFACE="${INTERFACE:-wlan0}"

# =============================================================================
# THERMAL & BATTERY POWER SAVING (matches KOReader koreader.sh / KoboMonza)
# =============================================================================
# 1. Switch CPUFreq governor from performance -> interactive / ondemand / conservative
CPUFREQ_DIR=""
ORIG_CPUFREQ_GOV=""
if [ -d "/sys/devices/system/cpu/cpufreq/policy0" ]; then
    CPUFREQ_DIR="/sys/devices/system/cpu/cpufreq/policy0"
elif [ -d "/sys/devices/system/cpu/cpu0/cpufreq" ]; then
    CPUFREQ_DIR="/sys/devices/system/cpu/cpu0/cpufreq"
fi
if [ -n "${CPUFREQ_DIR}" ] && [ -r "${CPUFREQ_DIR}/scaling_governor" ] && [ -r "${CPUFREQ_DIR}/scaling_available_governors" ]; then
    ORIG_CPUFREQ_GOV="$(cat "${CPUFREQ_DIR}/scaling_governor" 2>/dev/null)"
    AVAIL_GOVS="$(cat "${CPUFREQ_DIR}/scaling_available_governors" 2>/dev/null)"
    for want_gov in interactive ondemand conservative powersave; do
        if echo " ${AVAIL_GOVS} " | grep -q " ${want_gov} "; then
            if [ "${ORIG_CPUFREQ_GOV}" != "${want_gov}" ]; then
                echo "${want_gov}" > "${CPUFREQ_DIR}/scaling_governor" 2>/dev/null || true
            fi
            break
        fi
    done
fi

# 2. Park secondary CPU cores (cpu1..cpu3 offline) so MT8113T stays cool during E-Ink solving
PARKED_CPUS=""
for cpu_dir in /sys/devices/system/cpu/cpu[1-7]; do
    if [ -w "${cpu_dir}/online" ]; then
        if [ "$(cat "${cpu_dir}/online" 2>/dev/null)" = "1" ]; then
            if echo 0 > "${cpu_dir}/online" 2>/dev/null; then
                PARKED_CPUS="${PARKED_CPUS} ${cpu_dir}"
            fi
        fi
    fi
done

# 3. Shut down idle Wi-Fi radio at startup (sumi-kobo automatically turns Wi-Fi back on
#    on-demand when opening Browse Online, and turns it off again when leaving Online / sleeping!)
if [ -f /etc/resolv.conf ]; then
    cp -a /etc/resolv.conf /tmp/sumi-resolv.bak 2>/dev/null || true
fi
if [ -n "${INTERFACE}" ]; then
    if [ -x /sbin/dhcpcd ]; then
        dhcpcd -d -k "${INTERFACE}" >/dev/null 2>&1 || true
    fi
    killall -q -TERM udhcpc default.script dhcpcd >/dev/null 2>&1 || true
    wpa_cli -i "${INTERFACE}" terminate >/dev/null 2>&1 || true
    killall -q -TERM wpa_supplicant >/dev/null 2>&1 || true
    ifconfig "${INTERFACE}" down >/dev/null 2>&1 || true
fi
if [ -f /tmp/sumi-resolv.bak ]; then
    if [ ! -s /etc/resolv.conf ]; then
        mv -f /tmp/sumi-resolv.bak /etc/resolv.conf 2>/dev/null || true
    else
        rm -f /tmp/sumi-resolv.bak 2>/dev/null || true
    fi
fi
if [ -w "/dev/wmtWifi" ]; then
    echo 0 > /dev/wmtWifi 2>/dev/null || true
fi

# Ensure binary is executable and log verified startup power state (fresh per-session log)
mkdir -p "${SUMI_DATA_DIR}"
chmod 755 "${SUMI_DIR}/sumi-kobo" 2>/dev/null || true
CUR_GOV="$(cat "${CPUFREQ_DIR}/scaling_governor" 2>/dev/null || echo unknown)"
ONLINE_CPUS="$(cat /sys/devices/system/cpu/online 2>/dev/null || echo unknown)"
{
    echo "sumi.sh power: product=${PRODUCT:-unknown} platform=${PLATFORM} gov=${CUR_GOV} (was ${ORIG_CPUFREQ_GOV:-unknown}) cpus_online=${ONLINE_CPUS} parked=${PARKED_CPUS:-none} iface=${INTERFACE}"
} > "${SUMI_DIR}/sumi.log"

# Cleanly restore CPU cores, governor, and Nickel on exit or signal termination
restore_kobo() {
    trap - INT TERM HUP
    for cpu_dir in ${PARKED_CPUS}; do
        echo 1 > "${cpu_dir}/online" 2>/dev/null || true
    done
    if [ -n "${CPUFREQ_DIR}" ] && [ -n "${ORIG_CPUFREQ_GOV}" ] && [ -w "${CPUFREQ_DIR}/scaling_governor" ]; then
        echo "${ORIG_CPUFREQ_GOV}" > "${CPUFREQ_DIR}/scaling_governor" 2>/dev/null || true
    fi
    sync
    if [ "${VIA_NICKEL}" = "true" ] && [ -x "/tmp/sumi-nickel.sh" ]; then
        exec "/tmp/sumi-nickel.sh"
    fi
    exit 0
}
trap restore_kobo INT TERM HUP

cd "${SUMI_DIR}" || exit 1
"${SUMI_DIR}/sumi-kobo" >> "${SUMI_DIR}/sumi.log" 2>&1

restore_kobo
