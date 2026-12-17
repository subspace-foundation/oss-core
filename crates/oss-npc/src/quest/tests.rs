use super::*;
use proptest::prelude::*;

fn input(stage: &str) -> J {
    let quest = format!(
        r#"format=1
id="demo"
name="Demo"
start={{on="attach"}}
[[stage]]
id="one"
{stage}"#
    );
    json!({"files":{"server/quests/demo.quest.toml":quest},"players":[{"pid":1},{"pid":2},{"pid":3}]})
}

proptest! {
    #[test]
    fn identical_log(seed in any::<u64>(), hits in prop::collection::vec(1..=3i64, 0..64)) {
        let mut data = input(r#"goals=[{id="bonus",on="hit_taken",count=4,if="chance:50"}]
[rewards]
on_complete=[{do="give_xp",amount=10}]"#);
        data["seed"] = seed.into();
        data["ticks"] = hits.len().into();
        let mut script = vec![
            json!({"tick":0,"ev":"attach","pid":1}),
            json!({"tick":0,"ev":"attach","pid":2}),
        ];
        script.extend(hits.into_iter().enumerate().map(|(i, pid)| {
            json!({"tick":i+1,"ev":"hit_taken","pid":pid})
        }));
        data["script"] = script.into();
        let replay = || {
            let result = run_quest_json(&data);
            assert_eq!(result["events"][0]["ev"], "start", "{result}");
            serde_json::to_vec(&result["events"]).unwrap()
        };
        prop_assert_eq!(replay(), replay());
    }
}

#[test]
fn nested_start_sees_current_attempt() {
    let mut engine = Engine::new(&input(
        r#"rules=[{on="hit_taken",do=[{do="start",quest="demo"}]}]"#,
    ))
    .unwrap();
    engine.step([Trigger::Attach { pid: 1 }, Trigger::HitTaken { pid: 1 }]);
    assert_eq!(engine.running.len(), 1);
    let last = engine.take_events().pop().unwrap().into_json();
    assert_eq!(last["why"], "active");
}

#[test]
fn dialogue_uses_player_world_and_script_terms() {
    let mut data = input("");
    data["scripts"] = json!({"ready":true});
    data["world"] = json!(["open"]);
    let mut engine = Engine::new(&data).unwrap();
    engine.step([Trigger::Attach { pid: 1 }]);
    let text = "(level>=1 and world:open) and script:ready and not quest:demo = none";
    assert!(engine.dialogue_condition(text, 1));
    assert!(!engine.dialogue_condition(text, 2));
}

#[test]
fn waiting_player_starts_when_slot_opens() {
    let mut engine = Engine::new(&input(r#"goals=[{id="hit",on="hit_taken"}]"#)).unwrap();
    engine.set_queue_limit(1);
    engine.step((1..=3).map(|pid| Trigger::Attach { pid }));
    assert_eq!(engine.running.len(), 2);
    engine.step([Trigger::HitTaken { pid: 1 }]);
    engine.step([]);
    assert_eq!(engine.running[1].members, [3]);
}

#[test]
fn sustained_proximity_resets() {
    let mut data = input(r#"goals=[{id="stay",on="near",at="base",radius=10,sustain=1}]"#);
    data["files"]["server/places.toml"] = "[point]\nbase=[0,0]".into();
    let mut engine = Engine::new(&data).unwrap();
    engine.step([Trigger::Attach { pid: 1 }]);
    engine.step([Trigger::Death { pid: 1 }]);
    engine.step([Trigger::Respawn { pid: 1 }]);
    for _ in 0..98 {
        engine.step([])
    }
    assert_eq!(engine.running.len(), 1);
    engine.step([]);
    assert!(engine.running.is_empty());
}

#[test]
fn warn_on_untrusted_rewards() {
    let data = input(
        r#"goals=[{id="clean",on="elapsed",seconds=1,if="hits_taken = 0"}]
[rewards]
on_complete=[{do="give_credits",amount=1}]"#,
    );
    let engine = Engine::new(&data).unwrap();
    assert_eq!(engine.warnings[0].code, "untrusted_hits");
}

#[test]
#[ignore = "local timing measurement; run with --release --ignored --nocapture"]
fn tick_cost() {
    let mut files = json!({});
    for i in 0..=20 {
        let start = if i == 20 {
            r#"kind="event"
start={on="world",flag="active"}"#
        } else {
            r#"requires="level=1"
start={on="attach"}"#
        };
        files[format!("server/quests/q{i}.quest.toml")] = format!(
            r#"format=1
id="q{i}"
name="Quest {i}"
{start}
[[stage]]
id="run"
rules=[{{on="death",do=[{{do="fail"}}]}}]
goals=[{{id="survive",on="elapsed",seconds=600}}]"#
        )
        .into();
    }
    let players: Vec<_> = (1..=20).map(|pid| json!({"pid":pid})).collect();
    let mut engine = Engine::new(&json!({"files":files,"players":players})).unwrap();
    engine.step([
        Trigger::World {
            flag: "active".into(),
            set: true,
        },
        Trigger::Attach { pid: 1 },
    ]);
    engine.step([]);
    assert_eq!(engine.running.len(), 21);
    assert_eq!(engine.running.last().unwrap().members.len(), 20);
    let start = std::time::Instant::now();
    for _ in 0..10000 {
        engine.step([])
    }
    eprintln!("mean per tick {:?}", start.elapsed() / 10000);
    assert_eq!(engine.running.len(), 21);
}
