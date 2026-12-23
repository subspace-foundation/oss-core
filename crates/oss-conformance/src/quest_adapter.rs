//! Adapter for the NPC spec's run_quest operation.
use serde_json::Value;

/// Execute one run_quest input, returning the operation result.
pub fn run_quest(input: &Value) -> Value {
    oss_npc::quest::run_quest_json(input)
}

#[test]
fn vectors() {
    let mut cases = 0;
    for text in [
        include_str!("../vectors/quest/run-quest-parts.json"),
        include_str!("../vectors/quest/run-quest-zone.json"),
        include_str!("../vectors/quest/run-quests.json"),
    ] {
        let suite: Value = serde_json::from_str(text).unwrap();
        for case in suite["cases"].as_array().unwrap() {
            cases += 1;
            assert_eq!(case["op"], "run_quest");
            let got = run_quest(&case["input"]);
            // npc 0.8.0: a refusal is the result `{ "error": ... }` itself
            let expected = if case["expect"].get("error").is_some() {
                &case["expect"]
            } else {
                &case["expect"]["ok"]
            };
            assert_eq!(&got, expected, "{}", case["id"]);
        }
    }
    // every case ran: 128 accepted and 59 refused, at subspace-extensions 8476a72 (npc 0.19.0)
    assert_eq!(cases, 187);
}
