//! Adapter for the NPC spec's run_quest operation.
use serde_json::Value;

/// Execute one run_quest input, returning the operation result.
pub fn run_quest(input: &Value) -> Value {
    oss_npc::quest::run_quest_json(input)
}

#[test]
fn vectors() {
    for text in [
        include_str!("../vectors/quest/run-quest-parts.json"),
        include_str!("../vectors/quest/run-quest-zone.json"),
        include_str!("../vectors/quest/run-quests.json"),
    ] {
        let suite: Value = serde_json::from_str(text).unwrap();
        for case in suite["cases"].as_array().unwrap() {
            assert_eq!(case["op"], "run_quest");
            let got = run_quest(&case["input"]);
            let expected = &case["expect"]["ok"];
            assert_eq!(&got, expected, "{}", case["id"]);
        }
    }
}
