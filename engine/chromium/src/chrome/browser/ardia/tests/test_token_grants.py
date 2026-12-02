import pathlib
import shutil
import subprocess
import tempfile
import unittest


TESTS = pathlib.Path(__file__).resolve().parent
ROOT = TESTS.parent
STUBS = TESTS / "token_grants"


@unittest.skipUnless(shutil.which("clang++"), "clang++ is required")
class TokenGrantTests(unittest.TestCase):
    def test_a_token_lives_exactly_as_long_as_its_approval(self):
        with tempfile.TemporaryDirectory(prefix="ardia-token-grants-") as directory:
            executable = pathlib.Path(directory) / "token-grants"
            compiled = subprocess.run([
                "clang++", "-std=c++20", "-Wall", "-Wextra", "-Werror", "-g", "-O0",
                "-fsanitize=address,undefined", "-fno-omit-frame-pointer",
                "-I", str(STUBS), "-I", str(ROOT.parents[2]),
                str(ROOT / "ac_cli_token_grants.cc"), str(STUBS / "scenarios.cc"), "-o", str(executable),
            ], capture_output=True, text=True, timeout=180)
            self.assertEqual(compiled.returncode, 0, compiled.stderr)
            result = subprocess.run([str(executable)], capture_output=True, text=True, timeout=60)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertIn("token grant scenarios passed", result.stdout)


if __name__ == "__main__":
    unittest.main()
