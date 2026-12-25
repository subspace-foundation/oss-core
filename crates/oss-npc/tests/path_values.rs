//! A path setting's value that isn't a list of `[x, y]` whole numbers gives
//! the field no path, as if no value were set, and never panics.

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
    ] {
        assert_eq!(patrol(route.clone()), (1000, 1000), "{route}");
    }
}
