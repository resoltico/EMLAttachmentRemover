//! Field regressions at the real core boundary; no frontend admission or replay.
use eml_core::{
    ErrorCode, Event, EventSink, InvalidRequest, OutputLocation, RunControl, RunMode, RunRequest,
    RunStart, SettledItem, vocabulary::Outcome,
};
use std::{fs, io};
#[derive(Default)]
struct Capture {
    start: Option<RunStart>,
    items: Vec<SettledItem>,
}
impl EventSink for Capture {
    fn emit(&mut self, event: Event<'_>) -> io::Result<()> {
        match event {
            Event::Start(s) => self.start = Some(s.clone()),
            Event::Item(i) => self.items.push(i.into()),
            Event::Summary(_) => {}
        }
        Ok(())
    }
}
#[test]
fn check_admits_unavailable_folder_but_create_stays_prestream() {
    let root = tempfile::tempdir().unwrap();
    let folder = fs::canonicalize(root.path()).unwrap();
    let input = folder.join("mail.eml");
    fs::write(&input, b"Subject: Mail\r\n\r\nBody\r\n").unwrap();
    let missing = folder.join("missing/copies");
    let file = folder.join("file");
    fs::write(&file, b"owned").unwrap();
    let mut request = RunRequest::from_absolute(
        vec![input],
        OutputLocation::Directory(missing.clone()),
        RunMode::DryRun,
    )
    .unwrap();
    let control = RunControl::default();
    let mut check = Capture::default();
    let result = eml_core::preview(&request, &control, &mut check).unwrap();
    assert!(check.start.unwrap().output_unavailable);
    assert_eq!(result.result(), eml_core::RunResult::Failure);
    assert_eq!(result.run_error().unwrap().code(), ErrorCode::BindFailed);
    assert_eq!(check.items.len(), 1);
    assert_eq!(check.items[0].outcome(), Outcome::NothingToRemove);
    assert!(
        check.items[0]
            .destination
            .as_ref()
            .unwrap()
            .starts_with(missing)
    );
    request.output = OutputLocation::Directory(file);
    let mut check = Capture::default();
    assert!(matches!(
        eml_core::preview(&request, &control, &mut check),
        Err(InvalidRequest::OutputDirectory { .. })
    ));
    assert!(check.start.is_none() && check.items.is_empty());
    assert!(!folder.join("mail.no-attachments.eml").exists());
}

