//! Independent consumer fixtures, map representation and required-null controls.
use eml_protocol::records::{EventRecord, decode_record};
fn created() -> Vec<serde_json::Value> {
    include_str!("../../../tests/contract/protocol/created.jsonl")
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}
#[test]
fn hand_authored_records_decode_without_the_producer() {
    for record in created() {
        decode_record(&serde_json::to_vec(&record).unwrap()).unwrap();
    }
}

#[test]
fn discovery_path_can_be_present_or_absent_in_run_errors() {
    #[derive(serde::Deserialize)]
    struct SummaryProjection {
        run_error: eml_protocol::records::ErrorRecord,
    }
    let mut summary = created().pop().unwrap();
    summary["result"] = "failure".into();
    summary["collection_complete"] = false.into();
    summary["counts"] = serde_json::json!({"no_change":0,"created":0,"failed":0,"planned":0,"up_to_date":0,"not_processed":1,"canceled":0,"uncertain":0});
    summary["run_error"] = serde_json::json!({"code":"BIND_FAILED","phase":"admission","section":null,"cleanup":null,"detail":"Directory enumeration failed (OS error 5)"});
    for present in [false, true] {
        if present {
            summary["run_error"]["path"] = serde_json::json!({"display":"in","native":{"encoding":"unix-bytes","base64":"aW4="}});
        }
        let bytes = serde_json::to_vec(&summary).unwrap();
        assert_eq!(
            serde_json::from_slice::<SummaryProjection>(&bytes)
                .unwrap()
                .run_error
                .code,
            "BIND_FAILED"
        );
        let EventRecord::Summary(record) = decode_record(&bytes).unwrap() else {
            panic!("expected summary")
        };
        assert_eq!(record.run_error.value().unwrap().path.is_some(), present);
    }
}

#[test]
fn decoded_sync_receipts_expose_null_and_present_native_codes() {
    for (fixture, expected) in [
        (
            include_str!("../../../tests/contract/protocol/created.jsonl"),
            None,
        ),
        (
            include_str!("../../../tests/contract/protocol/created-limited-sync.jsonl"),
            Some(&45),
        ),
    ] {
        let item = fixture.lines().nth(1).unwrap();
        let EventRecord::Item(item) = decode_record(item.as_bytes()).unwrap() else {
            panic!("Expected the terminal item receipt");
        };
        assert_eq!(item.publication.file_sync.native_code.value(), expected);
        assert_eq!(
            item.publication.namespace_sync.native_code.value(),
            expected
        );
    }
}
#[test]
fn every_known_field_is_required_across_all_scenarios_including_present_nullable_values() {
    fn visit(value: &serde_json::Value, path: &str, root: &serde_json::Value) {
        match value {
            serde_json::Value::Object(object) => {
                for (key, child) in object {
                    let mut missing = root.clone();
                    missing
                        .pointer_mut(path)
                        .unwrap()
                        .as_object_mut()
                        .unwrap()
                        .remove(key);
                    assert!(
                        decode_record(&serde_json::to_vec(&missing).unwrap()).is_err(),
                        "Missing required key accepted: {path}/{key}"
                    );
                    let escaped = key.replace('~', "~0").replace('/', "~1");
                    visit(child, &format!("{path}/{escaped}"), root);
                }
            }
            serde_json::Value::Array(array) => {
                for (index, child) in array.iter().enumerate() {
                    visit(child, &format!("{path}/{index}"), root);
                }
            }
            _ => {}
        }
    }
    let directory =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/contract/protocol");
    let mut scenarios = 0;
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path
            .extension()
            .is_some_and(|extension| extension == "jsonl")
        {
            scenarios += 1;
            for line in std::fs::read_to_string(path).unwrap().lines() {
                let decoded = decode_record(line.as_bytes()).unwrap();
                let record: serde_json::Value = serde_json::from_str(line).unwrap();
                assert_eq!(
                    serde_json::to_value(decoded).unwrap(),
                    record,
                    "Known wire values changed"
                );
                visit(&record, "", &record);
            }
        }
    }
    assert_eq!(
        scenarios, 27,
        "Every shared hand-authored scenario must be discovered"
    );
}
#[test]
fn arrays_aliases_tagged_strings_and_duplicate_known_fields_reject() {
    let item = created().remove(1);
    let mut changed = item.clone();
    changed["source"] = serde_json::json!(["a.eml",{"encoding":"unix-bytes","base64":"YS5lbWw="}]);
    assert!(decode_record(&serde_json::to_vec(&changed).unwrap()).is_err());
    changed = item.clone();
    changed["status"] = serde_json::json!({"created":null});
    assert!(decode_record(&serde_json::to_vec(&changed).unwrap()).is_err());
    changed = item.clone();
    let source = changed
        .as_object_mut()
        .unwrap()
        .remove("source_bytes")
        .unwrap();
    changed["sourceBytes"] = source;
    assert!(decode_record(&serde_json::to_vec(&changed).unwrap()).is_err());
    let text = serde_json::to_string(&item).unwrap();
    let duplicate = text.replacen("\"index\":0", "\"index\":1,\"index\":0", 1);
    assert_ne!(text, duplicate);
    assert!(decode_record(duplicate.as_bytes()).is_err());
    assert!(decode_record(b"[]").is_err());
    assert!(decode_record(b"{\"type\":\"start\",\"type\":\"item\"}").is_err());
}
#[test]
fn additive_fields_are_ignored_and_do_not_enter_technical_record_exports() {
    let mut item = created().remove(1);
    item["future_extra"] = serde_json::json!({"arbitrary":"not retained"});
    let decoded = decode_record(&serde_json::to_vec(&item).unwrap()).unwrap();
    assert!(matches!(decoded, EventRecord::Item(_)));
    assert!(
        !serde_json::to_string(&decoded)
            .unwrap()
            .contains("not retained")
    );
}

