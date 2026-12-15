use crate::{Result, capture, tool};
use serde_json::Value;
use std::{collections::BTreeMap, fs, io::Write, path::Path, process::Command};

const MUSL_COPYRIGHT: &str = "legal/upstream/musl/COPYRIGHT-1.2.5.txt";
const SLINT_GRAPHICS_NOTICE: &str = "legal/slint/graphics-notices.txt";
const SLINT_SOURCE_PATH: &str = "slint-ui/slint/blob/";

struct Attribution {
    name: &'static str,
    // Paths and Git blob IDs of the upstream graphics reviewed together.
    graphics: &'static [(&'static str, &'static str)],
    credit_and_license: &'static [&'static str],
    source_paths: &'static [&'static str],
    external_links: &'static [&'static str],
}

const SLINT_ATTRIBUTIONS: [Attribution; 2] = [
    Attribution {
        name: "AboutSlint badges",
        graphics: &[
            (
                "widgets/common/MadeWithSlint-logo-light.svg",
                "a3b0e8429c528b39ad47f6176c23bc02e0cb5a49",
            ),
            (
                "widgets/common/MadeWithSlint-logo-dark.svg",
                "6801acc556e14061dee904b1a2fee7b0c700baec",
            ),
        ],
        credit_and_license: &["SixtyFPS GmbH", "info@slint.dev", "CC-BY-ND-4.0"],
        source_paths: &["REUSE.toml", "logo/README.md"],
        external_links: &["https://creativecommons.org/licenses/by-nd/4.0/legalcode"],
    },
    Attribution {
        name: "Cupertino submenu arrow",
        graphics: &[(
            "widgets/cupertino/_arrow_forward.svg",
            "cfd48a7aadc46a013b912cd123276b07de79eb30",
        )],
        credit_and_license: &["Material Icons", "Apache-2.0"],
        source_paths: &["REUSE.toml"],
        external_links: &[
            "https://github.com/material-icons/material-icons/blob/master/LICENSE",
            "https://www.apache.org/licenses/LICENSE-2.0",
        ],
    },
];

fn reviewed_graphics() -> impl Iterator<Item = (&'static str, &'static str)> {
    SLINT_ATTRIBUTIONS
        .iter()
        .flat_map(|group| group.graphics.iter().copied())
}

