use std::process::ExitCode;

use agentmesh_ops_free_model_benchmarks::handle_text;
use agentmesh_ops_kit::run_stdio_text;

fn main() -> ExitCode {
    // Metadata integers must stay comparable exactly as in Python, so this port
    // decodes the request text instead of a parsed Value. The ops kit keeps the
    // shared stdin/stdout, error and exit-code shape for both entry points.
    run_stdio_text(handle_text)
}
