//! Independent fixture round-trips and format rejection controls.
use super::*;

fn fixture(name: &str) -> Vec<u8> {
    let root =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/contract/protocol");
    std::fs::read(root.join(format!("{name}.jsonl"))).unwrap()
}

#[test]
fn every_contract_record_round_trips_byte_for_byte() {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/contract/protocol");
    let mut scenarios = 0;
    for entry in std::fs::read_dir(path).unwrap() {
        let path = entry.unwrap().path();
        if !path
            .extension()
            .is_some_and(|extension| extension == "jsonl")
        {
            continue;
        }
        scenarios += 1;
        let wire = std::fs::read(&path).unwrap();
        assert!(wire.is_ascii(), "{}", path.display());
        for line in wire
            .strip_suffix(b"\n")
            .unwrap()
            .split(|&byte| byte == b'\n')
        {
            let decoded =
                decode_record(line).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
            let mut encoded = Vec::new();
            crate::event::write_ascii(&mut encoded, &decoded).unwrap();
            assert_eq!(
                std::str::from_utf8(&encoded).unwrap(),
                std::str::from_utf8(line).unwrap(),
                "{}",
                path.display()
            );
        }
        let result = if path.file_stem().is_some_and(|name| name == "batch-report") {
            validate_batch(&wire)
        } else {
            validate_run(&wire)
        };
        result.unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    }
    assert!(scenarios >= 30);
}

#[test]
fn every_terminal_wire_variant_has_an_independent_fixture() {
    let directory =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/contract/protocol");
    let observed: std::collections::BTreeSet<_> = std::fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "jsonl")
        })
        .flat_map(|path| {
            std::fs::read_to_string(path)
                .unwrap()
                .lines()
                .filter_map(|line| {
                    serde_json::from_str::<serde_json::Value>(line).unwrap()["outcome"]
                        .as_str()
                        .map(str::to_owned)
                })
                .collect::<Vec<_>>()
        })
        .collect();
    assert_eq!(
        observed,
        [
            "planned",
            "verified",
            "created",
            "no_change",
            "refused",
            "failed",
            "uncertain",
            "stopped",
            "not_processed"
        ]
        .map(str::to_owned)
        .into()
    );
}

fn row(name: &str, index: usize) -> serde_json::Value {
    let wire = fixture(name);
    serde_json::from_slice(wire.split(|&byte| byte == b'\n').nth(index).unwrap()).unwrap()
}

#[test]
fn mime_limit_applies_only_to_limit_exceeded() {
    let original = row("mime-limit-refusal", 1);
    for (code, limit) in [
        ("LIMIT_EXCEEDED", serde_json::Value::Null),
        ("MALFORMED", original["error"]["limit"].clone()),
        (
            "LIMIT_EXCEEDED",
            serde_json::json!({"kind": "nesting", "max": 0}),
        ),
        (
            "LIMIT_EXCEEDED",
            serde_json::json!({"kind": "unknown", "max": 64}),
        ),
    ] {
        let mut item = original.clone();
        item["error"]["code"] = code.into();
        item["error"]["limit"] = limit;
        assert!(decode_record(&serde_json::to_vec(&item).unwrap()).is_err());
    }
    let mut missing = original;
    missing["error"].as_object_mut().unwrap().remove("limit");
    assert!(decode_record(&serde_json::to_vec(&missing).unwrap()).is_err());
}

#[test]
fn maps_required_values_and_current_version_are_enforced() {
    let original = row("created", 1);
    for key in [
        "source",
        "outcome",
        "note",
        "publication",
        "size_change_bytes",
        "kept_count",
    ] {
        let mut missing = original.clone();
        missing.as_object_mut().unwrap().remove(key);
        assert!(
            decode_record(&serde_json::to_vec(&missing).unwrap()).is_err(),
            "missing {key}"
        );
    }
    let mut malformed = original.clone();
    malformed["source"] =
        serde_json::json!(["a.eml", {"encoding":"unix-bytes","base64":"YS5lbWw="}]);
    assert!(decode_record(&serde_json::to_vec(&malformed).unwrap()).is_err());
    malformed = original.clone();
    malformed["outcome"] = serde_json::json!({"created": null});
    assert!(decode_record(&serde_json::to_vec(&malformed).unwrap()).is_err());
    malformed = original;
    malformed["size_change_bytes"] = serde_json::json!(500);
    assert!(decode_record(&serde_json::to_vec(&malformed).unwrap()).is_err());
    let mut start = row("created", 0);
    for old in [1, 2, 4] {
        start["protocol"] = serde_json::json!(old);
        assert!(decode_record(&serde_json::to_vec(&start).unwrap()).is_err());
    }
    assert!(decode_record(b"[]").is_err());
    assert!(decode_record(b"{\"type\":\"start\",\"type\":\"item\"}").is_err());
}