fn check_attributions(text: &str, commit: &str, mismatches: &mut Vec<String>) {
    let lines: Vec<_> = text.lines().collect();
    let mut paragraphs: Vec<_> = lines.split(|line| line.trim().is_empty()).collect();
    for attribution in &SLINT_ATTRIBUTIONS {
        let index = paragraphs.iter().position(|paragraph| {
            paragraph.first().is_some_and(|heading| {
                attribution
                    .graphics
                    .iter()
                    .all(|(path, _)| heading.contains(path.rsplit('/').next().unwrap_or(path)))
            })
        });
        let Some(index) = index else {
            mismatches.push(format!(
                "The notice is missing the attribution entry for {}.",
                attribution.name
            ));
            continue;
        };
        let content = paragraphs.remove(index).join("\n");
        for &required in attribution.credit_and_license {
            if !content.contains(required) {
                mismatches.push(format!(
                    "The attribution for {} is missing {required:?}.",
                    attribution.name
                ));
            }
        }
        let source_links = attribution
            .source_paths
            .iter()
            .map(|path| format!("https://github.com/{SLINT_SOURCE_PATH}{commit}/{path}"));
        for required in source_links.chain(
            attribution
                .external_links
                .iter()
                .map(|link| (*link).to_owned()),
        ) {
            if !content.split_whitespace().any(|token| {
                token.trim_matches(['<', '>', '(', ')', '[', ']', '.', ',']) == required
            }) {
                mismatches.push(format!(
                    "The attribution for {} is missing the required link {required}.",
                    attribution.name
                ));
            }
        }
    }
}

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
    for link in text.split(SLINT_SOURCE_PATH).skip(1) {
        let commit = link.split('/').next().unwrap_or_default();
        if commit != slint_commit {
            mismatches.push(format!(
                "A Slint source link uses commit {commit:?}. Expected {slint_commit}."
            ));
        }
    }
    check_attributions(text, slint_commit, &mut mismatches);
    for (path, expected) in reviewed_graphics() {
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
    for (path, _) in reviewed_graphics() {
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
    let mut config = tempfile::Builder::new()
        .suffix(".toml")
        .tempfile_in(out.parent().ok_or("Notice output has no parent")?)?;
    config.write_all(&fs::read("legal/about.toml")?)?;
    if target.ends_with("-windows-msvc") {
        config.write_all(&fs::read("legal/about-windows.toml")?)?;
    }
    config.flush()?;
    let mut command = Command::new("cargo");
    command
        .args(["about", "generate", "--fail", "--locked", "--config"])
        .arg(config.path())
        .arg("--manifest-path")
        .arg(format!("crates/{package}/Cargo.toml"));
    command.args(["--target", target]);
    if app {
        command.args([
            "--no-default-features",
            "--features",
            "desktop renderer-software",
        ]);
    }
    // cargo-about refuses redirected stdout when launched from PowerShell.
    // Keep its output private until all notice checks have succeeded.
    let generated = tempfile::NamedTempFile::new()?.into_temp_path();
    command
        .arg("--output-file")
        .arg(&generated)
        .arg("legal/about.hbs");
    let result = command.output()?;
    std::io::stderr().lock().write_all(&result.stderr)?;
    if String::from_utf8_lossy(&result.stderr)
        .lines()
        .any(|line| line.contains("not present in the graph"))
    {
        return Err(
            "cargo-about found a clarification for a crate outside this product’s dependency graph"
                .into(),
        );
    }
    if !result.status.success() {
        return Err(format!("cargo-about failed: {}", result.status).into());
    }
    let notices = fs::read(&generated)?;
    if notices.is_empty() {
        return Err("cargo-about produced no notices".into());
    }
    let mut texts = vec![notices];
    if target.ends_with("-unknown-linux-musl") {
        texts.push(format!("Upstream legal material: {MUSL_COPYRIGHT}\n\n").into_bytes());
        texts.push(fs::read(MUSL_COPYRIGHT)?);
    }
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
    const NOTICE: &str = "\
Slint 2.3.4 embedded widget graphics

MadeWithSlint-logo-light.svg and MadeWithSlint-logo-dark.svg
Copyright © SixtyFPS GmbH <info@slint.dev>
CC-BY-ND-4.0 <https://creativecommons.org/licenses/by-nd/4.0/legalcode>
https://github.com/slint-ui/slint/blob/1111111111111111111111111111111111111111/REUSE.toml
https://github.com/slint-ui/slint/blob/1111111111111111111111111111111111111111/logo/README.md

Cupertino widget _arrow_forward.svg
Material Icons <https://github.com/material-icons/material-icons/blob/master/LICENSE>
Apache-2.0 <https://www.apache.org/licenses/LICENSE-2.0>
https://github.com/slint-ui/slint/blob/1111111111111111111111111111111111111111/REUSE.toml
";

    fn reviewed_digests() -> BTreeMap<&'static str, String> {
        reviewed_graphics()
            .map(|(path, digest)| (path, digest.to_owned()))
            .collect()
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
    fn appended_http_link_to_stale_commit_is_refused() {
        let stale_commit = "e436f546f71481d786cbc2a74316b1be1ef678c1";
        let notice =
            format!("{NOTICE}\nhttp://github.com/slint-ui/slint/blob/{stale_commit}/REUSE.toml\n");
        let refusal = check_slint_notice(&notice, RELEASE, COMMIT, COMMIT, &reviewed_digests())
            .unwrap_err()
            .to_string();
        assert!(refusal.contains(&format!("A Slint source link uses commit {stale_commit:?}")));
    }

    #[test]
    fn notice_with_only_one_graphic_group_is_refused() {
        let notice = NOTICE.split_once("\n\nCupertino widget").unwrap().0;
        let refusal = check_slint_notice(notice, RELEASE, COMMIT, COMMIT, &reviewed_digests())
            .unwrap_err()
            .to_string();
        assert!(refusal.contains("missing the attribution entry for Cupertino submenu arrow"));
    }

    #[test]
    fn link_for_one_group_cannot_satisfy_the_other_group() {
        let reuse_link = "https://github.com/slint-ui/slint/blob/1111111111111111111111111111111111111111/REUSE.toml";
        let notice = NOTICE.replacen(&format!("{reuse_link}\n"), "", 1);
        let refusal = check_slint_notice(&notice, RELEASE, COMMIT, COMMIT, &reviewed_digests())
            .unwrap_err()
            .to_string();
        assert!(refusal.contains(&format!(
            "AboutSlint badges is missing the required link {reuse_link}"
        )));
    }

    #[test]
    fn missing_credit_or_license_reference_is_refused() {
        for required in [
            "SixtyFPS GmbH",
            "https://creativecommons.org/licenses/by-nd/4.0/legalcode",
            "https://github.com/material-icons/material-icons/blob/master/LICENSE",
            "https://www.apache.org/licenses/LICENSE-2.0",
        ] {
            let notice = NOTICE.replacen(required, "omitted", 1);
            let refusal = check_slint_notice(&notice, RELEASE, COMMIT, COMMIT, &reviewed_digests())
                .unwrap_err()
                .to_string();
            assert!(refusal.contains(required), "{refusal}");
        }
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
