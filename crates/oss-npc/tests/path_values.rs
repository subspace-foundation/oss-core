//! Points from `run_npc`'s input stay on the map (0–16383 pixels on each
//! axis): a path or point setting's value, or a spawn parameter's point, that
//! isn't one gives the field no place, as if not given; a spawn's `at` off the
//! map is refused. None of them panics.

use oss_npc::run_npc_json;
use serde_json::{Value, json};

/// A patrol whose path refers to the path setting `Route`, with `route` as
/// its value. Returns where the NPC is after the run.
fn patrol(route: Value) -> (i64, i64) {
    let npc = "format = 1\nid = \"walker\"\nname = \"Walker\"\nattitude = \"hostile\"\nflight = \"drone\"\n\n\
               [stats]\nhp = 1000\nship = 3\nspeed = 200\n[behaviour]\ninitial = \"s\"\n\
               states = [ { id = \"s\", kind = \"patrol\", path = { setting = \"Route\" }, speed = 100 } ]\n";
    let inp = json!({
        "files": { "server/npcs/walker.npc.toml": npc },
        "settings": [{ "key": "Route", "type": "path" }],
        "values": { "Route": route },
        "spawns": [{ "npc": "walker", "at": [1000, 1000] }],
        "ticks": 200,
    });
    let out = run_npc_json(&inp).expect("the run");
    let n = &out["npcs"][0];
    (n["x"].as_i64().unwrap(), n["y"].as_i64().unwrap())
}

#[test]
fn a_path_value_of_points_is_patrolled() {
    assert_ne!(patrol(json!([[1000, 1000], [1096, 1000]])), (1000, 1000));
}

#[test]
fn a_malformed_path_value_is_no_path() {
    for route in [
        json!([5, 6]),
        json!([[1]]),
        json!([[1, 2, 3]]),
        json!([[1, 2], "x"]),
        json!([[1, true], [2, 3]]),
        json!([[1.5, 2], [3, 4]]),
        json!([[i64::MAX, 0], [0, 0]]),
        json!([[10_000_000_000i64, 0], [0, 0]]),
        json!([[16_384, 0], [0, 0]]),
        json!([[-1, 0], [0, 0]]),
    ] {
        assert_eq!(patrol(route.clone()), (1000, 1000), "{route}");
    }
}

#[test]
fn a_path_at_the_maps_edges_is_patrolled() {
    assert_ne!(patrol(json!([[0, 0], [16_383, 16_383]])), (1000, 1000));
}

/// A warp to the point setting `Post`, with `post` as its value. Returns
/// where the NPC is after the run.
fn warp(post: Value) -> (i64, i64) {
    let npc = "format = 1\nid = \"blinker\"\nname = \"Blinker\"\nattitude = \"hostile\"\nflight = \"drone\"\n\n\
               [stats]\nhp = 1000\nship = 3\nspeed = 200\n[behaviour]\ninitial = \"s\"\n\
               states = [ { id = \"s\", kind = \"warp\", to = { setting = \"Post\" } } ]\n";
    let inp = json!({
        "files": { "server/npcs/blinker.npc.toml": npc },
        "settings": [{ "key": "Post", "type": "point" }],
        "values": { "Post": post },
        "spawns": [{ "npc": "blinker", "at": [1000, 1000] }],
        "ticks": 20,
    });
    let out = run_npc_json(&inp).expect("the run");
    let n = &out["npcs"][0];
    (n["x"].as_i64().unwrap(), n["y"].as_i64().unwrap())
}

#[test]
fn a_point_value_in_the_map_is_warped_to() {
    assert_eq!(warp(json!([648, 488])), (648, 488));
    assert_eq!(warp(json!([16_383, 0])), (16_383, 0));
}

#[test]
fn a_point_value_outside_the_map_or_not_whole_is_no_point() {
    for post in [
        json!([10_000_000_000i64, 0]),
        json!([i64::MAX, i64::MAX]),
        json!([16_384, 0]),
        json!([-1, 0]),
        json!([1.5, 2]),
        json!([1, true]),
        json!([1]),
    ] {
        assert_eq!(warp(post.clone()), (1000, 1000), "{post}");
    }
}

/// A warp to the spawn parameter `$post`, filled with `post`. Returns where the
/// NPC is after the run.
fn warp_param(post: &str) -> (i64, i64) {
    let npc = "format = 1\nid = \"blinker\"\nname = \"Blinker\"\nattitude = \"hostile\"\nflight = \"drone\"\n\n\
               [stats]\nhp = 1000\nship = 3\nspeed = 200\n[behaviour]\ninitial = \"s\"\n\
               states = [ { id = \"s\", kind = \"warp\", to = \"$post\" } ]\n";
    let inp = json!({
        "files": { "server/npcs/blinker.npc.toml": npc },
        "spawns": [{ "npc": "blinker", "at": [1000, 1000], "params": { "post": post } }],
        "ticks": 20,
    });
    let out = run_npc_json(&inp).expect("the run");
    let n = &out["npcs"][0];
    (n["x"].as_i64().unwrap(), n["y"].as_i64().unwrap())
}

#[test]
fn a_param_point_on_the_map_is_warped_to() {
    assert_eq!(warp_param("648,488"), (648, 488));
    assert_eq!(warp_param("0,16383"), (0, 16_383));
}

#[test]
fn a_param_point_off_the_map_or_malformed_names_no_point() {
    for post in [
        "10000000000,0",
        "99999999999999999999,0",
        "16384,0",
        "-1,0",
        "1, 2",
        " 1,2",
        "a,b",
        "1,2,3",
        "1,",
        ",2",
        "-,2",
        "+1,2",
    ] {
        assert_eq!(warp_param(post), (1000, 1000), "{post:?}");
    }
}

/// A run with one idle NPC spawned at `at`.
fn spawn_at(at: Value) -> Result<Value, String> {
    let npc = "format = 1\nid = \"post\"\nname = \"Post\"\nattitude = \"hostile\"\nflight = \"drone\"\n\n\
               [stats]\nhp = 1000\nship = 3\nspeed = 200\n[behaviour]\ninitial = \"s\"\n\
               states = [ { id = \"s\", kind = \"idle\" } ]\n";
    run_npc_json(&json!({
        "files": { "server/npcs/post.npc.toml": npc },
        "spawns": [{ "npc": "post", "at": at }],
        "ticks": 5,
    }))
}

#[test]
fn a_spawn_on_the_maps_edges_runs() {
    for at in [json!([0, 0]), json!([16_383, 16_383])] {
        let out = spawn_at(at.clone()).expect("the run");
        assert_eq!(out["npcs"][0]["x"], at[0], "{at}");
        assert_eq!(out["npcs"][0]["y"], at[1], "{at}");
    }
}

#[test]
fn a_spawn_off_the_map_is_refused() {
    for at in [
        json!([10_000_000_000i64, 0]),
        json!([i64::MAX, 0]),
        json!([16_384, 0]),
        json!([0, -1]),
    ] {
        let err = spawn_at(at.clone()).expect_err("refused");
        assert!(err.contains("from 0 to 16383"), "{at}: {err}");
    }
}