#[test]
fn unknown_members_cannot_give_no_change_publication_receipts() {
    let mut item = row("no-change-unix", 1);
    let published = row("created", 1);
    for field in ["publication", "destination", "copy_bytes", "plan"] {
        item[field] = published[field].clone();
    }
    let decoded = decode_record(&serde_json::to_vec(&item).unwrap()).unwrap();
    let EventRecord::Item(decoded) = decoded else {
        panic!("item")
    };
    assert!(matches!(decoded.outcome, ItemOutcomeRecord::NoChange(_)));
    assert!(decoded.outcome.copy().is_none());
    let canonical = serde_json::to_value(decoded).unwrap();
    for field in ["publication", "destination", "copy_bytes", "plan"] {
        assert!(canonical.get(field).is_none());
    }
}

#[test]
fn incomplete_detail_counts_and_batch_counts_are_refused() {
    let full = fixture("full-detail");
    let full = std::str::from_utf8(&full).unwrap();
    let lines: Vec<_> = full.split_inclusive('\n').collect();
    for invalid in [
        lines[..3].concat(),
        full.trim_end().to_owned(),
        [lines[0], lines[1], lines[3]].concat(),
        [lines[0], lines[1], lines[2], lines[2], lines[3]].concat(),
        full.replace("\"offset\":0", "\"offset\":1"),
        full.replace("\"removed_bytes\":507", "\"removed_bytes\":508"),
        full.replace("\"created\":1", "\"created\":0"),
        full.replace("\"not_processed\":0", "\"not_processed\":1"),
    ] {
        assert!(
            validate_run(invalid.as_bytes()).is_err(),
            "accepted forged stream"
        );
    }
    let batch = fixture("batch-report");
    let batch = std::str::from_utf8(&batch).unwrap();
    for invalid in [
        batch.replace("\"runs\":2", "\"runs\":1"),
        batch.replace("\"ordinal\":2", "\"ordinal\":1"),
        batch.trim_end().to_owned(),
    ] {
        assert!(validate_batch(invalid.as_bytes()).is_err());
    }
}

