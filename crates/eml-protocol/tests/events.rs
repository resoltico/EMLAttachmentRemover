//! Hand-authored protocol output and actual owned-library integration.
use eml_core::{Event, EventSink, OutputLocation, RunControl, RunMode, RunRequest, RunResult, run};
use eml_protocol::JsonSink;
use std::{
    fs, io,
    path::{Path, PathBuf},
};
fn root() -> tempfile::TempDir {
    let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/event-tests");
    fs::create_dir_all(&parent).unwrap();
    tempfile::tempdir_in(parent).unwrap()
}
fn request(root: &Path, mode: RunMode) -> RunRequest {
    RunRequest {
        paths: vec!["a.eml".into()],
        working_directory: fs::canonicalize(root).unwrap(),
        output: OutputLocation::BesideSource,
        mode,
    }
}
fn values(bytes: &[u8]) -> Vec<serde_json::Value> {
    assert_eq!(bytes.last(), Some(&b'\n'));
    bytes
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice(line).unwrap())
        .collect()
}
#[test]
fn replaced_destination_mirror_reports_a_wire_address_error_without_a_publication() {
    struct ReplaceMirror {
        wire: JsonSink<Vec<u8>>,
        mirror: PathBuf,
        former: PathBuf,
    }
    impl EventSink for ReplaceMirror {
        fn emit(&mut self, event: Event<'_>) -> io::Result<()> {
            if matches!(&event, Event::Item(first) if first.index == 0) {
                fs::rename(&self.mirror, &self.former)?;
                fs::create_dir(&self.mirror)?;
            }
            self.wire.emit(event)
        }
    }

    let root = root();
    let source = root.path().join("selected");
    let output = root.path().join("copies");
    let mirror = output.join("selected");
    fs::create_dir(&source).unwrap();
    fs::create_dir_all(&mirror).unwrap();
    let message = source.join("a.eml");
    let input = include_bytes!("../../../tests/contract/mime/inputs/01-gmail-attachment.eml");
    fs::write(&message, input).unwrap();
    let first = root.path().join("0-first.eml");
    fs::write(&first, input).unwrap();
    let request = RunRequest::from_absolute(
        vec![first, source],
        OutputLocation::Directory(output),
        RunMode::DryRun,
    )
    .unwrap();
    let mut sink = ReplaceMirror {
        wire: JsonSink::new(Vec::new()),
        mirror,
        former: root.path().join("former"),
    };
    let outcome = run(&request, &RunControl::default(), &mut sink).unwrap();
    assert_eq!(outcome.result(), RunResult::Failure);
    let events = values(&sink.wire.into_inner());
    assert_eq!(events.len(), 4);
    assert_eq!(
        events[2]["error"],
        serde_json::json!({
            "code": "ADDRESS_CHANGED",
            "phase": "address",
            "detail": "Destination parent differs from its planned binding",
            "section": null,
        })
    );
    assert_eq!(events[2]["publication"]["state"], "not_published");
    assert_eq!(events[2]["publication"]["address"], "changed");
    assert_eq!(events[3]["counts"]["failed"], 1);
    assert_eq!(fs::read(message).unwrap(), input);
    assert_eq!(fs::read_dir(sink.mirror).unwrap().count(), 0);
    assert_eq!(fs::read_dir(sink.former).unwrap().count(), 0);
}
#[test]
fn actual_no_change_check_matches_hand_authored_native_path_and_outcome() {
    let root = root();
    let input = b"Content-Type: text/plain\r\n\r\nbody\r\n";
    assert_eq!(input.len(), 34);
    fs::write(root.path().join("a.eml"), input).unwrap();
    let req = request(root.path(), RunMode::DryRun);
    let mut sink = JsonSink::new(Vec::new());
    let outcome = run(&req, &RunControl::default(), &mut sink).unwrap();
    assert_eq!(outcome.result(), RunResult::Success);
    let bytes = sink.into_inner();
    #[cfg(unix)]
    let actual = String::from_utf8(bytes).unwrap();
    #[cfg(windows)]
    {
        use base64::{Engine, engine::general_purpose::STANDARD};
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        let prefix: Vec<_> = req.working_directory.as_os_str().encode_wide().collect();
        let mut events = values(&bytes);
        let raw = STANDARD
            .decode(events[1]["source"]["native"]["base64"].as_str().unwrap())
            .unwrap();
        assert_eq!(raw.len() % 2, 0);
        let wide: Vec<_> = raw
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        assert!(wide.starts_with(&prefix));
        assert_eq!(wide[prefix.len()], 92);
        let mut normalized: Vec<_> = r"\\?\C:\ROOT".encode_utf16().collect();
        normalized.extend_from_slice(&wide[prefix.len()..]);
        let native = std::ffi::OsString::from_wide(&normalized);
        let encoded: Vec<_> = native.encode_wide().flat_map(u16::to_le_bytes).collect();
        events[1]["source"]["native"]["base64"] = STANDARD.encode(encoded).into();
        // Structural equality preserves the hand-authored protocol values while
        // normalization changes only the random temporary root.
        let expected = include_str!("../../../tests/contract/protocol/no-change-windows.jsonl")
            .replace("@VERSION@", env!("CARGO_PKG_VERSION"));
        assert_eq!(events, values(expected.as_bytes()));
    }
    #[cfg(unix)]
    assert_eq!(
        values(actual.as_bytes()),
        values(
            include_str!("../../../tests/contract/protocol/no-change-unix.jsonl")
                .replace("@VERSION@", env!("CARGO_PKG_VERSION"))
                .as_bytes()
        )
    );
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    assert_eq!(fs::read(root.path().join("a.eml")).unwrap(), input);
    root.close().unwrap();
}
#[test]
fn actual_check_matches_both_hand_authored_plan_actions() {
    let root = root();
    let input = include_bytes!("../../../tests/contract/mime/inputs/01-gmail-attachment.eml");
    let golden = include_bytes!("../../../tests/contract/mime/golden/01-gmail-attachment.eml");
    let source = root.path().join("a.eml");
    let copy = root.path().join("a.attachments-removed.eml");
    fs::write(&source, input).unwrap();
    let req = request(root.path(), RunMode::DryRun);
    for existing in [false, true] {
        if existing {
            fs::write(&copy, golden).unwrap();
        }
        let mut sink = JsonSink::new(Vec::new());
        let outcome = run(&req, &RunControl::default(), &mut sink).unwrap();
        assert_eq!(outcome.result(), RunResult::Success);
        let mut actual = values(&sink.into_inner());
        #[cfg(unix)]
        let expected = if existing {
            include_str!("../../../tests/contract/protocol/planned-existing.jsonl")
        } else {
            include_str!("../../../tests/contract/protocol/planned-create-unix.jsonl")
        };
        #[cfg(windows)]
        let expected = if existing {
            include_str!("../../../tests/contract/protocol/planned-existing-windows.jsonl")
        } else {
            include_str!("../../../tests/contract/protocol/planned-create-windows.jsonl")
        };
        let expected = values(
            expected
                .replace("@VERSION@", env!("CARGO_PKG_VERSION"))
                .as_bytes(),
        );
        #[cfg(windows)]
        for key in ["source", "destination"] {
            use base64::{Engine, engine::general_purpose::STANDARD};
            use std::os::windows::ffi::OsStrExt;
            let path = if key == "source" { &source } else { &copy };
            let path = req.working_directory.join(path.file_name().unwrap());
            let raw: Vec<_> = path
                .as_os_str()
                .encode_wide()
                .flat_map(u16::to_le_bytes)
                .collect();
            assert_eq!(actual[1][key]["native"]["base64"], STANDARD.encode(raw));
            actual[1][key]["native"]["base64"] = expected[1][key]["native"]["base64"].clone();
        }
        if existing {
            let identity = &mut actual[1]["existing_observation"]["identity"];
            let reference = &expected[1]["existing_observation"]["identity"];
            assert_eq!(identity["kind"], reference["kind"]);
            let value = identity["value"].as_str().unwrap();
            assert!(
                value
                    .split_once(':')
                    .is_some_and(|(volume, file)| !volume.is_empty() && !file.is_empty())
            );
            identity["value"] = reference["value"].clone();
        }
        assert_eq!(actual, expected);
        assert_eq!(fs::read(&source).unwrap(), input);
        if existing {
            assert_eq!(fs::read(&copy).unwrap(), golden);
        } else {
            assert!(!copy.exists());
        }
    }
}

