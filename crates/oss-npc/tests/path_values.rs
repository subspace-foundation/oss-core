//! A path or point setting's value that isn't made of `[x, y]` whole
//! numbers in the map's pixels (0–16383) gives the field no place, as if no
//! value were set, and never panics.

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