#[test]
fn folder_refusal_groups_claim_only_unique_unattempted_positions() {
    let wire = fixture("unsupported-save-folders");
    let wire = std::str::from_utf8(&wire).unwrap();
    assert!(validate_run(wire.as_bytes()).is_ok());
    let lines: Vec<_> = wire.split_inclusive('\n').collect();
    let interrupted = wire
        .replace("\"interrupted\":false", "\"interrupted\":true")
        .replace("\"result\":\"failure\"", "\"result\":\"interrupted\"");
    assert!(validate_run(interrupted.as_bytes()).is_ok());

    for (before, after) in [
        (
            "\"type\":\"folder_refused_source\",\"ordinal\":1,\"index\":2",
            "\"type\":\"folder_refused_source\",\"ordinal\":1,\"index\":0",
        ),
        (
            "\"type\":\"folder_refused_source\",\"ordinal\":2,\"index\":3",
            "\"type\":\"folder_refused_source\",\"ordinal\":2,\"index\":0",
        ),
        (
            "\"type\":\"folder_refused_source\",\"ordinal\":2,\"index\":3",
            "\"type\":\"folder_refused_source\",\"ordinal\":2,\"index\":1",
        ),
        (
            "\"type\":\"folder_refused_source\",\"ordinal\":2,\"index\":3",
            "\"type\":\"folder_refused_source\",\"ordinal\":2,\"index\":4",
        ),
        (
            "\"type\":\"folder_refused_source\",\"ordinal\":2,\"index\":3",
            "\"type\":\"folder_refused_source\",\"ordinal\":1,\"index\":3",
        ),
        (
            "\"type\":\"folder_refusal\",\"ordinal\":2",
            "\"type\":\"folder_refusal\",\"ordinal\":3",
        ),
        ("\"count\":2", "\"count\":0"),
        ("\"count\":2", "\"count\":4"),
        (
            "\"code\":\"DESTINATION_UNSUPPORTED\"",
            "\"code\":\"STAGE_FAILED\"",
        ),
        ("\"phase\":\"admission\"", "\"phase\":\"stage\""),
        ("\"result\":\"failure\"", "\"result\":\"success\""),
        ("\"result\":\"failure\"", "\"result\":\"interrupted\""),
        ("\"interrupted\":false", "\"interrupted\":true"),
        ("\"total\":4", "\"total\":32769"),
    ] {
        let invalid = wire.replace(before, after);
        assert_ne!(invalid, wire);
        assert!(validate_run(invalid.as_bytes()).is_err(), "{after}");
    }

    let later_item = lines[1].replace("\"index\":1", "\"index\":4");
    let larger_start = lines[0].replace("\"total\":4", "\"total\":5");
    let larger_summary = lines[7].replace("\"no_change\":1", "\"no_change\":2");
    let item_after_folders = [
        larger_start.as_str(),
        &lines[1..7].concat(),
        later_item.as_str(),
        larger_summary.as_str(),
    ]
    .concat();
    for invalid in [
        lines[..7].concat(),
        [lines[..6].concat(), lines[7].to_owned()].concat(),
        [lines[..2].concat(), lines[3..].concat()].concat(),
        item_after_folders,
    ] {
        assert!(validate_run(invalid.as_bytes()).is_err(), "{invalid}");
    }
}

#[test]
fn folder_refusal_groups_restart_for_each_batch_run() {
    let batch = fixture("batch-report");
    let batch = std::str::from_utf8(&batch).unwrap();
    let header = batch.split_inclusive('\n').next().unwrap();
    let wire = fixture("unsupported-save-folders");
    let first = std::str::from_utf8(&wire).unwrap();
    let second = first.replacen(
        "\"run\":{\"kind\":\"check\",\"ordinal\":1}",
        "\"run\":{\"kind\":\"check\",\"ordinal\":2}",
        1,
    );
    assert_ne!(first, second);
    assert!(validate_batch([header, first, &second].concat().as_bytes()).is_ok());
}

#[test]
fn a_refused_item_cannot_be_counted_as_a_failed_item() {
    let wire = fixture("mailbox-file");
    let wire = std::str::from_utf8(&wire).unwrap();
    assert!(validate_run(wire.as_bytes()).is_ok());
    for replacement in ["\"failed\":0,", "\"refused\":0,\"failed\":1,"] {
        let invalid = wire.replace("\"refused\":1,\"failed\":0,", replacement);
        assert_ne!(invalid, wire);
        assert!(validate_run(invalid.as_bytes()).is_err());
    }
}

#[test]
fn documented_protocol_identity_and_request_match_the_decoder() {
    let document = include_str!("../../../docs/protocol.md");
    assert_eq!(
        document.lines().next(),
        Some(format!("# Protocol {}", crate::PROTOCOL_VERSION).as_str())
    );
    let example = document
        .lines()
        .find(|line| line.starts_with("{\"protocol\""))
        .unwrap();
    let example: serde_json::Value = serde_json::from_str(example).unwrap();
    assert_eq!(example["protocol"], crate::PROTOCOL_VERSION);
    #[cfg(windows)]
    let example = {
        let mut native = example;
        native["paths"][0] = serde_json::json!({"encoding":"windows-utf16le","base64":"bQBlAHMAcwBhAGcAZQAuAGUAbQBsAA=="});
        native
    };
    let current = if cfg!(windows) { "C:\\" } else { "/" };
    let parsed =
        crate::decode_request(&serde_json::to_vec(&example).unwrap(), current.into()).unwrap();
    assert_eq!(parsed.mode, eml_core::RunMode::Check);
    assert_eq!(parsed.paths, [std::path::PathBuf::from("message.eml")]);
}
