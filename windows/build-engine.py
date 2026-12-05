"""Build the WinDivert helper with V2DPI's TCP window patch (Python 3.14+)."""
from concurrent.futures import ThreadPoolExecutor
from hashlib import sha256, sha512
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parents[1]
BUILD = ROOT / ".build" / "windows"
DOWNLOADS = BUILD / "toolchain-downloads"
MANIFEST = ROOT / "windows" / "build-cygwin.json"
REVISION = "c849e55ef0f1c244206f5a05ff7b1ab41a3824ee"
PATCH = ROOT / "native" / "utunws-wssize-ramp.patch"
HEADER = ROOT / "native" / "wssize_ramp.h"
RAMP_TEST = ROOT / "tests" / "wssize_ramp.c"


def download(url, filename, digest, algorithm):
    path = DOWNLOADS / filename
    if path.exists() and algorithm(path.read_bytes()).hexdigest() == digest:
        return path
    with tempfile.NamedTemporaryFile(dir=DOWNLOADS, delete=False) as tmp:
        partial = Path(tmp.name)
    try:
        subprocess.run(["curl.exe", "-fLsS", "--retry", "2", "--connect-timeout", "15",
                        "--max-time", "180", "-o", partial, url], check=True)
        if algorithm(partial.read_bytes()).hexdigest() != digest:
            raise RuntimeError(f"Invalid checksum for {filename}")
        partial.replace(path)
        return path
    finally:
        partial.unlink(missing_ok=True)


def get_package(spec):
    name = spec["archive"]
    return download("https://mirrors.dotsrc.org/cygwin/" + name, Path(name).name, spec["sha512"], sha512)


def compiler(root):
    # Only unpack the compiler's regular files. The Cygwin runtime mounts
    # /usr/bin and /usr/lib as /bin and /lib relative to its own cygwin1.dll.
    # No machine installation, postinstall scripts or symbolic links are needed.
    packages = json.loads(MANIFEST.read_bytes())
    with ThreadPoolExecutor(6) as pool:
        for archive in pool.map(get_package, packages.values()):
            with tarfile.open(archive, mode="r|*") as tar:
                for member in tar:
                    name = member.name
                    if not member.isfile() or not name.startswith(("usr/bin/", "usr/include/", "usr/lib/")):
                        continue
                    path = root / (name[4:] if name.startswith(("usr/bin/", "usr/lib/")) else name)
                    if not path.resolve().is_relative_to(root):
                        raise ValueError("Invalid toolchain path")
                    path.parent.mkdir(parents=True, exist_ok=True)
                    with path.open("wb") as out:
                        shutil.copyfileobj(tar.extractfile(member), out)
    (root / "tmp").mkdir(exist_ok=True)
    return root / "bin" / "gcc.exe"


def build(stage, output):
    source = download("https://codeload.github.com/bol-van/zapret/zip/" + REVISION,
                      "zapret-" + REVISION + ".zip",
                      "42daecb2bce66ebc4bda14407ac71b1f58281baaf38ab91936709552df1ece15", sha256)
    with ZipFile(source) as archive:
        archive.extractall(stage)
    tree = stage / ("zapret-" + REVISION)
    nfq = tree / "nfq"
    subprocess.run(["git", "apply", "--no-index", "--ignore-space-change",
                    "--directory=" + tree.relative_to(ROOT).as_posix(), PATCH], cwd=ROOT, check=True)
    shutil.copyfile(HEADER, nfq / HEADER.name)
    output.mkdir()
    with tarfile.open(output / "winws-source.tar.gz", "w:gz") as tar:
        tar.add(tree, arcname=tree.name)
    gcc = compiler(stage / "cygwin")
    env = dict(os.environ)
    env["PATH"] = str(gcc.parent) + os.pathsep + env["PATH"]
    test = stage / "ramp-test.exe"
    subprocess.run([gcc, "-std=gnu99", "-fuse-ld=bfd", "-Wall", "-Werror", RAMP_TEST.as_posix(),
                    "-o", test.as_posix()], cwd=stage, env=env, check=True)
    subprocess.run([test], cwd=stage, env=env, check=True)
    # Equivalent to upstream's nfq/Makefile cygwin64 target, with the same
    # x64 manifest, icon, Windows import libraries and statically linked zlib.
    sources = sorted(p.name for p in nfq.glob("*.c")) + sorted("crypto/" + p.name for p in (nfq / "crypto").glob("*.c"))
    def compile_file(source):
        obj = str(Path(source).with_suffix(".o")).replace("\\", "/")
        subprocess.run([gcc, "-std=gnu99", "-Os", "-Wno-address-of-packed-member",
                        "-Iwindows", "-c", source, "-o", obj], env=env, cwd=nfq, check=True)
        return obj

    with ThreadPoolExecutor(min(8, os.cpu_count() or 1)) as pool:
        objects = list(pool.map(compile_file, sources))
    subprocess.run([gcc, "-fuse-ld=bfd", "-static-libgcc", "-s", "-o", "winws.exe", *objects, "-l:libz.a", "-Lwindows/windivert",
                    "-lwlanapi", "-lole32", "-loleaut32", "-lwindivert64",
                    "windows/res/64/winmanifest.o", "windows/res/64/winicon.o"], env=env, cwd=nfq, check=True)
    shutil.copyfile(nfq / "winws.exe", output / "winws.exe")
    shutil.copyfile(gcc.parent / "cygwin1.dll", output / "cygwin1.dll")
    shutil.copyfile(tree / "docs" / "LICENSE.txt", output / "zapret-LICENSE.txt")
    runtime = json.loads(MANIFEST.read_bytes())["cygwin"]["archive"]
    with tarfile.open(DOWNLOADS / Path(runtime).name) as archive:
        for file in ("COPYING", "CYGWIN_LICENSE"):
            (output / ("cygwin-" + file + ".txt")).write_bytes(archive.extractfile("usr/share/doc/Cygwin/" + file).read())


def cache_name():
    fingerprint = sha256()
    for path in (Path(__file__), MANIFEST, HEADER, PATCH, RAMP_TEST):
        fingerprint.update(path.read_bytes())
    return "winws-" + fingerprint.hexdigest() + ".zip"


def main():
    if sys.version_info < (3, 14):
        raise SystemExit("Python 3.14+ is required to unpack the pinned Cygwin packages.")
    if sys.argv[1:] == ["--cache-name"]:
        print(cache_name())
        return
    dest = Path(sys.argv[1])
    DOWNLOADS.mkdir(parents=True, exist_ok=True)
    cache = BUILD / cache_name()
    if not cache.is_file():
        with tempfile.TemporaryDirectory(prefix="winws-build-", dir=BUILD) as tmp:
            stage = Path(tmp)
            result = stage / "result"
            build(stage, result)
            complete = stage / "engine.zip"
            with ZipFile(complete, "w") as packed:
                for file in result.iterdir():
                    packed.write(file, file.name)
            complete.replace(cache)
    with ZipFile(cache) as packed:
        packed.extractall(dest)


if __name__ == "__main__":
    main()
