"""Public Unix smoke keeps the download, manifest, and invocation pinned."""
import hashlib
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

INSTALL = Path(__file__).resolve().parent
INSTALLER = b"""#!/bin/sh
set -eu
[ "$1" = --install-dir ]
install_dir=$2
shift 2
[ "$1" = --no-modify-path ]
shift
case "$*" in
    '--version 1.2.3')
        mkdir "$install_dir"
        printf '#!/bin/sh\necho sample 1.2.3\n' > "$install_dir/sample"
        chmod +x "$install_dir/sample"
        ;;
    --uninstall)
        rm "$install_dir/sample"
        rmdir "$install_dir"
        ;;
    *) exit 99 ;;
esac
"""
CURL = """#!/bin/sh
set -eu
[ "$1 $2 $3 $4" = "--proto =https --proto-redir =https" ]
while [ "$#" -gt 1 ]; do
    if [ "$1" = --output ]; then out=$2; shift; fi
    shift
done
printf '%s\n' "$1" >> "$FIXTURES/urls"
case "$1" in
    */releases/download/v1.2.3/install.sh) cp "$FIXTURES/install.sh" "$out" ;;
    */releases/download/v1.2.3/manifest.sha256) cp "$FIXTURES/manifest" "$out" ;;
    # The latest alias has moved since publication of the tagged release.
    */releases/latest) printf 'https://github.com/example/project/releases/tag/v1.2.3' ;;
    */releases/latest/download/install.sh) printf 'new release' > "$out" ;;
    *) exit 98 ;;
esac
"""


class PublicSmoke(unittest.TestCase):
    def run_smoke(self, manifest):
        with tempfile.TemporaryDirectory() as path:
            fixture = Path(path)
            (fixture / "install.sh").write_bytes(INSTALLER)
            (fixture / "manifest").write_text(manifest, encoding="ascii")
            curl = fixture / "curl"
            curl.write_text(CURL, encoding="ascii")
            curl.chmod(0o755)
            completed = subprocess.run(
                ["sh", str(INSTALL / "smoke-public.sh"), "example/project", "v1.2.3",
                 "sample", "manifest.sha256"],
                env=dict(os.environ, PATH=path + os.pathsep + os.environ["PATH"], FIXTURES=path),
                capture_output=True, text=True, timeout=30,
            )
            urls = (fixture / "urls").read_text().splitlines()
            return completed, urls

    def test_exact_release_survives_latest_alias_movement(self):
        digest = hashlib.sha256(INSTALLER).hexdigest()
        result, urls = self.run_smoke(f"{digest}  install.sh\n")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("Public install and offline uninstall passed", result.stdout)
        self.assertEqual(urls, [
            "https://github.com/example/project/releases/download/v1.2.3/install.sh",
            "https://github.com/example/project/releases/download/v1.2.3/manifest.sha256",
        ])

    def test_wrong_and_duplicate_digests_refuse_execution(self):
        digest = hashlib.sha256(INSTALLER).hexdigest()
        for manifest, diagnostic in [
            ("0" * 64 + "  install.sh\n", "does not match the manifest"),
            (f"{digest}  install.sh\n{digest} *install.sh\n", "exactly one valid install.sh checksum"),
        ]:
            with self.subTest(diagnostic=diagnostic):
                result, _ = self.run_smoke(manifest)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(diagnostic, result.stderr)
                self.assertNotIn("Public install and offline uninstall passed", result.stdout)


if __name__ == "__main__":
    unittest.main()