#[test]
fn old_protocols_and_invalid_summary_results_are_refused() {
    let records = created();
    let encode = |record: &serde_json::Value| serde_json::to_vec(record).unwrap();
    let mut start = records[0].clone();
    for version in [
        serde_json::json!(1),
        serde_json::json!(2),
        serde_json::json!("2"),
    ] {
        start["protocol"] = version;
        assert!(decode_record(&encode(&start)).is_err());
    }
    let mut summary = records[2].clone();
    for result in [
        serde_json::json!(0),
        serde_json::json!("Successful"),
        serde_json::Value::Null,
    ] {
        summary["result"] = result;
        assert!(decode_record(&encode(&summary)).is_err());
    }
    summary.as_object_mut().unwrap().remove("result");
    summary["exit_code"] = 0.into();
    assert!(decode_record(&encode(&summary)).is_err());
    let valid = encode(&records[2]);
    assert!(decode_record(&valid[..valid.len() - 1]).is_err());
}

#[test]
fn explicit_probe_refusal_keeps_item_cleanup() {
    let fixture = include_str!("../../../tests/contract/protocol/publication-probe-refusal.jsonl");
    let line = fixture.lines().nth(1).unwrap();
    let EventRecord::Item(record) = decode_record(line.as_bytes()).unwrap() else {
        panic!("Expected an item");
    };
    assert_eq!(
        record.error.value().unwrap().code,
        "DESTINATION_UNSUPPORTED"
    );
    assert_eq!(
        record.publication.cleanup.state,
        eml_protocol::records::Cleanup::Complete
    );
    let mut invalid: serde_json::Value = serde_json::from_str(line).unwrap();
    invalid["publication"]["cleanup"]
        .as_object_mut()
        .unwrap()
        .remove("state");
    assert!(decode_record(&serde_json::to_vec(&invalid).unwrap()).is_err());
}

#[test]
fn no_change_refuses_forged_destination_and_receipt_facts() {
    let input = include_str!("../../../tests/contract/protocol/no-change-unix.jsonl")
        .lines()
        .nth(1)
        .unwrap();
    let item: serde_json::Value = serde_json::from_str(input).unwrap();
    decode_record(input.as_bytes()).unwrap();
    for (field, invalid) in [
        ("source_bytes", serde_json::Value::Null),
        ("retention", serde_json::Value::Null),
        ("plan", serde_json::json!("create")),
        ("destination", item["source"].clone()),
        ("copy_bytes", serde_json::json!(34)),
        ("net_reduction_bytes", serde_json::json!(0)),
        ("stripped_fields", serde_json::json!(["content-length"])),
    ] {
        let mut forged = item.clone();
        forged[field] = invalid;
        let error = decode_record(&serde_json::to_vec(&forged).unwrap()).unwrap_err();
        assert!(
            error.to_string().contains("Inconsistent no-change item"),
            "{field}: {error}"
        );
    }
    let mut forged = item;
    forged["publication"]["namespace_sync"]["required_edges"] = 1.into();
    assert!(decode_record(&serde_json::to_vec(&forged).unwrap()).is_err());
}

