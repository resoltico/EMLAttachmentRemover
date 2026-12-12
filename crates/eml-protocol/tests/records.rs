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
fn discovery_path_is_additive_to_protocol_two_run_errors() {
    #[derive(serde::Deserialize)]
    struct LegacySummary {
        run_error: eml_protocol::records::ErrorRecord,
    }
    let mut summary = created().pop().unwrap();
    summary["result"] = "failure".into();
    summary["collection_complete"] = false.into();
    summary["counts"] =
        serde_json::json!({"created":0,"failed":0,"planned":0,"up_to_date":0,"not_processed":1});
    summary["run_error"] = serde_json::json!({"code":"BIND_FAILED","phase":"admission","section":null,"cleanup":null,"detail":"Directory enumeration failed (OS error 5)"});
    for present in [false, true] {
        if present {
            summary["run_error"]["path"] = serde_json::json!({"display":"in","native":{"encoding":"unix-bytes","base64":"aW4="}});
        }
        let bytes = serde_json::to_vec(&summary).unwrap();
        assert_eq!(
            serde_json::from_slice::<LegacySummary>(&bytes)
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
        scenarios, 26,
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
fn protocol_one_and_invalid_summary_results_are_refused() {
    let records = created();
    let encode = |record: &serde_json::Value| serde_json::to_vec(record).unwrap();
    let mut start = records[0].clone();
    for version in [
        serde_json::json!(1),
        serde_json::json!(3),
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
fn explicit_probe_refusal_keeps_run_level_cleanup() {
    let fixture = include_str!("../../../tests/contract/protocol/publication-probe-refusal.jsonl");
    let summary = fixture.lines().nth(1).unwrap();
    let EventRecord::Summary(record) = decode_record(summary.as_bytes()).unwrap() else {
        panic!("Expected a summary");
    };
    let error = record.run_error.value().unwrap();
    assert_eq!(error.code, "DESTINATION_UNSUPPORTED");
    assert_eq!(
        error.cleanup.value().unwrap().state,
        eml_protocol::records::Cleanup::Complete
    );
    let mut invalid: serde_json::Value = serde_json::from_str(summary).unwrap();
    invalid["run_error"]["cleanup"]
        .as_object_mut()
        .unwrap()
        .remove("state");
    assert!(decode_record(&serde_json::to_vec(&invalid).unwrap()).is_err());
}
