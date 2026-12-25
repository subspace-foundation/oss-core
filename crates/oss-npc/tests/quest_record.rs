//! The quest engine's `record` event names the quest whose action kept the
//! time (npc 0.34.0), so a host can keep a best time under that quest's pack
//! even when another quest records on a board of the same name.

use oss_npc::quest::run_quest_json;
use serde_json::{Value, json};

const PLACES: &str = r#"[circle]
start_a = { x = 1000, y = 1000, r = 50 }
start_b = { x = 2000, y = 1000, r = 50 }
gate_a = { x = 3000, y = 1000, r = 50 }
gate_b = { x = 4000, y = 1000, r = 50 }
"#;

/// A solo quest that starts on entering `start`, completes at `gate`, and
/// records its time on the board `lap`.
fn quest(id: &str, start: &str, gate: &str) -> String {
    format!(
        r#"format = 1
id = "{id}"
name = "{id}"
kind = "quest"
who = "solo"
start = {{ on = "enter", region = "{start}" }}
repeat = "always"

[[stage]]
id = "run"
goals = [ {{ id = "g", on = "gate", gates = ["{gate}"], text = "Gate" }} ]

[rewards]
on_complete = [ {{ do = "record", board = "lap" }} ]
"#
    )
}

#[test]
fn overlapping_quests_on_one_board_each_name_their_own_quest() {
    // One pilot starts sprint, then long-haul while sprint is still running,
    // and finishes sprint first: both keep a time on `lap`.
    let input = json!({
        "files": {
            "server/places.toml": PLACES,
            "server/quests/sprint.quest.toml": quest("sprint", "start_a", "gate_a"),
            "server/quests/long-haul.quest.toml": quest("long-haul", "start_b", "gate_b"),
        },
        "players": [{"pid": 1, "name": "One", "track": [
            {"tick": 0, "x": 900, "y": 1000},
            {"tick": 10, "x": 1000, "y": 1000},
            {"tick": 50, "x": 2000, "y": 1000},
            {"tick": 100, "x": 3000, "y": 1000},
            {"tick": 150, "x": 4000, "y": 1000},
        ]}],
        "ticks": 200,
    });
    let out = run_quest_json(&input);
    let events = out["events"].as_array().expect("run_quest gives events");
    let starts: Vec<&Value> = events
        .iter()
        .filter(|e| e["ev"] == "start")
        .map(|e| &e["quest"])
        .collect();
    assert_eq!(starts, [&json!("sprint"), &json!("long-haul")], "{out}");
    let records: Vec<Value> = events
        .iter()
        .filter(|e| e["ev"] == "record")
        .map(|e| json!([e["pid"], e["quest"], e["board"], e["ms"], e["best"]]))
        .collect();
    assert_eq!(
        records,
        [
            json!([1, "sprint", "lap", 930, 930]),
            json!([1, "long-haul", "lap", 1000, 930]),
        ],
        "{out}"
    );
}
