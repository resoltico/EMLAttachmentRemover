//! Embed the supplied revision or the commit of this workspace checkout.
mod build_input;

use std::{path::Path, process::Command};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=build_input.rs");
    println!("cargo:rerun-if-env-changed=EML_SOURCE_REVISION");
    let supplied = match std::env::var("EML_SOURCE_REVISION") {
        Ok(value) => value,
        Err(std::env::VarError::NotPresent) => String::new(),
        Err(error) => return Err(error.into()),
    };
    let revision = if supplied.is_empty() {
        checkout_revision(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap_or_default()
    } else {
        build_input::revision(&supplied)?;
        supplied
    };
    println!("cargo:rustc-env=EML_SOURCE_REVISION={revision}");
    Ok(())
}

fn checkout_revision(manifest_directory: &Path) -> Option<String> {
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .arg("-C")
            .arg(manifest_directory)
            .args(args)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_COMMON_DIR")
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let stdout = String::from_utf8(output.stdout).ok()?;
        Some(stdout.trim_end_matches(['\n', '\r']).to_owned())
    };
    let workspace = manifest_directory.join("../..").canonicalize().ok()?;
    let top = git(&["rev-parse", "--show-toplevel"])?;
    if Path::new(&top).canonicalize().ok()? != workspace {
        return None;
    }

    let git_path = |name: &str| git(&["rev-parse", "--path-format=absolute", "--git-path", name]);
    watch(Path::new(&git_path("HEAD")?))?;
    // Linked worktrees resolve HEAD in their own git-dir and refs in the common
    // dir. A packed ref can gain a loose file when HEAD changes, so observe its
    // closest existing parent until that file exists.
    if let Some(reference) = git(&["symbolic-ref", "-q", "HEAD"]) {
        let path = git_path(&reference)?;
        let existing = Path::new(&path).ancestors().find(|path| path.exists())?;
        watch(existing)?;
    }
    let packed = git_path("packed-refs")?;
    if Path::new(&packed).is_file() {
        watch(Path::new(&packed))?;
    }
    // Watch the worktree pointer file without recursively including the
    // unrelated objects and logs of a checkout's .git directory.
    let marker = workspace.join(".git");
    if marker.is_file() {
        watch(&marker)?;
    }
    let revision = git(&["rev-parse", "--verify", "HEAD"])?;
    build_input::revision(&revision).ok()?;
    Some(revision)
}

fn watch(path: &Path) -> Option<()> {
    let path = path.to_str()?;
    if path.contains(['\n', '\r']) {
        return None;
    }
    println!("cargo:rerun-if-changed={path}");
    Some(())
}
