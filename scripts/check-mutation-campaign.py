"""Validate one Weekly attempt against cargo-mutants discovery and results."""

import collections
import json
import os
from pathlib import Path
import re
import subprocess
import sys


def read_object(path):
    value = json.loads(path.read_text())
    if not isinstance(value, dict):
        raise ValueError(f"{path} must contain a JSON object")
    return value


def identity():
    return {
        "revision": os.environ["GITHUB_SHA"],
        "run": os.environ["GITHUB_RUN_ID"],
        "attempt": os.environ["GITHUB_RUN_ATTEMPT"],
    }


def artifact_suffix():
    return f'{os.environ["GITHUB_RUN_ID"]}-{os.environ["GITHUB_RUN_ATTEMPT"]}'


def names(records):
    result = [record["name"] for record in records]
    if not all(isinstance(name, str) and name for name in result):
        raise ValueError("Invalid mutant identity")
    if len(set(result)) != len(result):
        raise ValueError("Duplicate mutant identity")
    return result


def discover():
    mutants = json.load(sys.stdin)
    selected = names(mutants)
    count = int(os.environ["MUTATION_SHARD_COUNT"])
    if not 0 < count <= len(selected):
        raise ValueError("Discovery must select at least one mutant per shard")
    # cargo-mutants round-robin assigns the ordered discovery item i to i % count.
    plan = {"identity": identity(), "shards": [selected[i::count] for i in range(count)]}
    Path("inventory.json").write_text(json.dumps(plan) + "\n")
    with Path(os.environ["GITHUB_OUTPUT"]).open("a") as output:
        print(f"shards={json.dumps(list(range(count)))}", file=output)
    print(f"Discovered {len(selected)} mutations across {count} shards")


def stamp(shard, exit_code):
    directory = Path("mutants.out")
    directory.mkdir(exist_ok=True)
    metadata = {"identity": identity(), "shard": shard, "exit_code": exit_code}
    (directory / "attempt.json").write_text(json.dumps(metadata) + "\n")


def phase_signature(phases):
    signature = []
    for entry in phases:
        status = entry["process_status"]
        if isinstance(status, dict) and set(status) == {"Failure"}:
            if type(status["Failure"]) is not int or status["Failure"] == 0:
                raise ValueError("Invalid failed process status")
            status = "Failure"
        elif status not in ("Success", "Timeout"):
            raise ValueError("Unexpected phase process status")
        signature.append((entry["phase"], status))
    return tuple(signature)


BUILD_OK = ("Build", "Success")
TEST_OK = ("Test", "Success")
TERMINAL_PHASES = {
    "CaughtMutant": {(BUILD_OK, ("Test", "Failure"))},
    "MissedMutant": {(BUILD_OK, TEST_OK)},
    "Timeout": {(("Build", "Timeout"),), (BUILD_OK, ("Test", "Timeout"))},
    "Unviable": {(("Build", "Failure"),)},
}


def evidence_file(folder, path, subdirectory):
    path = Path(path)
    if len(path.parts) != 2 or path.parts[0] != subdirectory or ".." in path.parts:
        raise ValueError(f"Invalid {subdirectory} evidence path: {path}")
    if not (folder / path).is_file():
        raise ValueError(f"Missing {path}")


def verify_shard(folder, shard, expected):
    metadata = read_object(folder / "attempt.json")
    if (
        metadata["identity"] != identity()
        or type(metadata["shard"]) is not int
        or metadata["shard"] != shard
    ):
        raise ValueError("Wrong revision, run, attempt or shard")
    exit_code = metadata.get("exit_code")
    if type(exit_code) is not int or exit_code not in (0, 2, 3):
        raise ValueError(f"No valid completion exit from cargo-mutants ({exit_code!r})")

    report = read_object(folder / "outcomes.json")
    if not isinstance(report["end_time"], str) or not report["end_time"]:
        raise ValueError("Missing completion time")
    baseline = []
    outcomes = []
    counts = collections.Counter()
    for row in report["outcomes"]:
        scenario = row["scenario"]
        phases = phase_signature(row["phase_results"])
        summary = row["summary"]
        evidence_file(folder, row["log_path"], "log")
        if scenario == "Baseline":
            baseline.append(row)
            continue
        if summary not in TERMINAL_PHASES:
            raise ValueError(f"Unexpected mutation outcome {summary}")
        evidence_file(folder, row["diff_path"], "diff")
        if phases not in TERMINAL_PHASES[summary]:
            raise ValueError(f"{summary} conflicts with the recorded phases")
        outcomes.append(scenario["Mutant"])
        counts[summary] += 1

    if len(baseline) != 1:
        raise ValueError(f"Expected one baseline, found {len(baseline)}")
    base = baseline[0]
    if base["summary"] != "Success" or phase_signature(base["phase_results"]) != (BUILD_OK, TEST_OK):
        raise ValueError("Setup or baseline failed before the mutants were assessed")
    actual = set(names(outcomes))
    if actual != expected:
        raise ValueError(
            f"Discovery mismatch ({len(expected - actual)} missing, {len(actual - expected)} unexpected)"
        )
    expected_exit = 0
    if counts["Timeout"]:
        expected_exit = 3
    elif counts["MissedMutant"]:
        expected_exit = 2
    if exit_code != expected_exit:
        raise ValueError(
            f"cargo-mutants exited {exit_code} but terminal outcomes require {expected_exit}"
        )
    return counts


