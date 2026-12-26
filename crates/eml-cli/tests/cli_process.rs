//! Actual owned executable/pipes, with finite deadlines and no process-name lookup.
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
    process::{Child, Command, Output, Stdio},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
const BIN: &str = env!("CARGO_BIN_EXE_emlattachmentremover");
const INPUT: &[u8] = include_bytes!("../../../tests/contract/mime/inputs/01-gmail-attachment.eml");
const GOLDEN: &[u8] = include_bytes!("../../../tests/contract/mime/golden/01-gmail-attachment.eml");

#[test]
fn positional_usage_and_request_document_encodings() {
    let temp = root();
    fs::write(temp.path().join("ē.eml"), INPUT).unwrap();
    let no_args = invoke(temp.path(), &[], None);
    assert_eq!(no_args.status.code(), Some(2));
    let error = String::from_utf8_lossy(&no_args.stderr);
    assert!(
        error.contains("Usage:") && error.contains("<PATH>..."),
        "{error}"
    );
    let format = invoke(temp.path(), &["--full-detail", "ē.eml"], None);
    assert_eq!(format.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&format.stderr)
            .lines()
            .any(|line| line.trim() == "--format <FORMAT>")
    );
    let document = request_bytes(Path::new("ē.eml"), true);
    for prefix in [&b""[..], &b"\xef\xbb\xbf"[..]] {
        let input = [prefix, &document].concat();
        let plan = invoke(
            temp.path(),
            &["--format", "json", "--request", "-"],
            Some(&input),
        );
        assert!(
            plan.status.success(),
            "{}",
            String::from_utf8_lossy(&plan.stderr)
        );
        assert!(plan.stdout.is_ascii());
        assert_eq!(events(&plan.stdout)[1]["source"]["display"], "ē.eml");
    }
    let padded = [b" \r\n\t" as &[u8], &document].concat();
    for (width, bom, little_endian) in [
        (2, &b"\xff\xfe"[..], true),
        (2, &b"\xfe\xff"[..], false),
        (4, &b"\xff\xfe\x00\x00"[..], true),
        (4, &b"\x00\x00\xfe\xff"[..], false),
    ] {
        for prefix in [&b""[..], bom] {
            let mut input = prefix.to_vec();
            for byte in &padded {
                let mut unit = vec![0; width];
                unit[if little_endian { 0 } else { width - 1 }] = *byte;
                input.extend(unit);
            }
            let refusal = invoke(temp.path(), &["--request", "-"], Some(&input));
            assert_eq!(refusal.status.code(), Some(2));
            assert!(refusal.stdout.is_empty());
            assert_eq!(
                String::from_utf8_lossy(&refusal.stderr).trim(),
                format!("The request is UTF-{}. Save it as UTF-8.", width * 8)
            );
        }
    }
}

#[cfg(windows)]
#[test]
fn command_wildcards_are_flat_and_document_paths_are_literal() {
    let temp = root();
    let base = temp.path();
    fs::create_dir_all(base.join("source/subfolder")).unwrap();
    fs::create_dir(base.join("copies")).unwrap();
    for name in [
        "ē.eml",
        ".hidden.eml",
        "hidden-attribute.eml",
        "old.attachments-removed.eml",
        "note.txt",
        "subfolder/child.eml",
    ] {
        fs::write(base.join("source").join(name), INPUT).unwrap();
    }
    assert!(
        Command::new("attrib")
            .args(["+H", "source\\hidden-attribute.eml"])
            .current_dir(base)
            .status()
            .unwrap()
            .success()
    );
    for (operands, planned, hidden, reserved, other) in [
        (&["source/*"][..], 1, 0, 0, 0),
        (&["source/*.eml"][..], 1, 0, 0, 0),
        (&["source"][..], 2, 2, 1, 1),
        (&["source", "source/*"][..], 2, 2, 1, 1),
    ] {
        let mut args = vec!["--format", "json", "--check"];
        args.extend(operands);
        let output = invoke(base, &args, None);
        assert!(output.status.success());
        let selected = events(&output.stdout);
        assert_eq!(selected[0]["total"], planned, "{operands:?}");
        assert_eq!(selected.last().unwrap()["counts"]["planned"], planned);
        assert_eq!(
            selected[0]["skipped"],
            serde_json::json!({"hidden": hidden, "link": 0, "reserved_name": reserved, "other_extension": other}),
            "{operands:?}",
        );
        assert!(selected[1..selected.len() - 1].iter().any(|item| {
            item["source"]["display"]
                .as_str()
                .unwrap()
                .ends_with("ē.eml")
        }));
    }
    let output = invoke(
        base,
        &[
            "--format",
            "json",
            "--output-dir",
            "copies",
            "source/Ē.*",
            "source/not-found*.eml",
        ],
        None,
    );
    assert_eq!(output.status.code(), Some(1));
    let records = events(&output.stdout);
    assert_eq!(records[0]["collection_complete"], true);
    assert_eq!(records.last().unwrap()["counts"]["created"], 1);
    assert_eq!(records.last().unwrap()["counts"]["failed"], 1);
    assert_eq!(
        fs::read(base.join("copies/ē.attachments-removed.eml")).unwrap(),
        GOLDEN
    );
    let no_match = invoke(base, &["source/not-found*.eml"], None);
    assert!(
        String::from_utf8_lossy(&no_match.stdout).contains("No .eml files match this pattern.")
    );
    let literal = request_bytes(Path::new("source/*.eml"), true);
    let document = invoke(
        base,
        &["--format", "json", "--request", "-"],
        Some(&literal),
    );
    assert_eq!(document.status.code(), Some(1));
    let records = events(&document.stdout);
    assert_eq!(records[1]["outcome"], "failed");
    assert_eq!(records[1]["error"]["code"], "READ_FAILED");
    assert_eq!(records[1]["error"]["phase"], "admission");
    assert_eq!(records[1].get("edit"), Some(&serde_json::Value::Null));
    let help = invoke(base, &["/?"], None);
    assert!(help.status.success() && String::from_utf8_lossy(&help.stdout).contains("Usage:"));
    let malformed = invoke(base, &["--output-dir", "folder\" source.eml"], None);
    assert_eq!(malformed.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&malformed.stderr).contains("remove the last backslash"));
}

#[cfg(unix)]
#[test]
fn unix_wildcard_characters_in_operands_are_literal() {
    let temp = root();
    fs::write(temp.path().join("*.eml"), INPUT).unwrap();
    fs::write(temp.path().join("other.eml"), INPUT).unwrap();
    let output = invoke(temp.path(), &["--format", "json", "*.eml"], None);
    assert!(output.status.success());
    assert_eq!(events(&output.stdout)[0]["total"], 1);
    assert_eq!(
        fs::read(temp.path().join("*.attachments-removed.eml")).unwrap(),
        GOLDEN
    );
}

