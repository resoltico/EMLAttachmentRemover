#!/usr/bin/env python3
"""Compare vendored installer engines and test drivers with a pinned PDFConcat commit."""
import argparse
import difflib
import re
import subprocess
import sys
import urllib.parse
import urllib.request
from pathlib import Path

ENGINES = ("install.sh", "install.ps1")
SHARED_TESTS = ("install_test.sh", "install_test.ps1", "smoke-public.sh", "smoke-public.ps1")
SHELL_KEYS = {
    "product_name", "command_name", "repo_url", "env_prefix", "archive_prefix",
    "archive_separator", "archive_versioned", "archive_rooted", "macos_x64", "macos_arm64",
    "linux_x64", "linux_arm64", "checksum_name", "minimum_macos", "legal_files",
}
PS_KEYS = {
    "name", "command", "repository", "environment", "archiveprefix", "separator",
    "versionedarchive", "rootedarchive", "windowsx64", "windowsarm64", "checksums", "windowsfolder",
    "minimummacos", "legalfiles",
}
BEGIN = "# BEGIN PRODUCT SETTINGS"
END = "# END PRODUCT SETTINGS"
SHELL_LITERAL = re.compile(r"[a-z_][a-z0-9_]*=(?:'[^']*'|[A-Za-z0-9_./:-]+)")
PS_STRING = r"'(?:[^']|'')*'"
PS_VALUE = rf"(?:{PS_STRING}|[0-9]+|\$(?:true|false)|@\(\s*(?:{PS_STRING}(?:\s*,\s*{PS_STRING})*)?\s*\))"
PS_LITERAL = re.compile(rf"[A-Za-z_][A-Za-z0-9_]*\s*=\s*{PS_VALUE}", re.IGNORECASE)
PS_TABLE = re.compile(r"\$Product\s*=\s*@\{", re.IGNORECASE)


def normalized(data, name):
    text = data.decode("utf-8").replace("\r\n", "\n")
    if "\r" in text:
        raise ValueError(f"{name}: bare carriage return")
    return text


def engine(data, name):
    """Remove one validated product settings block for exact engine comparison."""
    lines = normalized(data, name).splitlines(keepends=True)
    starts = [i for i, line in enumerate(lines) if line.strip() == BEGIN]
    ends = [i for i, line in enumerate(lines) if line.strip() == END]
    if len(starts) != 1 or len(ends) != 1 or starts[0] >= ends[0]:
        raise ValueError(f"{name}: expected exactly one bounded product settings block")
    first, last = starts[0], ends[0]
    rows = [line.strip() for line in lines[first + 1:last]
            if line.strip() and not line.lstrip().startswith("#")]
    allowed = SHELL_KEYS
    pattern = SHELL_LITERAL
    if name == "install.ps1":
        if len(rows) < 2 or not PS_TABLE.fullmatch(rows[0]) or rows[-1] != "}":
            raise ValueError(f"{name}: expected exactly one $Product hashtable")
        rows = rows[1:-1]
        allowed = PS_KEYS
        pattern = PS_LITERAL
    seen = set()
    for value in rows:
        if not pattern.fullmatch(value):
            raise ValueError(f"{name}: product settings must contain literal data only: {value}")
        key = value.split("=", 1)[0].strip()
        if name == "install.ps1":
            key = key.lower()
        if key not in allowed or key in seen:
            raise ValueError(f"{name}: unknown or duplicate product setting: {key}")
        seen.add(key)
    if missing := allowed - seen:
        raise ValueError(f"{name}: missing product settings: {', '.join(sorted(missing))}")
    return "".join(lines[:first + 1] + lines[last:])


def comparable(data, name):
    if name in ENGINES:
        return engine(data, name)
    return normalized(data, name)


class HttpsRedirects(urllib.request.HTTPRedirectHandler):
    """Keep development-time pinned-source downloads on HTTPS too."""
    def redirect_request(self, request, fp, code, msg, headers, newurl):
        if urllib.parse.urlsplit(newurl).scheme != "https":
            raise ValueError("Pinned installer source redirected outside HTTPS")
        return super().redirect_request(request, fp, code, msg, headers, newurl)


def reference(name, revision, checkout):
    if checkout:
        return subprocess.check_output(
            ["git", "-C", str(checkout), "show", f"{revision}:install/{name}"], timeout=30
        )
    url = f"https://raw.githubusercontent.com/resoltico/pdfconcat/{revision}/install/{name}"
    with urllib.request.build_opener(HttpsRedirects()).open(url, timeout=30) as response:
        data = response.read(1024 * 1024 + 1)
    if len(data) > 1024 * 1024:
        raise ValueError("Pinned installer source exceeds one MiB")
    return data


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("checkout", nargs="?", type=Path, help="local PDFConcat checkout for offline verification")
    args = parser.parse_args()
    root = Path(__file__).resolve().parent
    revision = (root / "engine-source.txt").read_text(encoding="ascii").strip()
    if not re.fullmatch(r"[0-9a-f]{40}|[0-9a-f]{64}", revision):
        raise ValueError("engine-source.txt must contain a full lowercase Git commit ID")
    failed = False
    for name in ENGINES + SHARED_TESTS:
        expected = comparable(reference(name, revision, args.checkout), name)
        actual = comparable((root / name).read_bytes(), name)
        if actual != expected:
            failed = True
            sys.stderr.writelines(difflib.unified_diff(
                expected.splitlines(True), actual.splitlines(True),
                fromfile=f"pdfconcat/{revision}/{name}", tofile=f"{root.parent.name}/{name}",
            ))
    if failed:
        raise ValueError("Installer files differ; synchronize the reviewed PDFConcat scripts and pin")
    print(f"Installer engines and shared tests match PDFConcat {revision}")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        sys.exit(str(error))
