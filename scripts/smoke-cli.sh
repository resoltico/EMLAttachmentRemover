#!/usr/bin/env bash
# Qualify one executable against the exact protocol and MIME corpus.
# Usage: smoke-cli.sh CLI_EXECUTABLE CONTRACT_DIR | smoke-cli.sh --self-test
set -euo pipefail
case "$(uname -s)" in
    MINGW*|MSYS*) python=python ;;
    *) python=python3 ;;
esac
"${python}" - "$(dirname "${BASH_SOURCE[0]}")/.." "$@" <<'PY'
import base64
from copy import deepcopy
from email.parser import BytesHeaderParser
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import sys
import tempfile
import tomllib
from types import SimpleNamespace


def require(condition, message):
    if not condition:
        raise ValueError(message)


def expectations(contract):
    manifest = {}
    for path in sorted((contract / "expected").glob("*.toml")):
        name = path.with_suffix(".eml").name
        require(re.fullmatch(r"[a-z0-9][a-z0-9-]*\.eml", name), f"invalid input {name}")
        with path.open("rb") as stream:
            entry = tomllib.load(stream)
        require(isinstance(entry.get("protects"), str) and entry["protects"].strip(),
                f"missing protection for {name}")
        status = entry.get("outcome")
        pending = entry.get("pending")
        require(pending in (None, "WP1"), f"invalid pending package for {name}")
        require((status == "refused") == ("refusal" in entry), f"invalid refusal for {name}")
        require(("limit" in entry) == (entry.get("refusal") == "LIMIT_EXCEEDED"),
                f"invalid typed limit for {name}")
        require((status == "edited") == ("anchor" in entry), f"invalid anchor for {name}")
        require(status == "edited" or "removed" not in entry, f"unexpected removals for {name}")
        details = {key: entry[key] for key in ("stripped_fields", "kept", "warning", "anchor", "limit")
                   if key in entry}
        if "limit" in details:
            limit = details["limit"]
            require(isinstance(limit, dict) and limit.keys() == {"kind", "max"}
                    and isinstance(limit["kind"], str) and re.fullmatch(r"[a-z_]+", limit["kind"])
                    and type(limit["max"]) is int and limit["max"] > 0,
                    f"invalid typed limit for {name}")
        if status == "edited":
            removed = entry.get("removed", [])
            facts = [part["section"] for part in removed]
            require(facts and all(re.fullmatch(r"[1-9][0-9]*(?:\.[1-9][0-9]*)*", section)
                                  for section in facts), f"invalid removal sections for {name}")
            sections = [tuple(map(int, section.split("."))) for section in facts]
            require(sections == sorted(set(sections)), f"removal sections must be unique and ordered for {name}")
            require(entry["anchor"] in ("append", "wrap", "replace_root"), f"invalid anchor for {name}")
            details["removed"] = [dict(section=part["section"], reason=part["reason"],
                                       content_type=part["content_type"], filename=part.get("filename"),
                                       **({"encoded_bytes": part["encoded_bytes"]} if not pending else {}),
                                       **({"decoded_bytes": part["decoded_bytes"]} if "decoded_bytes" in part else {}))
                                  for part in removed]
        elif status == "refused":
            facts = [entry["refusal"]]
            require(re.fullmatch(r"[A-Z_]+", facts[0]), f"invalid refusal code for {name}")
        else:
            require(status == "no_change", f"invalid outcome for {name}")
            facts = []
        manifest[name] = (status, facts, details, pending)
    inputs = {path.name for path in (contract / "inputs").glob("*.eml") if path.is_file()}
    goldens = {path.name for path in (contract / "golden").glob("*.eml") if path.is_file()}
    require(inputs, "no contract inputs")
    require(inputs == manifest.keys(), f"missing or orphan expectations: {inputs ^ manifest.keys()}")
    edits = {name for name, (status, _, _, pending) in manifest.items() if status == "edited" and not pending}
    require(goldens == edits, f"missing or orphan goldens: {goldens ^ edits}")
    return manifest


def version_matches(release, version, revision=None):
    commit_id = r"[0-9a-fA-F]{40}(?:[0-9a-fA-F]{24})?"
    match = re.fullmatch(rf"emlattachmentremover {re.escape(version)} \(({commit_id}|unknown revision)\)", release)
    require(match,
            f"unexpected version output for workspace {version}: {release!r}")
    if revision:
        require(re.fullmatch(commit_id, revision), "EML_SOURCE_REVISION must be a full hexadecimal commit ID")
        require(match[1].lower() == revision.lower(),
                f"expected source revision {revision}, observed {match[1]}")


