//! Real filesystem guarantees through the public core and held-object boundaries.
use eml_core::fs::{
    BoundDirectory, BoundFileError, CleanupState, PublicationState, StageOperation,
};
use eml_core::{Event, EventSink, OutputLocation, RunControl, RunMode, RunRequest, run};
use std::{fs, io, path::Path};
const MESSAGE: &[u8] =
    include_bytes!("../../../tests/contract/mime/inputs/01-gmail-attachment.eml");
struct Sink;
impl EventSink for Sink {
    fn emit(&mut self, _: Event<'_>) -> io::Result<()> {
        Ok(())
    }
}
fn request(root: &Path) -> RunRequest {
    RunRequest {
        paths: vec!["source.eml".into()],
        working_directory: root.to_owned(),
        output: OutputLocation::BesideSource,
        mode: RunMode::Create,
    }
}

#[test]
fn originals_keep_their_bytes_and_mtime_after_create_refuse_and_stop() {
    for action in ["create", "refuse", "stop"] {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source.eml");
        fs::write(&source, MESSAGE).unwrap();
        let before = fs::metadata(&source).unwrap().modified().unwrap();
        if action == "refuse" {
            fs::write(
                root.path().join("source.attachments-removed.eml"),
                b"winner",
            )
            .unwrap();
        }
        let control = RunControl::default();
        if action == "stop" {
            control.request_stop();
        }
        let result = run(&request(root.path()), &control, &mut Sink).unwrap();
        assert_eq!(fs::read(&source).unwrap(), MESSAGE);
        assert_eq!(fs::metadata(&source).unwrap().modified().unwrap(), before);
        match action {
            "create" => assert_eq!(result.counts().created(), 1),
            "refuse" => {
                assert_eq!(result.counts().failed(), 1);
                assert_eq!(
                    fs::read(root.path().join("source.attachments-removed.eml")).unwrap(),
                    b"winner"
                );
            }
            _ => {
                assert!(result.interrupted());
                assert!(!root.path().join("source.attachments-removed.eml").exists());
            }
        }
    }
}

#[test]
fn only_complete_staged_bytes_reach_a_new_final_name_and_existing_files_win() {
    let root = tempfile::tempdir().unwrap();
    let directory = BoundDirectory::open(root.path()).unwrap();
    let ready = directory
        .stage_bytes(b"complete verified copy", || Ok(()))
        .unwrap();
    let names: Vec<_> = fs::read_dir(root.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names.len(), 1);
    let name = names[0].to_string_lossy();
    assert!(name.starts_with(".emlattachmentremover-") && name.ends_with(".tmp"));
    assert!(!root.path().join("copy.eml").exists());
    let attempt = ready.publish("copy.eml".as_ref());
    assert_eq!(attempt.state, PublicationState::Published);
    assert!(attempt.error.is_none());
    assert_eq!(attempt.candidate.cleanup().state, CleanupState::Complete);
    assert_eq!(
        fs::read(root.path().join("copy.eml")).unwrap(),
        b"complete verified copy"
    );
    let loser = directory
        .stage_bytes(b"must not replace", || Ok(()))
        .unwrap()
        .publish("copy.eml".as_ref());
    assert_eq!(loser.state, PublicationState::NotPublished);
    assert!(loser.is_name_collision());
    assert_eq!(loser.candidate.cleanup().state, CleanupState::Complete);
    assert_eq!(
        fs::read(root.path().join("copy.eml")).unwrap(),
        b"complete verified copy"
    );
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
}

