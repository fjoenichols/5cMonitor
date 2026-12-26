#!/bin/sh
# Shows which readings 5cMonitor could use on this Mac or Linux PC.
#
#   sh probe.sh
#
# It takes about 15 seconds, needs no admin rights, installs nothing and changes no settings.
# The report is shown and saved as 5c-probe-mac.txt or 5c-probe-linux.txt in the current folder.
# Nothing is sent anywhere, apart from one ping to 1.1.1.1.
# Your user name, computer name, network addresses and serial numbers are left out.

LC_ALL=C
export LC_ALL
PATH=$PATH:/usr/sbin:/sbin
tmp=$(mktemp -d) || exit 1
trap 'rm -rf "$tmp"' EXIT
trap 'exit 1' INT TERM

section() { printf '\n== %s\n' "$1"; }
say() { printf '%-26s %s\n' "$1" "${2:-(nothing)}"; }
has() { command -v "$1" >/dev/null 2>&1; }
# The contents of a small file, or nothing.
get() { [ -r "$1" ] && head -c 300 "$1" 2>/dev/null | tr '\n' ' '; }
# Runs a command, but gives up after some seconds. It writes to a file, because anything it leaves
# running would hold a pipe open.
limit() {
    seconds=$1; shift
    out=$(mktemp "$tmp/out.XXXXXX")
    "$@" >"$out" 2>/dev/null &
    job=$!
    ( sleep "$seconds"; kill "$job" ) >/dev/null 2>&1 &
    timer=$!
    wait "$job" 2>/dev/null
    kill "$timer" 2>/dev/null
    cat "$out"
}
indent() { sed 's/^[[:space:]]*/    /'; }

# Removes anything personal that a tool printed anyway.
scrub() {
    awk -v home="$HOME" -v user="$(id -un)" -v host="$(uname -n)" '
        function hide(text, secret, name,    at, out) {
            if (length(secret) < 3 || secret == "root") return text
            while (at = index(text, secret)) {
                out = out substr(text, 1, at - 1) name
                text = substr(text, at + length(secret))
            }
            return out text
        }
        BEGIN { short = host; sub(/\..*/, "", short); h = "[0-9a-fA-F][0-9a-fA-F]"; mac = h ":" h ":" h ":" h ":" h ":" h }
        {
            line = hide(hide(hide(hide($0, home, "<home>"), host, "<computer>"), short, "<computer>"), user, "<user>")
            gsub(mac, "<address>", line)
            print line
            fflush()
        }'
}

##### Linux #####

