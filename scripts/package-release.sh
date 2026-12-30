#!/usr/bin/env bash
# Package the release archives and SHA256SUMS from the CI build artifacts.
#
# Usage: bash scripts/package-release.sh ARTIFACTS_DIR OUT_DIR
#
# ARTIFACTS_DIR is what `gh run download RUN_ID -D ARTIFACTS_DIR -p 'api-response-profiler-*'`
# writes for a CI run (one subdirectory per artifact):
#
#   api-response-profiler-linux-x64/api-response-profiler
#   api-response-profiler-macos-arm64/api-response-profiler
#   api-response-profiler-windows-x64/api-response-profiler.exe
#   api-response-profiler-third-party-licenses/THIRD-PARTY-LICENSES.html
#
# LICENSE and README.md come from this checkout, and the version from its Cargo.toml,
# so run the script from a checkout of the commit that CI built.
#
# OUT_DIR must be empty or not exist. The script writes
#
#   api-response-profiler-VERSION-linux-x64.tar.gz
#   api-response-profiler-VERSION-macos-arm64.tar.gz
#   api-response-profiler-VERSION-windows-x64.zip
#   SHA256SUMS
#
# SKIP_PLATFORMS, a space-separated list such as "macos-arm64", leaves archives out. It is for CI
# while a runner is not available. Without it, a missing binary is an error, as a release needs.
#
# Each archive holds api-response-profiler-VERSION/ with the binary, LICENSE, README.md and
# THIRD-PARTY-LICENSES.html. The archives are reproducible: entries are sorted, timestamps
# fixed (1970-01-01 in tar, 1980-01-01 in zip), owner and group 0, modes 0755 for the binary
# and 0644 otherwise, whatever the file system reports. Runs in Linux and Git Bash; needs
# Python 3.8+ (the archive and checksum code) and sha256sum (the final check).
set -euo pipefail

if [ "$#" -ne 2 ]; then
    echo "usage: bash scripts/package-release.sh ARTIFACTS_DIR OUT_DIR" >&2
    exit 2
fi
artifacts=$1
out=$2
root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)

version=$(sed -n 's/^version = "\([^"]*\)"$/\1/p' "$root/Cargo.toml" | head -n 1)
if [ -z "$version" ]; then
    echo "error: no package version found in $root/Cargo.toml" >&2
    exit 1
fi

python=
for candidate in python3 python; do
    if "$candidate" -c 'import sys; sys.exit(sys.version_info < (3, 8))' >/dev/null 2>&1; then
        python=$candidate
        break
    fi
done
if [ -z "$python" ]; then
    echo "error: Python 3.8 or newer is required" >&2
    exit 1
fi

"$python" -I - "$root" "$artifacts" "$out" "$version" <<'PY'
import gzip
import hashlib
import io
import os
import struct
import sys
import tarfile
import zipfile

root, artifacts, out, version = sys.argv[1:5]
NAME = "api-response-profiler"
PREFIX = f"{NAME}-{version}"
NOTICES = "THIRD-PARTY-LICENSES.html"
TAR_MTIME = 0  # 1970-01-01T00:00:00Z
ZIP_DATE = (1980, 1, 1, 0, 0, 0)  # earliest date a zip entry can hold


def fail(message):
    sys.exit(f"error: {message}")


def read(path):
    try:
        with open(path, "rb") as f:
            return f.read()
    except OSError as e:
        fail(f"cannot read {path}: {e.strerror}")


def is_elf_x86_64(data):
    return data[:4] == b"\x7fELF" and data[4] == 2 and struct.unpack_from("<H", data, 18)[0] == 0x3E


def is_macho_arm64(data):
    return data[:4] == b"\xcf\xfa\xed\xfe" and struct.unpack_from("<I", data, 4)[0] == 0x0100000C


def is_pe_x64(data):
    if data[:2] != b"MZ" or len(data) < 0x40:
        return False
    pe = struct.unpack_from("<I", data, 0x3C)[0]
    return data[pe:pe + 4] == b"PE\0\0" and struct.unpack_from("<H", data, pe + 4)[0] == 0x8664