// Validate across records independently of the borrowed serializer, including
// the last LF, file indices, accepted item counts, and full-detail completion.
fn complete_stream(wire: &str) -> bool {
    use eml_protocol::records::ItemStatus::*;
    let Some(wire) = wire.strip_suffix('\n') else {
        return false;
    };
    let mut records = wire.split('\n').map(|line| decode_record(line.as_bytes()));
    let Some(Ok(EventRecord::Start(start))) = records.next() else {
        return false;
    };
    let mut last = None;
    let mut counts = [0; 7];
    let mut pending = 0;
    let mut offset = 0;
    let mut detail_bytes = 0;
    for record in records.by_ref() {
        match record {
            Ok(EventRecord::Item(item)) if pending == 0 => {
                if item.index >= start.total || last.is_some_and(|last| last >= item.index) {
                    return false;
                }
                last = Some(item.index);
                let count = match item.status {
                    NoChange => 0,
                    Created => 1,
                    UpToDate => 2,
                    Planned => 3,
                    Failed => 4,
                    Canceled => 5,
                    Uncertain => 6,
                };
                counts[count] += 1;
                if start.full_detail {
                    if !item.removed.is_empty() {
                        return false;
                    }
                    pending = item.omitted_removals;
                    detail_bytes = item.removed_bytes.value().copied().unwrap_or_default();
                    offset = 0;
                }
            }
            Ok(EventRecord::RemovalDetail(record))
                if pending > 0 && last == Some(record.index) && record.offset == offset =>
            {
                let Some(remaining) = detail_bytes.checked_sub(record.part.bytes) else {
                    return false;
                };
                pending -= 1;
                offset += 1;
                detail_bytes = remaining;
                if pending == 0 && detail_bytes != 0 {
                    return false;
                }
            }
            Ok(EventRecord::Summary(summary)) if pending == 0 => {
                let count = summary.counts;
                return counts
                    == [
                        count.no_change,
                        count.created,
                        count.up_to_date,
                        count.planned,
                        count.failed,
                        count.canceled,
                        count.uncertain,
                    ]
                    && start.total.checked_sub(counts.into_iter().sum::<u32>())
                        == Some(count.not_processed)
                    && start.collection_complete == summary.collection_complete
                    && records.next().is_none();
            }
            _ => return false,
        }
    }
    false
}

#[test]
fn full_detail_stream_requires_its_terminal_line_and_every_ordered_part() {
    let full = include_str!("../../../tests/contract/protocol/full-detail.jsonl");
    assert!(complete_stream(full));
    let lines: Vec<_> = full.split_inclusive('\n').collect();
    assert_eq!(lines.len(), 4);
    for changed in [
        lines[..3].concat(),
        full.trim_end().to_owned(),
        [lines[0], lines[1], lines[3]].concat(),
        [lines[0], lines[1], lines[2], lines[2], lines[3]].concat(),
        full.replace("\"offset\":0", "\"offset\":1"),
        full.replace("\"removed_bytes\":507", "\"removed_bytes\":508"),
        full.replace("\"created\":1", "\"created\":0"),
        full.replace("\"not_processed\":0", "\"not_processed\":1"),
    ] {
        assert!(!complete_stream(&changed));
    }
    for fixture in [
        include_str!("../../../tests/contract/protocol/started-preedge-cancellation.jsonl"),
        include_str!("../../../tests/contract/protocol/postedge-cancellation.jsonl"),
        include_str!("../../../tests/contract/protocol/failed-root-admission.jsonl"),
        include_str!("../../../tests/contract/protocol/created.jsonl"),
    ] {
        assert!(complete_stream(fixture));
    }
}
