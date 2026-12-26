//! Gate input selection and failure propagation; external analyzers are stubbed.
#![cfg(unix)]
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
};
fn script(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../scripts")
        .join(name)
}
fn git(root: &Path, args: &[&str]) {
    assert!(
        Command::new("git")
            .current_dir(root)
            .args(args)
            .output()
            .unwrap()
            .status
            .success()
    );
}
fn repository() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    git(root.path(), &["init", "-q"]);
    git(root.path(), &["config", "user.name", "Gate Fixture"]);
    git(
        root.path(),
        &["config", "user.email", "gate@example.invalid"],
    );
    root
}
fn put(root: &Path, name: &str, text: &str) {
    let p = root.join(name);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}
#[test]
fn full_ci_uses_the_pr_merge_base_and_counts_removed_qualification_inputs() {
    let root = repository();
    let root = root.path();
    put(root, "docs/guide.md", "Baseline docs.\n");
    put(root, "xtask/tools.toml", "Baseline tools.\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "baseline"]);
    git(root, &["branch", "baseline"]);
    git(root, &["switch", "-qc", "upstream"]);
    put(root, "xtask/tools.toml", "Upstream tools.\n");
    git(root, &["commit", "-qam", "upstream qualification change"]);
    git(root, &["switch", "-qc", "topic", "baseline"]);
    let tier = |base| {
        Command::new("bash")
            .arg(script("ci-scope.sh"))
            .args(["tier", base, "HEAD"])
            .current_dir(root)
            .output()
            .unwrap()
    };
    put(root, "docs/guide.md", "Revised docs.\n");
    git(root, &["commit", "-qam", "docs change"]);
    let docs = tier("upstream");
    assert!(docs.status.success());
    assert_eq!(docs.stdout, b"false\n");
    git(root, &["mv", "xtask/tools.toml", "moved-tools.toml"]);
    git(root, &["commit", "-qm", "move qualification input out"]);
    let moved = tier("upstream");
    assert!(moved.status.success());
    assert_eq!(moved.stdout, b"true\n");
    for path in [
        "Cargo.toml",
        "rust-toolchain.toml",
        ".cargo/config.toml",
        "artwork/app-icon/EML.icns",
        "legal/NOTICE",
        "scripts/smoke-linux-release.sh",
        "tests/contract/mime/inputs/fixture.eml",
    ] {
        git(root, &["switch", "-qC", "build-input", "baseline"]);
        put(root, path, "A changed qualification input.\n");
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "change qualification input"]);
        let result = tier("upstream");
        assert!(result.status.success(), "{path}");
        assert_eq!(result.stdout, b"true\n", "{path}");
    }
    assert!(!tier("missing-revision").status.success());
}

#[test]
fn ci_result_only_accepts_skipped_jobs_that_were_excluded_by_the_tier() {
    let check = |full, release, jobs: &[&str]| {
        Command::new("bash")
            .arg(script("ci-scope.sh"))
            .args(["require", full, release])
            .args(jobs)
            .output()
            .unwrap()
            .status
            .success()
    };
    let modes = [
        (
            "false",
            "false",
            ["success", "skipped", "skipped", "skipped"],
        ),
        (
            "true",
            "false",
            ["skipped", "success", "success", "success"],
        ),
        ("true", "true", ["skipped", "skipped", "skipped", "success"]),
    ];
    for (full, release, tail) in modes {
        let mut results = ["success"; 7];
        results[3..].copy_from_slice(&tail);
        assert!(check(full, release, &results));
        for (index, expected) in results.into_iter().enumerate() {
            for unexpected in ["success", "skipped", "failure", "cancelled", ""] {
                if unexpected != expected {
                    let mut incorrect = results;
                    incorrect[index] = unexpected;
                    assert!(!check(full, release, &incorrect));
                }
            }
        }
        assert!(!check("", release, &results));
        assert!(!check(full, "", &results));
        assert!(!check("false", "true", &results));
    }
}