linux() {
    section "System"
    say "distribution" "$(. /etc/os-release 2>/dev/null; echo "$PRETTY_NAME")"
    say "kernel" "$(uname -r) $(uname -m)"
    say "libc" "$(ldd --version 2>&1 | head -1)"
    say "virtual machine" "$(has systemd-detect-virt && systemd-detect-virt)"
    say "uptime seconds" "$(cut -d' ' -f1 /proc/uptime)"

    section "Desktop (decides how the card can be drawn)"
    say "session" "$XDG_SESSION_TYPE"
    say "desktop" "$XDG_CURRENT_DESKTOP"
    say "Wayland / X11 display" "${WAYLAND_DISPLAY:-none} / ${DISPLAY:-none}"
    if has wayland-info; then
        say "layer-shell" "$(limit 3 wayland-info | grep -c zwlr_layer_shell_v1)"
    else
        say "layer-shell" "unknown, wayland-info isn't installed"
    fi
    if has xrandr && [ -n "$DISPLAY" ]; then
        limit 3 xrandr --current | grep '\*' | indent
    fi
    names=$(has busctl && limit 3 busctl --user --no-pager --no-legend list | cut -d' ' -f1)
    for name in org.kde.StatusNotifierWatcher org.freedesktop.portal.Desktop org.freedesktop.Notifications; do
        case "$names" in *"$name"*) say "$name" yes ;; *) say "$name" no ;; esac
    done
    if has gdbus; then
        portal=$(limit 3 gdbus introspect --session --dest org.freedesktop.portal.Desktop \
            --object-path /org/freedesktop/portal/desktop | grep -c 'interface org.freedesktop.portal.GlobalShortcuts')
        say "global shortcuts portal" "$portal"
    fi

    section "CPU"
    say "model" "$(sed -n 's/^model name[^:]*: //p' /proc/cpuinfo | head -1)"
    say "logical processors" "$(grep -c '^processor' /proc/cpuinfo)"
    head -1 /proc/stat >"$tmp/cpu1"; sleep 1; head -1 /proc/stat >"$tmp/cpu2"
    say "load over 1 s" "$(cat "$tmp/cpu1" "$tmp/cpu2" | awk '
        { idle = $5 + $6; all = 0; for (i = 2; i <= 9; i++) all += $i }
        NR == 1 { i0 = idle; a0 = all }
        END { if (all > a0) printf "%.1f%%", 100 * (1 - (idle - i0) / (all - a0)) }')"
    say "load average" "$(cut -d' ' -f1-3 /proc/loadavg)"
    cpu=/sys/devices/system/cpu/cpu0
    say "MHz now / max" "$(get $cpu/cpufreq/scaling_cur_freq) / $(get $cpu/cpufreq/cpuinfo_max_freq)"
    say "throttle count" "$(get $cpu/thermal_throttle/package_throttle_count)"

    section "Memory"
    grep -E '^(MemTotal|MemAvailable|SwapTotal|SwapFree|CommitLimit|Committed_AS):' /proc/meminfo | indent

    section "Temperatures and fans"
    found=
    for chip in /sys/class/hwmon/hwmon*; do
        [ -r "$chip/name" ] || continue
        found=1
        echo "    $(get "$chip/name")"
        for input in "$chip"/temp*_input "$chip"/fan*_input; do
            [ -e "$input" ] || continue
            printf '        %-14s %-22s %s\n' "$(basename "$input")" "$(get "${input%_input}_label")" "$(get "$input")"
        done
    done
    [ "$found" ] || echo "    no hwmon sensors"
    for zone in /sys/class/thermal/thermal_zone*; do
        [ -r "$zone/type" ] && echo "    zone $(get "$zone/type") $(get "$zone/temp")"
    done

    section "Graphics"
    found=
    for card in /sys/class/drm/card[0-9] /sys/class/drm/card[0-9][0-9]; do
        dev=$card/device
        [ -r "$dev/vendor" ] || continue
        found=1
        echo "    $(basename "$card") $(get "$dev/vendor")$(get "$dev/device")driver $(basename "$(readlink "$dev/driver")")"
        for file in boot_vga gpu_busy_percent mem_busy_percent mem_info_vram_used mem_info_vram_total \
            mem_info_gtt_used mem_info_gtt_total power/runtime_status; do
            [ -e "$dev/$file" ] && echo "        $file $(get "$dev/$file")"
        done
        # Intel's drivers put these in different places.
        for file in "$card"/gt_*_freq_mhz "$card"/gt/gt*/rc6_residency_ms "$card"/gt/gt*/rps_*_freq_mhz \
            "$dev"/tile*/gt*/gtidle/idle_residency_ms "$dev"/tile*/gt*/freq*/*_freq; do
            [ -e "$file" ] && echo "        ${file#"$card"/} $(get "$file")"
        done
    done
    [ "$found" ] || echo "    no graphics card in /sys/class/drm"
    if has lspci; then
        limit 3 lspci | grep -Ei 'vga|3d|display' | indent
    fi
    if has nvidia-smi; then
        say "nvidia-smi" "$(limit 5 nvidia-smi --format=csv,noheader \
            --query-gpu=name,driver_version,utilization.gpu,memory.used,memory.total,temperature.gpu)"
    fi
    say "NVIDIA library" "$(ldconfig -p 2>/dev/null | grep -m1 -o 'libnvidia-ml.so.1 .*')"
    # Apps report their own GPU use here, which is how Intel load can be read.
    say "per-app GPU data" "$(cat /proc/[0-9]*/fdinfo/* 2>/dev/null | grep -E '^drm-(driver|engine|total|resident|cycles)' |
        cut -d: -f1 | sort -u | tr '\n' ' ')"
    say "perf_event_paranoid" "$(get /proc/sys/kernel/perf_event_paranoid)"

    section "Disks"
    for disk in /sys/block/*; do
        name=$(basename "$disk")
        case $name in loop* | ram* | zram* | dm-* | sr* | md*) continue ;; esac
        echo "    $name $(get "$disk/device/model")rotational $(get "$disk/queue/rotational")"
        echo "        stat $(get "$disk/stat")"
        [ -r "/dev/$name" ] && echo "        health readable without admin" || echo "        health needs admin"
    done
    say "udisks (drive health)" "$(has busctl && limit 3 busctl --system --no-pager --no-legend list | grep -c UDisks2)"
    echo "    kind, size and used in KB, without folder names:"
    df -kPT 2>/dev/null | awk 'NR > 1 && $2 !~ /tmpfs|squashfs|overlay|efivarfs|9p|rootfs/ { print "        " $2, $3, $4 }'

    section "Network"
    wired=0
    for net in /sys/class/net/*; do
        [ -e "$net/device" ] || continue
        wired=$((wired + 1))
        kind=wired; [ -d "$net/wireless" ] || [ -e "$net/phy80211" ] && kind=wifi
        s=$net/statistics
        echo "    $kind #$wired $(get "$net/operstate")received $(get $s/rx_bytes)sent $(get $s/tx_bytes)errors $(get $s/rx_errors)$(get $s/tx_errors)dropped $(get $s/rx_dropped)$(get $s/tx_dropped)"
    done
    say "physical adapters" "$wired"
    say "has a router" "$(has ip && ip route show default 2>/dev/null | grep -c via)"
    say "ping without admin" "$(get /proc/sys/net/ipv4/ping_group_range)"
    say "ping 1.1.1.1" "$(has ping && limit 4 ping -c 1 -W 2 1.1.1.1 | grep -o 'time=.*')"

    section "Services and crashes"
    say "running as process 1" "$(get /proc/1/comm)"
    if has systemctl; then
        say "failed services" "$(limit 4 systemctl list-units --state=failed --no-legend --plain | grep -c .)"
    fi
    if has journalctl; then
        say "earlier starts readable" "$(limit 5 journalctl --list-boots --no-pager | grep -c .)"
    fi

    section "Tools for building"
    for tool in cargo cc pkg-config; do say "$tool" "$(has $tool && $tool --version 2>/dev/null | head -1)"; done
}

##### Mac #####

mac() {
    section "System"
    say "macOS" "$(sw_vers -productVersion) $(sw_vers -buildVersion)"
    say "model" "$(sysctl -n hw.model)"
    say "chip" "$(sysctl -n machdep.cpu.brand_string)"
    say "processor kind" "$(uname -m), translated: $(sysctl -n sysctl.proc_translated 2>/dev/null)"
    say "started" "$(sysctl -n kern.boottime)"

    section "Display and appearance"
    limit 10 system_profiler SPDisplaysDataType |
        grep -E '(Chipset Model|Total Number of Cores|Metal Support|Resolution|UI Looks like|Main Display|Mirror):?' | indent
    say "dark mode" "$(defaults read -g AppleInterfaceStyle 2>/dev/null)"

    section "CPU"
    say "logical processors" "$(sysctl -n hw.ncpu)"
    for level in 0 1; do
        say "core group $level" "$(sysctl -n hw.perflevel$level.name hw.perflevel$level.logicalcpu 2>/dev/null | tr '\n' ' ')"
    done
    say "load average" "$(sysctl -n vm.loadavg)"
    say "load over 1 s" "$(limit 8 top -l 2 -n 0 -s 1 | grep 'CPU usage' | tail -1)"
    echo "    slowed down by heat:"
    limit 3 pmset -g therm | indent

    section "Memory"
    say "installed bytes" "$(sysctl -n hw.memsize)"
    vm_stat | grep -E 'page size|free|active|wired|speculative|purgeable|occupied by|File-backed|Anonymous' | indent
    say "pressure (1, 2 or 4)" "$(sysctl -n kern.memorystatus_vm_pressure_level 2>/dev/null)"
    say "swap" "$(sysctl -n vm.swapusage)"

    section "Graphics"
    limit 5 ioreg -r -d 1 -w 0 -c IOAccelerator >"$tmp/gpu"
    grep -oE '"(model|gpu-core-count|IOClass)" ?= ?("[^"]*"|[0-9]+)' "$tmp/gpu" | indent
    grep -oE '"[^"]*(Utilization %|system memory[^"]*|Temperature[^"]*)"=[0-9]+' "$tmp/gpu" | indent
    [ -s "$tmp/gpu" ] || echo "    no IOAccelerator"

    section "Disks"
    limit 10 diskutil info disk0 | grep -E '(Device / Media Name|Protocol|SMART Status|Disk Size|Solid State):' | indent
    limit 6 iostat -d -c 2 -w 1 disk0 | indent
    limit 5 ioreg -r -d 1 -w 0 -c IOBlockStorageDriver |
        grep -oE '"(Operations|Bytes|Total Time|Latency Time) \((Read|Write)\)"=[0-9]+' | head -16 | indent
    say "main drive, KB" "$(df -kP /System/Volumes/Data 2>/dev/null | awk 'NR == 2 { print "size", $2, "used", $3, "free", $4 }')"
    say "other drives" "$(find /Volumes -mindepth 1 -maxdepth 1 -type d 2>/dev/null | grep -c .)"

    section "Network"
    # Counted from the end, because the address column can be empty.
    netstat -ibn | awk '$3 ~ /^<Link/ && $1 ~ /^en[0-9]/ {
        print "    " $1, "received", $(NF - 4), "sent", $(NF - 1), "errors", $(NF - 5), $(NF - 2) }'
    netstat -ibnd | awk 'NR == 1 { print "    column names:", $0 }'
    networksetup -listallhardwareports 2>/dev/null | grep -E '^(Hardware Port|Device):' | indent
    say "has a router" "$(route -n get default 2>/dev/null | grep -c gateway)"
    say "ping 1.1.1.1" "$(limit 4 ping -c 1 -t 2 1.1.1.1 | grep -o 'time=.*')"

    section "Services and crashes"
    say "crash reports (panics)" "$(find /Library/Logs/DiagnosticReports -name '*.panic' 2>/dev/null | grep -c .)"
    say "background services" "$(limit 4 launchctl list | grep -c .)"
    if has tmutil; then
        say "Time Machine set up" "$(limit 5 tmutil destinationinfo | grep -c '^Kind')"
    fi

    section "Temperatures"
    # Checked first, because running clang without Apple's tools opens an install window.
    if xcode-select -p >/dev/null 2>&1 && has clang; then
        mac_sensors >"$tmp/sensors.c"
        if clang -w -O1 "$tmp/sensors.c" -framework IOKit -framework CoreFoundation -o "$tmp/sensors" 2>"$tmp/errors"; then
            limit 10 "$tmp/sensors"
        else
            echo "    the sensor program didn't build:"
            head -20 "$tmp/errors" | indent
        fi
    else
        echo "    SKIPPED: reading these needs Apple's command line tools."
        echo "    To include them, run: xcode-select --install"
        echo "    and then run this script again."
    fi

    section "Tools for building"
    say "command line tools" "$(xcode-select -p 2>/dev/null)"
    say "cargo" "$(has cargo && cargo --version)"
}

# Apple doesn't document either way of reading temperatures. Both only read.
mac_sensors() {
    cat <<'EOF'
#include <CoreFoundation/CoreFoundation.h>
#include <IOKit/IOKitLib.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

typedef const void *Ref;
extern Ref IOHIDEventSystemClientCreate(CFAllocatorRef);
extern int IOHIDEventSystemClientSetMatching(Ref, CFDictionaryRef);
extern CFArrayRef IOHIDEventSystemClientCopyServices(Ref);
extern CFTypeRef IOHIDServiceClientCopyProperty(Ref, CFStringRef);
extern Ref IOHIDServiceClientCopyEvent(Ref, int64_t, int32_t, int64_t);
extern double IOHIDEventGetFloatValue(Ref, int32_t);

static void hid(void) {
    int page = 0xff00, usage = 5; /* Apple's temperature sensors */
    const void *keys[] = {CFSTR("PrimaryUsagePage"), CFSTR("PrimaryUsage")};
    const void *values[] = {CFNumberCreate(0, kCFNumberIntType, &page), CFNumberCreate(0, kCFNumberIntType, &usage)};
    CFDictionaryRef match = CFDictionaryCreate(0, keys, values, 2, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
    Ref client = IOHIDEventSystemClientCreate(kCFAllocatorDefault);
    if (!client) { printf("    HID: not available\n"); return; }
    IOHIDEventSystemClientSetMatching(client, match);
    CFArrayRef services = IOHIDEventSystemClientCopyServices(client);
    long count = services ? CFArrayGetCount(services) : 0;
    printf("    HID sensors: %ld\n", count);
    for (long i = 0; i < count; i++) {
        Ref service = CFArrayGetValueAtIndex(services, i);
        char name[128] = "?";
        CFTypeRef product = IOHIDServiceClientCopyProperty(service, CFSTR("Product"));
        if (product && CFGetTypeID(product) == CFStringGetTypeID())
            CFStringGetCString(product, name, sizeof name, kCFStringEncodingUTF8);
        Ref event = IOHIDServiceClientCopyEvent(service, 15, 0, 0);
        if (event) printf("        %-32s %.1f C\n", name, IOHIDEventGetFloatValue(event, 15 << 16));
        else printf("        %-32s no value\n", name);
    }
}

