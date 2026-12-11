"""Create and verify the Windows update delta against the previous released MSI."""
import ctypes
from ctypes import wintypes
from hashlib import file_digest
from pathlib import Path
import sys
import tempfile


class DeltaInput(ctypes.Structure):
    _fields_ = [("start", ctypes.c_void_p), ("size", ctypes.c_size_t), ("editable", wintypes.BOOL)]


def sha256(path):
    with path.open("rb") as stream:
        return file_digest(stream, "sha256").hexdigest()


def build(previous, target, output):
    dll = ctypes.WinDLL("msdelta.dll", use_last_error=True)
    path = wintypes.LPCWSTR
    flags = ctypes.c_int64
    dll.CreateDeltaW.argtypes = [flags, flags, flags, path, path, path, path, DeltaInput,
                                 ctypes.c_void_p, wintypes.UINT, path]
    dll.ApplyDeltaW.argtypes = [flags, path, path, path]
    name = f"V2DPI-windows-from-{sha256(previous)}.delta"
    with tempfile.TemporaryDirectory(dir=output) as temp:
        delta = Path(temp, name)
        rebuilt = Path(temp, "verify.msi")
        # DELTA_FILE_TYPE_RAW and DELTA_FLAG_IGNORE_FILE_SIZE_LIMIT from msdelta.h.
        # The default input limit is smaller than the Windows installer.
        if not dll.CreateDeltaW(1, 0x20000, 0, str(previous), str(target), None, None,
                                DeltaInput(), None, 0, str(delta)):
            raise ctypes.WinError(ctypes.get_last_error())
        if not dll.ApplyDeltaW(0, str(previous), str(delta), str(rebuilt)):
            raise ctypes.WinError(ctypes.get_last_error())
        if sha256(rebuilt) != sha256(target):
            raise ValueError("Reconstructed MSI differs from the release MSI")
        if delta.stat().st_size < target.stat().st_size:
            delta.replace(output / name)
            print(f"{name}: {(output / name).stat().st_size:,} bytes")


if __name__ == "__main__":
    build(*(Path(arg).resolve() for arg in sys.argv[1:]))
