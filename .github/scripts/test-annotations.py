"""Turns a failed `cargo test` log into GitHub error annotations.

Job logs need repository admin rights to download, annotations do not: this
makes failing tests, panics and compile errors readable through the public
check-runs API. Usage: python test-annotations.py <log file>
"""

import re
import sys

LIMIT = 3500  # characters per annotation message
MAX = 9  # GitHub shows at most 10 error annotations per step


def escape(text: str) -> str:
    return text.replace("%", "%25").replace("\r", "").replace("\n", "%0A")


def escape_property(text: str) -> str:
    return escape(text).replace(":", "%3A").replace(",", "%2C")


def main() -> None:
    log = open(sys.argv[1], encoding="utf-8", errors="replace").read()
    log = re.sub(r"\x1b\[[0-9;]*m", "", log)
    # libtest prints each failure's captured output as "---- name stdout ----". The log holds
    # several passes over the same tests: a test that failed in more than one is told once. Tests
    # of two programs can share a name, so the program (its line without the hash, which differs
    # by pass) and the file of the panic count too.
    programs = [
        (m.start(), re.sub(r"-[0-9a-f]{16}(?=(?:\.exe)?\)$)", "", m.group(1)))
        for m in re.finditer(r"^ *((?:Running|Doc-tests) .*?)\r?$", log, re.M)
    ]
    tests = {}
    for m in re.finditer(r"^---- (\S+) stdout ----\n(.*?)(?=^---- |^failures:$)", log, re.M | re.S):
        name, text = m.group(1), m.group(2).strip()
        program = next((p for at, p in reversed(programs) if at < m.start()), "")
        panic = re.search(r"panicked at (.+?):\d+:\d+", text)
        tests.setdefault((name, program, panic and panic.group(1)), (name, text))
    # One pass can fail to compile and another in a test. An error of rustc names its place.
    blocks = []
    for m in re.finditer(r"^(error(?:\[E\d+\])?: .*?)(?=^\s*$)", log, re.M | re.S):
        text = m.group(1).strip()
        if (not tests or re.search(r"^\s*--> ", text, re.M)) and ("compile error", text) not in blocks:
            blocks.append(("compile error", text))
    blocks = blocks[: MAX // 2] + list(tests.values()) if tests else blocks
    if not blocks:
        tail = "\n".join(log.splitlines()[-60:])
        blocks.append(("cargo test failed", tail))
    for title, body in blocks[:MAX]:
        print(f"::error title={escape_property(title)}::{escape(body[:LIMIT])}")
    if len(blocks) > MAX:
        rest = ", ".join(t for t, _ in blocks[MAX:])
        print(f"::error title=more failures::{escape(rest[:LIMIT])}")


main()