#[test]
fn staging_and_readback_keep_a_bounded_checkpoint_schedule() {
    let root = tempfile::tempdir().unwrap();
    let directory = BoundDirectory::open(root.path()).unwrap();
    let data: Vec<_> = (0..131_073).map(|offset| (offset % 251) as u8).collect();
    let final_path = root.path().join("copy.eml");
    let mut checkpoints = 0;
    let candidate = directory
        .stage_bytes(&data, || {
            checkpoints += 1;
            if checkpoints > 8 {
                return Err(io::Error::other("Unexpected per-block staging work"));
            }
            Ok(())
        })
        .expect(
            "Admission, three write blocks, three readback blocks and sync fit eight checkpoints",
        );
    assert_eq!(checkpoints, 8);
    assert!(candidate.file_sync().succeeded());
    assert!(!final_path.exists());
    let attempt = candidate.publish("copy.eml".as_ref());
    assert_eq!(attempt.state, PublicationState::Published);
    assert!(attempt.error.is_none());
    assert_eq!(fs::read(&final_path).unwrap(), data);
    assert_eq!(attempt.candidate.cleanup().state, CleanupState::Complete);
    assert_eq!(fs::read(&final_path).unwrap(), data);
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
}

#[test]
fn handled_staging_failure_cleans_its_file_and_never_sweeps_prior_residue() {
    let root = tempfile::tempdir().unwrap();
    let directory = BoundDirectory::open(root.path()).unwrap();
    let prior = root.path().join(".emlattachmentremover-prior.tmp");
    fs::write(&prior, b"prior run residue").unwrap();
    let data = vec![b'x'; 131_073];
    for (stop_at, operation, cleanup) in [
        (1, StageOperation::Create, CleanupState::NotNeeded),
        (3, StageOperation::Write, CleanupState::Complete),
        (6, StageOperation::Write, CleanupState::Complete),
        (8, StageOperation::Sync, CleanupState::Complete),
    ] {
        let mut calls = 0;
        let failed = directory
            .stage_bytes(&data, || {
                calls += 1;
                if calls == stop_at {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                Ok(())
            })
            .err()
            .expect("Injected checkpoint must reject the stage");
        assert_eq!(calls, stop_at);
        assert_eq!(failed.operation, operation);
        assert_eq!(failed.error.kind(), io::ErrorKind::Interrupted);
        assert!(failed.file_sync.is_none());
        assert_eq!(failed.cleanup.state, cleanup);
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
        assert_eq!(fs::read(&prior).unwrap(), b"prior run residue");
        assert!(!root.path().join("copy.eml").exists());
    }
}

#[test]
fn creation_collision_retains_native_error_and_cleanup_description() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join("mirror")).unwrap();
    let directory = BoundDirectory::open(root.path()).unwrap();
    let error = directory.create_child("mirror".as_ref()).err().unwrap();
    assert_eq!(error.error.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(error.cleanup.state, CleanupState::NotNeeded);
    let description = error.to_string();
    assert!(description.contains(&error.error.to_string()));
    assert!(description.ends_with("cleanup NotNeeded"));
    assert!(root.path().join("mirror").is_dir());
}

#[test]
fn cleanup_refuses_a_replaced_staging_name_and_preserves_both_files() {
    let root = tempfile::tempdir().unwrap();
    let directory = BoundDirectory::open(root.path()).unwrap();
    let ready = directory.stage_bytes(b"owned staging", || Ok(())).unwrap();
    let staging = fs::read_dir(root.path())
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let displaced = root.path().join("displaced-staging");
    fs::rename(&staging, &displaced).unwrap();
    fs::write(&staging, b"unrelated winner").unwrap();
    assert_eq!(ready.cleanup().state, CleanupState::Unknown);
    assert_eq!(fs::read(staging).unwrap(), b"unrelated winner");
    assert_eq!(fs::read(displaced).unwrap(), b"owned staging");
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 2);
}

#[cfg(unix)]
#[test]
fn held_directory_child_operations_refuse_path_expressions() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join("nested")).unwrap();
    fs::write(root.path().join("nested/mail.eml"), MESSAGE).unwrap();
    let directory = BoundDirectory::open(root.path()).unwrap();
    assert!(directory.observe_child("nested".as_ref()).is_ok());
    for expression in ["", ".", "..", "nested/mail.eml", "mail\0.eml"] {
        assert_eq!(
            directory
                .observe_child(expression.as_ref())
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput,
            "{expression:?}"
        );
    }
}

