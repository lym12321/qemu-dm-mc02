#!/usr/bin/env python3
"""Stage the Rust firmware CLI, native QEMU, licenses and corresponding sources."""

import argparse
import configparser
import hashlib
import importlib.util
import json
from pathlib import Path
import shutil
import subprocess
import tarfile


ROOT = Path(__file__).resolve().parents[1]
NATIVE = ROOT / "qemu/upstream"


def command(*arguments, cwd=None):
    return subprocess.check_output(arguments, cwd=cwd, text=True, encoding="utf-8").strip()


def digest(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def validate_build_identity(path, root_commit, native_commit, binary, sim, profile):
    try:
        identity = json.loads(path.read_text(encoding="utf-8"))
    except (AttributeError, OSError, json.JSONDecodeError) as error:
        raise ValueError(f"release build identity is unreadable: {path}") from error
    if (not isinstance(identity, dict) or
            identity.get("schema") != "dm-mc02/release-build/1" or
            identity.get("root_commit") != root_commit or
            identity.get("native_commit") != native_commit or
            identity.get("profile") != profile):
        raise ValueError("release build identity does not match the source or package profile")
    if (identity.get("qemu") != {"file": binary.name, "sha256": digest(binary)} or
            identity.get("sim") != {"file": sim.name, "sha256": digest(sim)}):
        raise ValueError("release build identity does not match the QEMU and sim binaries")
    build_dir = binary.parent
    meson_cmdline = build_dir / "meson-private/cmd_line.txt"
    if (not meson_cmdline.is_file() or
            identity.get("qemu_build_config_sha256") != digest(meson_cmdline)):
        raise ValueError("release build identity does not match the QEMU configuration")
    toolchain = build_dir / ".dm-toolchain"
    if identity.get("qemu_toolchain_sha256") != (digest(toolchain) if toolchain.is_file() else None):
        raise ValueError("release build identity does not match the QEMU toolchain")
    return identity


def source_identities(development=False):
    root_commit = command("git", "rev-parse", "HEAD", cwd=ROOT)
    native_commit = command("git", "rev-parse", "HEAD", cwd=NATIVE)
    gitlink = command("git", "ls-tree", root_commit, "qemu/upstream", cwd=ROOT)
    lock = dict(line.split("=", 1) for line in (ROOT / "qemu.lock").read_text().splitlines()
                if line and not line.startswith("#"))
    if (not gitlink.startswith(f"160000 commit {native_commit}\t") or
            lock.get("fork_commit") != native_commit):
        raise ValueError("native HEAD, root gitlink and qemu.lock must agree")
    # ROM submodule checkouts are not part of the board binary or source archive.
    if not development:
        subprocess.run(["git", "diff", "--quiet", "--ignore-submodules=all", "HEAD"],
                       cwd=ROOT, check=True)
        untracked = command("git", "ls-files", "--others", "--exclude-standard", cwd=ROOT)
        if untracked:
            raise ValueError("release source tree contains untracked files; use an explicit development snapshot")
        subprocess.run(["git", "diff", "--quiet", "--ignore-submodules=all", "HEAD"],
                       cwd=NATIVE, check=True)
    return root_commit, native_commit


def archive_worktree(commit, directory, *, repository=None, name="dm-mc02-qemu"):
    """Explicit development evidence; never describe uncommitted bytes as HEAD."""
    repository = ROOT if repository is None else repository
    names = subprocess.check_output(
        ["git", "ls-files", "--cached", "--others", "--exclude-standard", "-z"], cwd=repository
    ).decode().split("\0")
    prefix = f"{name}-development-{commit}"
    archive = directory / f"{prefix}.tar.gz"
    files = {}
    with tarfile.open(archive, "w:gz", dereference=False) as output:
        for filename in sorted(set(names)):
            path = repository / filename
            if not filename or (not path.is_file() and not path.is_symlink()):
                continue
            output.add(path, arcname=f"{prefix}/{filename}", recursive=False)
            files[filename] = {"symlink": str(path.readlink())} if path.is_symlink() else digest(path)
    manifest_name = "development-worktree.json" if name == "dm-mc02-qemu" else f"{name}-development-worktree.json"
    manifest = directory / manifest_name
    manifest.write_text(json.dumps({"head": commit, "files": files}, indent=2) + "\n")
    return {"path": f"sources/{archive.name}", "head": commit,
            "uncommitted": True, "sha256": digest(archive),
            "manifest": f"sources/{manifest.name}", "manifest_sha256": digest(manifest)}


def archive_source(repository, commit, name, directory):
    path = directory / f"{name}-{commit}.tar.gz"
    subprocess.run(["git", "archive", "--format=tar.gz", f"--prefix={name}-{commit}/",
                    "--output", str(path), commit], cwd=repository, check=True)
    return {"path": f"sources/{path.name}", "commit": commit, "sha256": digest(path)}


def archive_subproject(name, sources, licenses):
    wrap = configparser.ConfigParser()
    wrap.read(NATIVE / "subprojects" / f"{name}.wrap", encoding="utf-8")
    identity = wrap["wrap-git"]
    repository = NATIVE / "subprojects" / name
    revision = identity["revision"]
    if command("git", "rev-parse", "HEAD", cwd=repository) != revision:
        raise ValueError(f"{name} HEAD must match its pinned wrap revision")
    subprocess.run(["git", "diff", "--quiet", "--ignore-submodules=all", "HEAD"],
                   cwd=repository, check=True)
    result = archive_source(repository, revision, name, sources)
    result.update(url=identity["url"], restore_path=f"qemu/upstream/subprojects/{name}")
    license_names = {
        "dtc": ("BSD-2-Clause", "GPL", "README.license"),
        "keycodemapdb": ("LICENSE.GPL2", "LICENSE.BSD"),
    }
    destination = licenses / name
    destination.mkdir()
    for filename in license_names[name]:
        shutil.copy2(repository / filename, destination / filename)
    return result


def windows_dependencies(binary, dll_directory):
    # The pinned upstream installer owns PE dependency traversal; share it rather
    # than maintaining a second objdump parser here.
    spec = importlib.util.spec_from_file_location("qemu_nsis", NATIVE / "scripts/nsis.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    dependencies = module.find_deps(str(binary), str(dll_directory), set())
    return sorted({Path(path) for path in dependencies if Path(path) != binary},
                  key=lambda path: path.name.lower())


def msys2_license(owner, destination):
    listing = command("pacman", "-Ql", owner)
    directory = destination / "licenses/msys2" / owner
    directory.mkdir(parents=True)
    copied = []
    for line in listing.splitlines():
        _, path = line.split(" ", 1)
        if "/share/licenses/" not in path or path.endswith("/"):
            continue
        source = Path(command("cygpath", "-w", path))
        relative = path.split("/share/licenses/", 1)[1]
        target = directory / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(source, target)
        copied.append(str(target.relative_to(destination)).replace("\\", "/"))
    if not copied:
        raise ValueError(f"MSYS2 package has no installed license files: {owner}")
    information = command("pacman", "-Qi", owner)
    (directory / "PACKAGE.txt").write_text(information + "\n", encoding="utf-8")
    return {"package": command("pacman", "-Q", owner), "licenses": copied,
            "package_url": f"https://packages.msys2.org/package/{owner}"}


def rust_provenance(sim, sources, licenses, features=()):
    """Use Cargo's own vendoring format, including upstream license files."""
    options = ("--features", ",".join(f"sim-host/{feature}" for feature in features)) if features else ()
    metadata = json.loads(command("cargo", "metadata", "--locked", "--format-version=1",
                                  *options, cwd=ROOT))
    (sources / "rust-crates").mkdir()
    vendor_config = command("cargo", "vendor", "--locked", "--versioned-dirs",
                            "--respect-source-config",
                            "--manifest-path", str(ROOT / "Cargo.toml"), "rust-crates",
                            cwd=sources)
    (sources / "cargo-config.toml").write_text(vendor_config + "\n", encoding="utf-8")
    shutil.copy2(ROOT / "Cargo.lock", sources / "Cargo.lock")
    dependencies = [{key: package[key] for key in
                     ("name", "version", "license", "license_file", "repository", "source")}
                    for package in metadata["packages"] if package["source"] is not None]

    # rustc ships the notices for the statically linked standard library even
    # when the optional rust-docs component is absent.
    sysroot = Path(command("rustc", "--print", "sysroot"))
    rust_docs = sysroot / "share/doc/rust"
    rust_licenses = licenses / "rust"
    rust_licenses.mkdir()
    shutil.copy2(rust_docs / "COPYRIGHT-library.html", rust_licenses / "COPYRIGHT-library.html")
    shutil.copytree(rust_docs / "licenses", rust_licenses / "licenses")
    return {
        "file": sim.name,
        "sha256": digest(sim),
        "scope": "firmware terminal and reset-paused GDB listener",
        "features": list(features),
        "rustc": command("rustc", "--version", "--verbose"),
        "cargo": command("cargo", "--version"),
        "cargo_lock_sha256": digest(ROOT / "Cargo.lock"),
        "licenses": "licenses/rust",
        "source_dependencies": dependencies,
        "vendored_sources": "sources/rust-crates",
        "vendor_restore_path": "rust-crates",
        "vendor_config": "sources/cargo-config.toml",
        "vendor_config_restore_path": ".cargo/config.toml",
    }


def package(binary, sim, output, dll_directory=None, *, development=False, linux_full=None,
            lab=False, windows_lab=False, build_identity=None):
    binary = binary.resolve(strict=True)
    sim = sim.resolve(strict=True)
    if not binary.is_file():
        raise ValueError(f"QEMU must be a regular file: {binary}")
    if not sim.is_file():
        raise ValueError(f"sim must be a regular file: {sim}")
    windows = binary.suffix.lower() == ".exe"
    if windows_lab and not windows:
        raise ValueError("Windows Lab requires Windows binaries")
    lab = lab or windows_lab
    if windows != (sim.suffix.lower() == ".exe"):
        raise ValueError("sim and QEMU must target the same platform")
    if windows and dll_directory is None:
        raise ValueError("Windows QEMU requires --dll-dir for its runtime dependencies")
    if dll_directory is not None:
        dll_directory = dll_directory.resolve(strict=True)
        if not dll_directory.is_dir():
            raise ValueError("--dll-dir must be a directory")
    if windows and linux_full:
        raise ValueError("the full native runtime profile is Linux only")
    root_commit, native_commit = source_identities(development)
    profile = "linux-full" if linux_full else ("windows-lab" if windows else "linux-lab") if lab else "firmware"
    build_identity_data = None
    if build_identity is not None:
        build_identity_data = validate_build_identity(
            build_identity, root_commit, native_commit, binary, sim, profile)
    output = output.absolute()
    output.mkdir(parents=True)
    (output / "bin").mkdir()
    shutil.copy2(binary, output / "bin" / binary.name)
    launcher = output / ("sim.exe" if windows else "sim")
    shutil.copy2(sim, launcher)
    (output / "docs").mkdir()
    shutil.copy2(ROOT / "README.md", output / "README.md")
    shutil.copy2(ROOT / "docs/USAGE.md", output / "docs/USAGE.md")
    shutil.copy2(ROOT / "qemu.lock", output / "qemu.lock")
    licenses = output / "licenses"
    licenses.mkdir()
    for name in ("COPYING", "COPYING.LIB"):
        shutil.copy2(NATIVE / name, licenses / name)
    root_license = ROOT / "LICENSE"
    if root_license.is_file():
        shutil.copy2(root_license, licenses / "LICENSE")
    shutil.copy2(ROOT / "crates/sim-host/src/native_process/LICENSE-process-wrap.txt",
                 licenses / "LICENSE-process-wrap.txt")
    shutil.copy2(NATIVE / "LICENSES/renode-dwc2-MIT.txt", licenses / "renode-dwc2-MIT.txt")

    dlls, owners = [], {}
    if dll_directory is not None:
        for dependency in windows_dependencies(binary, dll_directory):
            unix_path = command("cygpath", "-u", str(dependency))
            owner = command("pacman", "-Qoq", unix_path)
            if owner not in owners:
                owners[owner] = msys2_license(owner, output)
            shutil.copy2(dependency, output / "bin" / dependency.name)
            dlls.append({"file": f"bin/{dependency.name}", "sha256": digest(dependency),
                         "package": owner})

    sources = output / "sources"
    sources.mkdir()
    source_archives = [archive_worktree(root_commit, sources) if development else
                       archive_source(ROOT, root_commit, "dm-mc02-qemu", sources),
                       archive_worktree(native_commit, sources, repository=NATIVE, name="qemu")
                       if development else archive_source(NATIVE, native_commit, "qemu", sources)]
    # libfdt is linked statically; generated keycode tables are linked into QEMU.
    # Berkeley softfloat/testfloat subprojects are only used by unpublished tests.
    source_archives.extend(archive_subproject(name, sources, licenses)
                           for name in ("dtc", "keycodemapdb"))
    provenance = {
        "schema": 1,
        "root_commit": root_commit,
        "native_commit": native_commit,
        "build_identity": build_identity_data,
        "build_identity_sha256": digest(build_identity) if build_identity_data else None,
        "qemu": {"file": f"bin/{binary.name}", "sha256": digest(binary)},
        "qemu_lock_sha256": digest(ROOT / "qemu.lock"),
        "root_license": "licenses/LICENSE" if root_license.is_file() else None,
        "dlls": dlls,
        "msys2_packages": owners,
        "sources": source_archives,
        "source_submodules": "Git archives omit submodule checkouts, including ROM repositories.",
        "rust": rust_provenance(launcher, sources, licenses,
                                ["linux-runtime"] if linux_full else
                                ["windows-lab"] if lab else []),
        "development_worktree": development,
    }
    if lab or linux_full:
        shutil.copy2(ROOT / "crates/sim-host/src/usbip/LICENSE-usbip", licenses / "LICENSE-usbip")
        provenance["usbip_codec"] = {
            "upstream": "https://github.com/jiegec/usbip", "version": "0.9.0",
            "commit": "5561aa4abf372f5d3eb05c65b1474a9489b735f8",
            "license": "MIT", "notice": "licenses/LICENSE-usbip",
            "scope": "wire serialization and metadata; guest firmware owns USB classes",
        }
        material = ROOT / "third_party/material/mdui"
        notices = licenses / "mdui"
        notices.mkdir()
        for name in ("LICENSE", "THIRD-PARTY-NOTICES.txt", "PROVENANCE.json"):
            shutil.copy2(material / name, notices / name)
        identity = json.loads((material / "PROVENANCE.json").read_text(encoding="utf-8"))
        provenance["web_ui"] = {
            **{key: identity[key] for key in ("name", "version", "upstream", "commit")},
            "licenses": "licenses/mdui",
            "provenance": "licenses/mdui/PROVENANCE.json",
            "vendored_sources": "third_party/material/mdui",
        }
        terminal = ROOT / "third_party/xterm"
        notices = licenses / "xterm"
        notices.mkdir()
        for name in ("LICENSE", "LICENSE-addon-fit", "PROVENANCE.json"):
            shutil.copy2(terminal / name, notices / name)
        provenance["web_terminal"] = {
            **json.loads((terminal / "PROVENANCE.json").read_text(encoding="utf-8")),
            "licenses": "licenses/xterm", "vendored_sources": "third_party/xterm",
        }
    if lab:
        provenance["rust"]["scope"] = (
            f"native {'Windows' if windows else 'Linux'} interactive/Web Lab, USB/IP and ARM GDB debugging")
    if linux_full:
        import linux_runtime
        provenance["linux_runtime"] = linux_runtime.collect(output, **linux_full)
        provenance["rust"].update(
            scope="complete Linux native runtime", features=["linux-runtime"],
            sha256=digest(launcher), unpatched_sha256=digest(sim))
        provenance["qemu"].update(unpatched_sha256=digest(binary),
                                  sha256=digest(output / "bin" / binary.name))
    (output / "provenance.json").write_text(
        json.dumps(provenance, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    return output


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--qemu", required=True, type=Path, help="built native QEMU executable")
    parser.add_argument("--sim", required=True, type=Path,
                        help="Rust CLI built with cargo build --release --locked -p sim-host")
    parser.add_argument("--output", required=True, type=Path, help="new release directory")
    parser.add_argument("--dll-dir", type=Path, help="MSYS2 MinGW bin directory, for Windows")
    parser.add_argument("--linux-full", action="store_true", help="bundle the complete Linux native runtime")
    parser.add_argument("--lab", "--windows-lab", dest="lab", action="store_true",
                        help="record the native interactive/Web Lab feature profile")
    parser.add_argument("--gazebo-prefix", type=Path, default=ROOT / "build/rust-gazebo-native/install")
    parser.add_argument("--ros-prefix", type=Path, default=Path("/opt/ros/jazzy"))
    parser.add_argument("--mujoco-prefix", type=Path, default=Path("/opt/mujoco-3.12.0"))
    parser.add_argument("--development-worktree", action="store_true",
                        help="archive the current root and QEMU sources and mark the result as development")
    parser.add_argument("--build-identity", type=Path,
                        help="identity written after the matching native builds")
    arguments = parser.parse_args()
    if arguments.build_identity is None and not arguments.development_worktree:
        parser.error("--build-identity is required for release packages")
    full = dict(gazebo_prefix=arguments.gazebo_prefix, ros_prefix=arguments.ros_prefix,
                mujoco_prefix=arguments.mujoco_prefix) if arguments.linux_full else None
    destination = package(arguments.qemu, arguments.sim, arguments.output, arguments.dll_dir,
                          development=arguments.development_worktree, linux_full=full,
                          lab=arguments.lab, build_identity=arguments.build_identity)
    print(f"Release staged: {destination}")


if __name__ == "__main__":
    main()
