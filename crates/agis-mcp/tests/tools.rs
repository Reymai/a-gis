//! The MCP server through the protocol: an rmcp client talks to the server over an in-memory
//! pipe, as Claude Code does over standard input and output.

use agis_mcp::{AgisServer, Config, MAX_ANSWER_BYTES, TOOLS};
use rmcp::model::{CallToolRequestParams, CallToolResult, ContentBlock};
use rmcp::service::RunningService;
use rmcp::{RoleClient, ServiceExt};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

type Client = RunningService<RoleClient, ()>;

fn testdata() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata")
        .canonicalize()
        .unwrap()
}

/// A server whose folder is a copy of `testdata/riga`, and a client connected to it.
async fn connect(server: impl FnOnce(Config) -> AgisServer) -> (Client, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    for e in std::fs::read_dir(testdata().join("riga")).unwrap() {
        let e = e.unwrap();
        std::fs::copy(e.path(), dir.path().join(e.file_name())).unwrap();
    }
    let config = Config {
        root: dir.path().to_path_buf(),
        max_bytes: agis_io::DEFAULT_MAX_BYTES,
    };
    let server = server(config);
    let (client_io, server_io) = tokio::io::duplex(1 << 20);
    tokio::spawn(async move {
        let running = server.serve(server_io).await.expect("server starts");
        let _ = running.waiting().await;
    });
    let client = ().serve(client_io).await.expect("client connects");
    (client, dir)
}

async fn start() -> (Client, tempfile::TempDir) {
    connect(|c| AgisServer::new(c).unwrap()).await
}

async fn call(client: &Client, tool: &str, args: Value) -> CallToolResult {
    let args = args.as_object().cloned().unwrap_or_default();
    client
        .call_tool(CallToolRequestParams::new(tool.to_string()).with_arguments(args))
        .await
        .unwrap_or_else(|e| panic!("{tool}: protocol error {e}"))
}

fn text(r: &CallToolResult) -> &str {
    r.content
        .iter()
        .find_map(|c| c.as_text())
        .map(|t| t.text.as_str())
        .expect("a text answer")
}

/// The JSON answer of a successful call, checked against the size budget.
fn ok(r: &CallToolResult) -> Value {
    assert_ne!(r.is_error, Some(true), "{}", text(r));
    let t = text(r);
    assert!(
        t.len() <= MAX_ANSWER_BYTES,
        "answer of {} bytes is over the budget: {t}",
        t.len()
    );
    serde_json::from_str(t).expect("JSON")
}

fn error(r: &CallToolResult) -> String {
    assert_eq!(r.is_error, Some(true), "expected an error: {}", text(r));
    text(r).to_string()
}

#[tokio::test]
async fn exposes_exactly_six_tools() {
    let (client, _dir) = start().await;
    let mut names: Vec<String> = client
        .list_all_tools()
        .await
        .unwrap()
        .into_iter()
        .map(|t| t.name.to_string())
        .collect();
    names.sort();
    let mut expected: Vec<&str> = TOOLS.to_vec();
    expected.sort();
    assert_eq!(names, expected);
    let info = client.peer_info().expect("server info");
    assert!(
        info.instructions
            .as_deref()
            .unwrap_or("")
            .contains("`open`")
    );
}

