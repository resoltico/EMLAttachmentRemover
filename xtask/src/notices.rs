use crate::{Result, capture, tool};
use serde_json::Value;
use std::{collections::BTreeMap, fs, io::Write, path::Path, process::Command};

const SLINT_GRAPHICS_NOTICE: &str = "legal/slint/graphics-notices.txt";

// Git blob IDs of the upstream graphics reviewed for attribution.
const SLINT_GRAPHICS: [(&str, &str); 3] = [
    (
        "widgets/common/MadeWithSlint-logo-light.svg",
        "a3b0e8429c528b39ad47f6176c23bc02e0cb5a49",
    ),
    (
        "widgets/common/MadeWithSlint-logo-dark.svg",
        "6801acc556e14061dee904b1a2fee7b0c700baec",
    ),
    (
        "widgets/cupertino/_arrow_forward.svg",
        "cfd48a7aadc46a013b912cd123276b07de79eb30",
    ),
];

fn check_slint_notice(
    text: &str,
    version: &str,
    slint_commit: &str,
    compiler_commit: &str,
    digests: &BTreeMap<&str, String>,
) -> Result<()> {
    let mut mismatches = Vec::new();
    let heading = text.lines().next().unwrap_or_default();
    let expected = format!("Slint {version} embedded widget graphics");
    if heading != expected {
        mismatches.push(format!("Line 1 says {heading:?}. Expected {expected:?}."));
    }
    if slint_commit != compiler_commit {
        mismatches.push(format!(
            "slint uses commit {slint_commit}, but i-slint-compiler uses {compiler_commit}."
        ));
    }
    let mut links = text.split("slint-ui/slint/blob/").skip(1).peekable();
    if links.peek().is_none() {
        mismatches
            .push("The notice is missing a Slint source link with the reviewed commit.".into());
    }
    for link in links {
        let commit = link.split('/').next().unwrap_or_default();
        if commit != slint_commit {
            mismatches.push(format!(
                "A Slint source link uses commit {commit:?}. Expected {slint_commit}."
            ));
        }
    }
    for (path, expected) in SLINT_GRAPHICS {
        match digests.get(path) {
            Some(actual) if actual == expected => {}
            Some(actual) => mismatches.push(format!(
                "{path} has blob ID {actual}. Expected the reviewed blob ID {expected}."
            )),
            None => mismatches.push(format!("The blob ID for {path} is missing.")),
        }
    }
    if mismatches.is_empty() {
        return Ok(());
    }
    Err(format!(
        "Slint graphics notice refused ({SLINT_GRAPHICS_NOTICE}). Review the upstream attribution as described in docs/release.md.\n{}",
        mismatches.join("\n")
    )
    .into())
}

pub(crate) fn reviewed_slint_notice() -> Result<String> {
    let metadata: Value = serde_json::from_str(&capture(Command::new("cargo").args([
        "metadata",
        "--locked",
        "--format-version",
        "1",
    ]))?)?;
    let packages = metadata["packages"]
        .as_array()
        .ok_or("Cargo metadata did not report packages")?;
    let slint = slint_package(packages, "slint")?;
    let slint_commit = slint.commit()?;
    let compiler = slint_package(packages, "i-slint-compiler")?;
    let compiler_commit = compiler.commit()?;
    let mut digests = BTreeMap::new();
    for (path, _) in SLINT_GRAPHICS {
        // Compute SHA-1 blob IDs independently of any surrounding Git repository.
        let digest = capture(
            Command::new("git")
                .args(["--git-dir=", "hash-object", "--no-filters", "--"])
                .arg(compiler.directory.join(path)),
        )?;
        digests.insert(path, digest);
    }
    let text = fs::read_to_string(SLINT_GRAPHICS_NOTICE).map_err(|error| {
        format!("Required upstream license material {SLINT_GRAPHICS_NOTICE}: {error}")
    })?;
    check_slint_notice(
        &text,
        slint.version,
        &slint_commit,
        &compiler_commit,
        &digests,
    )?;
    Ok(text)
}

struct SlintPackage<'a> {
    version: &'a str,
    directory: &'a Path,
}

impl SlintPackage<'_> {
    fn commit(&self) -> Result<String> {
        let path = self.directory.join(".cargo_vcs_info.json");
        let read = || -> Result<String> {
            let metadata: Value = serde_json::from_slice(&fs::read(&path)?)?;
            let sha = metadata["git"]["sha1"].as_str().ok_or("missing git.sha1")?;
            if sha.len() != 40 || !sha.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return Err("invalid git.sha1".into());
            }
            Ok(sha.to_owned())
        };
        read().map_err(|error| {
            format!("Slint package revision in {}: {error}", path.display()).into()
        })
    }
}

fn slint_package<'a>(packages: &'a [Value], name: &str) -> Result<SlintPackage<'a>> {
    let mut matches = packages.iter().filter(|package| package["name"] == name);
    let Some(package) = matches.next() else {
        return Err(format!("Cargo metadata did not report the locked {name} package").into());
    };
    if matches.next().is_some() {
        return Err(format!("Cargo metadata reported multiple locked {name} packages").into());
    }
    let version = package["version"]
        .as_str()
        .ok_or_else(|| format!("Cargo metadata did not report a version for {name}"))?;
    let directory = package["manifest_path"]
        .as_str()
        .and_then(|path| Path::new(path).parent())
        .ok_or_else(|| format!("Cargo metadata did not report a manifest directory for {name}"))?;
    Ok(SlintPackage { version, directory })
}

