#!/usr/bin/env bash
set -Eeuo pipefail

script_dir=$(CDPATH= cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
root_dir=$(CDPATH= cd -- "$script_dir/.." && pwd)
export PYTHONPATH="$root_dir/tools${PYTHONPATH:+:$PYTHONPATH}"
qemu_bin=${QEMU_SYSTEM_ARM:-"$root_dir/build/qemu/qemu-system-arm"}
command -v arm-none-eabi-gcc >/dev/null 2>&1 || { printf '%s\n' 'blocked: arm-none-eabi-gcc is required' >&2; exit 1; }
command -v python3 >/dev/null 2>&1 || { printf '%s\n' 'blocked: python3 is required' >&2; exit 1; }
[[ -x "$qemu_bin" ]] || { printf 'blocked: QEMU not found: %s\n' "$qemu_bin" >&2; exit 1; }

run_dir=$(mktemp -d "/tmp/dm-qemu.dm-mc02-can-medium.XXXXXX")
guest_elf="$run_dir/can-medium.elf"
trap 'rm -rf -- "$run_dir"' EXIT

arm-none-eabi-gcc -mcpu=cortex-m7 -mthumb -ffreestanding -fno-builtin \
    -fno-stack-protector -nostdlib -nostartfiles -Wl,--gc-sections \
    -Wl,--build-id=none -Wl,-T,"$root_dir/smoke/dm_mc02_can_medium_smoke.ld" \
    -o "$guest_elf" "$root_dir/smoke/dm_mc02_can_medium_smoke.c"

python3 "$script_dir/dm_mc02_test_harness.py" --timeout 20 \
    --socket qmp \
    --python-arg "{qmp}" -- \
    "$qemu_bin" -object can-bus,id=canbus \
    -machine dm-mc02,canbus=canbus -kernel "$guest_elf" -nodefaults \
    -display none -monitor none -serial none -d guest_errors \
    -D /tmp/dm-mc02-can-medium.log \
    -qmp "unix:{qmp},server=on,wait=off" <<'PY'
from dm_mc02_qmp import QmpSession
import re
import sys
import time

sock = QmpSession(sys.argv[1], timeout=2.0)

command = sock.command

def words(command_line):
    text = command("human-monitor-command", {"command-line": command_line}) or ""
    return [int(v, 16) for v in re.findall(r"0x([0-9a-fA-F]{8})", text)]

deadline = time.monotonic() + 3.0
last = []
while time.monotonic() < deadline:
    last = words("xp /18wx 0x20000000")
    if len(last) >= 18 and last[0] == 0x434d4431 and last[17] == 1:
        if last[1:3] != [0x321, 0xa5]:
            raise RuntimeError("FDCAN1->FDCAN2 mismatch: %r" % last[1:3])
        if last[4:6] != [0x220, 0x33]:
            raise RuntimeError("FDCAN2->FDCAN3 mismatch: %r" % last[4:6])
        if last[7:11] != [0x500, 0x11, 0x100, 0x22]:
            raise RuntimeError("standard bus ordering mismatch: %r" % last[7:11])
        if last[12:15] != [0, 0, 0]:
            raise RuntimeError("unexpected CAN error counters: %r" % last[12:15])
        if (last[15] & 3) != 3 or not (last[16] & 1):
            raise RuntimeError("TX completion missing: %r" % last[15:17])
        print("RESULT: FDCAN standard CAN bus smoke passed")
        break
    time.sleep(0.01)
else:
    raise RuntimeError("CAN medium result was not observed: %r" % last)
command("quit")
sock.close()
PY

# With separate physical buses, the same first transmission has no peer.
python3 "$script_dir/dm_mc02_test_harness.py" --timeout 20 \
    --socket qmp --python-arg "{qmp}" -- \
    "$qemu_bin" -object can-bus,id=bus2 -object can-bus,id=bus3 \
    -machine dm-mc02,canbus2=bus2,canbus3=bus3 -kernel "$guest_elf" \
    -nodefaults -display none -monitor none -serial none \
    -qmp "unix:{qmp},server=on,wait=off" <<'PY'
from dm_mc02_qmp import QmpSession
import re
import sys
import time

sock = QmpSession(sys.argv[1], timeout=2.0)

def read_reg(addr):
    reply = sock.command("human-monitor-command", {"command-line": f"xp /1wx {addr:#x}"})
    return int(re.search(r"0x[0-9a-fA-F]{8}", reply)[0], 16)

deadline = time.monotonic() + 2
while not (read_reg(0x4000a040) & 0xff):
    if time.monotonic() >= deadline:
        raise RuntimeError("FDCAN1 did not report the missing ACK")
    time.sleep(0.01)
if (read_reg(0x4000a044) & 7) != 3 or read_reg(0x4000a4a4) & 0x7f:
    raise RuntimeError("Isolated FDCAN buses exchanged a frame or ACK")
sock.command("quit")
sock.close()
print("RESULT: isolated FDCAN buses smoke passed")
PY
