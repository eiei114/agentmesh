use std::path::Path;

#[test]
fn python_fixtures_match() {
    let testdata = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    agentmesh_ops_kit::check_parity(&testdata, agentmesh_ops_direct_tick_common::handle)
        .expect("direct_tick_common.json_output should match the Python fixtures");
}
