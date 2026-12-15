use std::path::Path;

use agentmesh_ops_kit::check_parity;
use agentmesh_ops_schedule_collision::handle;

#[test]
fn python_fixtures_match() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    let count = check_parity(&dir, handle).expect("schedule_collision_common should match Python");
    assert!(count >= 40, "fixture pairs were dropped: {count}");
}

#[test]
fn stdio_binary_writes_result_and_error_documents() {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let run = |input: &str| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentmesh-ops-schedule-collision"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        (
            String::from_utf8(output.stdout).unwrap(),
            output.status.code().unwrap(),
        )
    };
    let (stdout, code) = run(r#"{"op":"valve_tick_start","dt":"2026-07-11T08:47:00+09:00"}"#);
    assert_eq!(
        (stdout.as_str(), code),
        ("\"2026-07-11T08:30:00+09:00\"\n", 0)
    );
    let (stdout, code) =
        run(r#"{"op":"cron_matches_day","cron_expression":"61 * * * *","day":"2026-07-11"}"#);
    assert_eq!(code, 1);
    assert!(
        stdout.contains("cron field out of range 0..59: '61'"),
        "{stdout}"
    );
    let (stdout, code) = run(r#"{"op":"nope"}"#);
    assert_eq!(code, 2);
    assert!(stdout.contains("invalid_request"), "{stdout}");
}