def fields(record, **expected):
    # JSON booleans and numbers must stay distinct.
    actual = {key: record[key] for key in expected}
    require(json.dumps(actual, sort_keys=True) == json.dumps(expected, sort_keys=True),
            f"expected {expected!r}, observed {actual!r}")


def unique_fields(pairs):
    result = dict(pairs)
    require(len(result) == len(pairs), "duplicate JSON field")
    return result


def reject_constant(value):
    raise ValueError(f"invalid JSON number {value}")


def read_records(stream):
    require(stream.isascii(), "expected ASCII JSON records")
    lines = stream.split(b"\n")
    require(len(lines) == 4 and lines[-1] == b"" and b"\r" not in stream,
            "expected three LF-terminated JSON records")
    return [json.loads(line.decode("utf-8"), object_pairs_hook=unique_fields,
                       parse_constant=reject_constant) for line in lines[:-1]]


WINDOWS = sys.platform == "win32"
NATIVE_ENCODING = "windows-utf16le" if WINDOWS else "unix-bytes"


def windows_path(path):
    if path.startswith("\\\\?\\UNC\\"):
        return Path("\\\\" + path[8:])
    return Path(path.removeprefix("\\\\?\\"))


def check_path(path, expected):
    encoded = path["native"]["base64"]
    raw = base64.b64decode(encoded, validate=True)
    require(base64.b64encode(raw).decode() == encoded, "noncanonical native path")
    encoding = path["native"]["encoding"]
    require(encoding == NATIVE_ENCODING, f"expected native encoding {NATIVE_ENCODING}, observed {encoding}")
    actual = (windows_path(raw.decode("utf-16le", errors="surrogatepass"))
              if WINDOWS else Path(os.fsdecode(raw)))
    if not actual.anchor:
        actual = expected.parent / actual
    expected = windows_path(str(expected)) if WINDOWS else expected
    fields(path, display=expected.name)
    require(actual == expected, f"incorrect native path for {expected}: {path}")


def require_ordinary(info, path):
    attributes = getattr(info, "st_file_attributes", 0)
    require(stat.S_ISREG(info.st_mode) and not attributes & stat.FILE_ATTRIBUTE_REPARSE_POINT,
            f"expected an ordinary file at {path}")


def ordinary_file(path):
    if WINDOWS:
        # Directory enumeration sees attributes of the entry even when
        # Windows resolves non-name-surrogate reparse points during lstat.
        with os.scandir(path.parent) as entries:
            entry = next((entry for entry in entries if entry.name == path.name), None)
            require(entry is not None, f"missing ordinary file at {path}")
            require_ordinary(entry.stat(follow_symlinks=False), path)
    info = path.lstat()
    require_ordinary(info, path)
    require(info.st_ino != 0, f"missing file identity at {path}")
    return info


def file_identity(info):
    return info.st_dev, info.st_ino


SOURCE_PERMISSION = "read-only attribute" if WINDOWS else "permission mode"


def original_permissions(info):
    return (info.st_file_attributes & stat.FILE_ATTRIBUTE_READONLY
            if WINDOWS else stat.S_IMODE(info.st_mode))


def published_identity(info):
    device, inode = file_identity(info)
    if not WINDOWS:
        return f"{device}:{inode}"
    if sys.implementation.name == "cpython" and sys.version_info >= (3, 12):
        # CPython exposes the volume and a little-endian FILE_ID_128 integer.
        return f"{device:016X}:{inode.to_bytes(16, 'little').hex().upper()}"
    return None


UNATTEMPTED_SYNC = dict(method="not_requested", state="not_attempted", native_code=None)
ONE_EDGE = dict(required_edges=1, completed_edges=1, failed_edge_index=None)
NAMESPACE_SYNC = "flush_file_buffers" if WINDOWS else "fsync"
FILE_SYNC = "full_fsync" if sys.platform == "darwin" else NAMESPACE_SYNC
SMOKE_TIMEOUT = 60
# The three small records for one fixture fit far below the protocol's 64 MiB
# per-line limit. Bound the total here, including LF, before decoding any JSON.
SMOKE_STDOUT_BYTES = 256 * 1024
VERSION_STDOUT_BYTES = 1024
SMOKE_STDERR_BYTES = 1024
DIAGNOSTIC_CHARS = 2048