#[test]
fn shell_lint_includes_new_files_and_fails_closed_on_listing_or_analyzer_failure() {
    let root = repository();
    let root = root.path();
    put(root, "scripts/old.sh", "#!/bin/sh\n");
    git(root, &["add", "."]);
    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    let stub = bin.join("shellcheck");
    fs::write(
        &stub,
        "#!/bin/sh\nfor arg do case $arg in *new*) exit 42;; esac; done\n",
    )
    .unwrap();
    fs::set_permissions(&stub, fs::Permissions::from_mode(0o700)).unwrap();
    let run = |dir: &Path| {
        Command::new("bash")
            .arg(script("check-shell.sh"))
            .current_dir(dir)
            .env(
                "PATH",
                format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()),
            )
            .output()
            .unwrap()
    };
    assert!(run(root).status.success());
    put(root, "scripts/new file.sh", "#!/bin/sh\n");
    assert_eq!(run(root).status.code(), Some(42));
    let outside = tempfile::tempdir().unwrap();
    assert!(!run(outside.path()).status.success());
    fs::remove_file(root.join("scripts/old.sh")).unwrap();
    fs::remove_file(root.join("scripts/new file.sh")).unwrap();
    assert!(!run(root).status.success());
}
#[test]
fn tool_pins_come_from_the_invoking_workspace_and_reject_multiline_values() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    put(
        root,
        "Cargo.toml",
        "[workspace]\nmembers=[\"member\"]\nresolver=\"3\"\n",
    );
    put(
        root,
        "member/Cargo.toml",
        "[package]\nname=\"tool-pin-fixture\"\nversion=\"0.0.0\"\nedition=\"2024\"\n",
    );
    put(root, "member/src/lib.rs", "");
    put(
        root,
        "xtask/tools.toml",
        "[versions]\nactionlint=\"9.8.7\"\n",
    );
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_xtask"))
            .arg("tool-versions")
            .current_dir(root.join("member"))
            .output()
            .unwrap()
    };
    let result = run();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(result.stdout, b"actionlint=9.8.7\n");
    put(
        root,
        "xtask/tools.toml",
        "[versions]\nactionlint=\"9.8.7\\nother=value\"\n",
    );
    assert!(!run().status.success());
}

#[test]
fn plain_build_tracks_packed_worktree_revision_and_ignores_ancestor_git() {
    let root = repository();
    let root = root.path();
    let package = "crates/revision-fixture";
    put(
        root,
        "Cargo.toml",
        "[workspace]\nmembers=[\"crates/revision-fixture\"]\nresolver=\"3\"\n",
    );
    put(
        root,
        &format!("{package}/Cargo.toml"),
        "[package]\nname=\"revision-fixture\"\nversion=\"0.0.0\"\nedition=\"2024\"\n",
    );
    put(
        root,
        &format!("{package}/src/main.rs"),
        "fn main() { print!(\"{}\", env!(\"EML_SOURCE_REVISION\")); }\n",
    );
    put(
        root,
        &format!("{package}/build.rs"),
        include_str!("../../crates/eml-core/build.rs"),
    );
    put(
        root,
        &format!("{package}/build_input.rs"),
        include_str!("../../crates/eml-core/build_input.rs"),
    );
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "revision fixture"]);

    let scratch = tempfile::tempdir().unwrap();
    let linked = scratch.path().join("linked");
    git(
        root,
        &[
            "worktree",
            "add",
            "-qb",
            "linked-test",
            linked.to_str().unwrap(),
        ],
    );
    git(root, &["pack-refs", "--all", "--prune"]);
    assert!(!root.join(".git/refs/heads/linked-test").exists());

    let commit = || {
        let output = Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(&linked)
            .output()
            .unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    let reported = |directory: &Path, revision: Option<&str>| {
        let mut cargo = Command::new("cargo");
        cargo
            .args(["run", "--quiet", "--offline"])
            .current_dir(directory)
            .env("CARGO_TARGET_DIR", scratch.path().join("artifacts"))
            .env_remove("EML_SOURCE_REVISION");
        if let Some(revision) = revision {
            cargo.env("EML_SOURCE_REVISION", revision);
        }
        let output = cargo.output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    let first = commit();
    assert_eq!(reported(&linked, None), first);
    git(
        &linked,
        &["commit", "-qm", "advance linked ref", "--allow-empty"],
    );
    let second = commit();
    assert_ne!(first, second);
    assert_eq!(reported(&linked, None), second);
    assert_eq!(reported(&linked, Some(&"a".repeat(40))), "a".repeat(40));

    let extracted = root.join("extracted");
    for path in [
        "Cargo.toml",
        &format!("{package}/Cargo.toml"),
        &format!("{package}/src/main.rs"),
        &format!("{package}/build.rs"),
        &format!("{package}/build_input.rs"),
    ] {
        put(
            &extracted,
            path,
            &fs::read_to_string(root.join(path)).unwrap(),
        );
    }
    assert_eq!(reported(&extracted, None), "");
}

#[test]
fn source_archive_lists_untracked_paths_on_separate_escaped_lines() {
    let root = repository();
    let root = root.path();
    put(root, "Cargo.toml", "[workspace]\nresolver=\"3\"\n");
    git(root, &["add", "Cargo.toml"]);
    git(root, &["commit", "-qm", "source fixture"]);
    put(root, "example-a", "");
    put(root, "example-b\ncontinued", "");
    let output = tempfile::tempdir().unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["source", "--out"])
        .arg(output.path())
        .current_dir(root)
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert_eq!(fs::read_dir(output.path()).unwrap().count(), 0);
    let stderr = String::from_utf8(result.stderr).unwrap();
    assert!(!stderr.contains('\0'));
    assert!(
        stderr.ends_with("  \"example-a\"\n  \"example-b\\ncontinued\"\n"),
        "{stderr}"
    );
}

