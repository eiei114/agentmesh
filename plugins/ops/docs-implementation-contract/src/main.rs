use std::io::{self, Read, Write};
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut input = String::new();
    if let Err(err) = io::stdin().lock().read_to_string(&mut input) {
        let error =
            agentmesh_ops_kit::OpsError::invalid_request(format!("cannot read stdin: {err}"));
        return write_document(&error.to_json(), agentmesh_ops_kit::EXIT_INVALID_REQUEST);
    }
    let (document, code) = agentmesh_ops_docs_implementation_contract::respond_with_status(&input);
    if code == agentmesh_ops_kit::EXIT_INVALID_REQUEST || code == agentmesh_ops_kit::EXIT_FAILED {
        let message = document
            .pointer("/error/message")
            .and_then(serde_json::Value::as_str);
        if let Some(message) = message {
            eprintln!("{message}");
        }
    }
    write_document(&document, code)
}

fn write_document(document: &serde_json::Value, code: u8) -> ExitCode {
    let mut out = io::stdout().lock();
    let written = serde_json::to_writer(&mut out, document)
        .map_err(io::Error::from)
        .and_then(|()| out.write_all(b"\n"))
        .and_then(|()| out.flush());
    if written.is_err() {
        return ExitCode::from(agentmesh_ops_kit::EXIT_FAILED);
    }
    ExitCode::from(code)
}
