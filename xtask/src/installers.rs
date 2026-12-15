//! Native installer qualification against the CLI archive produced by this checkout.
use crate::{Result, dist, run};
use std::process::Command;

pub(crate) fn check() -> Result<()> {
    let out = tempfile::tempdir()?;
    dist::build(true, false, None, out.path())?;
    run(Command::new("python3")
        .arg("install/prepare-test-release.py")
        .arg(out.path()))?;
    if cfg!(target_os = "linux") {
        return run(Command::new("bash")
            .arg("scripts/smoke-linux-release.sh")
            .arg(out.path())
            .arg(dist::default_target(&crate::host()?))
            .arg(crate::source::revision()?)
            .arg("--include-alpine"));
    }
    run(Command::new("bash")
        .arg("install/install_test.sh")
        .arg(out.path()))
}