#[test]
fn actual_created_and_up_to_date_wire_fields_come_from_qualified_core_results() {
    let root = root();
    let input = include_bytes!("../../../tests/contract/mime/inputs/01-gmail-attachment.eml");
    let golden = include_bytes!("../../../tests/contract/mime/golden/01-gmail-attachment.eml");
    fs::write(root.path().join("a.eml"), input).unwrap();
    let req = request(root.path(), RunMode::Create);
    for status in ["created", "up_to_date"] {
        let mut sink = JsonSink::new(Vec::new());
        let outcome = run(&req, &RunControl::default(), &mut sink).unwrap();
        assert_eq!(outcome.result(), RunResult::Success);
        let events = values(&sink.into_inner());
        assert_eq!(events.len(), 3);
        let item = &events[1];
        assert_eq!(item["status"], status);
        assert!(item["error"].is_null());
        assert!(item["plan"].is_null());
        assert_eq!(item["removed"][0]["reason"], "attachment");
        assert_eq!(item["removed"][0]["filename"], "report.pdf");
        let receipt = if status == "created" {
            assert_eq!(item["publication"]["state"], "published");
            assert!(item["existing_observation"].is_null());
            &item["publication"]
        } else {
            assert_eq!(item["publication"]["state"], "not_published");
            assert_eq!(item["publication"]["file_sync"]["state"], "not_attempted");
            assert_eq!(item["existing_observation"]["bytes_equal"], true);
            &item["existing_observation"]
        };
        assert_eq!(receipt["address"], "verified");
        let attempted = status == "created";
        let state = if attempted {
            "succeeded"
        } else {
            "not_attempted"
        };
        assert_eq!(receipt["file_sync"]["state"], state);
        assert_eq!(receipt["namespace_sync"]["state"], state);
        assert_eq!(
            receipt["namespace_sync"]["required_edges"],
            usize::from(attempted)
        );
        assert_eq!(
            receipt["namespace_sync"]["completed_edges"],
            usize::from(attempted)
        );
        assert_eq!(events[2]["result"], "success");
        #[cfg(unix)]
        assert_unix_result_golden(&events, status);
        assert_eq!(
            fs::read(root.path().join("a.attachments-removed.eml")).unwrap(),
            golden
        );
        assert_eq!(fs::read(root.path().join("a.eml")).unwrap(), input);
    }
    root.close().unwrap();
}

