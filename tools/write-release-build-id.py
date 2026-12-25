#!/usr/bin/env python3
"""Record the exact native executables and QEMU configuration staged for release."""

import argparse
import hashlib
import json
from pathlib import Path
import subprocess


ROOT = Path(__file__).resolve().parents[1]


def digest(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def command(*arguments, cwd):
    return subprocess.check_output(arguments, cwd=cwd, text=True).strip()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--qemu", required=True, type=Path)
    parser.add_argument("--sim", required=True, type=Path)
    parser.add_argument("--qemu-build-dir", required=True, type=Path)
    parser.add_argument("--profile", required=True,
                        choices=("firmware", "linux-lab", "windows-lab", "linux-full"))
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()

    qemu = args.qemu.resolve(strict=True)
    sim = args.sim.resolve(strict=True)
    build_dir = args.qemu_build_dir.resolve(strict=True)
    meson_cmdline = build_dir / "meson-private/cmd_line.txt"
    if not meson_cmdline.is_file():
        parser.error(f"QEMU build configuration is missing: {meson_cmdline}")
    if build_dir != qemu.parent:
        parser.error("QEMU must be the executable produced in --qemu-build-dir")
    if not sim.is_file() or not qemu.is_file():
        parser.error("release executables must be regular files")
    output = args.output.absolute()
    if output.exists():
        parser.error(f"refusing to replace existing build identity: {output}")
    root_commit = command("git", "rev-parse", "HEAD", cwd=ROOT)
    native_commit = command("git", "rev-parse", "HEAD", cwd=ROOT / "qemu/upstream")
    if (command("git", "status", "--porcelain", "--untracked-files=all", cwd=ROOT) or
            command("git", "status", "--porcelain", "--untracked-files=all",
                    cwd=ROOT / "qemu/upstream")):
        parser.error("release source trees must be clean when build identity is recorded")
    manifest = {
        "schema": "dm-mc02/release-build/1",
        "root_commit": root_commit,
        "native_commit": native_commit,
        "profile": args.profile,
        "qemu": {"file": qemu.name, "sha256": digest(qemu)},
        "sim": {"file": sim.name, "sha256": digest(sim)},
        "qemu_build_config_sha256": digest(meson_cmdline),
    }
    toolchain = build_dir / ".dm-toolchain"
    if toolchain.is_file():
        manifest["qemu_toolchain_sha256"] = digest(toolchain)
    output.parent.mkdir(parents=True, exist_ok=True)
    with output.open("x", encoding="utf-8") as stream:
        json.dump(manifest, stream, indent=2)
        stream.write("\n")


if __name__ == "__main__":
    main()
