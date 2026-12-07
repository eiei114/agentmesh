use std::path::Path;

#[test]
fn python_parity() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    agentmesh_ops_kit::check_parity(&fixtures, agentmesh_ops_run_scheduled_work_queues::handle)
        .expect("work-queue tick coalescing matches Python");
}