#[cfg(unix)]
fn assert_unix_result_golden(events: &[serde_json::Value], status: &str) {
    let mut normalized = events.to_vec();
    let observation = if status == "created" {
        &mut normalized[1]["publication"]
    } else {
        &mut normalized[1]["existing_observation"]
    };
    let identity_key = if status == "created" {
        "candidate_identity"
    } else {
        "identity"
    };
    assert_eq!(observation[identity_key]["kind"], "posix");
    assert!(
        !observation[identity_key]["value"]
            .as_str()
            .unwrap()
            .is_empty()
    );
    observation[identity_key]["value"] = "1:2".into();
    if status == "created" {
        for key in ["file_sync", "namespace_sync"] {
            assert_eq!(observation[key]["state"], "succeeded");
            assert!(matches!(
                observation[key]["method"].as_str().unwrap(),
                "fsync" | "fsync_fullfsync" | "fsync_fullfsync_unsupported"
            ));
            if !observation[key]["native_code"].is_null() {
                assert_eq!(observation[key]["method"], "fsync_fullfsync_unsupported");
            }
            // Only native identity and actual OS receipt observations vary.
            observation[key]["method"] = "fsync".into();
            observation[key]["native_code"] = serde_json::Value::Null;
        }
        assert!(matches!(
            observation["cleanup"]["state"].as_str().unwrap(),
            "complete" | "not_needed"
        ));
        assert!(observation["cleanup"]["native_code"].is_null());
        observation["cleanup"]["state"] = "complete".into();
    }
    let expected = if status == "created" {
        include_str!("../../../tests/contract/protocol/created-attachment.jsonl")
    } else {
        include_str!("../../../tests/contract/protocol/up-to-date-attachment.jsonl")
    }
    .replace("@VERSION@", env!("CARGO_PKG_VERSION"));
    assert_eq!(normalized, values(expected.as_bytes()));
}

#[test]
fn actual_json_lines_escape_unicode_separators_inside_strings() {
    let root = root();
    let name = "mail\u{85}\u{2028}.eml";
    let input = b"Content-Type: text/plain\r\n\r\nbody\r\n";
    fs::write(root.path().join(name), input).unwrap();
    let mut req = request(root.path(), RunMode::DryRun);
    req.paths = vec![name.into()];
    let mut sink = JsonSink::new(Vec::new());
    let outcome = run(&req, &RunControl::default(), &mut sink).unwrap();
    assert_eq!(outcome.result(), RunResult::Success);
    let bytes = sink.into_inner();
    assert!(bytes.is_ascii());
    assert!(
        std::str::from_utf8(&bytes)
            .unwrap()
            .contains(r"mail\u0085\u2028.eml")
    );
    assert_eq!(bytes.iter().filter(|byte| **byte == b'\n').count(), 3);
    let events = values(&bytes);
    assert_eq!(events.len(), 3);
    assert_eq!(events[1]["source"]["display"], name);
    assert_eq!(fs::read(root.path().join(name)).unwrap(), input);
    root.close().unwrap();
}