#[test]
fn a_changed_source_signature_is_refused_after_an_actual_read() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("source.eml"), MESSAGE).unwrap();
    let directory = BoundDirectory::open(root.path()).unwrap();
    let source = directory.open_file("source.eml".as_ref(), false).unwrap();
    let mut prefix = [0; 8];
    assert_eq!(source.read_at(&mut prefix, 0).unwrap(), 8);
    source.check_binding().unwrap();
    // Only the fixture author changes the source; production holds a read-only handle.
    fs::write(
        root.path().join("source.eml"),
        b"replacement with another length",
    )
    .unwrap();
    assert!(matches!(
        source.check_binding(),
        Err(BoundFileError::Changed)
    ));
    assert!(!root.path().join("source.attachments-removed.eml").exists());
}

#[cfg(unix)]
#[test]
fn a_retargeted_source_link_is_refused_while_the_held_file_is_unchanged() {
    let root = tempfile::tempdir().unwrap();
    let link = root.path().join("source.eml");
    fs::write(root.path().join("original.eml"), MESSAGE).unwrap();
    fs::write(root.path().join("replacement.eml"), MESSAGE).unwrap();
    std::os::unix::fs::symlink("original.eml", &link).unwrap();
    let directory = BoundDirectory::open(root.path()).unwrap();
    let observed = directory.observe_child("source.eml".as_ref()).unwrap();
    assert_eq!(observed.kind, eml_core::fs::EntryKind::Symlink);
    assert!(observed.file.is_none());
    let source = directory.open_file("source.eml".as_ref(), true).unwrap();
    source.check_binding().unwrap();

    fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink("replacement.eml", &link).unwrap();

    assert_eq!(
        source.current_signature().unwrap(),
        source.initial_signature()
    );
    assert!(matches!(
        source.check_binding(),
        Err(BoundFileError::Changed)
    ));
}

#[cfg(unix)]
#[test]
fn destination_links_are_never_followed_for_files_or_mirrored_directories() {
    let root = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    fs::write(target.path().join("winner.eml"), b"untouched").unwrap();
    std::os::unix::fs::symlink(
        target.path().join("winner.eml"),
        root.path().join("copy.eml"),
    )
    .unwrap();
    std::os::unix::fs::symlink(target.path(), root.path().join("mirror")).unwrap();
    let directory = BoundDirectory::open(root.path()).unwrap();
    assert!(directory.open_child("mirror".as_ref()).is_err());
    assert!(directory.open_child("mirror/".as_ref()).is_err());
    let attempt = directory
        .stage_bytes(b"loser", || Ok(()))
        .unwrap()
        .publish("copy.eml".as_ref());
    assert_eq!(attempt.state, PublicationState::NotPublished);
    assert!(attempt.is_name_collision());
    assert_eq!(attempt.candidate.cleanup().state, CleanupState::Complete);
    assert_eq!(
        fs::read(target.path().join("winner.eml")).unwrap(),
        b"untouched"
    );
    assert_eq!(fs::read_dir(target.path()).unwrap().count(), 1);
}

#[cfg(windows)]
#[test]
fn a_destination_junction_is_refused_without_writing_into_its_target() {
    let root = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    let junction = root.path().join("mirror");
    let output = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&junction)
        .arg(target.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "junction creation: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let directory = BoundDirectory::open(root.path()).unwrap();
    assert!(directory.open_child("mirror".as_ref()).is_err());
    assert!(directory.open_child("mirror/".as_ref()).is_err());
    let attempt = directory
        .stage_bytes(b"loser", || Ok(()))
        .unwrap()
        .publish("mirror".as_ref());
    assert_ne!(attempt.state, PublicationState::Published);
    assert!(attempt.error.is_some());
    assert_eq!(attempt.candidate.cleanup().state, CleanupState::Complete);
    assert_eq!(fs::read_dir(target.path()).unwrap().count(), 0);
}

