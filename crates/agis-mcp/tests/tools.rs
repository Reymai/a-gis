//! Stage 3 MCP tests. `cargo test -- --ignored`.

#[test]
fn exposes_exactly_six_tools() {
    assert_eq!(
        agis_mcp::TOOLS,
        ["open", "inspect", "run", "render", "export", "ops"]
    );
}

#[test]
#[ignore = "stage 3"]
fn every_tool_answer_fits_2000_tokens() {
    todo!("open the 3000 addresses, call every tool, assert each answer < ~8 KB of JSON");
}
