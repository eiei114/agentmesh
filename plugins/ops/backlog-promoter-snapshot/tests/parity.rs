//! Parity suite: every expected file is the Python implementation's own output.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use agentmesh_ops_backlog_promoter_snapshot::{
    build_snapshot_skeleton, content_hash, handle, load_snapshot_file, validate_snapshot,
    write_canonical_snapshot,
};
use agentmesh_ops_kit::{
    check_parity, load_parity_cases, respond, EXIT_FAILED, EXIT_INVALID_REQUEST,
};
use serde_json::{json, Value};

fn testdata() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

fn fixture(name: &str) -> Value {
    let path = testdata().join(name);
    serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap()
}

fn stdio(input: &[u8]) -> Output {
    let mut child = Command::new(env!(
        "CARGO_BIN_EXE_agentmesh-ops-backlog-promoter-snapshot"
    ))
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

/// Same document with every object's keys in the opposite insertion order.
fn reorder(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut reordered = serde_json::Map::new();
            for (key, item) in map.iter().rev() {
                reordered.insert(key.clone(), reorder(item));
            }
            Value::Object(reordered)
        }
        Value::Array(items) => Value::Array(items.iter().map(reorder).collect()),
        other => other.clone(),
    }
}

#[test]
fn library_matches_python() {
    check_parity(&testdata(), handle).unwrap();
}

#[test]
fn binary_matches_python() {
    for case in load_parity_cases(&testdata()).unwrap() {
        let output = stdio(&serde_json::to_vec(&case.input).unwrap());
        if case.expected.pointer("/error/kind").is_some() {
            // A rejected snapshot is a handled failure: exit 1 and a stderr message.
            assert_eq!(
                output.status.code(),
                Some(i32::from(EXIT_FAILED)),
                "{}: {output:?}",
                case.name
            );
            assert!(!output.stderr.is_empty(), "{}", case.name);
        } else {
            assert!(output.status.success(), "{}: {output:?}", case.name);
            assert!(output.stderr.is_empty(), "{}", case.name);
        }
        assert!(output.stdout.ends_with(b"\n"), "{}", case.name);
        let actual: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(actual, case.expected, "{}", case.name);
    }
}

/// Port of `test_content_hash_is_stable_for_reordered_object_keys`.
#[test]
fn content_hash_is_stable_for_reordered_object_keys() {
    let input = fixture("load-snapshot-file.input.json");
    let raw = input["data"].as_str().unwrap();
    let loaded = load_snapshot_file(raw.as_bytes(), "snapshot.json", false, false).unwrap();

    assert_eq!(
        content_hash(&loaded.snapshot),
        content_hash(&reorder(&loaded.snapshot))
    );
    assert_eq!(
        loaded.hash_meta["consumed_snapshot_hash"],
        json!(content_hash(&loaded.snapshot))
    );
    assert_eq!(loaded.hash_meta["consumed_snapshot_hash_mode"], "content");
    let digest = loaded.hash_meta["consumed_snapshot_hash"].as_str().unwrap();
    assert_eq!(digest.len(), 64);
    // Exact digest produced by the Python implementation, not by this crate.
    assert_eq!(
        digest,
        "2f051d1dc71b88e9ad7d387142b0c4b813b8220b9883db3922786e0b2bea7eb4"
    );
}

/// Port of `test_rejects_wrong_schema_version`.
#[test]
fn rejects_wrong_schema_version() {
    let mut snapshot = build_snapshot_skeleton(
        "2026-07-15T00:00:00+00:00",
        "2026-07-15T09:00:00+09:00",
        "2026-07-15T09:00:00+09:00",
        200,
        2_000_000,
    );
    snapshot["snapshot_schema_version"] = json!("nope");
    let error = validate_snapshot(&snapshot, false, false).unwrap_err();
    // Python formats the value with repr, so the message carries single quotes.
    assert_eq!(error.message, "unsupported snapshot_schema_version: 'nope'");
    let expected = fixture("validate-wrong-schema-version.expected.json");
    assert_eq!(expected["error"]["message"], json!(error.message));
}

/// The content-hash fixtures hold digests the Python implementation produced.
#[test]
fn content_hash_fixtures_are_python_digests() {
    let base = fixture("content-hash.expected.json");
    let reordered = fixture("content-hash-reordered.expected.json");
    let non_ascii = fixture("content-hash-non-ascii.expected.json");
    assert_eq!(base, reordered);
    assert_eq!(
        base,
        json!("f9c6a1992188e5e8bf8117d24721695f9edf5c3c10845bd59386a5272f697471")
    );
    assert_eq!(
        non_ascii,
        json!("9f3347a350aa94f486eaa706abfdacdee1fb89f012d545623492f4e444f6fc9a")
    );
}

/// A canonicalisation change would make every shadow run report a false
/// identity failure, so the byte spelling is asserted directly.
#[test]
fn canonical_bytes_keep_python_spelling() {
    let request = fixture("canonical-json-non-ascii.input.json");
    let result = handle(request).unwrap();
    assert_eq!(
        result,
        json!("{\"note\":\"ASCII と非ASCII\",\"title\":\"雪の日\"}")
    );

    let request = fixture("canonical-json-control-chars.input.json");
    let result = handle(request).unwrap();
    assert_eq!(result, json!("{\"k\":\"a\\tb\\nc\\u0001d\\\"e\\\\f\"}"));
}

/// serde_json cannot hold a non-finite number, so a request carrying one is
/// rejected instead of being serialised into a hash.
#[test]
fn non_finite_numbers_fail_instead_of_serialising() {
    for text in [
        r#"{"op":"canonical_json_bytes","value":{"x":NaN}}"#,
        r#"{"op":"canonical_json_bytes","value":{"x":Infinity}}"#,
        r#"{"op":"content_hash","snapshot":{"x":-Infinity}}"#,
        r#"{"op":"content_hash","snapshot":{"x":1e999}}"#,
    ] {
        let (document, code) = respond(text, handle);
        assert_eq!(code, EXIT_INVALID_REQUEST, "{text}");
        assert_eq!(
            document.pointer("/error/kind"),
            Some(&json!("invalid_request"))
        );
    }
}

/// A rejected snapshot is a handled failure, not a malformed request.
#[test]
fn snapshot_errors_exit_one() {
    let (document, code) = respond(r#"{"op":"validate_snapshot","snapshot":[]}"#, handle);
    assert_eq!(code, EXIT_FAILED);
    assert_eq!(document.pointer("/error/kind"), Some(&json!("failed")));
    assert_eq!(
        document.pointer("/error/message"),
        Some(&json!("snapshot root must be an object"))
    );
}

#[test]
fn write_and_load_agree_on_the_identity_hash() {
    let loaded = fixture("load-snapshot-file.expected.json");
    let snapshot = loaded["snapshot"].clone();
    let written = write_canonical_snapshot(&snapshot, "out.snapshot.json").unwrap();
    let reloaded = load_snapshot_file(
        written.payload.as_bytes(),
        "out.snapshot.json",
        false,
        false,
    )
    .unwrap();
    assert_eq!(
        written.hash_meta["consumed_snapshot_hash"],
        reloaded.hash_meta["consumed_snapshot_hash"]
    );
    assert_eq!(
        written.hash_meta["consumed_snapshot_hash"],
        json!(content_hash(&written.snapshot))
    );
    assert_eq!(
        written.hash_meta["raw_file_sha256"],
        reloaded.hash_meta["raw_file_sha256"]
    );
    assert!(written.payload.ends_with('\n'));
}