/// Scenario 1 through every tool: each answer is a summary under ~2,000 tokens.
#[tokio::test]
async fn every_tool_answer_fits_2000_tokens() {
    let (client, dir) = start().await;
    let addresses = ok(&call(
        &client,
        "open",
        json!({"path": "addresses_vzd.csv", "id": "addresses"}),
    )
    .await);
    assert_eq!(addresses["features"], 3000);
    assert_eq!(addresses["crs"]["epsg"], 4326);
    let zones = ok(&call(
        &client,
        "open",
        json!({"path": "delivery_zones_synthetic.geojson", "id": "zones"}),
    )
    .await);
    assert_eq!(zones["session"], json!(["addresses", "zones"]));
    ok(&call(&client, "inspect", json!({"layer": "addresses"})).await);
    ok(&call(&client, "ops", json!({})).await);
    for op in agis_ops::OPS {
        ok(&call(&client, "ops", json!({"name": op})).await);
    }
    let run = ok(&call(
        &client,
        "run",
        json!({"steps": [
            {"op": "spatial_join", "input": "addresses", "join": "zones", "predicate": "within", "fields": ["depot"], "as": "address_zone"},
            {"op": "aggregate", "input": "zones", "source": "addresses", "stats": [{"fn": "count", "as": "n"}], "as": "zone_counts"}
        ]}),
    )
    .await);
    assert_eq!(run["layers"][0]["features"], 3000);
    ok(&call(&client, "inspect", json!({"layer": "zone_counts"})).await);
    // More rows than fit are cut, and the answer says so.
    let rows = ok(&call(
        &client,
        "inspect",
        json!({"layer": "addresses", "rows": 200}),
    )
    .await);
    let kept = rows["rows"].as_array().unwrap().len();
    assert!(kept > 20 && kept < 200, "{kept}");
    let cut = rows["truncated"]["cuts"][0].as_str().unwrap();
    assert!(cut.contains(&format!("/rows shows {kept} of 200")), "{cut}");

    let map = call(
        &client,
        "render",
        json!({"title": "Delivery zones", "layers": [
            {"layer": "zone_counts", "color_by": "depot", "label": "n"},
            {"layer": "address_zone", "color_by": "depot", "point_size": 2}
        ]}),
    )
    .await;
    let info = ok(&map);
    assert_eq!(info["png"], "map.png");
    assert_eq!(info["svg"], "map.svg");
    assert!(dir.path().join("map.png").is_file());
    let image = map
        .content
        .iter()
        .find_map(|c| match c {
            ContentBlock::Image(i) => Some(i),
            _ => None,
        })
        .expect("the map as an image");
    assert_eq!(image.mime_type, "image/png");
    // A second render without `output` does not overwrite the first.
    let again = ok(&call(&client, "render", json!({"layers": ["zone_counts"]})).await);
    assert_eq!(again["png"], "map-2.png");

    let saved = ok(&call(
        &client,
        "export",
        json!({"layer": "zone_counts", "path": "zone_counts.geojson", "crs": 4326}),
    )
    .await);
    assert_eq!(saved["path"], "zone_counts.geojson");
    assert_eq!(saved["features"], 3);

    // A run with many steps is cut to the budget, and says so.
    let steps: Vec<Value> = (0..40)
        .map(
            |i| json!({"op": "buffer", "input": "zones", "distance": i + 1, "as": format!("b{i}")}),
        )
        .collect();
    let zones_m = ok(&call(
        &client,
        "run",
        json!({"steps": [{"op": "reproject", "input": "zones", "crs": 3059, "as": "zones_m"}]}),
    )
    .await);
    assert_eq!(zones_m["layers"][0]["crs"]["epsg"], 3059);
    let steps: Vec<Value> = steps
        .into_iter()
        .map(|mut s| {
            s["input"] = json!("zones_m");
            s
        })
        .collect();
    let many = ok(&call(&client, "run", json!({"steps": steps})).await);
    assert!(many["truncated"].is_object(), "{many}");
}

/// Issue #5: a panic inside a tool is an error naming the tool and its input, and the server
/// answers the next call.
#[tokio::test]
async fn a_panic_leaves_the_server_answering() {
    let (client, _dir) = connect(|c| AgisServer::new(c).unwrap().with_panic_in("inspect")).await;
    ok(&call(&client, "open", json!({"path": "depots_synthetic.csv"})).await);
    let e = error(&call(&client, "inspect", json!({"layer": "depots_synthetic"})).await);
    assert!(e.contains("internal error in `inspect`"), "{e}");
    assert!(e.contains("depots_synthetic"), "the input is quoted: {e}");
    // The session survived, and other tools work.
    let again = ok(&call(
        &client,
        "run",
        json!({"steps": [{"op": "bbox", "input": "depots_synthetic", "as": "box"}]}),
    )
    .await);
    assert_eq!(again["session"], json!(["box", "depots_synthetic"]));
}