#[cfg(windows)]
#[test]
fn windows_download_marks_are_preserved_or_refused_before_publication() {
    let temp = root();
    let base = temp.path();
    let mut mark = b"[ZoneTransfer]\r\nZoneId=3\r\n".to_vec();
    mark.resize(65_536, b'x');
    for name in ["marked", "unmarked", "oversize"] {
        fs::write(base.join(format!("{name}.eml")), INPUT).unwrap();
    }
    fs::write(base.join("marked.eml:Zone.Identifier"), &mark).unwrap();
    let mut oversize = mark.clone();
    oversize.push(b'x');
    let oversize_stream = base.join("oversize.eml:Zone.Identifier");
    fs::write(&oversize_stream, &oversize).unwrap();
    let original = base.join("oversize.eml");
    let modified = fs::metadata(&original).unwrap().modified().unwrap();
    let check = invoke(base, &["--format", "json", "--check", "oversize.eml"], None);
    assert!(check.status.success());
    let checked = events(&check.stdout);
    assert_eq!(checked[1]["outcome"], "planned");
    assert_eq!(fs::read(&original).unwrap(), INPUT);
    assert_eq!(fs::read(&oversize_stream).unwrap(), oversize);
    assert_eq!(
        fs::metadata(&original).unwrap().modified().unwrap(),
        modified
    );
    assert_eq!(fs::read_dir(base).unwrap().count(), 3);
    let output = invoke(base, &["--format", "json", "."], None);
    assert_eq!(
        output.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let records = events(&output.stdout);
    assert_eq!(records[1]["outcome"], "created", "{:?}", records[1]);
    assert_eq!(
        records[2]["error"]["code"], "DOWNLOAD_MARK_TOO_LARGE",
        "{:?}",
        records[2]
    );
    assert_eq!(records[2]["outcome"], "refused");
    assert_eq!(records[2]["edit"]["note"]["entries"], 1);
    assert!(records[2].get("copy_bytes").is_none());
    assert_eq!(records[2]["publication"]["state"], "not_published");
    assert_eq!(
        records[2]["publication"]["file_sync"]["state"],
        "not_attempted"
    );
    assert_eq!(records[2]["publication"]["cleanup"]["state"], "complete");
    assert!(
        records[2]["error"]["detail"]
            .as_str()
            .unwrap()
            .contains("64 KiB")
    );
    let human = invoke(base, &["oversize.eml"], None);
    assert_eq!(human.status.code(), Some(1));
    let text = String::from_utf8_lossy(&human.stdout);
    assert!(
        text.contains("Obtain a fresh copy from the original source"),
        "{text}"
    );
    assert_eq!(fs::read(&original).unwrap(), INPUT);
    assert_eq!(
        fs::metadata(&original).unwrap().modified().unwrap(),
        modified
    );
    assert_eq!(fs::read(&oversize_stream).unwrap(), oversize);
    assert_eq!(records[3]["outcome"], "created", "{:?}", records[3]);
    for name in ["marked", "unmarked"] {
        assert_eq!(fs::read(base.join(format!("{name}.eml"))).unwrap(), INPUT);
        assert_eq!(
            fs::read(base.join(format!("{name}.attachments-removed.eml"))).unwrap(),
            GOLDEN
        );
    }
    assert_eq!(
        fs::read(base.join("marked.eml:Zone.Identifier")).unwrap(),
        mark
    );
    assert_eq!(
        fs::read(base.join("marked.attachments-removed.eml:Zone.Identifier")).unwrap(),
        mark
    );
    assert_eq!(
        fs::read(base.join("unmarked.attachments-removed.eml:Zone.Identifier"))
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::NotFound
    );
    assert!(!base.join("oversize.attachments-removed.eml").exists());
    assert_eq!(fs::read_dir(base).unwrap().count(), 5);
}

#[test]
fn create_removes_attachments_with_unusual_filenames_and_preserves_survivors() {
    let temp = root();
    let source = temp.path().join("a.eml");
    let target = temp.path().join("a.attachments-removed.eml");
    for (input, golden) in [
        (
            include_bytes!("../../../tests/contract/mime/inputs/45-empty-filename.eml").as_slice(),
            include_bytes!("../../../tests/contract/mime/golden/45-empty-filename.eml").as_slice(),
        ),
        (
            include_bytes!("../../../tests/contract/mime/inputs/46-unquoted-slash.eml"),
            include_bytes!("../../../tests/contract/mime/golden/46-unquoted-slash.eml"),
        ),
        (
            include_bytes!("../../../tests/contract/mime/inputs/47-unquoted-space.eml"),
            include_bytes!("../../../tests/contract/mime/golden/47-unquoted-space.eml"),
        ),
    ] {
        fs::write(&source, input).unwrap();
        let output = invoke(temp.path(), &["--format", "json", "--", "a.eml"], None);
        assert_eq!(output.status.code(), Some(0));
        let records = events(&output.stdout);
        assert_eq!(records[1]["outcome"], "created");
        assert_eq!(records[1]["removed"][0]["section"], "2");
        assert_eq!(fs::read(&source).unwrap(), input);
        assert_eq!(fs::read(&target).unwrap(), golden);
        fs::remove_file(&target).unwrap();
    }
    let input = include_bytes!("../../../tests/contract/mime/inputs/48-multiple-attachments.eml");
    let golden = include_bytes!("../../../tests/contract/mime/golden/48-multiple-attachments.eml");
    fs::write(&source, input).unwrap();
    let output = invoke(temp.path(), &["--format", "json", "--", "a.eml"], None);
    assert!(output.status.success());
    let records = events(&output.stdout);
    let removed = records[1]["removed"].as_array().unwrap();
    assert_eq!(removed.len(), 2);
    assert_eq!(removed[0]["section"], "2");
    assert!(removed[0]["filename"].is_null());
    assert_eq!(removed[1]["section"], "4");
    assert_eq!(removed[1]["filename"], "a b.txt");
    assert_eq!(fs::read(&source).unwrap(), input);
    assert_eq!(fs::read(target).unwrap(), golden);
}

#[test]
fn detail_budget_caps_both_inline_and_streamed_prefixes_without_losing_totals() {
    use std::fmt::Write as _;
    let temp = root();
    let source = temp.path().join("a.eml");
    let mut input =
        String::from("Content-Type: multipart/mixed; boundary=B\r\n\r\n--B\r\n\r\nbody\r\n");
    let segment = "x".repeat(900);
    for _ in 0..60 {
        input.push_str("--B\r\nContent-Disposition: attachment");
        for index in 0..120 {
            write!(input, ";\r\n filename*{index}={segment}").unwrap();
        }
        input.push_str("\r\n\r\nfile\r\n");
    }
    input.push_str("--B--\r\n");
    fs::write(&source, &input).unwrap();
    let output = invoke(temp.path(), &["--format", "json", "--", "a.eml"], None);
    assert_eq!(output.status.code(), Some(0));
    let records = events(&output.stdout);
    assert_eq!(records[1]["outcome"], "created");
    assert_eq!(records[1]["removal_count"], 60);
    // A detail is charged for its 108,000-byte filename at the worst-case
    // UTF-8 replacement width. 19 fit the 6 MiB budget and 20 cannot fit.
    let included = 19;
    assert_eq!(records[1]["omitted_removals"], 60 - included);
    let inline = records[1]["removed"].as_array().unwrap();
    assert_eq!(inline.len(), included);
    assert_eq!(fs::read_to_string(source).unwrap(), input);
    let candidate = fs::read(temp.path().join("a.attachments-removed.eml")).unwrap();
    let prefix = b"Content-Type: multipart/mixed; boundary=B\r\n\r\n--B\r\n\r\nbody\r\n--B\r\n";
    assert!(candidate.starts_with(prefix));
    assert!(candidate.ends_with(b"--B--\r\n"));
    assert_eq!(
        candidate
            .split(|&byte| byte == b'\n')
            .filter(|line| line.starts_with(b"- sha256:"))
            .count(),
        60
    );
    let full = invoke(
        temp.path(),
        &["--format", "json", "--full-detail", "--", "a.eml"],
        None,
    );
    assert_eq!(full.status.code(), Some(0));
    let stream = events(&full.stdout);
    assert_eq!(stream[0]["full_detail"], true);
    assert_eq!(stream[1]["outcome"], "verified");
    assert_eq!(stream[1]["removal_count"], 60);
    assert_eq!(stream[1]["removed_bytes"], records[1]["removed_bytes"]);
    assert_eq!(stream[1]["omitted_removals"], 60 - included);
    assert_eq!(stream[1]["removed"], serde_json::json!([]));
    for (offset, record) in stream[2..2 + included].iter().enumerate() {
        assert_eq!(record["type"], "removal_detail");
        assert_eq!(record["index"], 0);
        assert_eq!(record["offset"], offset);
        assert_eq!(record["part"]["section"], (offset + 2).to_string());
        assert_eq!(record["part"], inline[offset]);
    }
    assert_eq!(stream.len(), 3 + included);
    assert_eq!(stream[2 + included]["type"], "summary");
}

#[test]
fn kept_inline_and_streamed_details_retain_section_reason_and_totals() {
    let root = root();
    let source = root.path().join("related.eml");
    let input = include_bytes!("../../../tests/contract/mime/inputs/02-outlook-related-image.eml");
    fs::write(&source, input).unwrap();
    let expected_part = serde_json::json!({
        "section": "2", "content_type": "image/png", "filename": "image001.png",
        "encoded_bytes": 351, "reason": "referenced"
    });
    for streamed in [false, true] {
        let mut args = vec!["--format", "json", "--check"];
        if streamed {
            args.push("--full-detail");
        }
        args.extend(["--", "related.eml"]);
        let output = invoke(root.path(), &args, None);
        assert!(output.status.success());
        let stream = events(&output.stdout);
        let item = &stream[1];
        assert_eq!(item["outcome"], "no_change");
        assert_eq!(item["kept_count"], 1);
        assert_eq!(item["omitted_kept"], 0);
        assert_eq!(item["attachments_kept"], false);
        assert!(item.get("note").is_none());
        if streamed {
            assert_eq!(item["kept"], serde_json::json!([]));
            assert_eq!(
                stream[2],
                serde_json::json!({"type":"kept_detail","index":0,"offset":0,"part":expected_part})
            );
        } else {
            assert_eq!(item["kept"], serde_json::json!([expected_part]));
        }
        assert_eq!(stream.last().unwrap()["counts"]["no_change"], 1);
    }
    assert_eq!(fs::read(&source).unwrap(), input);
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
}

#[test]
fn one_residue_record_preserves_existing_temporary_files_without_inflating_item_counts() {
    let root = root();
    let out = root.path().join("copies");
    fs::create_dir(&out).unwrap();
    let temporary = ".emlattachmentremover-0123456789abcdef0123456789abcdef.tmp";
    fs::write(out.join(temporary), b"interrupted").unwrap();
    for name in ["a.eml", "b.eml"] {
        fs::write(root.path().join(name), INPUT).unwrap();
    }
    let args = [
        "--check",
        "--format",
        "json",
        "--output-dir",
        "copies",
        "a.eml",
        "b.eml",
    ];
    let output = invoke(root.path(), &args, None);
    assert!(output.status.success());
    let stream = events(&output.stdout);
    assert_eq!(stream.len(), 5);
    assert!(stream[1..3].iter().all(|item| item["outcome"] == "planned"));
    let residue = &stream[3];
    assert_eq!(residue["type"], "residue");
    assert_eq!(residue["count"], 1);
    assert_eq!(residue["paths"][0]["bytes"], 11);
    let display = residue["paths"][0]["path"]["display"].as_str().unwrap();
    assert_eq!(Path::new(display).file_name().unwrap(), temporary);
    assert_eq!(stream[4]["counts"]["planned"], 2);
    assert_eq!(fs::read(out.join(temporary)).unwrap(), b"interrupted");
    assert_eq!(fs::read_dir(out).unwrap().count(), 1);
}

#[cfg(windows)]
#[test]
fn literal_and_ordinary_device_names_have_distinct_streams_and_effects() {
    let temp = root();
    let cwd = fs::canonicalize(temp.path()).unwrap();
    let source = cwd.join("mail");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("CON.eml"), INPUT).unwrap();
    fs::write(source.join("last.eml"), INPUT).unwrap();
    let target = source.join("_CON.attachments-removed.eml");
    let check = invoke(&cwd, &["--check", "--format", "json", "--", "mail"], None);
    assert!(check.status.success());
    assert_eq!(
        events(&check.stdout).last().unwrap()["counts"]["planned"],
        2
    );
    assert!(!target.exists());
    let create = invoke(&cwd, &["--format", "json", "--", "mail"], None);
    assert!(create.status.success());
    let records = events(&create.stdout);
    assert_eq!(records[1]["publication"]["state"], "published");
    assert_eq!(records[3]["counts"]["created"], 2);
    assert_eq!(fs::read(target).unwrap(), GOLDEN);
    assert_eq!(fs::read(source.join("CON.eml")).unwrap(), INPUT);
    let ordinary = invoke(&cwd, &["--check", "--", "mail\\CON.eml"], None);
    assert_eq!(ordinary.status.code(), Some(1));
    let diagnostic = String::from_utf8(ordinary.stdout).unwrap();
    assert!(
        diagnostic.contains("mail\\CON.eml") && diagnostic.contains("select its containing folder")
    );
}

