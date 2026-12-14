//! Stage 3 rendering tests. `cargo test -- --ignored`.

#[test]
#[ignore = "stage 3"]
fn renders_choropleth_deterministically() {
    let a = agis_render::render_svg(&[]).expect("render");
    let b = agis_render::render_svg(&[]).expect("render");
    assert_eq!(a, b, "same input must give byte-identical SVG");
    todo!("snapshot the scenario 4 choropleth (SVG and PNG) with insta");
}