PLATFORMS = [
    # (asset suffix, binary name, format check, archive type)
    ("linux-x64", NAME, is_elf_x86_64, "tar.gz"),
    ("macos-arm64", NAME, is_macho_arm64, "tar.gz"),
    ("windows-x64", NAME + ".exe", is_pe_x64, "zip"),
]

skipped = os.environ.get("SKIP_PLATFORMS", "").split()
for suffix in skipped:
    if suffix not in [p[0] for p in PLATFORMS]:
        fail(f"SKIP_PLATFORMS has an unknown platform: {suffix}")
    print(f"skipped: {suffix}")
PLATFORMS = [p for p in PLATFORMS if p[0] not in skipped]
if not PLATFORMS:
    fail("SKIP_PLATFORMS leaves nothing to package")


def text_file(path):
    data = read(path)
    if b"\r\n" in data:
        fail(f"{path} has CRLF line endings; check out the repository with LF line endings")
    return data


license_text = text_file(os.path.join(root, "LICENSE"))
readme = text_file(os.path.join(root, "README.md"))
notices = text_file(os.path.join(artifacts, f"{NAME}-third-party-licenses", NOTICES))
# Text that only the aws-lc-sys LICENSE file contains (see about.toml).
for marker in (b"<pre>AWS Libcrypto (AWS-LC)", b"Eric Young (eay@cryptsoft.com)", b"Stephan Mueller"):
    if marker not in notices:
        fail(f"{NOTICES} does not contain {marker.decode()!r}; regenerate it with about.toml")


def write_tar_gz(path, entries):
    raw = io.BytesIO()
    with tarfile.open(fileobj=raw, mode="w", format=tarfile.USTAR_FORMAT) as tar:
        for arcname, data, mode in entries:
            info = tarfile.TarInfo(arcname)
            info.size = len(data)
            info.mode = mode
            info.mtime = TAR_MTIME
            info.uid = info.gid = 0
            info.uname = info.gname = ""
            tar.addfile(info, io.BytesIO(data))
    with open(path, "wb") as f:
        with gzip.GzipFile(filename="", mode="wb", fileobj=f, compresslevel=9, mtime=0) as gz:
            gz.write(raw.getvalue())


def write_zip(path, entries):
    with zipfile.ZipFile(path, "w") as zf:
        for arcname, data, mode in entries:
            info = zipfile.ZipInfo(arcname, date_time=ZIP_DATE)
            info.create_system = 3  # Unix, so external_attr carries the file mode
            info.external_attr = (0o100000 | mode) << 16
            info.compress_type = zipfile.ZIP_DEFLATED
            zf.writestr(info, data, compresslevel=9)


if os.path.isdir(out) and os.listdir(out):
    fail(f"{out} is not empty")
os.makedirs(out, exist_ok=True)

written = []
for suffix, binary_name, check, kind in PLATFORMS:
    binary_path = os.path.join(artifacts, f"{NAME}-{suffix}", binary_name)
    binary = read(binary_path)
    if not check(binary):
        fail(f"{binary_path} is not a {suffix} executable")
    entries = sorted([
        (f"{PREFIX}/{binary_name}", binary, 0o755),
        (f"{PREFIX}/LICENSE", license_text, 0o644),
        (f"{PREFIX}/README.md", readme, 0o644),
        (f"{PREFIX}/{NOTICES}", notices, 0o644),
    ])
    archive = f"{PREFIX}-{suffix}.{kind}"
    (write_zip if kind == "zip" else write_tar_gz)(os.path.join(out, archive), entries)
    written.append(archive)
    print(f"{archive}:")
    for arcname, data, mode in entries:
        print(f"  {mode:o} {len(data):>10} {arcname}")

lines = []
for archive in sorted(written):
    digest = hashlib.sha256(read(os.path.join(out, archive))).hexdigest()
    lines.append(f"{digest}  {archive}\n")
with open(os.path.join(out, "SHA256SUMS"), "w", encoding="ascii", newline="\n") as f:
    f.writelines(lines)
print("SHA256SUMS:")
print("".join(lines), end="")
PY

cd "$out"
sha256sum --check --strict SHA256SUMS