#[test]
fn source_capture_rejects_inputs_changed_during_vendoring() {
    for mutation in ["none", "bytes", "index", "untracked", "new-tracked"] {
        let root = repository();
        let root = root.path();
        put(root, "Cargo.toml", "[workspace]\nresolver=\"3\"\n");
        put(root, ".cargo/config.toml", "");
        put(root, "data.txt", "original source\n");
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "source fixture"]);
        let tools = tempfile::tempdir().unwrap();
        let cargo = tools.path().join("cargo");
        fs::write(
            &cargo,
            r#"#!/bin/sh
set -eu
case "$1" in
  locate-project) printf '%s/Cargo.toml\n' "$SOURCE_FIXTURE" ;;
  vendor)
    case "$SOURCE_MUTATION" in
      bytes) printf 'changed\n' >> "$SOURCE_FIXTURE/data.txt" ;;
      index) git -C "$SOURCE_FIXTURE" update-index --chmod=+x data.txt ;;
      untracked) printf 'late input\n' > "$SOURCE_FIXTURE/late.txt" ;;
      new-tracked)
        printf 'late input\n' > "$SOURCE_FIXTURE/late.txt"
        git -C "$SOURCE_FIXTURE" add late.txt
        ;;
      none) : ;;
      *) exit 72 ;;
    esac
    ;;
  *) exit 73 ;;
esac
"#,
        )
        .unwrap();
        fs::set_permissions(&cargo, fs::Permissions::from_mode(0o700)).unwrap();
        let output = tempfile::tempdir().unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_xtask"))
            .args(["source", "--out"])
            .arg(output.path())
            .current_dir(root)
            .env("SOURCE_FIXTURE", root)
            .env("SOURCE_MUTATION", mutation)
            .env_remove("EML_SOURCE_REVISION")
            .env_remove("SOURCE_DATE_EPOCH")
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    tools.path().display(),
                    std::env::var("PATH").unwrap()
                ),
            )
            .output()
            .unwrap();
        let archives = fs::read_dir(output.path()).unwrap().count();
        assert_eq!(
            result.status.success(),
            mutation == "none",
            "{mutation}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(archives, usize::from(mutation == "none"), "{mutation}");
        if mutation != "none" {
            assert!(
                String::from_utf8_lossy(&result.stderr).contains("changed while vendoring"),
                "{mutation}: {}",
                String::from_utf8_lossy(&result.stderr)
            );
        }
    }
}
