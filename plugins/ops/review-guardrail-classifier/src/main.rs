use std::process::ExitCode;

use agentmesh_ops_review_guardrail_classifier::handle;

fn main() -> ExitCode {
    agentmesh_ops_kit::run_stdio(handle)
}
