"""Parity rejects shared changes and accepts only complete literal product settings."""
import importlib.util
import re
import unittest
from pathlib import Path

INSTALL = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("check_sync", INSTALL / "check-sync.py")
check_sync = importlib.util.module_from_spec(spec)
spec.loader.exec_module(check_sync)


def script(name):
    return (INSTALL / name).read_bytes().replace(b"\r\n", b"\n")


class EngineComparison(unittest.TestCase):
    def test_product_literals_and_crlf_do_not_change_engine(self):
        for name, setting in [("install.sh", rb"^command_name=[^\n]+"),
                              ("install.ps1", rb"^    Name = [^\n]+")]:
            first = script(name)
            other, count = re.subn(setting, b"    Name = 'Other'" if name.endswith(".ps1")
                                   else b"command_name='other'", first, flags=re.MULTILINE)
            self.assertEqual(count, 1)
            other = other.replace(b"\n", b"\r\n")
            with self.subTest(name=name):
                self.assertEqual(check_sync.engine(first, name), check_sync.engine(other, name))
                self.assertNotEqual(check_sync.engine(first, name), check_sync.engine(other + b"# changed\r\n", name))

    def test_bash_requires_literal_complete_bounded_settings(self):
        first = script("install.sh")
        pattern = rb"(?m)^command_name=[^\n]+\n"
        for replacement in [b"", b"COMMAND_NAME='x'\n", b"command_name=$(bad)\n",
                            b"command_name='x'\ncommand_name='y'\n", b"hidden() { bad; }\n",
                            b"# BEGIN PRODUCT SETTINGS\ncommand_name='x'\n"]:
            data, count = re.subn(pattern, replacement, first)
            self.assertEqual(count, 1)
            with self.subTest(replacement=replacement), self.assertRaises(ValueError):
                check_sync.engine(data, "install.sh")

    def test_powershell_requires_one_complete_literal_product_table(self):
        first = script("install.ps1")
        name = re.search(rb"(?m)^    Name = [^\n]+\n", first)[0]
        for old, new in [
            (b"$Product = @{\n", b"$Other = @{\n"),
            (b"$Product = @{\n", b""),
            (name, b""),
            (name, b"$Name = 'x'\n"),
            (name, b"    Name = (Invoke-Bad)\n"),
            (name, b"    Name = 'x'\n    Name = 'y'\n"),
            (name, b"}\n$Other = @{\n" + name),
        ]:
            with self.subTest(old=old, new=new), self.assertRaises(ValueError):
                check_sync.engine(first.replace(old, new, 1), "install.ps1")

    def test_shared_test_drivers_allow_only_line_ending_differences(self):
        for name in check_sync.SHARED_TESTS:
            external = b"# BEGIN PRODUCT SETTINGS\nactual test\n# END PRODUCT SETTINGS\n"
            changed = external.replace(b"actual test", b"different test")
            with self.subTest(name=name):
                self.assertEqual(check_sync.comparable(external, name),
                                 check_sync.comparable(external.replace(b"\n", b"\r\n"), name))
                self.assertNotEqual(check_sync.comparable(external, name), check_sync.comparable(changed, name))
                with self.assertRaises(ValueError):
                    check_sync.comparable(b"other\rword\n", name)


if __name__ == "__main__":
    unittest.main()
