use std::io::{self, Read, Write};
use std::process::ExitCode;

use agentmesh_ops_kit::{ErrorKind, OpsError, EXIT_FAILED, EXIT_INVALID_REQUEST};

fn main() -> ExitCode {
    // The generic kit runner serializes a `serde_json::Value`, which rounds
    // integers outside the i64/u64 range. Keep the kit's error document and
    // exit codes while writing the captured document text unchanged.
    let mut input = String::new();
    let result = io::stdin()
        .lock()
        .read_to_string(&mut input)
        .map_err(|err| OpsError::invalid_request(format!("cannot read stdin: {err}")))
        .and_then(|_| agentmesh_ops_direct_tick_common::handle(&input));
    let (document, code) = match result {
        Ok(document) => (document, 0),
        Err(err) => {
            eprintln!("{}", err.message);
            let code = match err.kind {
                ErrorKind::InvalidRequest => EXIT_INVALID_REQUEST,
                ErrorKind::Failed => EXIT_FAILED,
            };
            (err.to_json().to_string(), code)
        }
    };
    let mut out = io::stdout().lock();
    if writeln!(out, "{document}")
        .and_then(|()| out.flush())
        .is_err()
    {
        return ExitCode::from(EXIT_FAILED);
    }
    ExitCode::from(code)
}
