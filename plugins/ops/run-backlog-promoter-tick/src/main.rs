fn main() -> std::process::ExitCode {
    agentmesh_ops_kit::run_stdio(agentmesh_ops_run_backlog_promoter_tick::handle)
}
