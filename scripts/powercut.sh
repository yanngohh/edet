#!/usr/bin/env bash
# The power cuts `malachite_powercut` asks for. Run as root, beside the harness:
#
#   sudo scripts/powercut.sh DIR [MOUNT_OPTIONS]
#
# DIR is a directory of the invoking user's. An ext4 file system is made on a
# device-mapper device over a loop file in it and mounted at DIR/disk for that
# user, with ext4's defaults and MOUNT_OPTIONS (default `noatime`). With
# `noatime,noauto_da_alloc` the disk keeps only what a program synced, as XFS
# does: without auto_da_alloc ext4 no longer writes a file's data for a program
# that renames it over another without syncing it. The harness asks on DIR/ask (a FIFO) and reads the answer on
# DIR/answer:
#
#   cut PID   PID is frozen (SIGSTOP), so it acts on nothing after this
#             instant; the device is turned to drop every write; PID is killed;
#             the file system is unmounted, and what the page cache held that
#             no sync had sent to the device is lost with it; the device is
#             made again over the same loop file and mounted. That is what a
#             power cut at the instant of the stop leaves on the disk. The
#             files' digests at the stop and after the mount are written to
#             DIR/before and DIR/after. Answers `ok`, or `refused: why`.
#
# Nothing else is read from the FIFO. PID must be an `edet-node` of the
# invoking user that holds a file open under DIR/disk. Ctrl-C unmounts and
# removes the device, the loop, the image, the FIFOs and the digests.
set -euo pipefail

[ $# -ge 1 ] && [ $# -le 2 ] || { echo "usage: sudo $0 DIR [MOUNT_OPTIONS]" >&2; exit 2; }
options=${2:-noatime}
[[ $options =~ ^[a-z_,=0-9]+$ ]] || { echo "$options: not a list of mount options" >&2; exit 2; }
uid=${SUDO_UID:?run it with sudo, as the user the harness runs as}
gid=${SUDO_GID:?}
dir=$(realpath "$1")
[ -d "$dir" ] && [ "$(stat -c %u "$dir")" = "$uid" ] || { echo "$dir: not a directory of uid $uid" >&2; exit 2; }
name=edet-powercut
img=$dir/disk.img
mnt=$dir/disk
[ -e /dev/mapper/$name ] && { echo "/dev/mapper/$name exists (a run that did not clean up): dmsetup remove $name" >&2; exit 1; }

loop=
cleanup() {
    mountpoint -q "$mnt" && umount "$mnt" || true
    [ -e /dev/mapper/$name ] && dmsetup remove $name || true
    [ -n "$loop" ] && losetup -d "$loop" || true
    rm -f "$img" "$dir/ask" "$dir/answer" "$dir/before" "$dir/after"
}
trap cleanup EXIT

truncate -s 2G "$img"
loop=$(losetup --find --show "$img")
sectors=$(blockdev --getsz "$loop")
linear="0 $sectors linear $loop 0"
# Up for 0 s and down for 1 s: never up, every write dropped and answered as done.
dropping="0 $sectors flakey $loop 0 0 1 1 drop_writes"

dmsetup create $name --table "$linear"
mkfs.ext4 -q -F -E lazy_itable_init=0,lazy_journal_init=0 /dev/mapper/$name
mkdir -p "$mnt"
mount -o "$options" /dev/mapper/$name "$mnt"
chown "$uid:$gid" "$mnt"
rm -f "$dir/ask" "$dir/answer"
mkfifo -m 600 "$dir/ask" "$dir/answer"
chown "$uid:$gid" "$dir/ask" "$dir/answer"

# Every thread of PID in state `want` (T stopped, Z exited), or PID gone.
await_state() {
    local pid=$1 want=$2 task state
    for _ in $(seq 500); do
        [ -d /proc/$pid ] || return 0
        state=$want
        for task in /proc/$pid/task/*/stat; do
            [ "$(sed 's/.*) //' "$task" 2>/dev/null | cut -c1)" = "$want" ] || { state=; break; }
        done
        [ "$state" = "$want" ] && return 0
        sleep 0.01
    done
    return 1
}

digests() {
    (cd "$mnt" && find . -type f -print0 | sort -z | xargs -0 -r sha256sum)
}

cut_power() {
    local pid=$1
    [[ $pid =~ ^[0-9]+$ ]] || { echo "refused: not a pid"; return; }
    [ "$(stat -c %u /proc/$pid 2>/dev/null)" = "$uid" ] || { echo "refused: no process of uid $uid"; return; }
    [ "$(cat /proc/$pid/comm)" = edet-node ] || { echo "refused: not an edet-node"; return; }
    find /proc/$pid/fd -lname "$mnt/*" -print -quit 2>/dev/null | grep -q . || { echo "refused: holds nothing on $mnt"; return; }

    kill -STOP "$pid"
    await_state "$pid" T || { kill -KILL "$pid"; echo "refused: did not stop"; return; }
    digests > "$dir/before" || { kill -KILL "$pid"; echo "refused: could not read the disk"; return; }
    dmsetup suspend --nolockfs --noflush $name &&
        dmsetup load $name --table "$dropping" &&
        dmsetup resume $name || { kill -KILL "$pid"; echo "refused: the device would not turn"; return; }
    kill -KILL "$pid"
    await_state "$pid" Z || { echo "refused: did not die"; return; }

    local tries=0
    until umount "$mnt" 2>/dev/null; do
        tries=$((tries + 1))
        [ $tries -lt 100 ] || { echo "refused: $mnt stays busy: $(fuser -vm "$mnt" 2>&1 | tr '\n' ' ')"; return; }
        sleep 0.1
    done
    # A device made afresh, so no block the kernel cached of the dropped
    # writes is read back.
    tries=0
    until dmsetup remove $name 2>/dev/null; do
        tries=$((tries + 1))
        [ $tries -lt 100 ] || { echo "refused: $name stays busy"; return; }
        sleep 0.1
    done
    dmsetup create $name --table "$linear" || { echo "refused: the device was not made again"; return; }
    mount -o "$options" /dev/mapper/$name "$mnt" || { echo "refused: the disk did not mount again"; return; }
    digests > "$dir/after" || { echo "refused: could not read the disk again"; return; }
    echo ok
}

echo "ready: $mnt, mounted $options (Ctrl-C to stop)"
while true; do
    read -r verb pid < "$dir/ask" || continue
    case "$verb" in
        cut) answer=$(cut_power "${pid:-}" 2>&1) || answer="refused: $answer" ;;
        *) answer="refused: $verb" ;;
    esac
    echo "$(date +%T) $verb ${pid:-}: $answer"
    echo "$answer" > "$dir/answer"
done