pub(crate) fn write(app: bool, target: &str, out: &Path) -> Result<()> {
    let slint_notice = app.then(reviewed_slint_notice).transpose()?;
    tool("cargo-about", "cargo_about")?;
    let package = if app { "eml-gui" } else { "eml-cli" };
    let mut command = Command::new("cargo");
    command
        .args([
            "about",
            "generate",
            "--fail",
            "--locked",
            "--config",
            "legal/about.toml",
            "--manifest-path",
        ])
        .arg(format!("crates/{package}/Cargo.toml"));
    command.args(["--target", target]);
    if app {
        command.args([
            "--no-default-features",
            "--features",
            "desktop renderer-software",
        ]);
    }
    command.arg("legal/about.hbs");
    // Keep cargo-about's diagnostics visible, including incomplete license sources.
    let result = command.stderr(std::process::Stdio::inherit()).output()?;
    if !result.status.success() {
        return Err(format!("cargo-about failed: {}", result.status).into());
    }
    if result.stdout.is_empty() {
        return Err("cargo-about produced no notices".into());
    }
    let mut texts = vec![result.stdout];
    if let Some(slint_notice) = slint_notice {
        texts.push(format!("Upstream legal material: {SLINT_GRAPHICS_NOTICE}\n\n").into_bytes());
        texts.push(slint_notice.into_bytes());
        // These upstream attribution files are absent from the registry packages
        // or cargo-about's selected text. Keep their complete terms with the app.
        for path in [
            "legal/slint/CC-BY-ND-4.0.txt",
            "legal/upstream/accesskit/LICENSE-MIT-23f18e03dc49.txt",
            "legal/upstream/accesskit/LICENSE-APACHE-62c7a1e35f56.txt",
            "legal/upstream/objc2/LICENSE-e353f37b12ae.txt",
            "legal/objc2/LICENSE.md",
            "legal/upstream/lyon/LICENSE-MIT-80f275e90d79.txt",
            "legal/upstream/rspolib/LICENSE-4fe9b5fce8fd.txt",
            "legal/upstream/taffy/LICENSE-f97daf1a0124.txt",
        ] {
            let text = fs::read(path)
                .map_err(|error| format!("Required upstream license material {path}: {error}"))?;
            if text.is_empty() {
                return Err(format!("missing legal material: {path}").into());
            }
            texts.push(format!("Upstream legal material: {path}\n\n").into_bytes());
            texts.push(text);
        }
    }
    let sysroot = capture(Command::new("rustc").args(["--print", "sysroot"]))?;
    texts.push(fs::read(
        Path::new(&sysroot).join("share/doc/rust/COPYRIGHT.html"),
    )?);
    // Do not replace an owner's output. Dist writes into a fresh temporary stage.
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(out)?;
    for text in texts {
        file.write_all(&text)?;
        file.write_all(b"\n\n")?;
    }
    file.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const RELEASE: &str = "2.3.4";
    const COMMIT: &str = "1111111111111111111111111111111111111111";
    const OTHER_COMMIT: &str = "2222222222222222222222222222222222222222";
    const NOTICE: &str = concat!(
        "Slint 2.3.4 embedded widget graphics\n",
        "https://github.com/slint-ui/slint/blob/1111111111111111111111111111111111111111/REUSE.toml\n",
        "https://github.com/slint-ui/slint/blob/1111111111111111111111111111111111111111/logo/README.md\n",
    );

    fn reviewed_digests() -> BTreeMap<&'static str, String> {
        BTreeMap::from(SLINT_GRAPHICS.map(|(path, digest)| (path, digest.to_owned())))
    }

    #[test]
    fn matching_slint_notice_is_accepted() {
        check_slint_notice(NOTICE, RELEASE, COMMIT, COMMIT, &reviewed_digests()).unwrap();
    }

    #[test]
    fn wrong_notice_version_is_refused() {
        let refusal = check_slint_notice(NOTICE, "2.3.5", COMMIT, COMMIT, &reviewed_digests())
            .unwrap_err()
            .to_string();
        assert!(refusal.contains("Expected \"Slint 2.3.5 embedded widget graphics\"."));
    }

    #[test]
    fn wrong_commit_in_one_source_link_is_refused() {
        let notice = NOTICE.replacen(COMMIT, OTHER_COMMIT, 1);
        let refusal = check_slint_notice(&notice, RELEASE, COMMIT, COMMIT, &reviewed_digests())
            .unwrap_err()
            .to_string();
        assert!(refusal.contains(&format!("A Slint source link uses commit {OTHER_COMMIT:?}")));
    }

    #[test]
    fn notice_without_a_source_link_is_refused() {
        let notice = NOTICE.lines().next().unwrap();
        let refusal = check_slint_notice(notice, RELEASE, COMMIT, COMMIT, &reviewed_digests())
            .unwrap_err()
            .to_string();
        assert!(refusal.contains("The notice is missing a Slint source link"));
    }

    #[test]
    fn different_slint_package_commits_are_refused() {
        let refusal =
            check_slint_notice(NOTICE, RELEASE, COMMIT, OTHER_COMMIT, &reviewed_digests())
                .unwrap_err()
                .to_string();
        assert!(refusal.contains(&format!("i-slint-compiler uses {OTHER_COMMIT}")));
    }

    #[test]
    fn changed_embedded_graphic_is_refused() {
        let mut digests = reviewed_digests();
        let path = "widgets/cupertino/_arrow_forward.svg";
        digests.insert(path, OTHER_COMMIT.to_owned());
        let refusal = check_slint_notice(NOTICE, RELEASE, COMMIT, COMMIT, &digests)
            .unwrap_err()
            .to_string();
        assert!(refusal.contains(&format!("{path} has blob ID {OTHER_COMMIT}")));
    }
}
