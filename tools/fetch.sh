#!/usr/bin/env bash
# Puts QEMU 9.2.4 into ~/.cache/escapement, or $CACHE, where fuzz.py looks for it. For Linux on x86-64; needs no root.
# It is the same place that escapement uses, so that one download is enough for both.
set -euo pipefail

cache=${CACHE:-$HOME/.cache/escapement}
archive=xpack-qemu-riscv-9.2.4-1-linux-x64.tar.gz
file=$cache/dl/$archive

if [ ! -x "$cache/qemu/bin/qemu-system-riscv32" ]; then
    mkdir -p "$cache/dl" "$cache/qemu"
    if [ ! -e "$file" ]; then
        curl --fail --location --silent --show-error --retry 3 --output "$file.part" \
            "https://github.com/xpack-dev-tools/qemu-riscv-xpack/releases/download/v9.2.4-1/$archive"
        mv "$file.part" "$file"
    fi
    echo "7cd69277dcf32bb024351ea225d549577713302cc5141444bad12836d5967b8c  $file" | sha256sum --check --quiet
    tar -xzf "$file" -C "$cache/qemu" --strip-components=1
fi
"$cache/qemu/bin/qemu-system-riscv32" --version | head -n 1