#[cfg(unix)]
#[test]
fn the_selected_save_folder_follows_its_final_link() {
    let root = tempfile::tempdir().unwrap();
    let folder = fs::canonicalize(root.path()).unwrap();
    let input = folder.join("mail.eml");
    let output = folder.join("copies");
    let alias = folder.join("alias");
    let file_alias = folder.join("file-alias");
    fs::write(&input, b"Subject: Mail\r\n\r\nBody\r\n").unwrap();
    fs::create_dir(&output).unwrap();
    std::os::unix::fs::symlink(&output, &alias).unwrap();
    std::os::unix::fs::symlink(&input, &file_alias).unwrap();
    let control = RunControl::default();
    let mut request = RunRequest::from_absolute(
        vec![input.clone()],
        OutputLocation::Directory(alias),
        RunMode::DryRun,
    )
    .unwrap();
    for mode in [RunMode::DryRun, RunMode::Create] {
        request.mode = mode;
        let result = eml_core::run(&request, &control, &mut Capture::default()).unwrap();
        assert_eq!(result.result(), eml_core::RunResult::Success);
        request.output = OutputLocation::Directory(file_alias.clone());
        let mut capture = Capture::default();
        let error = eml_core::run(&request, &control, &mut capture).unwrap_err();
        assert!(
            error
                .into_failure()
                .explanation()
                .contains("is a link to something")
        );
        assert!(capture.start.is_none() && capture.items.is_empty());
        request.output = OutputLocation::Directory(folder.join("alias"));
    }
    assert_eq!(
        fs::read(output.join("mail.no-attachments.eml")).unwrap(),
        fs::read(input).unwrap()
    );
}
#[cfg(unix)]
#[test]
fn preview_refuses_an_existing_link_with_a_missing_target() {
    let root = tempfile::tempdir().unwrap();
    let folder = fs::canonicalize(root.path()).unwrap();
    let input = folder.join("mail.eml");
    let broken = folder.join("broken");
    fs::write(&input, b"Subject: Mail\r\n\r\nBody\r\n").unwrap();
    std::os::unix::fs::symlink(folder.join("missing"), &broken).unwrap();
    let request = RunRequest::from_absolute(
        vec![input],
        OutputLocation::Directory(broken),
        RunMode::DryRun,
    )
    .unwrap();
    let mut sink = Capture::default();
    assert!(matches!(
        eml_core::preview(&request, &RunControl::default(), &mut sink),
        Err(InvalidRequest::OutputDirectory { link: true, .. })
    ));
    assert!(sink.start.is_none() && sink.items.is_empty());
}
#[test]
fn whitespace_after_end_is_silent_without_claiming_byte_identical_copy() {
    let root = tempfile::tempdir().unwrap();
    let folder = fs::canonicalize(root.path()).unwrap();
    let input = folder.join("mail.eml");
    let original = b"Content-Type: multipart/mixed; boundary=B\r\n\r\npreamble\r\n--B\r\n\r\nbody\r\n--B--\r\n \t\r\n";
    fs::write(&input, original).unwrap();
    let request =
        RunRequest::from_absolute(vec![input], OutputLocation::BesideSource, RunMode::Create)
            .unwrap();
    let mut sink = Capture::default();
    eml_core::run(&request, &RunControl::default(), &mut sink).unwrap();
    assert!(sink.items[0].removed.is_empty());
    assert_eq!(sink.items[0].outcome(), Outcome::CopySaved);
    assert_eq!(
        fs::read(folder.join("mail.no-attachments.eml")).unwrap(),
        &original[..original.len() - 4]
    );
}

#[cfg(unix)]
#[test]
fn copies_keep_only_source_read_and_write_bits() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let folder = fs::canonicalize(root.path()).unwrap();
    for mode in [0o644, 0o640, 0o444, 0o755] {
        let source = folder.join(format!("{mode:o}.eml"));
        let target = folder.join(format!("{mode:o}.no-attachments.eml"));
        fs::write(&source, b"Subject: Mail\r\n\r\nBody\r\n").unwrap();
        fs::set_permissions(&source, fs::Permissions::from_mode(mode)).unwrap();
        let request = RunRequest::from_absolute(
            vec![source.clone()],
            OutputLocation::BesideSource,
            RunMode::Create,
        )
        .unwrap();
        let outcome =
            eml_core::run(&request, &RunControl::default(), &mut Capture::default()).unwrap();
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

#[test]
fn collection_reports_naturally_ordered_work_and_excluded_entries() {
    let root = tempfile::tempdir().unwrap();
    let folder = fs::canonicalize(root.path()).unwrap();
    for name in [
        "b10.eml",
        "b2.eml",
        "b1.eml",
        "a01.eml",
        "a1.eml",
        ".hidden.eml",
        "earlier.no-attachments.eml",
        "other.emlx",
    ] {
        fs::write(folder.join(name), b"Subject: Test\r\n\r\nBody").unwrap();
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink("b1.eml", folder.join("link.eml")).unwrap();
    let request =
        RunRequest::from_absolute(vec![folder], OutputLocation::BesideSource, RunMode::DryRun)
            .unwrap();
    let mut capture = Capture::default();
    let result = eml_core::run(&request, &RunControl::default(), &mut capture).unwrap();
    assert_eq!(result.result(), eml_core::RunResult::Success);
    let start = capture.start.unwrap();
    let actual: Vec<_> = start
        .known
        .iter()
        .enumerate()
        .map(|(index, source)| {
            assert_eq!(index, source.index);
            source.display.file_name().unwrap().to_str().unwrap()
        })
        .collect();
    assert_eq!(actual, ["a1.eml", "a01.eml", "b1.eml", "b2.eml", "b10.eml"]);
    assert_eq!(
        start.skipped,
        eml_core::SkippedEntries {
            hidden: 1,
            link: usize::from(cfg!(unix)),
            generated_copy: 1,
            other_extension: 1,
        }
    );
}