def missing_reason(shard, jobs):
    job = jobs.get(f"Mutation shard {shard}")
    if job is None:
        return "No job evidence"
    # The jobs endpoint exposes step state but omits GitHub's runner-loss reason.
    # Read check annotations for missing artifacts, and only attribute proven loss.
    try:
        data = subprocess.check_output(
            ["gh", "api", "--paginate", "--slurp", job["check_run_url"] + "/annotations"],
            text=True,
        )
        if any(
            "hosted runner lost communication" in annotation["message"].lower()
            for page in json.loads(data)
            for annotation in page
        ):
            return "Hosted runner lost communication"
    except (KeyError, OSError, ValueError, subprocess.CalledProcessError):
        pass
    if job.get("conclusion") == "cancelled":
        return "Cancelled"
    for step in job.get("steps", []):
        if step["conclusion"] == "failure":
            return f"Failed step {step['name']}"
    return f"Artifact missing ({job.get('conclusion', 'unknown job conclusion')})"


def verify(directory, job_file):
    suffix = artifact_suffix()
    plan = read_object(directory / f"mutation-inventory-{suffix}" / "inventory.json")
    if plan["identity"] != identity():
        raise ValueError("Inventory belongs to another revision, run or attempt")
    shards = plan["shards"]
    if len(shards) != int(os.environ["MUTATION_SHARD_COUNT"]) or not all(shards):
        raise ValueError("Incomplete discovery inventory")
    expected = [set(shard) for shard in shards]
    total = sum(map(len, shards))
    if total != len(set.union(*expected)):
        raise ValueError("Duplicate mutant in discovery inventory")
    jobs = {}
    if job_file.is_file():
        for page in json.loads(job_file.read_text()):
            for job in page["jobs"]:
                jobs[job["name"]] = job

    artifacts = {}
    for folder in directory.glob("mutation-shard-*"):
        match = re.fullmatch(rf"mutation-shard-(0|[1-9]\d*)-{re.escape(suffix)}", folder.name)
        if not match:
            raise ValueError(f"Unexpected shard artifact name {folder.name}")
        shard = int(match[1])
        if shard in artifacts or not 0 <= shard < len(expected):
            raise ValueError(f"Duplicate or unexpected shard {shard}")
        artifacts[shard] = folder

    complete = 0
    totals = collections.Counter()
    for shard, selection in enumerate(expected):
        try:
            if shard not in artifacts:
                raise ValueError(missing_reason(shard, jobs))
            result = verify_shard(artifacts[shard], shard, selection)
            totals.update(result)
            complete += 1
            print(f"Shard {shard}: {len(selection)} terminal outcomes")
        except (OSError, ValueError, TypeError, KeyError) as error:
            print(f"Shard {shard} incomplete: {error}")

    print(
        f"Coverage: {complete}/{len(shards)} shards, {sum(totals.values())}/{total} mutants"
        f" | caught {totals['CaughtMutant']} | survivors {totals['MissedMutant']}"
        f" | timeouts {totals['Timeout']} | unviable {totals['Unviable']}"
    )
    return 2 if complete != len(shards) else int(bool(totals["MissedMutant"] or totals["Timeout"]))


if __name__ == "__main__":
    try:
        command, *args = sys.argv[1:]
        if command == "discover":
            discover()
        elif command == "stamp":
            shard, exit_code = map(int, args)
            stamp(shard, exit_code)
        elif command == "verify":
            sys.exit(verify(Path(args[0]), Path(args[1])))
        else:
            raise ValueError(f"Unknown command {command}")
    except (OSError, ValueError, TypeError, KeyError) as error:
        print(f"Incomplete mutation evidence: {error}", file=sys.stderr)
        sys.exit(2)
