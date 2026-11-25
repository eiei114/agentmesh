use std::io::{self, Read, Write};
use std::process::ExitCode;

use agentmesh_ops_kit::{OpsError, EXIT_FAILED, EXIT_INVALID_REQUEST};
use agentmesh_ops_review_thread_common::handle_json;

fn main() -> ExitCode {
    // Preserve raw numbers for hashing while retaining the ops-kit protocol.
    let mut input = String::new();
    let result = io::stdin()
        .lock()
        .read_to_string(&mut input)
        .map_err(|err| OpsError::invalid_request(format!("cannot read stdin: {err}")))
        .and_then(|_| handle_json(&input));
    let (document, code) = match result {
        Ok(value) => (value, 0),
        Err(err) => {
            eprintln!("{}", err.message);
            (err.to_json(), EXIT_INVALID_REQUEST)
        }
    };
    let mut out = io::stdout().lock();
    let written = serde_json::to_writer(&mut out, &document)
        .map_err(io::Error::from)
        .and_then(|()| out.write_all(b"\n"))
        .and_then(|()| out.flush());
    ExitCode::from(if written.is_ok() { code } else { EXIT_FAILED })
}
