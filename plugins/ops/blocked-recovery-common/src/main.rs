use std::io::{self, Read, Write};
use std::process::ExitCode;

use agentmesh_ops_blocked_recovery_common::handle_json;
use agentmesh_ops_kit::{ErrorKind, OpsError, EXIT_FAILED, EXIT_INVALID_REQUEST};

fn main() -> ExitCode {
    // `docs/python-migration-v0.md` pairs every port with
    // `agentmesh_ops_kit::run_stdio`. That helper takes and returns
    // `serde_json::Value`, which stores numbers as `f64`, so it would round
    // `18446744073709551617` before the handler runs. The source Issue records
    // this crate's exception (repeated in `testdata/README.md`): keep the same
    // one-request/one-result framing, error envelope and exit codes, but read
    // and write raw JSON. The kit is coordinator-owned and unchanged here.
    let mut input = String::new();
    let result = io::stdin()
        .lock()
        .read_to_string(&mut input)
        .map_err(|err| OpsError::invalid_request(format!("cannot read stdin: {err}")))
        .and_then(|_| handle_json(&input));
    let mut out = io::stdout().lock();
    let (written, code) = match result {
        Ok(document) => (out.write_all(document.as_str().as_bytes()), 0),
        Err(err) => {
            eprintln!("{}", err.message);
            let code = match err.kind {
                ErrorKind::InvalidRequest => EXIT_INVALID_REQUEST,
                ErrorKind::Failed => EXIT_FAILED,
            };
            (
                serde_json::to_writer(&mut out, &err.to_json()).map_err(io::Error::from),
                code,
            )
        }
    };
    let written = written
        .and_then(|()| out.write_all(b"\n"))
        .and_then(|()| out.flush());
    ExitCode::from(if written.is_ok() { code } else { EXIT_FAILED })
}
