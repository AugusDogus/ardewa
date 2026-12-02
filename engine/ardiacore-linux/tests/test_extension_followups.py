import pathlib
import unittest

from support import compile_and_run

ROOT = pathlib.Path(__file__).resolve().parents[1]
LINUX = ROOT / 'src/ardia/linux'
FIXTURES = ROOT / 'tests/fixtures'


class ExtensionFollowupHelperTests(unittest.TestCase):
    def test_shortcut_book(self):
        output = compile_and_run(self, 'extension-followups', [
            LINUX / 'ac_linux_extension_shortcuts.cc',
            FIXTURES / 'extension_followups_scenarios.cc',
        ])
        self.assertIn('extension follow-up scenarios passed', output)


if __name__ == '__main__':
    unittest.main()