typedef struct {
    uint32_t key;
    struct { uint8_t major, minor, build, reserved; uint16_t release; } version;
    struct { uint16_t version, length; uint32_t cpu, gpu, memory; } limits;
    struct { uint32_t size, type; uint8_t attributes; } info;
    uint8_t result, status, command;
    uint32_t index;
    uint8_t bytes[32];
} Smc;
_Static_assert(sizeof(Smc) == 80, "the SMC expects 80 bytes");

static io_connect_t smc;

static int call(Smc *in, Smc *out) {
    size_t size = sizeof *out;
    memset(out, 0, size);
    return IOConnectCallStructMethod(smc, 2, in, sizeof *in, out, &size) == 0 && out->result == 0;
}

/* Reads a key's value into out, and its size and type into info. */
static int value(uint32_t key, Smc *info, Smc *out) {
    Smc in = {.key = key, .command = 9};
    if (!call(&in, info)) return 0;
    in.info.size = info->info.size;
    in.command = 5;
    return call(&in, out);
}

static uint32_t key_count(void) {
    Smc info, out;
    if (!value('#KEY', &info, &out)) return 0;
    return (uint32_t)out.bytes[0] << 24 | out.bytes[1] << 16 | out.bytes[2] << 8 | out.bytes[3];
}

static void controller(void) {
    io_iterator_t found;
    io_service_t service;
    uint32_t count = 0;
    if (IOServiceGetMatchingServices(0, IOServiceMatching("AppleSMC"), &found) != 0) return;
    while (!count && (service = IOIteratorNext(found))) {
        int error = IOServiceOpen(service, mach_task_self(), 0, &smc);
        IOObjectRelease(service);
        if (error) { printf("    SMC: can't open, error 0x%x\n", error); continue; }
        if (!(count = key_count())) IOServiceClose(smc);
    }
    printf("    SMC keys: %u. Temperatures (T) and fans (F):\n", count);
    for (uint32_t i = 0; i < count && i < 10000; i++) {
        Smc in = {.command = 8, .index = i}, out, info;
        if (!call(&in, &out)) continue;
        uint32_t key = out.key;
        char first = key >> 24;
        if (first != 'T' && first != 'F') continue;
        if (!value(key, &info, &out) || info.info.type != 'flt ') continue;
        float number;
        memcpy(&number, out.bytes, 4);
        if (number <= 0 || (first == 'T' && number > 150)) continue;
        printf("        %c%c%c%c %.1f\n", key >> 24, key >> 16 & 255, key >> 8 & 255, key & 255, number);
    }
}

int main(void) {
    hid();
    controller();
    return 0;
}
EOF
}

case $(uname -s) in
    Darwin) system=mac ;;
    Linux) system=linux ;;
    *) echo "This is for Mac and Linux only."; exit 1 ;;
esac
report=5c-probe-$system.txt
if ! : >"$report"; then
    echo "Can't write $report here. Try from another folder, such as your home folder."
    exit 1
fi

{ echo "5cMonitor probe, version 1, $system"; $system 2>/dev/null; } | scrub | tee "$report"
printf '\nSaved as %s in this folder. Have a look through it before you share it.\n' "$report"
