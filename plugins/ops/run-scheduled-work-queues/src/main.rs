fn main() -> std::process::ExitCode {
    agentmesh_ops_kit::run_stdio(agentmesh_ops_run_scheduled_work_queues::handle)
}