#[test]
fn an_explicitly_named_reserved_file_is_admitted_without_a_destination() {
    let root = root();
    for name in ["a.attachments-removed.eml", "a.no-attachments.eml"] {
        let input = b"Subject: original\r\n\r\nbody";
        fs::write(root.path().join(name), input).unwrap();
        let mut request = request(root.path(), RunMode::Create);
        request.paths = vec![name.into()];
        let mut sink = JsonSink::new(Vec::new());
        let outcome = run(&request, &RunControl::default(), &mut sink).unwrap();
        assert_eq!(outcome.result(), RunResult::Success);
        let wire = values(&sink.into_inner());
        assert_eq!(wire[0]["skipped"]["reserved_name"], 0);
        assert_eq!(wire[1]["status"], "no_change");
        assert_eq!(wire[1]["source_bytes"], input.len());
        assert!(wire[1]["destination"].is_null());
        assert_eq!(wire[2]["counts"]["no_change"], 1);
        assert_eq!(fs::read(root.path().join(name)).unwrap(), input);
    }
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 2);
}

#[test]
fn interrupted_stream_accounts_for_an_already_settled_no_change() {
    struct StopAfterFirst {
        wire: JsonSink<Vec<u8>>,
        stop: RunControl,
    }
    impl EventSink for StopAfterFirst {
        fn emit(&mut self, event: Event<'_>) -> io::Result<()> {
            let item = matches!(event, Event::Item(_));
            self.wire.emit(event)?;
            if item {
                self.stop.request_stop();
            }
            Ok(())
        }
    }
    let dir = root();
    fs::write(dir.path().join("a.eml"), b"Subject: clean\n\nbody").unwrap();
    let edit = include_bytes!("../../../tests/contract/mime/inputs/01-gmail-attachment.eml");
    fs::write(dir.path().join("b.eml"), edit).unwrap();
    let mut req = request(dir.path(), RunMode::Create);
    req.paths.push("b.eml".into());
    let control = RunControl::default();
    let mut sink = StopAfterFirst {
        wire: JsonSink::new(Vec::new()),
        stop: control.clone(),
    };
    let outcome = run(&req, &control, &mut sink).unwrap();
    assert_eq!(outcome.result(), RunResult::Interrupted);
    let stream = values(&sink.wire.into_inner());
    assert_eq!(stream.len(), 3);
    assert_eq!(stream[1]["status"], "no_change");
    assert_eq!(stream[2]["counts"]["no_change"], 1);
    assert_eq!(stream[2]["counts"]["not_processed"], 1);
    assert_eq!(stream[2]["counts"]["failed"], 0);
    assert_eq!(stream[2]["result"], "interrupted");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[test]
fn unavailable_preview_records_deferred_destination_plans() {
    use eml_protocol::records::{EventRecord, Plan, decode_record};
    let root = root();
    let input = include_bytes!("../../../tests/contract/mime/inputs/01-gmail-attachment.eml");
    let paths = ["notes.eml", "agenda.eml"].map(|name| root.path().join(name));
    for path in &paths {
        fs::write(path, input).unwrap();
    }
    let missing = root.path().join("unavailable");
    let request = RunRequest::from_absolute(
        paths.into(),
        OutputLocation::Directory(missing.clone()),
        RunMode::DryRun,
    )
    .unwrap();
    let mut sink = JsonSink::capture();
    let outcome = eml_core::preview(&request, &RunControl::default(), &mut sink).unwrap();
    assert_eq!(outcome.counts().planned(), 2);
    assert_eq!(
        outcome.run_error().unwrap().code(),
        eml_core::ErrorCode::BindFailed
    );
    let bytes = sink.into_inner().into_bytes();
    let mut items = 0;
    for line in bytes
        .strip_suffix(b"\n")
        .unwrap()
        .split(|&byte| byte == b'\n')
    {
        if let EventRecord::Item(item) = decode_record(line).unwrap() {
            assert_eq!(item.plan.value(), Some(&Plan::DeferredDestination));
            assert_eq!(item.removal_count, 1);
            items += 1;
        }
    }
    assert_eq!(items, 2);
    assert!(!missing.exists());
}