#[cfg(windows)]
#[test]
fn moved_directory_address_is_refused_before_staging_or_child_observation() {
    let root = tempfile::tempdir().unwrap();
    let parent = root.path().join("out");
    let moved = root.path().join("moved");
    fs::create_dir(&parent).unwrap();
    let directory = BoundDirectory::open(&parent).unwrap();
    // Windows forbids moving a directory with an open child file. Move while
    // only the directory is held, before attempting staging at its old address.
    fs::rename(&parent, &moved).unwrap();
    fs::create_dir(&parent).unwrap();
    fs::write(parent.join("unrelated"), b"winner").unwrap();
    assert!(!directory.check_requested_address().unwrap());
    let refusal = directory
        .stage_bytes(b"must not enter the replacement", || Ok(()))
        .err()
        .expect("Staging must refuse the changed directory address");
    assert_eq!(refusal.error.kind(), io::ErrorKind::InvalidData);
    assert_eq!(refusal.cleanup.state, CleanupState::NotNeeded);
    let observation = directory
        .observe_child_if_present("missing-stage.tmp".as_ref())
        .unwrap_err();
    assert_eq!(observation.kind(), io::ErrorKind::InvalidData);
    assert_eq!(fs::read(parent.join("unrelated")).unwrap(), b"winner");
    assert_eq!(fs::read_dir(&parent).unwrap().count(), 1);
    assert_eq!(fs::read_dir(&moved).unwrap().count(), 0);
}

#[test]
fn whitespace_after_end_keeps_the_no_change_result_without_a_copy() {
    let root = tempfile::tempdir().unwrap();
    let folder = fs::canonicalize(root.path()).unwrap();
    let input = folder.join("mail.eml");
    let original = b"Content-Type: multipart/mixed; boundary=B\r\n\r\npreamble\r\n--B\r\n\r\nbody\r\n--B--\r\n \t\r\n";
    fs::write(&input, original).unwrap();
    let request =
        RunRequest::from_absolute(vec![input], OutputLocation::BesideSource, RunMode::Create)
            .unwrap();
    let mut sink = SettledRows::default();
    let result = eml_core::run(&request, &RunControl::default(), &mut sink).unwrap();
    assert_eq!(result.counts().no_change(), 1);
    assert!(sink.items[0].removed.is_empty());
    assert_eq!(
        sink.items[0].outcome(),
        eml_core::vocabulary::Outcome::NoChange
    );
    assert!(sink.items[0].copy_bytes.is_none());
    assert!(sink.items[0].destination.is_none());
    assert!(!folder.join("mail.attachments-removed.eml").exists());
    assert_eq!(fs::read(folder.join("mail.eml")).unwrap(), original);
}

#[cfg(unix)]
#[test]
fn copies_keep_only_source_read_and_write_bits() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let folder = fs::canonicalize(root.path()).unwrap();
    for mode in [0o644, 0o640, 0o444, 0o755] {
        let source = folder.join(format!("{mode:o}.eml"));
        let target = folder.join(format!("{mode:o}.attachments-removed.eml"));
        fs::write(&source, MESSAGE).unwrap();
        fs::set_permissions(&source, fs::Permissions::from_mode(mode)).unwrap();
        let request = RunRequest::from_absolute(
            vec![source.clone()],
            OutputLocation::BesideSource,
            RunMode::Create,
        )
        .unwrap();
        let outcome = eml_core::run(&request, &RunControl::default(), &mut Sink).unwrap();
        assert_eq!(outcome.result(), eml_core::RunResult::Success);
        assert_eq!(
            fs::metadata(target).unwrap().permissions().mode() & 0o777,
            mode & 0o666
        );
        assert_eq!(
            fs::metadata(source).unwrap().permissions().mode() & 0o777,
            mode
        );
    }
}

#[derive(Default)]
struct SettledRows {
    items: Vec<eml_core::SettledItem>,
}
impl EventSink for SettledRows {
    fn emit(&mut self, event: Event<'_>) -> io::Result<()> {
        if let Event::Item(item) = event {
            self.items.push(item.into());
        }
        Ok(())
    }
}
