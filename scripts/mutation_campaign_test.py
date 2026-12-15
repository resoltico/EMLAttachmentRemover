"""Contract checks for the Weekly evidence command."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).with_name("check-mutation-campaign.py").resolve()
IDENTITY = {"revision": "test-revision", "run": "10", "attempt": "2"}
BUILD = {"phase": "Build", "process_status": "Success"}
TEST_SUCCESS = {"phase": "Test", "process_status": "Success"}
ENV = dict(os.environ, GITHUB_SHA=IDENTITY["revision"], GITHUB_RUN_ID="10",
           GITHUB_RUN_ATTEMPT="2", MUTATION_SHARD_COUNT="1")
TERMINAL = {
    "CaughtMutant": {"phase": "Test", "process_status": {"Failure": 101}},
    "MissedMutant": TEST_SUCCESS,
    "Timeout": {"phase": "Test", "process_status": "Timeout"},
}


class CampaignExitContract(unittest.TestCase):
    def verify(self, exit_code, *outcomes, test_phase=None):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            inventory = root / "mutation-inventory-10-2"
            inventory.mkdir()
            names = [f"case-{i}" for i in range(len(outcomes))]
            (inventory / "inventory.json").write_text(json.dumps({
                "identity": IDENTITY, "shards": [names],
            }))

            subprocess.run([sys.executable, SCRIPT, "stamp", "0", str(exit_code)],
                           cwd=root, env=ENV, check=True, capture_output=True)
            folder = root / "mutation-shard-0-10-2"
            (root / "mutants.out").rename(folder)
            (folder / "log").mkdir()
            (folder / "diff").mkdir()
            (folder / "log/baseline.log").touch()
            rows = [{
                "scenario": "Baseline", "summary": "Success",
                "log_path": "log/baseline.log", "phase_results": [BUILD, TEST_SUCCESS],
            }]
            for name, summary in zip(names, outcomes):
                log = f"log/{name}.log"
                diff = f"diff/{name}.diff"
                (folder / log).touch()
                (folder / diff).touch()
                rows.append({
                    "scenario": {"Mutant": {"name": name}}, "summary": summary,
                    "log_path": log, "diff_path": diff,
                    "phase_results": [BUILD, TERMINAL[summary] if test_phase is None else test_phase],
                })
            (folder / "outcomes.json").write_text(json.dumps({
                "end_time": "2026-12-01T00:00:00Z", "outcomes": rows,
            }))
            return subprocess.run(
                [sys.executable, SCRIPT, "verify", root, root / "jobs.json"],
                env=ENV, capture_output=True, text=True, check=False,
            )

    def test_missing_inventory_is_incomplete(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            result = subprocess.run(
                [sys.executable, SCRIPT, "verify", root, root / "jobs.json"],
                env=ENV, capture_output=True, text=True, check=False,
            )
        self.assertEqual(result.returncode, 2, result.stderr)
        self.assertIn("Incomplete mutation evidence", result.stderr)
        self.assertIn("inventory.json", result.stderr)

    def test_infrastructure_exit_with_clean_artifacts_is_incomplete(self):
        for status in (1, 4, 70, 143):
            with self.subTest(status=status):
                result = self.verify(status, "CaughtMutant")
                self.assertEqual(result.returncode, 2, result.stdout)
                self.assertIn(f"No valid completion exit from cargo-mutants ({status})", result.stdout)

    def test_failure_without_native_exit_is_incomplete(self):
        result = self.verify(0, "CaughtMutant", test_phase={"phase": "Test", "process_status": "Failure"})
        self.assertEqual(result.returncode, 2, result.stdout)
        self.assertIn("Unexpected phase process status", result.stdout)

    def test_outcome_exit_contradictions_are_incomplete(self):
        for status, outcomes, expected in (
            (2, ("CaughtMutant",), 0),
            (0, ("MissedMutant",), 2),
            (0, ("Timeout",), 3),
            (2, ("MissedMutant", "Timeout"), 3),
            (3, ("MissedMutant",), 2),
        ):
            with self.subTest(status=status, outcomes=outcomes):
                result = self.verify(status, *outcomes)
                self.assertEqual(result.returncode, 2, result.stdout)
                self.assertIn(f"exited {status} but terminal outcomes require {expected}", result.stdout)
                self.assertIn("Coverage: 0/1 shards", result.stdout)

    def test_clean_and_finding_exits_are_complete(self):
        for status, outcomes in (
            (0, ("CaughtMutant",)),
            (2, ("MissedMutant",)),
            (3, ("Timeout",)),
            (3, ("MissedMutant", "Timeout")),
        ):
            with self.subTest(status=status, outcomes=outcomes):
                result = self.verify(status, *outcomes)
                self.assertEqual(result.returncode, int(status != 0), result.stdout)
                self.assertIn("Coverage: 1/1 shards", result.stdout)


if __name__ == "__main__":
    unittest.main()