#[tokio::test]
async fn files_stay_inside_the_folder() {
    let (client, _dir) = start().await;
    for path in [
        "../riga/addresses_vzd.csv",
        "/etc/passwd",
        "nothing/../../x.csv",
    ] {
        let e = error(&call(&client, "open", json!({"path": path})).await);
        assert!(
            e.contains("outside the server's folder")
                || e.contains("refused")
                || e.contains("cannot open"),
            "{path}: {e}"
        );
    }
    ok(&call(
        &client,
        "open",
        json!({"path": "depots_synthetic.csv", "id": "depots"}),
    )
    .await);
    let e = error(
        &call(
            &client,
            "export",
            json!({"layer": "depots", "path": "../depots.geojson"}),
        )
        .await,
    );
    assert!(e.contains("outside"), "{e}");
    let e = error(
        &call(
            &client,
            "render",
            json!({"layers": ["depots"], "output": "/tmp/x.png"}),
        )
        .await,
    );
    assert!(e.contains("outside"), "{e}");
    // Pipelines cannot read or write files: that is what open and export are for.
    let e = error(
        &call(
            &client,
            "run",
            json!({"inputs": {"a": "x.csv"}, "steps": [{"op": "bbox", "input": "a"}]}),
        )
        .await,
    );
    assert!(e.contains("open files with `open`"), "{e}");
}

/// The files next to the named one are read too, so a link there must not lead outside.
#[cfg(unix)]
#[tokio::test]
async fn sidecar_links_do_not_lead_outside_the_folder() {
    use std::os::unix::fs::symlink;
    let (client, dir) = start().await;
    let outside = tempfile::tempdir().unwrap();
    let riga = testdata().join("riga");
    for ext in ["dbf", "shx", "prj", "cpg"] {
        let secret = outside.path().join(format!("secret.{ext}"));
        std::fs::copy(riga.join(format!("apkaimes_lks92.{ext}")), &secret).unwrap();
        let link = dir.path().join(format!("apkaimes_lks92.{ext}"));
        std::fs::remove_file(&link).unwrap();
        symlink(&secret, &link).unwrap();
        let e = error(&call(&client, "open", json!({"path": "apkaimes_lks92.shp"})).await);
        assert!(e.contains("outside") && e.contains("copy"), "{ext}: {e}");
        std::fs::remove_file(&link).unwrap();
        std::fs::copy(&secret, &link).unwrap();
    }
    symlink(
        outside.path().join("secret.prj"),
        dir.path().join("depots_synthetic.prj"),
    )
    .unwrap();
    let e = error(&call(&client, "open", json!({"path": "depots_synthetic.csv"})).await);
    assert!(e.contains("outside"), "{e}");

    // A link that stays in the folder works.
    std::fs::rename(
        dir.path().join("apkaimes_lks92.dbf"),
        dir.path().join("table.dbf"),
    )
    .unwrap();
    symlink("table.dbf", dir.path().join("apkaimes_lks92.dbf")).unwrap();
    ok(&call(&client, "open", json!({"path": "apkaimes_lks92.shp"})).await);
}

#[tokio::test]
async fn errors_say_how_to_fix_them() {
    let (client, _dir) = start().await;
    let e = error(&call(&client, "inspect", json!({"layer": "nope"})).await);
    assert!(e.contains("open a file first"), "{e}");
    ok(&call(
        &client,
        "open",
        json!({"path": "apkaimes_lks92.shp", "id": "apkaimes"}),
    )
    .await);
    let e = error(
        &call(
            &client,
            "render",
            json!({"layers": [{"layer": "apkaimes", "colour_by": "x"}]}),
        )
        .await,
    );
    assert!(e.contains("unknown field `colour_by`"), "{e}");
    let e = error(
        &call(
            &client,
            "render",
            json!({"layers": [{"layer": "apkaimes", "color_by": "population"}]}),
        )
        .await,
    );
    assert!(
        e.contains("no field `population`") && e.contains("apkaime"),
        "{e}"
    );
    let e = error(&call(&client, "ops", json!({"name": "bufer"})).await);
    assert!(e.contains("buffer"), "{e}");
}

