"""Verify the Chinese fixture against Windows ICU with the pinned ICU 67.1 rules.

No downloads or local Rust builds. The installed ICU executes the explicit
rule text, independently of the operating system's own transliteration data.
"""
import ctypes as c
from pathlib import Path
import re

HERE = Path(__file__).resolve().parent
RULES = (HERE.parents[2] / "assets/icu/Hans_Hant.txt").read_text(encoding="utf-8-sig")
ICU = c.CDLL("icu.dll")
INT, PTR, TEXT = c.c_int32, c.c_void_p, c.c_wchar_p
ADDRESS = c.POINTER(INT)
ICU.utrans_openU.argtypes = [TEXT, INT, INT, TEXT, INT, PTR, ADDRESS]
ICU.utrans_openU.restype = PTR
ICU.utrans_transUChars.argtypes = [PTR, TEXT, ADDRESS, INT, INT, ADDRESS, ADDRESS]
ICU.utrans_transUChars.restype = None
ICU.utrans_close.argtypes = [PTR]
ICU.utrans_close.restype = None


def reference(handle, text):
    units = len(text.encode("utf-16-le")) // 2
    capacity = 2 * units + 16
    buf = c.create_unicode_buffer(text, capacity)
    size, limit, status = INT(units), INT(units), INT()
    ICU.utrans_transUChars(
        handle, buf, c.byref(size), capacity, 0, c.byref(limit), c.byref(status)
    )
    if status.value > 0:
        raise RuntimeError(f"ICU transliteration failed ({status.value})")
    return buf.value


def literals(reverse):
    for raw in RULES.splitlines():
        rule = raw.partition("#")[0].strip()
        if not rule or any(marker in rule for marker in "={}"):
            continue
        left, arrow, right = re.split("(↔|→|←)", rule.rstrip(";"))
        if reverse and arrow != "→":
            yield right, left
        elif not reverse and arrow != "←":
            yield left, right


def main():
    data = (HERE / "icu67-chinese.tsv").read_text(encoding="utf-8")
    samples = [row.split("\t") for row in data.splitlines()]
    for direction, count in (("s2t", 3596), ("t2s", 3952)):
        reverse = direction == "t2s"
        status = INT()
        handle = ICU.utrans_openU(
            "Aegisub-ICU67", -1, reverse, RULES, -1, None, c.byref(status)
        )
        if not handle or status.value > 0:
            raise RuntimeError(f"Cannot open ICU transform ({status.value})")
        try:
            cases = list(literals(reverse))
            mixed = [(x, y) for tag, x, y in samples if tag == direction]
            if len(cases) != count or len(mixed) != 40:
                raise ValueError("Unexpected number of ICU test cases")
            for source, expected in cases + mixed:
                actual = reference(handle, source)
                if actual != expected:
                    raise ValueError((direction, source, expected, actual))
            print(f"{direction}: {count} literal rules + {len(mixed)} mixed examples")
        finally:
            ICU.utrans_close(handle)


if __name__ == "__main__":
    main()