def check_publication(publication, candidate=None):
    edited = candidate is not None
    if not edited:
        fields(publication, state="not_published", candidate_identity=None, address="not_checked")
        fields(publication["file_sync"], **UNATTEMPTED_SYNC)
        fields(publication["namespace_sync"], **UNATTEMPTED_SYNC,
               required_edges=0, completed_edges=0, failed_edge_index=None)
    else:
        fields(publication, state="published", address="verified")
        identity = publication["candidate_identity"]
        kind, pattern = ("windows", r"[0-9A-F]{16}:[0-9A-F]{32}") if WINDOWS else ("posix", r"[0-9]+:[0-9]+")
        require(identity["kind"] == kind and re.fullmatch(pattern, identity["value"]), "invalid publication identity")
        observed = published_identity(candidate)
        if observed is not None:
            require(identity["value"] == observed, "publication identity differs from copy")
        file_sync = publication["file_sync"]
        if sys.platform == "darwin" and file_sync["method"] == "fsync":
            fields(file_sync, state="succeeded")
            require(file_sync["native_code"] in (22, 45, 102), "unexpected limited file sync method")
        else:
            fields(file_sync, method=FILE_SYNC, state="succeeded", native_code=None)
        fields(publication["namespace_sync"], method=NAMESPACE_SYNC, state="succeeded", native_code=None, **ONE_EDGE)
    fields(publication["cleanup"], state="complete" if edited else "not_needed", residual_name=None, native_code=None)


def check_kept(item, details):
    expected = details.get("kept", [])
    warning = details.get("warning", {}).get("attachments_kept", False)
    fields(item, kept_count=len(expected), omitted_kept=0, attachments_kept=warning)
    for observed, part in zip(item["kept"], expected, strict=True):
        fields(observed, **{"filename": None, **part})


def root_headers(contents, separator):
    headers = b"\n".join(contents[:separator]).removeprefix(b"\xef\xbb\xbf")
    return BytesHeaderParser().parsebytes(headers)


def note_facts(golden, anchor, original):
    lines = golden.splitlines(keepends=True)
    contents = [line.rstrip(b"\r\n") for line in lines]
    require(b"" in contents, "missing root header separator at note anchor")
    separator = contents.index(b"")
    if anchor == "replace_root":
        require(separator >= 4, "incomplete headers at removal note anchor")
        start, end = separator - 4, len(lines)
    else:
        require(anchor in ("append", "wrap"), "unknown removal note anchor")
        root = root_headers(contents, separator)
        boundary = root.get_boundary()
        require(root.get_content_type() == "multipart/mixed" and boundary,
                "missing root multipart boundary at note anchor")
        original_lines = original.splitlines()
        require(b"" in original_lines, "missing original header separator at note anchor")
        original_root = root_headers(original_lines, original_lines.index(b""))
        same_boundary = original_root.get_boundary() == boundary
        require(same_boundary == (anchor == "append"), "wrong root boundary at note anchor")
        delimiter = b"--" + boundary.encode("ascii")
        start = end = None
        parts = 0
        for i in range(separator + 1, len(contents)):
            line = contents[i].rstrip(b" \t")
            if line == delimiter:
                start = i + 1
                parts += 1
            elif line == delimiter + b"--":
                end = i
                break
        require(start is not None and end is not None, "missing final root part at note anchor")
        require(anchor != "wrap" or parts == 2, "wrong wrapped part count at note anchor")
    anchored = contents[start:end]
    require(len(anchored) >= 7 and anchored[0] == b"Content-Type: text/plain; charset=utf-8"
            and anchored[1] in (b"Content-Transfer-Encoding: 7bit", b"Content-Transfer-Encoding: 8bit")
            and anchored[2:7] == [
                b"Content-Disposition: inline",
                b"X-EML-Attachment-Remover: removal-note; version=1",
                b"",
                b"Attachments removed by EML Attachment Remover:",
                b"",
            ], "missing removal note headers or title at note anchor")
    note = lines[start:end]
    return dict(entries=sum(line.startswith(b"- sha256:") for line in note[7:]), bytes=sum(map(len, note)))


def check_preparation_error(error, code, limit):
    fields(error, code=code, phase="prepare", limit=limit)
    require(isinstance(error["detail"], str) and error["detail"]
            and (error["section"] is None or re.fullmatch(r"[1-9][0-9]{0,3}(?:\.[1-9][0-9]{0,3}){0,63}", error["section"])),
            f"invalid preparation error: {error}")