/// Snapshots of the JSON answers (insta): any change to what the agent reads shows in review.
#[tokio::test]
async fn answers_match_snapshots() {
    let (client, _dir) = start().await;
    let open = ok(&call(
        &client,
        "open",
        json!({"path": "apkaimes_lks92.shp", "id": "apkaimes"}),
    )
    .await);
    ok(&call(
        &client,
        "open",
        json!({"path": "apkaimes_population.csv", "id": "population"}),
    )
    .await);
    let inspect = ok(&call(&client, "inspect", json!({"layer": "population"})).await);
    let run = ok(&call(
        &client,
        "run",
        json!({"steps": [{"op": "join_table", "input": "apkaimes", "table": "population", "on": "apkaime", "as": "apkaimes_population"}]}),
    )
    .await);
    let render = ok(&call(
        &client,
        "render",
        json!({"title": "Population", "layers": [{"layer": "apkaimes_population", "color_by": "population", "label": "apkaime"}]}),
    )
    .await);
    let ops = ok(&call(&client, "ops", json!({"name": "join_table"})).await);
    let largest = ok(&call(
        &client,
        "run",
        json!({"steps": [{"op": "sort", "input": "population", "by": "population", "descending": true, "limit": 3, "show": ["apkaime", "population"], "as": "largest"}]}),
    )
    .await);
    let rows = ok(&call(
        &client,
        "inspect",
        json!({"layer": "largest", "fields": ["apkaime"], "rows": 2}),
    )
    .await);
    insta::assert_json_snapshot!("open", open);
    insta::assert_json_snapshot!("sort", largest);
    insta::assert_json_snapshot!("rows", rows);
    insta::assert_json_snapshot!("inspect", inspect);
    insta::assert_json_snapshot!("run", run);
    insta::assert_json_snapshot!("render", render);
    insta::assert_json_snapshot!("ops_join_table", ops);
}

/// Review of #27: `export` with overwrite never replaces a file opened in the session.
#[tokio::test]
async fn export_never_replaces_an_opened_file() {
    let (client, dir) = start().await;
    ok(&call(&client, "open", json!({"path": "apkaimes_lks92.shp"})).await);
    ok(&call(&client, "open", json!({"path": "supermarkets_osm.csv"})).await);
    let before = std::fs::read(dir.path().join("apkaimes_lks92.dbf")).unwrap();
    for path in [
        "apkaimes_lks92.shp",
        "apkaimes_lks92.dbf",
        "supermarkets_osm.csv",
    ] {
        let e = error(
            &call(
                &client,
                "export",
                json!({"layer": "supermarkets_osm", "path": path, "overwrite": true}),
            )
            .await,
        );
        assert!(e.contains("which was opened in this session"), "{e}");
    }
    assert_eq!(
        std::fs::read(dir.path().join("apkaimes_lks92.dbf")).unwrap(),
        before
    );
    // Other paths are still written, and overwritten when asked.
    for _ in 0..2 {
        ok(&call(
            &client,
            "export",
            json!({"layer": "supermarkets_osm", "path": "shops.geojson", "overwrite": true}),
        )
        .await);
    }
}

/// Review of #27: a big map is shown scaled down, saved full size.
#[tokio::test]
async fn big_maps_are_shown_scaled_down() {
    let (client, dir) = start().await;
    ok(&call(&client, "open", json!({"path": "apkaimes_lks92.shp"})).await);
    let r = call(
        &client,
        "render",
        json!({"layers": ["apkaimes_lks92"], "width": 3200, "height": 2400}),
    )
    .await;
    let info = ok(&r);
    assert_eq!(
        (info["width"].as_u64(), info["height"].as_u64()),
        (Some(3200), Some(2400))
    );
    assert_eq!(
        info["shown"],
        "image scaled to 1568×1176; the saved PNG is full size"
    );
    let png = r
        .content
        .iter()
        .find_map(|c| c.as_image())
        .map(|i| {
            use base64::Engine;
            base64::engine::general_purpose::STANDARD
                .decode(&i.data)
                .unwrap()
        })
        .expect("an image");
    let size = |b: &[u8]| {
        (
            u32::from_be_bytes(b[16..20].try_into().unwrap()),
            u32::from_be_bytes(b[20..24].try_into().unwrap()),
        )
    };
    assert_eq!(size(&png), (1568, 1176));
    let saved = std::fs::read(dir.path().join("map.png")).unwrap();
    assert_eq!(size(&saved), (3200, 2400));
}
