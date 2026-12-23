"""Tests of test-annotations.py over made-up `cargo test` logs.

    python3 -I -B -m unittest discover -s .github/scripts -p 'test_test_annotations.py'
"""

import os
import subprocess
import sys
import tempfile
import unittest

SCRIPT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "test-annotations.py")


def program(source: str, digest: str, *failures: str) -> str:
    stem = os.path.splitext(os.path.basename(source))[0]
    return (
        f"\x1b[1m\x1b[92m     Running\x1b[0m {source} (target/debug/deps/{stem}-{digest * 16})\n"
        "\nrunning 9 tests\n\nfailures:\n\n" + "\n".join(failures) + "\nfailures:\n    names\n\n"
    )


def failure(name: str, place: str, text: str = "it broke") -> str:
    return f"---- {name} stdout ----\n\nthread '{name}' (4711) panicked at {place}:\n{text}\n"


def annotations(log: str) -> list[str]:
    with tempfile.TemporaryDirectory() as folder:
        path = os.path.join(folder, "test.log")
        with open(path, "w", encoding="utf-8") as file:
            file.write(log)
        done = subprocess.run(
            [sys.executable, "-I", SCRIPT, path], capture_output=True, encoding="utf-8", check=True
        )
    return done.stdout.splitlines()


class Annotations(unittest.TestCase):
    def test_a_test_that_failed_in_two_passes_is_told_once(self):
        lines = annotations(
            program("tests/shell.rs", "a", failure("t", "crates/app/tests/shell.rs:3:5", "first"))
            + program("tests/shell.rs", "b", failure("t", "crates/app/tests/shell.rs:9:5", "second"))
        )
        self.assertEqual(len(lines), 1, lines)
        self.assertIn("first", lines[0])

    def test_tests_of_one_name_in_two_programs_are_both_told(self):
        lines = annotations(
            program("tests/a.rs", "a", failure("t", "crates/x/tests/a.rs:3:5"))
            + program("tests/b.rs", "b", failure("t", "crates/x/tests/b.rs:3:5"))
        )
        self.assertEqual(len(lines), 2, lines)

    def test_a_shared_helper_does_not_hide_the_second_program(self):
        place = "crates/x/tests/support/mod.rs:3:5"
        lines = annotations(
            program("tests/a.rs", "a", failure("t", place)) + program("tests/b.rs", "b", failure("t", place))
        )
        self.assertEqual(len(lines), 2, lines)

    def test_programs_of_one_name_in_two_packages_are_both_told(self):
        lines = annotations(
            program("tests/live.rs", "a", failure("t", "crates/x/tests/live.rs:3:5"))
            + program("tests/live.rs", "b", failure("t", "crates/y/tests/live.rs:3:5"))
        )
        self.assertEqual(len(lines), 2, lines)

    def test_a_compile_error_is_told_beside_a_failed_test(self):
        lines = annotations(
            program("tests/a.rs", "a", failure("t", "crates/x/tests/a.rs:3:5"))
            + "error[E0425]: cannot find value `x`\n --> crates/x/src/lib.rs:1:1\n\n"
            + "error: 1 target failed:\n    `-p x --test a`\n\n"
        )
        self.assertEqual(len(lines), 2, lines)
        self.assertTrue(lines[0].startswith("::error title=compile error::"), lines)

    def test_a_log_without_a_known_failure_gives_its_tail(self):
        lines = annotations("one\ntwo\n")
        self.assertEqual(lines, ["::error title=cargo test failed::one%0Atwo"])


if __name__ == "__main__":
    unittest.main()