def verify_result(result, contract, version, name, status, facts, details, work, source_before):
    original = (contract / "inputs" / name).read_bytes()
    source = work / name
    copy = source.with_suffix(".attachments-removed.eml")
    require(result.returncode == (1 if status == "refused" else 0), f"exit {result.returncode}: {result.stderr!r}")
    require(not result.stderr, f"unexpected stderr: {result.stderr!r}")
    start, item, summary = read_records(result.stdout)
    fields(start, type="start", protocol=3, program="emlattachmentremover", version=version,
           run=dict(kind="create", ordinal=1), check=False, full_detail=False, total=1, collection_complete=True)
    fields(start["skipped"], hidden=0, link=0, reserved_name=0, other_extension=0)
    expected = {"edited": "created", "refused": "refused", "no_change": "no_change"}[status]
    fields(item, type="item", index=0, outcome=expected)
    check_path(item["source"], source)
    counts = dict.fromkeys(("created", "planned", "verified", "no_change", "refused", "failed", "stopped", "uncertain", "not_processed"), 0)
    counts[expected] = 1
    fields(summary, type="summary", interrupted=False, collection_complete=True, run_error=None,
           result="failure" if status == "refused" else "success")
    fields(summary["counts"], **counts)
    source_after = ordinary_file(source)
    require(file_identity(source_after) == file_identity(source_before), "original file identity changed")
    require(source_after.st_mtime_ns == source_before.st_mtime_ns, "original modification time changed")
    require(original_permissions(source_after) == original_permissions(source_before),
            f"original {SOURCE_PERMISSION} changed")
    require(source.read_bytes() == original, "original changed")
    entries = {name}
    if status == "edited":
        golden = (contract / "golden" / name).read_bytes()
        entries.add(copy.name)
        candidate = ordinary_file(copy)
        require(candidate.st_nlink == 1, "expected a single-link copy")
        require(copy.read_bytes() == golden, "copy differs from golden")
        check_publication(item["publication"], candidate)
        fields(item, source_bytes=len(original), copy_bytes=len(golden), size_change_bytes=len(golden) - len(original),
               stripped_fields=details.get("stripped_fields", []), note=note_facts(golden, details["anchor"], original),
               removal_count=len(facts), omitted_removals=0)
        check_path(item["destination"], copy)
        check_kept(item, details)
        require(len(item["removed"]) == len(facts), "incorrect edited detail count")
        for part in item["removed"]:
            require(isinstance(part["content_type"], str) and "/" in part["content_type"]
                    and (part["filename"] is None or isinstance(part["filename"], str))
                    and type(part["encoded_bytes"]) is int and 0 < part["encoded_bytes"] <= len(original)
                    and (part["decoded_bytes"] is None) == (part["sha256_decoded"] is None)
                    and (part["sha256_decoded"] is None or re.fullmatch(r"[0-9a-f]{64}", part["sha256_decoded"])),
                    f"invalid removed entity: {part}")
        for part, expected_part in zip(item["removed"], details["removed"], strict=True):
            fields(part, **expected_part)
        fields(item, removed_bytes=sum(part["encoded_bytes"] for part in item["removed"]))
    elif status == "no_change":
        fields(item, source_bytes=len(original))
        check_kept(item, details)
        require(not item.keys() & {"destination", "publication", "plan", "error", "copy_bytes", "edit"},
                "no-change contains copy facts")
    else:
        check_publication(item["publication"])
        fields(item, destination=None, edit=None, existing_observation=None)
        check_preparation_error(item["error"], facts[0], details.get("limit"))
    require({path.name for path in work.iterdir()} == entries, "unexpected scratch-directory entries")

def read_capture(stream, limit, label):
    stream.seek(0)
    data = stream.read(limit + 1)
    require(len(data) <= limit, f"{label} exceeds the smoke capture limit of {limit} bytes")
    return data


def run_cli(command, phase, *, cwd=None, timeout=SMOKE_TIMEOUT, stdout_limit=SMOKE_STDOUT_BYTES):
    # File-backed capture keeps a descendant's inherited output handles from
    # blocking collection after the tested process is killed on timeout.
    with tempfile.TemporaryFile() as stdout, tempfile.TemporaryFile() as stderr:
        try:
            result = subprocess.run(command, cwd=cwd, stdout=stdout, stderr=stderr, timeout=timeout)
        except subprocess.TimeoutExpired as exc:
            raise ValueError(f"{phase} timed out after {timeout:g} seconds") from exc
        return subprocess.CompletedProcess(
            result.args, result.returncode,
            read_capture(stdout, stdout_limit, f"{phase} stdout"),
            read_capture(stderr, SMOKE_STDERR_BYTES, f"{phase} stderr"),
        )


