//! Source/configuration checks shared by local CI and the hosted lint job.
use crate::{Result, run as command, tool};
use std::process::Command;

const CLI_DEPENDENCY_TARGETS: [&str; 4] = [
    "x86_64-unknown-linux-musl",
    "aarch64-unknown-linux-musl",
    "x86_64-pc-windows-msvc",
    "aarch64-pc-windows-msvc",
];

pub(crate) fn run() -> Result<()> {
    command(Command::new("cargo").args(["fmt", "--all", "--check"]))?;
    for (name, key) in [
        ("cargo-deny", "cargo_deny"),
        ("actionlint", "actionlint"),
        ("shellcheck", "shellcheck"),
    ] {
        tool(name, key)?;
    }
    crate::notices::reviewed_slint_notice()?;
    // Refresh the shared advisory database and each workspace's registry data
    // before checking the graphs against the same snapshot.
    command(Command::new("cargo").args(["deny", "--locked", "fetch", "db", "index"]))?;
    command(Command::new("cargo").args([
        "deny",
        "--manifest-path",
        "fuzz/Cargo.toml",
        "--locked",
        "fetch",
        "index",
    ]))?;
    // Native backends are platform selections, not an all-features union.
    // Headless covers macOS/Linux; Windows audits core and CLI only.
    for (features, targets) in [
        (
            "eml-gui/renderer-software",
            &[
                "aarch64-apple-darwin",
                "x86_64-apple-darwin",
                "x86_64-unknown-linux-gnu",
                "aarch64-unknown-linux-gnu",
            ][..],
        ),
        (
            "eml-gui/desktop,eml-gui/renderer-software",
            &["aarch64-apple-darwin", "x86_64-apple-darwin"][..],
        ),
        (
            "eml-gui/desktop,eml-gui/renderer-skia",
            &["aarch64-apple-darwin", "x86_64-apple-darwin"][..],
        ),
        (
            "eml-gui/desktop,eml-gui/renderer-software,eml-gui/renderer-skia",
            &["aarch64-apple-darwin", "x86_64-apple-darwin"][..],
        ),
    ] {
        for target in targets {
            dependency_graph(features, target)?;
        }
    }
    for target in CLI_DEPENDENCY_TARGETS {
        command(Command::new("cargo").args([
            "deny",
            "--manifest-path",
            "crates/eml-cli/Cargo.toml",
            "--locked",
            "--offline",
            "--target",
            target,
            "check",
        ]))?;
    }
    command(Command::new("cargo").args([
        "deny",
        "--manifest-path",
        "fuzz/Cargo.toml",
        "--locked",
        "--offline",
        "check",
    ]))?;
    command(Command::new("cargo").args([
        "clippy",
        "--locked",
        "--manifest-path",
        "fuzz/Cargo.toml",
        "--all-targets",
    ]))?;
    command(Command::new("python3").args([
        "-m",
        "unittest",
        "discover",
        "-s",
        "install",
        "-p",
        "*_test.py",
    ]))?;
    command(Command::new("python3").arg("install/check-sync.py"))?;
    command(Command::new("python3").arg("scripts/mutation_campaign_test.py"))?;
    command(Command::new("bash").args(["scripts/smoke-cli.sh", "--self-test"]))?;
    let analyzer = crate::tools::read()?
        .get("psscriptanalyzer")
        .ok_or("missing psscriptanalyzer tool pin")?
        .to_owned();
    command(Command::new("pwsh").args([
        "-NoProfile",
        "-File",
        "install/lint.ps1",
        "-RequiredVersion",
        &analyzer,
    ]))?;
    command(&mut Command::new("actionlint"))?;
    command(Command::new("bash").arg("scripts/check-shell.sh"))?;
    command(Command::new("bash").arg("scripts/check-budget.sh"))
}

fn dependency_graph(features: &str, target: &str) -> Result<()> {
    command(Command::new("cargo").args([
        "deny",
        "--locked",
        "--offline",
        "--no-default-features",
        "--features",
        features,
        "--target",
        target,
        "check",
    ]))
}
