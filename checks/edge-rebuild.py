"""Compare a verified, unpacked Worker with an independent Rust build.

No code in either tree is loaded. This is not a signature check or a Wasm
validator. Compare the complete binaries, allowing only crate disambiguators
inside the optional WebAssembly name section to differ.
"""
from hashlib import sha256
from pathlib import Path
import re
import sys

MAGIC = b"\0asm\1\0\0\0"
TAGS = re.compile(rb"\b(devkey_edge|devkey_gateway)\[([a-f0-9]{16})\]")
LIMIT = 4 * 1024 * 1024


def number(data, pos):
    value = 0
    for shift in range(0, 35, 7):
        if pos >= len(data):
            raise ValueError("truncated section length")
        b = data[pos]
        pos += 1
        value |= (b & 127) << shift
        if b < 128 and value < 2**32:
            return value, pos
    raise ValueError("invalid section length")


def sections(data):
    if not data.startswith(MAGIC):
        raise ValueError("unexpected WebAssembly header")
    pos = len(MAGIC)
    found = set()
    while pos < len(data):
        start = pos
        kind = data[pos]
        length, pos = number(data, pos + 1)
        end = pos + length
        if end > len(data):
            raise ValueError("truncated WebAssembly section")
        key = kind
        if kind == 0:
            size, offset = number(data, pos)
            if offset + size > end:
                raise ValueError("truncated custom section name")
            key = data[offset:offset + size]
        if key in found:
            raise ValueError("unexpected duplicate section")
        found.add(key)
        yield key, data[start:end]
        pos = end
    if not {10, 11}.issubset(found):
        raise ValueError("missing Worker code or data")


def compare(first, second):
    changed = 0
    ids = {}
    for (kind, left), (other, right) in zip(sections(first), sections(second), strict=True):
        if kind != other:
            raise ValueError("different section order")
        if left == right:
            continue
        if kind != b"name":
            raise ValueError("different bytes outside the name section")
        cursor = 0
        for a, b in zip(TAGS.finditer(left), TAGS.finditer(right), strict=True):
            if a.start() != b.start() or a[1] != b[1] or left[cursor:a.start()] != right[cursor:b.start()]:
                raise ValueError("different name section structure")
            pair = a[2], b[2]
            if ids.setdefault(a[1], pair) != pair:
                raise ValueError("inconsistent crate identifiers")
            changed += a[2] != b[2]
            cursor = a.end()
        if left[cursor:] != right[cursor:]:
            raise ValueError("unexpected name section changes")
    return changed


def check(first, second):
    def read(folder, filename):
        p = Path(folder) / "build" / filename
        if p.is_symlink() or not p.is_file() or not 0 < p.stat().st_size <= LIMIT:
            raise ValueError("missing or invalid Worker file")
        return p.read_bytes()

    for filename in ("index.js", "package.json"):
        if read(first, filename) != read(second, filename):
            raise ValueError("different " + filename)
    a, b = (read(folder, "index_bg.wasm") for folder in (first, second))
    print("First Wasm SHA-256", sha256(a).hexdigest())
    print("Second Wasm SHA-256", sha256(b).hexdigest())
    if a != b:
        left, right = dict(sections(a)), dict(sections(b))
        changes = [k for k in left.keys() | right.keys() if left.get(k) != right.get(k)]
        codes = sorted(k for k in changes if isinstance(k, int))
        print("Different standard section IDs", codes)
        print("Different custom section count", len(changes) - len(codes))
    count = compare(a, b)
    if count:
        print(f"Different Wasm digests. Only {count} crate tags differ inside the name section.")
    else:
        print("All three build files are byte-identical.")


def self_test():
    def module(tag, code=b"x", text=b"test"):
        name = b"\x04name" + text + b" devkey_edge[" + tag * 16 + b"]"
        return MAGIC + b"\x0a\x01" + code + b"\x0b\x01y\0" + bytes([len(name)]) + name

    a = module(b"a")
    if compare(a, a) or compare(a, module(b"1")) != 1:
        raise ValueError("comparison error")
    for bad in (module(b"1", b"z"), module(b"g"), module(b"1", text=b"temp"),
                a[:-1], a + b"\0\x05\x04name", a + b"\0\x80", a + b"\x01\0",
                a.replace(b"\x0b\x01y", b"\x0b\x01z"), b"", MAGIC):
        try:
            compare(a, bad)
        except ValueError:
            continue
        raise ValueError("accepted changed or truncated test input")
    print("Verified exact and tag-only matches plus ten refusals.")


if __name__ == "__main__":
    try:
        if sys.argv[1:] == ["--self-test"]:
            self_test()
        elif len(sys.argv) == 3:
            check(*sys.argv[1:])
        else:
            sys.exit("usage: python3 -I checks/edge-rebuild.py UNPACKED REBUILT")
    except (OSError, ValueError) as error:
        sys.exit(str(error))