fn root() -> tempfile::TempDir {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/cli-tests");
    fs::create_dir_all(&base).unwrap();
    tempfile::tempdir_in(base).unwrap()
}
struct OwnedChild(Child);
impl Drop for OwnedChild {
    fn drop(&mut self) {
        if self.0.try_wait().is_ok_and(|status| status.is_none()) {
            drop(self.0.kill());
            drop(self.0.wait());
        }
    }
}
fn wait(child: &mut Child) -> std::process::ExitStatus {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        if Instant::now() > deadline {
            child.kill().unwrap();
            let status = child.wait().unwrap();
            panic!("Owned CLI exceeded deadline; killed with {status}");
        }
        thread::sleep(Duration::from_millis(10));
    }
}
fn drain(
    mut reader: impl Read + Send + 'static,
    observed: Arc<AtomicUsize>,
) -> thread::JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let mut buffer = [0; 16 * 1024];
        loop {
            let n = reader.read(&mut buffer).unwrap();
            if n == 0 {
                return bytes;
            }
            observed.fetch_add(n, Ordering::Relaxed);
            if bytes.len() + n <= 256 * 1024 * 1024 {
                bytes.extend_from_slice(&buffer[..n]);
            } else {
                panic!("Owned CLI output exceeded retention bound");
            }
        }
    })
}
fn written_input(child: &mut Child, bytes: &[u8]) -> std::process::ChildStdin {
    let mut input = child.stdin.take().unwrap();
    let bytes = bytes.to_owned();
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    thread::spawn(move || {
        let result = input.write_all(&bytes);
        drop(sender.send((input, result)));
    });
    match receiver.recv_timeout(Duration::from_secs(10)) {
        Ok((input, result)) => {
            result.unwrap();
            input
        }
        Err(error) => {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("Owned input write did not complete: {error}");
        }
    }
}
fn invoke(root: &Path, args: &[&str], input: Option<&[u8]>) -> Output {
    let mut child = OwnedChild(
        Command::new(BIN)
            .current_dir(root)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let stdout = drain(
        child.0.stdout.take().unwrap(),
        Arc::new(AtomicUsize::new(0)),
    );
    let stderr = drain(
        child.0.stderr.take().unwrap(),
        Arc::new(AtomicUsize::new(0)),
    );
    if let Some(input) = input {
        drop(written_input(&mut child.0, input));
    } else {
        drop(child.0.stdin.take());
    }
    let status = wait(&mut child.0);
    Output {
        status,
        stdout: stdout.join().unwrap(),
        stderr: stderr.join().unwrap(),
    }
}
fn document(dry: bool) -> Vec<u8> {
    request_bytes(Path::new("a.eml"), dry)
}
fn request_bytes(path: &Path, dry: bool) -> Vec<u8> {
    #[cfg(unix)]
    let (native, encoding) = (path.as_os_str().as_encoded_bytes().to_vec(), "unix-bytes");
    #[cfg(windows)]
    use std::os::windows::ffi::OsStrExt;
    #[cfg(windows)]
    let (native, encoding) = (
        path.as_os_str()
            .encode_wide()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>(),
        "windows-utf16le",
    );
    serde_json::to_vec(&serde_json::json!({"protocol":3,"paths":[{"encoding":encoding,"base64":STANDARD.encode(native)}],"output_directory":null,"check":dry})).unwrap()
}
fn events(bytes: &[u8]) -> Vec<serde_json::Value> {
    assert!(bytes.is_ascii(), "non-ASCII protocol output");
    eml_protocol::records::validate_run(bytes).expect("CLI emitted a complete protocol 3 run");
    bytes
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice(line).unwrap())
        .collect()
}
#[test]
fn usage_errors_preserve_layout_and_explain_missing_output_folders() {
    let root = root();
    let output = invoke(root.path(), &["--output", "copies", "message.eml"], None);
    assert_eq!(output.status.code(), Some(2));
    let text = String::from_utf8(output.stderr).unwrap();
    assert!(text.contains("\n\nUsage:"), "{text}");
    assert!(!text.contains("\\n\\nUsage:"), "{text}");
    let missing = invoke(
        root.path(),
        &["--output-dir", "missing", "message.eml"],
        None,
    );
    assert_eq!(missing.status.code(), Some(2));
    let text = String::from_utf8(missing.stderr).unwrap();
    assert!(
        text.contains("Check that it exists and is connected, or use another folder"),
        "{text}"
    );
    assert!(text.contains("OS error"), "{text}");
}
#[test]
fn dry_run_and_create_refuse_an_unusable_output_before_streaming() {
    let root = root();
    fs::write(root.path().join("existing-file"), b"owned").unwrap();
    for folder in ["missing", "existing-file"] {
        let args = ["--output-dir", folder, "--", "message.eml"];
        let create = invoke(root.path(), &args, None);
        let mut dry_args = vec!["--check"];
        dry_args.extend(args);
        let check = invoke(root.path(), &dry_args, None);
        assert_eq!(check.status.code(), Some(2));
        assert_eq!(create.status.code(), Some(2));
        assert!(check.stdout.is_empty() && create.stdout.is_empty());
        assert_eq!(check.stderr, create.stderr);
    }
}
#[test]
fn actual_binary_version_help_and_argument_conflicts_have_checked_channel_contracts() {
    let root = root();
    let version = invoke(root.path(), &["--version"], None);
    assert!(version.status.success());
    assert_eq!(
        version.stdout,
        format!(
            "emlattachmentremover {}\n",
            eml_core::product::VERSION_WITH_REVISION.as_str()
        )
        .as_bytes()
    );
    assert!(version.stderr.is_empty());
    let help = invoke(root.path(), &["--help"], None);
    assert!(help.status.success());
    assert!(help.stderr.is_empty());
    assert!(
        String::from_utf8(help.stdout)
            .unwrap()
            .contains("--request")
    );
    for args in [
        vec!["--request", "-", "a.eml"],
        vec!["--request", "-", "--check"],
        vec!["--request", "-", "--output-dir", "out"],
        vec!["--format", "bogus"],
    ] {
        let output = invoke(root.path(), &args, None);
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert!(!output.stderr.is_empty());
    }
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    root.close().unwrap();
}
#[test]
fn actual_binary_positional_create_and_rerun_match_independent_bytes_and_exit() {
    let root = root();
    fs::write(root.path().join("a.eml"), INPUT).unwrap();
    for status in ["created", "verified"] {
        let output = invoke(root.path(), &["--format", "json", "--", "a.eml"], None);
        assert_eq!(
            output.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.stderr.is_empty());
        let values = events(&output.stdout);
        assert_eq!(values.len(), 3);
        assert_eq!(values[1]["outcome"], status);
        assert_eq!(values[2]["result"], "success");
        assert_eq!(
            fs::read(root.path().join("a.attachments-removed.eml")).unwrap(),
            GOLDEN
        );
        assert_eq!(fs::read(root.path().join("a.eml")).unwrap(), INPUT);
    }
    root.close().unwrap();
}
#[test]
fn actual_request_file_and_stdin_accept_both_output_formats_without_creating_dry_run_files() {
    let root = root();
    fs::write(root.path().join("a.eml"), INPUT).unwrap();
    let bytes = document(true);
    fs::write(root.path().join("request.json"), &bytes).unwrap();
    for format in ["human", "json"] {
        let file = invoke(
            root.path(),
            &["--request", "request.json", "--format", format],
            None,
        );
        assert_eq!(file.status.code(), Some(0));
        let pipe = invoke(
            root.path(),
            &["--request", "-", "--format", format],
            Some(&bytes),
        );
        assert_eq!(pipe.status.code(), Some(0));
        assert_eq!(file.stdout, pipe.stdout);
        assert!(file.stderr.is_empty() && pipe.stderr.is_empty());
    }
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 2);
    assert!(!root.path().join("a.attachments-removed.eml").exists());
    root.close().unwrap();
}
#[test]
fn malformed_and_oversize_request_errors_are_pre_stream_and_do_not_echo_document() {
    let root = root();
    for (bytes, offending_field) in [
        (b"{\"colour\":\"secret-synthetic-field\"}".to_vec(), None),
        (b"{\"protocol\":\"secret-synthetic-field\"}".to_vec(), None),
        (
            include_bytes!("../../../tests/contract/protocol/invalid-request.json").to_vec(),
            Some("unexpected"),
        ),
        (vec![b' '; 8 * 1024 * 1024 + 1], None),
    ] {
        let output = invoke(
            root.path(),
            &["--request", "-", "--format", "json"],
            Some(&bytes),
        );
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert!(output.stderr.len() < 2048);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!stderr.contains("secret-synthetic-field"));
        if let Some(field) = offending_field {
            assert!(stderr.contains(field), "{stderr}");
        }
    }
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    root.close().unwrap();
}
#[test]
fn missing_source_fails_alone_while_invalid_output_is_exit_two() {
    let root = root();
    fs::write(root.path().join("a.eml"), INPUT).unwrap();
    let output = invoke(
        root.path(),
        &["--format", "json", "--", "missing.eml", "a.eml"],
        None,
    );
    assert_eq!(output.status.code(), Some(1));
    let values = events(&output.stdout);
    let failed = values[1..3]
        .iter()
        .find(|item| item["outcome"] == "failed")
        .unwrap();
    assert_eq!(failed["error"]["code"], "READ_FAILED");
    assert_eq!(failed.get("edit"), Some(&serde_json::Value::Null));
    let display = Path::new(failed["source"]["display"].as_str().unwrap());
    assert_eq!(display.file_name().unwrap(), "missing.eml");
    assert_eq!(values[3]["counts"]["created"], 1);
    assert!(values[3]["run_error"].is_null());
    assert_eq!(values[3]["collection_complete"], true);
    assert_eq!(fs::read(root.path().join("a.eml")).unwrap(), INPUT);
    assert_eq!(
        fs::read(root.path().join("a.attachments-removed.eml")).unwrap(),
        GOLDEN
    );
    let output = invoke(
        root.path(),
        &["--format", "json", "--output-dir", "missing", "--", "a.eml"],
        None,
    );
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(!output.stderr.is_empty());
    root.close().unwrap();
}
#[cfg(unix)]
#[test]
fn a_symlink_loop_is_refused_without_blocking_a_valid_source() {
    let dir = root();
    fs::write(dir.path().join("good.eml"), INPUT).unwrap();
    std::os::unix::fs::symlink("loop", dir.path().join("loop")).unwrap();
    let output = invoke(
        dir.path(),
        &["--format", "json", "--", "loop", "good.eml"],
        None,
    );
    assert_eq!(output.status.code(), Some(1));
    let records = events(&output.stdout);
    let summary = records.last().unwrap();
    assert!(summary["run_error"].is_null());
    assert_eq!(summary["collection_complete"], true);
    assert_eq!(summary["counts"]["not_processed"], 0);
    assert_eq!(summary["counts"]["failed"], 1);
    assert_eq!(summary["counts"]["created"], 1);
    let item = records
        .iter()
        .find(|line| line["outcome"] == "failed")
        .unwrap();
    assert_eq!(item["source"]["display"], "loop");
    assert_eq!(item["error"]["code"], "READ_FAILED");
    assert_eq!(item["error"]["phase"], "admission");
    let copy = dir.path().join("good.attachments-removed.eml");
    assert_eq!(fs::read(&copy).unwrap(), GOLDEN);
    assert_eq!(fs::read(dir.path().join("good.eml")).unwrap(), INPUT);

    let human = invoke(dir.path(), &["--check", "--", "loop", "good.eml"], None);
    assert_eq!(human.status.code(), Some(1));
    let text = String::from_utf8_lossy(&human.stdout);
    assert!(text.contains("too many symbolic links"), "{text}");
    assert!(!text.contains("The total is incomplete"), "{text}");
}