def read_version(cli, *, timeout=SMOKE_TIMEOUT):
    with tempfile.TemporaryDirectory() as work:
        result = run_cli([*cli, "--version"], "version probe", cwd=work, timeout=timeout,
                         stdout_limit=VERSION_STDOUT_BYTES)
        require(result.returncode == 0, f"version probe exited {result.returncode}: {result.stderr!r}")
        require(not result.stderr, f"unexpected version stderr: {result.stderr!r}")
        require(not any(Path(work).iterdir()), "version probe left unexpected scratch-directory entries")
        return result.stdout.decode("utf-8").strip()


def qualify(cli, contract, version, name, status, facts, details, work, *, timeout=SMOKE_TIMEOUT):
    source = work / name
    source.write_bytes((contract / "inputs" / name).read_bytes())
    source_before = ordinary_file(source)
    result = run_cli([*cli, "--format", "json", "--", name], "item run", cwd=work, timeout=timeout)
    verify_result(result, contract, version, name, status, facts, details, work, source_before)


def self_test(repo):
    def rejects(check, diagnostic):
        try:
            check()
        except ValueError as exc:
            require(diagnostic in str(exc), f"expected {diagnostic!r}, observed {exc}")
        else:
            raise ValueError(f"accepted a negative control for {diagnostic}")

    with tempfile.TemporaryDirectory() as directory:
        contract = Path(directory)
        (contract / "inputs").mkdir()
        (contract / "golden").mkdir()
        (contract / "expected").mkdir()
        manifest = contract / "expected" / "bad.toml"
        rejects(lambda: expectations(contract), "no contract inputs")
        (contract / "inputs" / "bad.eml").write_bytes(b"fixture")
        header = 'protects = "A malformed message is refused."\n'
        correct = header + 'outcome = "refused"\nrefusal = "MALFORMED"\n'
        edit = header + 'outcome = "edited"\nanchor = "append"\n'

        def removal(section):
            return (f'[[removed]]\nsection = "{section}"\nreason = "attachment"\n'
                    'content_type = "application/pdf"\nencoded_bytes = 12\n')

        for contents, diagnostic in [
            (edit + removal("2.10") + removal("2.9"), "must be unique and ordered"),
            (edit + removal("2") + removal("2"), "must be unique and ordered"),
            (edit + removal("2x"), "invalid removal sections"),
            (edit + removal("2.9") + removal("2.10"), "missing or orphan goldens"),
            (header + 'outcome = "refused"', "invalid refusal"),
            (correct * 2, "Cannot overwrite"),
            (correct.replace('MALFORMED', 'malformed'), "invalid refusal code"),
            (correct.replace('MALFORMED', 'LIMIT_EXCEEDED'), "invalid typed limit"),
            (correct + 'limit = {kind = "nesting", max = 64}\n', "invalid typed limit"),
            (correct.replace('MALFORMED', 'LIMIT_EXCEEDED') + 'limit = {kind = "nesting", max = true}\n',
             "invalid typed limit"),
        ]:
            manifest.write_text(contents, encoding="utf-8")
            rejects(lambda: expectations(contract), diagnostic)
        manifest.unlink()
        rejects(lambda: expectations(contract), "missing or orphan expectations")
        manifest.write_text(correct, encoding="utf-8")
        orphan = contract / "golden" / "orphan.eml"
        orphan.write_bytes(b"fixture")
        rejects(lambda: expectations(contract), "missing or orphan goldens")
        orphan.unlink()
        require(expectations(contract) == {"bad.eml": ("refused", ["MALFORMED"], {}, None)},
                "invalid positive manifest")
        work = contract / "work"
        work.mkdir()
        work = work.resolve()
        version = "13.0.0"
        rejects(lambda: version_matches("emlattachmentremover 99.0.0", version), "workspace 13.0.0")
        revision = "1" * 40
        version_matches(f"emlattachmentremover {version} ({revision})", version, revision)
        version_matches(f"emlattachmentremover {version} ({'0' * 40})", version, "")
        rejects(lambda: version_matches(f"emlattachmentremover {version} ({'0' * 40})", version, revision),
                "expected source revision")
        version_matches(f"emlattachmentremover {version} (unknown revision)", version)
        rejects(lambda: version_matches(f"emlattachmentremover {version}", version),
                "unexpected version output")
        rejects(lambda: version_matches(f"emlattachmentremover {version} (unknown revision)", version, revision),
                "expected source revision")

        marker = contract / "started"
        stall = [
            sys.executable, "-c",
            "from pathlib import Path; import sys, time; "
            "Path(sys.argv[1]).write_text(sys.argv[-1]); time.sleep(8)",
            str(marker),
        ]
        rejects(lambda: read_version(stall, timeout=2), "version probe timed out after 2 seconds")
        require(marker.read_text() == "--version", "version timeout control did not start")
        timeout_work = contract / "timeout-work"
        timeout_work.mkdir()
        rejects(lambda: qualify(stall, contract, version, "bad.eml", "refused", ["MALFORMED"], {}, timeout_work, timeout=2),
                "item run timed out after 2 seconds")
        require(marker.read_text() == "bad.eml", "item timeout control did not start")

        long_version = [sys.executable, "-c", "import sys; sys.stdout.buffer.write(b'x' * (2 * 1024 * 1024))"]
        rejects(lambda: read_version(long_version), "version probe stdout exceeds the smoke capture limit of 1024 bytes")
        padded = [sys.executable, "-c",
                  r"import sys; sys.stdout.buffer.write(b'{}\n{}' + b' ' * (256 * 1024) + b'\n{}\n')"]
        rejects(lambda: qualify(padded, contract, version, "bad.eml", "refused", ["MALFORMED"], {}, timeout_work),
                "item run stdout exceeds the smoke capture limit of 262144 bytes")
        noisy = [sys.executable, "-c", "import sys; sys.stderr.buffer.write(b'x' * 1025)"]
        rejects(lambda: read_version(noisy), "version probe stderr exceeds the smoke capture limit of 1024 bytes")

        caller = contract / "version-caller"
        caller.mkdir()
        writer = [
            sys.executable, "-c",
            "from pathlib import Path; import sys; "
            "assert not any(Path.cwd().iterdir()); Path(sys.argv[1]).write_text(str(Path.cwd()), encoding='utf-8'); "
            "Path('unexpected.txt').touch(); print('emlattachmentremover 13.0.0')",
            str(marker),
        ]
        previous = Path.cwd()
        try:
            os.chdir(caller)
            rejects(lambda: read_version(writer), "version probe left unexpected scratch-directory entries")
            scratch = Path(marker.read_text(encoding="utf-8"))
            require(scratch.is_absolute() and scratch != caller.resolve() and not scratch.exists(),
                    "version probe did not clean a separate scratch directory")
            require(not any(caller.iterdir()), "version probe wrote to the caller's directory")
        finally:
            os.chdir(previous)

        def native_model(path, windows=WINDOWS):
            wire = str(path).encode("utf-16le", errors="surrogatepass") if windows else os.fsencode(path)
            return dict(encoding="windows-utf16le" if windows else "unix-bytes",
                        base64=base64.b64encode(wire).decode())

        def scenario(fixture, source, status, facts, golden=None, details=None, removed=None):
            details = dict(details or {})
            records = [json.loads(line.replace("@VERSION@", version)) for line in
                       (repo / "tests" / "contract" / "protocol" / fixture).read_text(encoding="utf-8").splitlines()]
            records[0].update(check=False, run=dict(kind="create", ordinal=1))
            (contract / "inputs" / "a.eml").write_bytes(source)
            input_path = work / "a.eml"
            input_path.write_bytes(source)
            source_before = ordinary_file(input_path)
            output = work / "a.attachments-removed.eml"
            item = records[1]
            item["source"]["native"] = native_model(input_path)
            if item.get("destination") is not None:
                item["destination"]["native"] = native_model(output)
            if golden is not None:
                details.setdefault("anchor", "append")
                (contract / "golden" / "a.eml").write_bytes(golden)
                output.write_bytes(golden)
                item.update(source_bytes=len(source), copy_bytes=len(golden), size_change_bytes=len(golden) - len(source), note=note_facts(golden, details["anchor"], source))
                if removed is not None:
                    item.update(removed=removed, removal_count=len(removed),
                                removed_bytes=sum(part["encoded_bytes"] for part in removed))
                publication = item["publication"]
                value = published_identity(ordinary_file(output))
                publication["candidate_identity"] = (dict(kind="windows", value=value or f"{'0' * 16}:{'0' * 32}")
                                                     if WINDOWS else dict(kind="posix", value=value))
                publication["file_sync"]["method"] = FILE_SYNC
                publication["namespace_sync"]["method"] = NAMESPACE_SYNC

            def check(data=records, separator=b"\n", terminator=b"\n"):
                stdout = separator.join(json.dumps(record).encode() for record in data) + terminator
                result = subprocess.CompletedProcess([], int(status == "refused"), stdout, b"")
                verify_result(result, contract, version, "a.eml", status, facts, details, work, source_before)

            def change(record, path, value):
                mutated = deepcopy(records)
                obj = mutated[record]
                for key in path[:-1]:
                    obj = obj[key]
                obj[path[-1]] = value
                return lambda: check(mutated)

            check()
            return check, change

        check, change = scenario("no-change-unix.jsonl", b"x" * 34, "no_change", [])
        rejects(lambda: check(separator=b"\r", terminator=b"\r"), "LF-terminated")
        rejects(lambda: check(terminator=b""), "LF-terminated")
        rejects(change(0, ["version"], "99.0.0"), "version")
        rejects(change(0, ["total"], True), "total")
        rejects(change(1, ["publication"], {"address": "verified"}), "no-change contains copy facts")
        rejects(change(1, ["source", "native"], native_model(work / "missing" / "a.eml")), "incorrect native path")
        rejects(change(1, ["source", "native"], native_model(work / "a.eml", not WINDOWS)), "expected native encoding")
        rejects(change(1, ["kept_count"], 10000), "kept_count")
        rejects(change(1, ["attachments_kept"], True), "attachments_kept")
        rejects(change(2, ["run_error"], {}), "run_error")
        residue = work / ".staging"
        residue.touch()
        rejects(check, "unexpected scratch-directory entries")
        residue.unlink()

        _, change = scenario("mailbox-file.jsonl", b"fixture", "refused", ["MAILBOX_FILE"])
        rejects(change(1, ["error", "code"], "PUBLISH_FAILED"), "MAILBOX_FILE")
        rejects(change(1, ["publication", "namespace_sync", "required_edges"], 1), "required_edges")
        rejects(change(1, ["destination"], {"native": native_model(work / "missing" / "a.attachments-removed.eml"),
                                              "display": "a.attachments-removed.eml"}),
                "destination")
        limit_fixture = repo / "tests" / "contract" / "protocol" / "mime-limit-refusal.jsonl"
        error = json.loads(limit_fixture.read_text(encoding="utf-8").splitlines()[1])["error"]
        limit = {"kind": "nesting", "max": 64}
        check_preparation_error(error, "LIMIT_EXCEEDED", limit)
        rejects(lambda: check_preparation_error(error, "LIMIT_EXCEEDED", {**limit, "kind": "copy_growth"}),
                "nesting")
        rejects(lambda: check_preparation_error(error, "LIMIT_EXCEEDED", {**limit, "max": 32}), "max")

        sample = repo / "tests" / "contract" / "mime"
        name = "01-gmail-attachment.eml"
        for wrong_anchor in ("replace_root", "wrap"):
            rejects(lambda: note_facts((sample / "golden" / name).read_bytes(), wrong_anchor,
                                       (sample / "inputs" / name).read_bytes()), "note anchor")
        check, change = scenario("created-attachment.jsonl", (sample / "inputs" / name).read_bytes(),
                                 "edited", ["2"], (sample / "golden" / name).read_bytes(),
                                 dict(removed=[dict(section="2", reason="attachment", content_type="application/pdf",
                                                    filename="report.pdf", encoded_bytes=507)]))
        rejects(change(1, ["stripped_fields"], ["x-made-up"]), "stripped_fields")
        for field, value in [("content_type", "image/jpeg"), ("filename", "different.jpg"), ("encoded_bytes", 1),
                             ("reason", "unreferenced_file"), ("section", "3")]:
            rejects(change(1, ["removed", 0, field], value), field)
        rejects(change(1, ["size_change_bytes"], 300), "size_change_bytes")
        rejects(change(1, ["note", "entries"], 0), "note")
        rejects(change(1, ["note", "bytes"], 5), "note")
        rejects(change(1, ["publication", "file_sync", "method"], "fsync" if WINDOWS else "flush_file_buffers"),
                "method")
        rejects(change(1, ["publication", "namespace_sync", "method"], "full_fsync"), "method")
        rejects(change(1, ["destination", "display"], str(work / "elsewhere" / "a.attachments-removed.eml")), "display")

        output = work / "a.attachments-removed.eml"
        golden_path = contract / "golden" / "a.eml"
        expected_bytes = golden_path.read_bytes()
        golden_path.write_bytes(bytes([expected_bytes[0] ^ 1]) + expected_bytes[1:])
        rejects(check, "copy differs from golden")
        golden_path.write_bytes(expected_bytes)
        candidate = ordinary_file(output)
        value = published_identity(candidate)
        if value is not None:
            different = value[:-1] + ("1" if value[-1] == "0" else "0")
            rejects(change(1, ["publication", "candidate_identity", "value"], different),
                    "publication identity differs from copy")

        reparse = SimpleNamespace(st_mode=stat.S_IFREG, st_file_attributes=stat.FILE_ATTRIBUTE_REPARSE_POINT)
        rejects(lambda: require_ordinary(reparse, output), "expected an ordinary file")
        saved = contract / "saved-output"
        golden = output.read_bytes()
        output.replace(saved)
        try:
            try:
                output.symlink_to(saved)
            except OSError as error:
                if not WINDOWS or error.winerror != 1314:
                    raise
                print("Windows symlink control requires symlink permission. Reparse attribute control passed.")
            else:
                require(output.is_symlink() and output.read_bytes() == golden
                        and file_identity(output.stat()) == file_identity(candidate),
                        "link control did not preserve the followed file and bytes")
                rejects(check, "expected an ordinary file")
        finally:
            if output.is_symlink():
                output.unlink()
            saved.replace(output)

        link = contract / "linked-output"
        os.link(output, link)
        try:
            linked = ordinary_file(output)
            require(linked.st_nlink == 2 and file_identity(linked) == file_identity(candidate)
                    and file_identity(ordinary_file(link)) == file_identity(candidate) and output.read_bytes() == golden,
                    "hard link control did not preserve the published identity and bytes")
            rejects(check, "expected a single-link copy")
        finally:
            link.unlink()

        source = work / "a.eml"
        before = ordinary_file(source)
        replacement = contract / "replacement"
        original = source.read_bytes()
        mode = stat.S_IMODE(before.st_mode)
        source.chmod(mode ^ (stat.S_IWRITE if WINDOWS else stat.S_IXUSR))
        try:
            altered = ordinary_file(source)
            require(original_permissions(altered) != original_permissions(before)
                    and file_identity(altered) == file_identity(before)
                    and altered.st_mtime_ns == before.st_mtime_ns and source.read_bytes() == original,
                    "permission control did not isolate the permission change")
            rejects(check, f"original {SOURCE_PERMISSION} changed")
        finally:
            source.chmod(mode)
        replacement.write_bytes(original)
        os.utime(replacement, ns=(before.st_atime_ns, before.st_mtime_ns))
        saved = contract / "saved-source"
        source.replace(saved)
        replacement.replace(source)
        try:
            after = ordinary_file(source)
            require(file_identity(after) != file_identity(before) and source.read_bytes() == original
                    and after.st_mtime_ns == before.st_mtime_ns, "replacement control changed more than file identity")
            rejects(check, "original file identity changed")
        finally:
            saved.replace(source)
        check()

        name = "48-multiple-attachments.eml"
        source = (sample / "inputs" / name).read_bytes()
        golden = (sample / "golden" / name).read_bytes()
        removed = [dict(section=section, content_type="text/plain", filename=None, encoded_bytes=1, decoded_bytes=None, sha256_decoded=None, reason="attachment")
                   for section in ("2", "4")]
        _, change = scenario("created-attachment.jsonl", source, "edited", ["2", "4"], golden,
                             details=dict(removed=removed), removed=removed)
        rejects(change(1, ["removed_bytes"], 10), "removed_bytes")
    print("CLI smoke negative controls passed")


