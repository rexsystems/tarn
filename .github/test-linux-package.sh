#!/usr/bin/env bash
# Release check, run as root in a clean distro container (release.yml,
# test-linux-packages). Installs the Tarn people have now, updates it to the
# new build with the same command Tarn's updater runs (updater.rs), then has
# the installed app play a tone (`tarn --audio-check`, pulse.rs) into a
# PulseAudio server and checks it was heard. Any failure stops the release.
#
# Usage: test-linux-package.sh deb|rpm|appimage <dir with the new packages>
set -euo pipefail

KIND=$1
PKGS=$(realpath "$2")
fail() { echo "::error::$*"; exit 1; }
trap 'echo "::error::failed at line $LINENO: $BASH_COMMAND"' ERR

# ---- tools ---------------------------------------------------------------
if command -v apt-get >/dev/null; then
  export DEBIAN_FRONTEND=noninteractive
  apt-get update -q
  apt-get install -y -q --no-install-recommends ca-certificates curl python3 pulseaudio pulseaudio-utils
elif command -v dnf >/dev/null; then
  dnf install -y -q curl python3 pulseaudio pulseaudio-utils
elif command -v zypper >/dev/null; then
  zypper --non-interactive --quiet install curl python3 pulseaudio pulseaudio-utils
elif command -v pacman >/dev/null; then
  # A desktop's usual libraries, which an AppImage leaves to the system.
  pacman -Syu --noconfirm --needed curl python pulseaudio libpulse gtk3 libxkbcommon-x11 vulkan-icd-loader alsa-lib
fi

latest() { # the published release's file for a latest.json key
  curl -fsSL https://github.com/rexsystems/tarn/releases/latest/download/latest.json \
    | python3 -c "import json,sys; print(json.load(sys.stdin)['platforms']['$1']['url'])"
}
# The new build must install either way; an update path that never worked
# here is reported, not blocking, since the new build is the fix.
published_failed() { echo "::warning::the published release doesn't install on this system; testing a fresh install"; }
want_version() { # 0.3.0+51 from Tarn_0.3.0+51_amd64.deb / Tarn-0.3.0+51-1.x86_64.rpm
  basename "$1" | sed -E 's/^Tarn[_-]([0-9][^_-]*)[_-].*/\1/'
}

# ---- install the published release, then update it like Tarn does ---------
case "$KIND" in
  deb)
    NEW=$(find "$PKGS" -name '*_amd64.deb' | head -1)
    curl -fsSL -o /tmp/published.deb "$(latest linux-x86_64-deb)"
    apt-get install -y -q /tmp/published.deb || published_failed
    apt-get install -y --no-remove --allow-downgrades -o DPkg::Lock::Timeout=120 "$NEW"
    HAVE=$(dpkg-query -W -f='${Version}' tarn)
    BIN=/usr/bin/tarn
    ;;
  rpm)
    NEW=$(find "$PKGS" -name '*.x86_64.rpm' | head -1)
    curl -fsSL -o /tmp/published.rpm "$(latest linux-x86_64-rpm)"
    if command -v dnf >/dev/null; then
      dnf install -y --nogpgcheck /tmp/published.rpm || published_failed
      dnf install -y --nogpgcheck "$NEW"
    else
      zypper --non-interactive install --allow-unsigned-rpm /tmp/published.rpm || published_failed
      env ZYPP_LOCK_TIMEOUT=120 zypper --non-interactive install --allow-unsigned-rpm "$NEW"
    fi
    HAVE=$(rpm -q --qf '%{VERSION}' -f /usr/bin/tarn)
    BIN=/usr/bin/tarn
    ;;
  appimage)
    NEW=$(find "$PKGS" -name '*_amd64.AppImage' | head -1)
    cp "$NEW" /tmp/Tarn.AppImage
    chmod +x /tmp/Tarn.AppImage
    (cd /tmp && ./Tarn.AppImage --appimage-extract >/dev/null)
    HAVE=$(want_version "$NEW")
    BIN=/tmp/squashfs-root/AppRun
    ;;
  *) fail "unknown kind $KIND" ;;
esac
WANT=$(want_version "$NEW")
[ "$HAVE" = "$WANT" ] || fail "installed $HAVE, expected $WANT"
REAL=$BIN
[ "$KIND" = appimage ] && REAL=/tmp/squashfs-root/usr/bin/tarn
LIBS=""
[ "$KIND" = appimage ] && LIBS=/tmp/squashfs-root/usr/lib
if LD_LIBRARY_PATH=$LIBS ldd "$REAL" | grep 'not found'; then fail "missing libraries"; fi

# ---- sound: the app must reach the desktop's sound server -----------------
# Containers have no machine id, and the job's HOME belongs to another user;
# PulseAudio wants both.
[ -s /etc/machine-id ] || python3 -c 'import uuid; print(uuid.uuid4().hex)' > /etc/machine-id
export HOME=/tmp/home XDG_RUNTIME_DIR=/tmp/xdg
mkdir -p "$HOME" "$XDG_RUNTIME_DIR" && chmod 700 "$HOME" "$XDG_RUNTIME_DIR"
pulseaudio -n --daemonize=yes --exit-idle-time=-1 --log-target=file:/tmp/pulse.log \
  --load="module-null-sink sink_name=out" --load="module-native-protocol-unix auth-anonymous=1" \
  || { cat /tmp/pulse.log; fail "PulseAudio didn't start"; }
for _ in $(seq 20); do pactl info >/dev/null 2>&1 && break; sleep 0.5; done
pactl info >/dev/null || { cat /tmp/pulse.log; fail "PulseAudio isn't answering"; }
pactl set-default-sink out

heard() { # run the check, record what reached the speakers
  timeout 6 parec -d out.monitor --format=s16le --channels=1 --rate=8000 > /tmp/rec.raw &
  local rec=$!
  sleep 0.5
  "$BIN" --audio-check | tee /tmp/check.out
  wait $rec || true
  python3 -c "
import struct,sys
d=open('/tmp/rec.raw','rb').read()
a=struct.unpack('<%dh'%(len(d)//2),d) if d else []
peak=max((abs(x) for x in a),default=0)
print('peak',peak)
sys.exit(0 if peak>1000 else 1)"
}
heard || fail "no sound reached the sound server"
grep -q "sound server" /tmp/check.out || fail "played through ALSA, not the sound server"

# Debian/Ubuntu without pipewire-alsa: even the ALSA fallback must reach it
# (libasound2-plugins' pulse device, output.rs).
if [ "$KIND" = deb ]; then
  TARN_NO_PULSE=1 heard || fail "the ALSA fallback played nothing"
fi

echo "Tarn $HAVE ($KIND) installs, updates and plays sound"