#[test]
fn request_pipe_requires_eof_before_any_stream_or_copy() {
    let root = root();
    fs::write(root.path().join("a.eml"), INPUT).unwrap();
    let mut child = OwnedChild(
        Command::new(BIN)
            .current_dir(root.path())
            .args(["--request", "-", "--format", "json"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let observed = Arc::new(AtomicUsize::new(0));
    let stdout = drain(child.0.stdout.take().unwrap(), observed.clone());
    let stderr = drain(
        child.0.stderr.take().unwrap(),
        Arc::new(AtomicUsize::new(0)),
    );
    let mut padded = document(false);
    padded.resize(8_388_608, b' ');
    let input = written_input(&mut child.0, &padded);
    thread::sleep(Duration::from_millis(150));
    assert!(child.0.try_wait().unwrap().is_none());
    assert_eq!(observed.load(Ordering::Relaxed), 0);
    assert!(!root.path().join("a.attachments-removed.eml").exists());
    drop(input);
    assert_eq!(wait(&mut child.0).code(), Some(0));
    let values = events(&stdout.join().unwrap());
    assert_eq!(values[1]["outcome"], "created");
    assert!(stderr.join().unwrap().is_empty());
    assert_eq!(
        fs::read(root.path().join("a.attachments-removed.eml")).unwrap(),
        GOLDEN
    );
    root.close().unwrap();
}
#[test]
fn closed_stdout_before_request_eof_stops_before_business_work() {
    let root = root();
    fs::write(root.path().join("a.eml"), INPUT).unwrap();
    let mut child = OwnedChild(
        Command::new(BIN)
            .current_dir(root.path())
            .args(["--request", "-", "--format", "json"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let stderr = drain(
        child.0.stderr.take().unwrap(),
        Arc::new(AtomicUsize::new(0)),
    );
    // Close the sole reader before admitting any request. This establishes the
    // delivery failure without racing the helper's first event write.
    drop(child.0.stdout.take());
    drop(written_input(&mut child.0, &document(false)));
    let status = wait(&mut child.0).code();
    let diagnostics = stderr.join().unwrap();
    assert_eq!(status, Some(1), "{}", String::from_utf8_lossy(&diagnostics));
    assert!(
        String::from_utf8_lossy(&diagnostics)
            .contains("Output could not be written, so processing stopped after 0 of 1 emails."),
        "{}",
        String::from_utf8_lossy(&diagnostics)
    );
    assert_eq!(fs::read(root.path().join("a.eml")).unwrap(), INPUT);
    let mut entries: Vec<_> = fs::read_dir(root.path())
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            (entry.file_name(), entry.file_type().unwrap())
        })
        .collect();
    entries.sort_by(|left, right| left.0.cmp(&right.0));
    assert!(
        matches!(&entries[..], [(name, kind)] if name == "a.eml" && kind.is_file()),
        "Expected only the original file after stdout closed before Start. Found {entries:?}"
    );
    root.close().unwrap();
}
#[cfg(unix)]
fn signal(child: &Child, signal: rustix::process::Signal) {
    let pid = rustix::process::Pid::from_raw(i32::try_from(child.id()).unwrap()).unwrap();
    rustix::process::kill_process(pid, signal).unwrap();
}
#[cfg(unix)]
#[test]
fn first_stop_interrupts_unfinished_request_fifo_after_real_reader_handshake() {
    use rustix::fs::{Mode, OFlags, open};
    use rustix::io::ioctl_fionread;

    for delivered in [
        rustix::process::Signal::INT,
        rustix::process::Signal::TERM,
        rustix::process::Signal::HUP,
    ] {
        let root = root();
        fs::write(root.path().join("a.eml"), INPUT).unwrap();
        let fifo = root.path().join("request.fifo");
        assert!(
            Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap()
                .success()
        );
        let flags = OFlags::NONBLOCK | OFlags::CLOEXEC;
        let probe = open(&fifo, OFlags::RDONLY | flags, Mode::empty()).unwrap();
        let mut input = fs::File::from(open(&fifo, OFlags::WRONLY | flags, Mode::empty()).unwrap());
        let request = document(false);
        input.write_all(&request).unwrap();
        assert_eq!(ioctl_fionread(&probe).unwrap(), request.len() as u64);
        let mut child = OwnedChild(
            Command::new(BIN)
                .current_dir(root.path())
                .args(["--request", "request.fifo", "--format", "json"])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let observed = Arc::new(AtomicUsize::new(0));
        let stdout = drain(child.0.stdout.take().unwrap(), observed.clone());
        let stderr = drain(
            child.0.stderr.take().unwrap(),
            Arc::new(AtomicUsize::new(0)),
        );
        // The probe never reads. Only the child can drain the queued request,
        // which proves it started reading after installing its signal handler.
        // Keeping the writer open withholds EOF throughout the signal check.
        let deadline = Instant::now() + Duration::from_secs(10);
        while ioctl_fionread(&probe).unwrap() != 0 {
            assert!(
                child.0.try_wait().unwrap().is_none(),
                "CLI exited before reading"
            );
            assert!(
                Instant::now() < deadline,
                "CLI did not read the queued request"
            );
            thread::sleep(Duration::from_millis(10));
        }
        drop(probe);
        assert!(child.0.try_wait().unwrap().is_none());
        assert_eq!(observed.load(Ordering::Relaxed), 0);
        signal(&child.0, delivered);
        let status = wait(&mut child.0);
        assert_eq!(status.code(), Some(130), "after {delivered:?}: {status}");
        drop(input);
        assert!(stdout.join().unwrap().is_empty());
        assert!(stderr.join().unwrap().is_empty());
        assert!(!root.path().join("a.attachments-removed.eml").exists());
        assert_eq!(fs::read(root.path().join("a.eml")).unwrap(), INPUT);
        root.close().unwrap();
    }
}
#[test]
fn empty_selection_is_an_invocation_error_at_both_entry_points() {
    let root = root();
    for args in [vec![], vec!["--check"], vec!["--format", "json"]] {
        let output = invoke(root.path(), &args, None);
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert!(!output.stderr.is_empty());
    }
    let empty = br#"{"protocol":3,"paths":[],"output_directory":null,"check":false}"#;
    let output = invoke(
        root.path(),
        &["--request", "-", "--format", "json"],
        Some(empty),
    );
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("The request has no paths."));
    root.close().unwrap();
}
#[test]
fn invalid_argument_newlines_and_controls_cannot_forge_terminal_structure() {
    let root = root();
    for (plain, hostile) in [
        (
            vec!["--format", "bad", "--", "a.eml"],
            vec!["--format", "bad\nforged\u{1b}", "--", "a.eml"],
        ),
        (vec!["--bad"], vec!["--bad\nforged\u{1b}"]),
    ] {
        let baseline = invoke(root.path(), &plain, None);
        let output = invoke(root.path(), &hostile, None);
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        // Clap's authored formatting is allowed; argv may not add physical lines.
        assert_eq!(
            output.stderr.iter().filter(|b| **b == b'\n').count(),
            baseline.stderr.iter().filter(|b| **b == b'\n').count()
        );
        assert!(!output.stderr.contains(&0x1b));
        let text = String::from_utf8(output.stderr).unwrap();
        assert!(text.contains("<U+000A>forged<U+001B>"), "{text}");
        assert!(!text.contains("\nforged"), "{text}");
    }
    root.close().unwrap();
}

#[cfg(unix)]
#[test]
fn caller_argv_zero_does_not_replace_authored_help_program_name() {
    use std::os::unix::process::CommandExt;
    let root = root();
    let mut child = OwnedChild(
        Command::new(BIN)
            .arg0("fake\n\u{1b}name")
            .arg("--help")
            .current_dir(root.path())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let stdout = drain(
        child.0.stdout.take().unwrap(),
        Arc::new(AtomicUsize::new(0)),
    );
    let stderr = drain(
        child.0.stderr.take().unwrap(),
        Arc::new(AtomicUsize::new(0)),
    );
    assert_eq!(wait(&mut child.0).code(), Some(0));
    let bytes = stdout.join().unwrap();
    assert!(!bytes.contains(&0x1b));
    assert!(!String::from_utf8(bytes).unwrap().contains("fake"));
    assert!(stderr.join().unwrap().is_empty());
    root.close().unwrap();
}

#[path = "support/report_message.rs"]
mod report_message;
use report_message::large_report_message;
#[cfg(unix)]
#[test]
fn distinct_termination_requests_force_owned_process_after_observed_partial_report() {
    let root = root();
    let (input, golden) = large_report_message();
    fs::write(root.path().join("a.eml"), &input).unwrap();
    let mut child = OwnedChild(
        Command::new(BIN)
            .current_dir(root.path())
            .args(["--format", "json", "--", "a.eml"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let stderr = drain(
        child.0.stderr.take().unwrap(),
        Arc::new(AtomicUsize::new(0)),
    );
    let mut stdout = child.0.stdout.take().unwrap();
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    thread::spawn(move || {
        let mut prefix = vec![0; 65_536];
        let read = stdout.read_exact(&mut prefix);
        drop(sender.send((stdout, prefix, read)));
    });
    let (mut stdout, mut partial, read) = match receiver.recv_timeout(Duration::from_secs(15)) {
        Ok(observation) => observation,
        Err(error) => {
            child.0.kill().unwrap();
            child.0.wait().unwrap();
            panic!("Owned CLI did not deliver the report prefix: {error}");
        }
    };
    read.unwrap();
    assert!(String::from_utf8_lossy(&partial).contains("\"removed\":["));
    let copy = root.path().join("a.attachments-removed.eml");
    assert_eq!(fs::read(&copy).unwrap(), golden);
    assert!(child.0.try_wait().unwrap().is_none());
    // Both handlers are installed before the actual report is emitted. Distinct
    // standard signals cannot coalesce with each other; ctrlc queues a semaphore
    // post for each native delivery. Do not infer callback readiness from sleeps.
    signal(&child.0, rustix::process::Signal::INT);
    signal(&child.0, rustix::process::Signal::TERM);
    assert_eq!(wait(&mut child.0).code(), Some(130));
    stdout.read_to_end(&mut partial).unwrap();
    assert!(!partial.is_empty());
    assert!(!String::from_utf8_lossy(&partial).contains("\"type\":\"summary\""));
    assert_eq!(
        stderr.join().unwrap(),
        b"Stopped immediately after a second termination request.\n"
    );
    assert_eq!(fs::read(&copy).unwrap(), golden);
    assert_eq!(fs::read(root.path().join("a.eml")).unwrap(), input);
    root.close().unwrap();
}

#[test]
fn force_kill_preserves_original_bytes_mtime_and_the_complete_published_copy() {
    let root = root();
    let (input, golden) = large_report_message();
    let source = root.path().join("a.eml");
    fs::write(&source, &input).unwrap();
    let modified = fs::metadata(&source).unwrap().modified().unwrap();
    let mut child = OwnedChild(
        Command::new(BIN)
            .current_dir(root.path())
            .args(["--format", "json", "--", "a.eml"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let stderr = drain(
        child.0.stderr.take().unwrap(),
        Arc::new(AtomicUsize::new(0)),
    );
    let mut stdout = child.0.stdout.take().unwrap();
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    thread::spawn(move || {
        let mut prefix = vec![0; 65_536];
        let read = stdout.read_exact(&mut prefix);
        drop(sender.send((stdout, prefix, read)));
    });
    let (mut stdout, mut partial, read) = receiver
        .recv_timeout(Duration::from_secs(15))
        .expect("CLI must deliver its actual partial item report");
    read.unwrap();
    assert!(String::from_utf8_lossy(&partial).contains("\"removed\":["));
    assert_eq!(
        fs::read(root.path().join("a.attachments-removed.eml")).unwrap(),
        golden
    );
    // The remaining report exceeds the pipe capacity, so the producer is still
    // alive without a sleep or a private publication hook.
    assert!(child.0.try_wait().unwrap().is_none());
    child.0.kill().unwrap();
    let status = wait(&mut child.0);
    assert!(!status.success());
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(status.signal(), Some(9));
    }
    stdout.read_to_end(&mut partial).unwrap();
    assert!(!String::from_utf8_lossy(&partial).contains("\"type\":\"summary\""));
    assert!(stderr.join().unwrap().is_empty());
    assert_eq!(fs::read(&source).unwrap(), input);
    assert_eq!(fs::metadata(&source).unwrap().modified().unwrap(), modified);
    assert_eq!(
        fs::read(root.path().join("a.attachments-removed.eml")).unwrap(),
        golden
    );
}

#[test]
fn root_admission_agrees_across_create_check_and_request_without_touching_existing_files() {
    for (source, admitted) in [
        (b"not an email at all\0\xff".as_slice(), false),
        (b"Subject: minimal\r\n\r\nbody\0\xff".as_slice(), true),
    ] {
        for dry in [false, true] {
            for request in [false, true] {
                let root = root();
                fs::write(root.path().join("a.eml"), source).unwrap();
                let mut args = vec!["--format", "json"];
                if request {
                    args.extend(["--request", "-"]);
                } else {
                    if dry {
                        args.push("--check");
                    }
                    args.extend(["--", "a.eml"]);
                }
                let input = document(dry);
                let output = invoke(root.path(), &args, request.then_some(input.as_slice()));
                assert_eq!(output.status.code(), Some(i32::from(!admitted)));
                let values = events(&output.stdout);
                let item = &values[1];
                let expected_status = if admitted { "no_change" } else { "refused" };
                assert_eq!(item["outcome"], expected_status);
                if admitted {
                    assert_eq!(item["source_bytes"], source.len());
                    assert!(item.get("destination").is_none());
                    assert!(item.get("publication").is_none());
                    assert!(item.get("error").is_none());
                } else {
                    assert_eq!(item["error"]["code"], "MALFORMED");
                    assert_eq!(item["error"]["phase"], "prepare");
                    assert_eq!(item["publication"]["state"], "not_published");
                    assert_eq!(item.get("edit"), Some(&serde_json::Value::Null));
                }
                let target = root.path().join("a.attachments-removed.eml");
                assert!(!target.exists());
                fs::write(&target, b"existing target").unwrap();
                let retry = invoke(root.path(), &args, request.then_some(input.as_slice()));
                assert_eq!(events(&retry.stdout)[1]["outcome"], expected_status);
                assert_eq!(fs::read(target).unwrap(), b"existing target");
                assert_eq!(fs::read(root.path().join("a.eml")).unwrap(), source);
                assert_eq!(fs::read_dir(root.path()).unwrap().count(), 2);
            }
        }
    }
}

#[test]
fn plain_outcomes_and_diagnostics_preserve_process_exit_contract() {
    let root = root();
    fs::write(root.path().join("one.eml"), INPUT).unwrap();
    fs::write(
        root.path().join("plain.eml"),
        b"Subject: Plain\r\n\r\nBody\r\n",
    )
    .unwrap();
    fs::write(root.path().join("empty.eml"), b"").unwrap();
    fs::write(root.path().join("garbage.eml"), b"garbage").unwrap();
    fs::write(root.path().join("notes.txt"), b"not an email").unwrap();
    let mut observed = String::new();
    for (args, code, labels) in [
        (
            vec!["--check", "--", "one.eml", "plain.eml"],
            0,
            vec!["Ready", "Nothing to remove"],
        ),
        (
            vec!["--", "one.eml", "plain.eml"],
            0,
            vec!["Copy saved", "Nothing to remove"],
        ),
        (
            vec!["--", "one.eml", "plain.eml"],
            0,
            vec!["Copy already exists"],
        ),
        (
            vec!["--check", "--", "empty.eml", "garbage.eml", "notes.txt"],
            1,
            vec!["Not an email"],
        ),
        (vec!["--", "missing.eml"], 1, vec!["Can’t be read"]),
    ] {
        let output = invoke(root.path(), &args, None);
        assert_eq!(output.status.code(), Some(code));
        let text = String::from_utf8(output.stdout).unwrap();
        observed += &format!("$ {}\n{text}", args.join(" "));
        for label in labels {
            assert!(text.contains(label), "{text}");
        }
        for forbidden in [
            "Known items",
            "Prepared only",
            "No new copy published",
            "[0]",
        ] {
            assert!(!text.contains(forbidden), "{text}");
        }
        if text.contains("[Code: MALFORMED") {
            assert!(
                text.find("This file isn’t an email.").unwrap()
                    < text.find("[Code: MALFORMED").unwrap(),
                "{text}"
            );
            assert!(text.contains("It may be empty or a different kind of file"));
        }
        assert!(text.contains(&format!("Exit {code}")));
        assert!(!text.contains("0 not processed"));
    }
    assert_eq!(
        observed,
        include_str!("support/human-output.txt").replace(
            "@VERSION@",
            eml_core::product::VERSION_WITH_REVISION.as_str()
        )
    );
}

#[test]
fn field_human_native_failures_keep_numeric_causes() {
    let root = root();
    let human = invoke(root.path(), &["--", "missing.eml"], None);
    let json = invoke(
        root.path(),
        &["--format", "json", "--", "missing.eml"],
        None,
    );
    assert_eq!(human.status.code(), Some(1));
    assert_eq!(json.status.code(), Some(1));
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.contains("(OS error 2)"), "{text}");
    let records: Vec<serde_json::Value> = json
        .stdout
        .split(|b| *b == b'\n')
        .filter(|l| !l.is_empty())
        .map(|l| serde_json::from_slice(l).unwrap())
        .collect();
    assert!(
        records[1]["error"]["detail"]
            .as_str()
            .unwrap()
            .contains("(OS error 2)")
    );
}

#[test]
fn human_preview_reports_only_observed_resource_conflicts() {
    let dir = root();
    let input =
        include_bytes!("../../../tests/contract/mime/inputs/39-mixed-resource-conflict.eml");
    fs::write(dir.path().join("one.eml"), input).unwrap();
    let result = invoke(dir.path(), &["--check", "--", "one.eml"], None);
    assert_eq!(result.status.code(), Some(0));
    let text = String::from_utf8(result.stdout).unwrap();
    assert!(
        text.contains("Kept: conflict.png (shown in the message)")
            && text.contains("Kept: resource.png (shown in the message)"),
        "{text}"
    );
    assert!(!text.contains("saved."), "{text}");
    assert!(!dir.path().join("one.attachments-removed.eml").exists());
}

#[test]
fn incomplete_collection_does_not_invent_a_read_failure() {
    let root = root();
    fs::write(root.path().join("one.eml"), INPUT).unwrap();
    fs::create_dir(root.path().join("copies")).unwrap();
    let args = ["--output-dir", "copies", "--", "."];
    let human = invoke(root.path(), &args, None);
    let json = invoke(
        root.path(),
        &["--format", "json", "--output-dir", "copies", "--", "."],
        None,
    );
    assert_eq!(human.status.code(), Some(1));
    assert_eq!(json.status.code(), Some(1));
    let records = events(&json.stdout);
    assert_eq!(records[1]["run_error"]["code"], "OUTPUT_OVERLAP");
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(
        !text.contains("Selection checking did not complete"),
        "{text}"
    );
    assert!(
        text.contains("The save folder is inside a selected folder"),
        "{text}"
    );
    assert_eq!(text.lines().last(), Some("Exit 1"));
    let equal = invoke(
        root.path(),
        &["--output-dir", "copies", "--", "copies"],
        None,
    );
    let equal = String::from_utf8(equal.stdout).unwrap();
    assert_eq!(text.lines().next(), equal.lines().next());
    assert!(!text.contains("selected paths could not be read"));
    assert_eq!(fs::read_dir(root.path().join("copies")).unwrap().count(), 0);

    let prefix = invoke(
        root.path(),
        &["--output-dir", "copies", "--", "one.eml", "."],
        None,
    );
    let text = String::from_utf8(prefix.stdout).unwrap();
    assert_eq!(prefix.status.code(), Some(1));
    assert!(!text.contains("1 not processed"), "{text}");

    let empty = invoke(root.path(), &["--check", "--", "copies"], None);
    let text = String::from_utf8(empty.stdout).unwrap();
    assert_eq!(empty.status.code(), Some(1));
    assert!(!text.contains(" · ."), "{text}");
}

#[test]
fn absolute_requests_emit_paths_compatible_with_native_worker_navigation() {
    let root = root();
    let source = root.path().join("one.eml");
    fs::write(&source, INPUT).unwrap();
    let request = serde_json::json!({"protocol":3,"paths":[eml_protocol::NativePathValue::new(&source)],"output_directory":null,"check":true});
    let encoded = serde_json::to_vec(&request).unwrap();
    let result = invoke(
        root.path(),
        &["--format", "json", "--request", "-"],
        Some(&encoded),
    );
    assert_eq!(result.status.code(), Some(0));
    let records = events(&result.stdout);
    assert_eq!(records[1]["outcome"], "planned");
    for field in ["source", "destination"] {
        let path: eml_protocol::records::ReportPathRecord =
            serde_json::from_value(records[1][field].clone()).unwrap();
        assert!(path.native_absolute_path().is_some(), "{field}");
    }
    assert!(!root.path().join("one.attachments-removed.eml").exists());
}

#[test]
fn cli_omits_empty_attachment_counts_and_indents_item_details() {
    let root = root();
    fs::write(root.path().join("empty.eml"), b"").unwrap();
    fs::write(
        root.path().join("plain.eml"),
        b"Content-Type: text/plain\r\n\r\nbody\r\n",
    )
    .unwrap();
    let output = invoke(
        root.path(),
        &["--check", "--", "empty.eml", "plain.eml"],
        None,
    );
    let text = String::from_utf8(output.stdout).unwrap();
    for label in ["Not an email", "Nothing to remove"] {
        let line = text
            .lines()
            .find(|line| line.starts_with(label))
            .unwrap_or_else(|| panic!("Missing {label:?} item in {text:?}"));
        assert!(
            !line.contains("→") && !line.contains("0 attachments"),
            "{line}"
        );
    }
    let mut details = text.lines().filter(|line| line.starts_with(' ')).peekable();
    assert!(details.peek().is_some(), "Missing item details in {text:?}");
    for line in details {
        assert!(line.starts_with(&" ".repeat(25)), "{line}");
    }
}

#[test]
fn cli_final_line_uses_shared_verdict_and_parts() {
    use eml_core::catalog::{BatchTotals, HeadlineMode, Outcome};
    let root = root();
    fs::write(root.path().join("one.eml"), INPUT).unwrap();
    fs::write(
        root.path().join("plain.eml"),
        b"Subject: Plain\r\n\r\nBody\r\n",
    )
    .unwrap();
    fs::write(root.path().join("bad.eml"), b"").unwrap();
    for dry in [true, false] {
        let args = if dry {
            vec!["--check", "--", "one.eml", "plain.eml", "bad.eml"]
        } else {
            vec!["--", "one.eml", "plain.eml", "bad.eml"]
        };
        let output = invoke(root.path(), &args, None);
        let totals = BatchTotals::from(
            [
                (
                    Some(if dry {
                        Outcome::Ready
                    } else {
                        Outcome::CopySaved
                    }),
                    eml_core::catalog::Removals { attachments: 1 },
                ),
                (Some(Outcome::NoChange), Default::default()),
                (
                    Some(Outcome::Failed(eml_core::ErrorCode::Malformed)),
                    Default::default(),
                ),
            ],
            0,
        );
        let h = totals.headline(if dry {
            HeadlineMode::Check { total: Some(3) }
        } else {
            HeadlineMode::Done {
                incomplete_create: false,
            }
        });
        let text = String::from_utf8(output.stdout).unwrap();
        assert_eq!(
            text.lines().last().unwrap(),
            format!("{} · {}. Exit 1", h.verdict, h.parts.join(" · "))
        );
        assert!(h.parts.iter().all(|p| !p.starts_with("0 ")));
    }
}

#[test]
fn help_and_usage_are_exact_prose() {
    let root = root();
    let help = invoke(root.path(), &["--help"], None);
    #[cfg(not(windows))]
    let expected_help = include_bytes!("support/field-help.txt").as_slice();
    #[cfg(windows)]
    let expected_help = include_bytes!("support/field-help-windows.txt").as_slice();
    assert_eq!(help.stdout, expected_help);
    assert!(help.stderr.is_empty());
    let usage = invoke(root.path(), &["--format", "bogus"], None);
    assert_eq!(usage.stderr, include_bytes!("support/field-usage.txt"));
}
#[test]
fn mailbox_and_incomplete_multipart_are_refused_without_a_copy() {
    let root = root();
    for (name, wire, code) in [
        (
            "mailbox",
            include_bytes!("../../../tests/contract/mime/inputs/15-mailbox-export.eml").as_slice(),
            "MAILBOX_FILE",
        ),
        (
            "malformed",
            include_bytes!("../../../tests/contract/mime/inputs/18-incomplete-multipart.eml"),
            "MALFORMED",
        ),
    ] {
        let source = format!("{name}.eml");
        fs::write(root.path().join(&source), wire).unwrap();
        let output = invoke(root.path(), &["--format", "json", "--", &source], None);
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stderr.is_empty());
        let line = output.stdout.split(|&byte| byte == b'\n').nth(1).unwrap();
        let item: serde_json::Value = serde_json::from_slice(line).unwrap();
        assert_eq!(item["outcome"], "refused");
        assert_eq!(item["error"]["code"], code);
        assert!(
            !root
                .path()
                .join(format!("{name}.attachments-removed.eml"))
                .exists()
        );
        assert_eq!(fs::read(root.path().join(source)).unwrap(), wire);
    }
}

#[test]
fn unavailable_save_folder_has_one_plain_core_explanation() {
    let root = root();
    fs::write(root.path().join("a.eml"), INPUT).unwrap();
    let missing = root.path().join("missing");
    let output = invoke(
        root.path(),
        &["--output-dir", missing.to_str().unwrap(), "--", "a.eml"],
        None,
    );
    assert!(String::from_utf8(output.stderr).unwrap().contains(&format!(
        "The save folder isn’t available: {}. Check that it exists and is connected, or use another folder.",
        expected_display_path(&missing)
    )));
    assert!(!root.path().join("a.attachments-removed.eml").exists());
}
#[test]
fn damaged_mail_has_different_guidance_from_non_mail() {
    let root = root();
    fs::write(
        root.path().join("damaged.eml"),
        include_bytes!("../../../tests/contract/mime/inputs/18-incomplete-multipart.eml"),
    )
    .unwrap();
    fs::write(root.path().join("empty.eml"), b"").unwrap();
    let output = invoke(root.path(), &["--", "damaged.eml", "empty.eml"], None);
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("This email’s structure is damaged or incomplete. No copy was made."));
    assert!(
        text.contains("This file isn’t an email. It may be empty or a different kind of file.")
    );
    let mut over_limit = b"Content-Type: multipart/mixed; boundary=B\r\n\r\n".to_vec();
    for _ in 0..10_000 {
        over_limit.extend_from_slice(b"--B\r\n\r\nbody\r\n");
    }
    over_limit.extend_from_slice(b"--B--\r\n");
    fs::write(root.path().join("large.eml"), over_limit).unwrap();
    let output = invoke(root.path(), &["--", "large.eml"], None);
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("10,000 inspected parts"), "{text}");
    assert!(!text.contains("256 MiB"), "{text}");
    let output = invoke(
        root.path(),
        &["--check", "--format", "json", "--", "large.eml"],
        None,
    );
    let item: serde_json::Value =
        serde_json::from_slice(output.stdout.split(|byte| *byte == b'\n').nth(1).unwrap()).unwrap();
    assert_eq!(item["error"]["code"], "LIMIT_EXCEEDED");
    assert_eq!(
        item["error"]["limit"],
        serde_json::json!({"kind": "parts", "max": 10_000})
    );
}

#[test]
fn request_document_names_the_reason_once() {
    let root = root();
    for (wire, reason) in [
        (
            r#"{"protocol":3,"paths":[],"output_directory":null,"check":true,"colour":"red"}"#,
            "unknown field `colour`",
        ),
        (
            r#"{"protocol":3,"protocol":3,"paths":[],"output_directory":null,"check":true}"#,
            "duplicate field `protocol`",
        ),
        (
            r#"{"protocol":3,"paths":[],"output_directory":null,"check":true} trailing"#,
            "trailing characters",
        ),
    ] {
        let output = invoke(root.path(), &["--request", "-"], Some(wire.as_bytes()));
        let text = String::from_utf8(output.stderr).unwrap();
        assert_eq!(
            text.matches("Invalid request document").count(),
            1,
            "{text}"
        );
        assert!(text.contains(reason), "{text}");
    }
}

#[test]
fn cli_failure_labels_and_file_destination_are_truthful() {
    let root = root();
    fs::write(root.path().join("empty.eml"), b"").unwrap();
    fs::write(
        root.path().join("damaged.eml"),
        include_bytes!("../../../tests/contract/mime/inputs/18-incomplete-multipart.eml"),
    )
    .unwrap();
    let output = invoke(
        root.path(),
        &["--check", "--", "empty.eml", "damaged.eml"],
        None,
    );
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(
        text.lines().any(|l| l.starts_with("Not an email ")),
        "{text}"
    );
    assert!(
        text.lines().any(|l| l.starts_with("Damaged email ")),
        "{text}"
    );
    let target = root.path().join("file");
    fs::write(&target, b"owned").unwrap();
    let output = invoke(
        root.path(),
        &[
            "--output-dir",
            target.to_str().unwrap(),
            "--",
            "damaged.eml",
        ],
        None,
    );
    assert!(String::from_utf8(output.stderr).unwrap().contains(&format!(
        "{} isn’t a folder. Use a folder for the copies.",
        expected_display_path(&target)
    )));
}

fn expected_display_path(path: &Path) -> String {
    let path = path.to_string_lossy();
    if cfg!(windows) {
        path.replace('/', "\\")
    } else {
        path.into_owned()
    }
}

#[test]
fn mixed_protocol_results_keep_successful_copies_and_failure_status() {
    let root = root();
    fs::write(root.path().join("a-good.eml"), INPUT).unwrap();
    fs::write(root.path().join("b-invalid.eml"), b"Not an email").unwrap();
    let output = invoke(
        root.path(),
        &["--format", "json", "--", "a-good.eml", "b-invalid.eml"],
        None,
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stderr.is_empty());
    assert_eq!(
        fs::read(root.path().join("a-good.attachments-removed.eml")).unwrap(),
        include_bytes!("../../../tests/contract/mime/golden/01-gmail-attachment.eml")
    );
    let records: Vec<serde_json::Value> = std::str::from_utf8(&output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(records.len(), 4);
    assert_eq!(records[0]["protocol"], 3);
    assert_eq!(records[1]["publication"]["state"], "published");
    assert_eq!(records[2]["outcome"], "refused");
    assert_eq!(
        records[3],
        serde_json::json!({
            "type": "summary",
            "counts": {"no_change": 0, "created": 1, "verified": 0, "planned": 0, "refused": 1, "failed": 0, "stopped": 0, "uncertain": 0, "not_processed": 0},
            "interrupted": false,
            "collection_complete": true,
            "run_error": null,
            "additional_folder_loss": null,
            "result": "failure"
        })
    );
}

#[test]
fn requests_for_other_protocols_exit_before_opening_a_stream() {
    let root = root();
    for version in [2, 4, 99] {
        let request =
            format!(r#"{{"protocol":{version},"paths":[],"output_directory":null,"check":true}}"#);
        let output = invoke(
            root.path(),
            &["--format", "json", "--request", "-"],
            Some(request.as_bytes()),
        );
        assert_eq!(output.status.code(), Some(2), "protocol {version}");
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains("Request must use protocol 3"));
    }
}

#[cfg(unix)]
#[test]
fn mirrored_folders_apply_the_child_process_umask() {
    use std::os::unix::fs::PermissionsExt;
    let root = root();
    fs::create_dir(root.path().join("source")).unwrap();
    fs::write(root.path().join("source/note.eml"), INPUT).unwrap();
    for (umask, expected) in [("022", 0o755), ("077", 0o700)] {
        let target = root.path().join(umask);
        fs::create_dir(&target).unwrap();
        let result = Command::new("/bin/sh")
            .current_dir(root.path())
            .args(["-c", "umask \"$1\"; shift; exec \"$@\"", "test", umask])
            .arg(env!("CARGO_BIN_EXE_emlattachmentremover"))
            .args(["--output-dir", umask, "--", "source"])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(
            fs::metadata(target.join("source"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            expected
        );
    }
}

#[test]
fn declared_filename_errors_are_distinct_from_literal_replacement_text() {
    let root = root();
    for (name, filename, human, wire) in [
        (
            "bad",
            "filename*=UTF-8''a%FFb.txt",
            "a<0xFF>b.txt",
            "a�b.txt",
        ),
        ("literal", "filename=\"a�b.txt\"", "a�b.txt", "a�b.txt"),
        (
            "bom",
            "filename*=UTF-8''%EF%BB%BFa.txt",
            "<U+FEFF>a.txt",
            "\u{feff}a.txt",
        ),
        (
            "mixed",
            "filename*=Shift_JIS''%82%a0%ffb.txt",
            "あ<0xFF>b.txt",
            "あ�b.txt",
        ),
        (
            "wide",
            "filename*=UTF-16LE''%61%00%00%D8%62%00",
            "a<0x00><0xD8>b",
            "a�b",
        ),
    ] {
        let name = format!("{name}.eml");
        let source = format!(
            "Content-Type: multipart/mixed; boundary=B\r\n\r\n--B\r\n\r\nBody\r\n--B\r\nContent-Disposition: attachment; {filename}\r\n\r\nfile\r\n--B--\r\n"
        );
        fs::write(root.path().join(&name), source).unwrap();
        let result = invoke(root.path(), &["--check", "--", &name], None);
        assert!(result.status.success());
        let human_output = String::from_utf8(result.stdout).unwrap();
        assert!(human_output.contains(human), "{human_output}");
        let result = invoke(
            root.path(),
            &["--check", "--format", "json", "--", &name],
            None,
        );
        let rows = events(&result.stdout);
        assert_eq!(rows[1]["removed"][0]["filename"], wire);
    }
}

#[test]
fn malformed_headers_report_the_failing_direct_or_forwarded_section() {
    let dir = root();
    let outer = "Content-Type: multipart/mixed; boundary=B\r\n\r\n--B\r\n\r\nbody\r\n--B\r\n";
    for (name, child) in [
        (
            "direct.eml",
            "Content-Type: text/plain\r\ninvalid header\r\n\r\nbody",
        ),
        (
            "forward.eml",
            "Content-Type: message/rfc822\r\n\r\nSubject: inner\r\ninvalid header",
        ),
    ] {
        let wire = format!("{outer}{child}\r\n--B--\r\n");
        fs::write(dir.path().join(name), wire.as_bytes()).unwrap();
        let result = invoke(dir.path(), &["--format", "json", "--", name], None);
        let wire_events = events(&result.stdout);
        let item = &wire_events[1];
        assert_eq!(item["outcome"], "refused");
        assert_eq!(result.status.code(), Some(1));
        assert_eq!(item["error"]["code"], "MALFORMED");
        assert_eq!(item["error"]["section"], "2");
        assert_eq!(fs::read(dir.path().join(name)).unwrap(), wire.as_bytes());
    }
}

#[test]
fn long_status_rows_keep_both_absolute_paths_on_separate_lines() {
    let root = root();
    let folder = root.path().join("long-folder-".repeat(10));
    fs::create_dir(&folder).unwrap();
    let source = folder.join("mail.eml");
    let destination = folder.join("mail.attachments-removed.eml");
    fs::write(&source, INPUT).unwrap();
    let shown_source = expected_display_path(&source);
    let shown_destination = expected_display_path(&destination);
    let result = invoke(
        root.path(),
        &["--check", "--", source.to_str().unwrap()],
        None,
    );
    assert!(result.status.success());
    let output = String::from_utf8(result.stdout).unwrap();
    let row = output
        .lines()
        .find(|line| line.starts_with("Ready"))
        .unwrap();
    assert!(row.ends_with(&shown_source), "{output}");
    assert!(
        output.lines().any(|line| line
            .trim_start()
            .starts_with(&format!("→ {shown_destination}"))),
        "{output}"
    );
}

#[test]
fn directory_at_copy_name_is_described_as_an_existing_entry() {
    let root = root();
    fs::write(root.path().join("mail.eml"), INPUT).unwrap();
    fs::create_dir(root.path().join("mail.attachments-removed.eml")).unwrap();
    let result = invoke(root.path(), &["--", "mail.eml"], None);
    assert_eq!(result.status.code(), Some(1));
    let output = String::from_utf8(result.stdout).unwrap();
    assert!(output.contains("mail.attachments-removed.eml"), "{output}");
    assert!(
        output.contains("An existing entry already uses the copy’s name"),
        "{output}"
    );
    assert!(!output.contains("different file"), "{output}");
    assert!(
        output
            .lines()
            .any(|line| line.contains("mail.eml") && line.contains("1 attachment")),
        "{output}"
    );
    assert!(!output.contains("report.pdf"), "{output}");

    let result = invoke(root.path(), &["--format", "json", "--", "mail.eml"], None);
    assert_eq!(result.status.code(), Some(1));
    let records = events(&result.stdout);
    let item = &records[1];
    assert_eq!(item["outcome"], "refused");
    assert_eq!(item["error"]["code"], "DESTINATION_EXISTS");
    assert_eq!(item["publication"]["state"], "not_published");
    assert_eq!(item["edit"]["copy_bytes"], GOLDEN.len());
    assert_eq!(item["edit"]["note"]["entries"], 1);
    assert!(item.get("copy_bytes").is_none());
    assert!(root.path().join("mail.attachments-removed.eml").is_dir());
}

#[test]
fn depth_refusal_states_the_limit_once_and_keeps_the_remedy_before_exit() {
    let root = root();
    let deep =
        (0..=eml_core::MAX_WALK_DEPTH).fold(root.path().join("deep"), |path, _| path.join("a"));
    fs::create_dir_all(&deep).unwrap();
    fs::write(deep.join("mail.eml"), INPUT).unwrap();
    let result = invoke(root.path(), &["--check", "--", "deep"], None);
    assert_eq!(result.status.code(), Some(1));
    let output = String::from_utf8(result.stdout).unwrap();
    assert_eq!(
        output
            .matches("Folders are nested more than 64 levels deep")
            .count(),
        1
    );
    assert!(output.contains("Process a shallower folder."), "{output}");
    assert_eq!(output.lines().last(), Some("Exit 1"));
}

#[test]
fn explicit_save_root_overlap_is_directional_in_check_and_create() {
    for (output, accepted) in [
        ("Tree", false),
        ("Tree/child", false),
        #[cfg(unix)]
        ("inside-link", false),
        (".", true),
        ("copies", true),
    ] {
        let temp = root();
        let base = temp.path();
        fs::create_dir_all(base.join("Tree/child")).unwrap();
        fs::create_dir(base.join("copies")).unwrap();
        #[cfg(unix)]
        if output == "inside-link" {
            std::os::unix::fs::symlink("Tree/child", base.join(output)).unwrap();
        }
        let originals = ["Tree/top.eml", "Tree/child/nested.eml"];
        for path in originals {
            fs::write(base.join(path), INPUT).unwrap();
        }
        let saved = base.join(output);
        let destinations = [
            saved.join("Tree/top.attachments-removed.eml"),
            saved.join("Tree/child/nested.attachments-removed.eml"),
        ];
        for checking in [true, false] {
            let mut args = vec![
                "--format",
                "json",
                "--output-dir",
                saved.to_str().unwrap(),
                "Tree",
            ];
            if checking {
                args.insert(0, "--check");
            }
            let result = invoke(base, &args, None);
            let records = events(&result.stdout);
            assert_eq!(
                result.status.code(),
                Some(i32::from(!accepted)),
                "{output}: {records:?}"
            );
            let summary = records.last().unwrap();
            if accepted {
                assert_eq!(records.len(), 4, "{records:?}");
                let items = &records[1..3];
                assert_eq!(
                    items
                        .iter()
                        .map(|item| item["outcome"].as_str().unwrap())
                        .collect::<Vec<_>>(),
                    [if checking { "planned" } else { "created" }; 2]
                );
                for path in &destinations {
                    assert!(items.iter().any(|item| {
                        item["destination"]["display"]
                            .as_str()
                            .is_some_and(|display| Path::new(display) == path)
                    }));
                    if checking {
                        assert!(!path.exists());
                    } else {
                        assert_eq!(fs::read(path).unwrap(), GOLDEN);
                    }
                }
            } else {
                assert_eq!(records.len(), 2, "{records:?}");
                assert_eq!(summary["run_error"]["code"], "OUTPUT_OVERLAP");
                assert_eq!(summary["counts"]["created"], 0);
                assert_eq!(fs::read_dir(base.join("Tree")).unwrap().count(), 2);
                assert_eq!(fs::read_dir(base.join("Tree/child")).unwrap().count(), 1);
            }
            for path in originals {
                assert_eq!(fs::read(base.join(path)).unwrap(), INPUT);
            }
        }
    }
}