def main():
    repo = Path(sys.argv[1]).resolve()
    operands = sys.argv[2:]
    if operands == ["--self-test"]:
        self_test(repo)
        return
    require(len(operands) == 2, "expected a CLI executable and contract directory")
    cli, contract = (Path(operand).resolve() for operand in operands)
    manifest = expectations(contract)
    cargo = (repo / "Cargo.toml").read_text(encoding="utf-8")
    _, marker, package = cargo.partition("[workspace.package]\n")
    require(marker, "workspace package section missing")
    match = re.search(r'^version = "([^"]+)"$', package.split("\n[", 1)[0], re.MULTILINE)
    require(match, "workspace package version missing")
    version = match[1]
    release = read_version([cli])
    version_matches(release, version, os.environ.get("EML_SOURCE_REVISION"))
    pending_cases = [name for name, (_, _, _, pending) in manifest.items() if pending]
    for name in pending_cases:
        print(f"pending WP1: {name}")
    for name, (status, facts, details, pending) in manifest.items():
        if pending:
            continue
        with tempfile.TemporaryDirectory() as work:
            try:
                qualify([cli], contract, version, name, status, facts, details, Path(work).resolve())
            except (KeyError, OSError, TypeError, ValueError) as exc:
                raise ValueError(f"{name}: {exc}") from exc
    print(f"{release}\ncli smoke ok: {len(manifest) - len(pending_cases)} inputs, {len(pending_cases)} pending")


try:
    main()
except (OSError, ValueError, subprocess.SubprocessError) as exc:
    detail = str(exc)
    ellipsis = "..." if len(detail) > DIAGNOSTIC_CHARS else ""
    sys.exit(f"CLI smoke failed: {detail[:DIAGNOSTIC_CHARS]}{ellipsis}")
PY
