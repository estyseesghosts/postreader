#!/usr/bin/env python3
"""Compile C sources for x86_64-pc-windows-gnu with Zig's clang driver.

The host's only C compiler is an MSYS2 gcc that targets the Cygwin ABI. SQLite
compiled with it produces objects the MinGW linker cannot resolve, so this
wrapper translates the target spelling cc-rs passes (`pc-windows-gnu`) into the
one Zig understands (`windows-gnu`).

Use it only on such a host:

    CC_x86_64_pc_windows_gnu="python scripts/zig-cc.py"
"""

import subprocess
import sys

STRIPPED = "--target=x86_64-pc-windows-gnu"


def main() -> int:
    arguments = [argument for argument in sys.argv[1:] if argument != STRIPPED]
    command = ["zig", "cc", "-target", "x86_64-windows-gnu", *arguments]
    return subprocess.call(command)


if __name__ == "__main__":
    raise SystemExit(main())
