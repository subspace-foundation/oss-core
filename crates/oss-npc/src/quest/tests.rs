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

fn hit_input(seed: u64, hits: &[i64]) -> J {
    let mut data = input(
        r#"goals=[{id="bonus",on="hit_taken",count=4,if="chance:50"}]
[rewards]
on_complete=[{do="give_xp",amount=10}]"#,
    );
    data["seed"] = seed.into();
    data["ticks"] = hits.len().into();
    let mut script = vec![
        json!({"tick":0,"ev":"attach","pid":1}),
        json!({"tick":0,"ev":"attach","pid":2}),
    ];
    script.extend(
        hits.iter()
            .enumerate()
            .map(|(i, pid)| json!({"tick":i+1,"ev":"hit_taken","pid":pid})),
    );
    data["script"] = script.into();
    data
}

/// The same run through the live API, draining the log after each batch of ticks.
fn live_log(data: &J, hits: &[i64], batches: &[usize]) -> Vec<J> {
    let mut engine = Engine::new(data).unwrap();
    let mut log = vec![];
    let mut sizes = batches.iter().cycle();
    let mut tick = 0;
    while tick <= hits.len() {
        let end = (tick + sizes.next().copied().unwrap_or(1)).min(hits.len() + 1);
        for t in tick..end {
            if t == 0 {
                engine.step([Trigger::Attach { pid: 1 }, Trigger::Attach { pid: 2 }]);
            } else {
                engine.step([Trigger::HitTaken { pid: hits[t - 1] }]);
            }
        }
        log.extend(engine.take_events().into_iter().map(Event::into_json));
        tick = end;
    }
    log
}

proptest! {
    #[test]
    fn identical_log(
        seed in any::<u64>(),
        hits in prop::collection::vec(1..=3i64, 0..64),
        batches in prop::collection::vec(1..8usize, 1..6),
    ) {
        let data = hit_input(seed, &hits);
        let replay = || {
            let result = run_quest_json(&data);
            assert_eq!(result["events"][0]["ev"], "start", "{result}");
            result["events"].as_array().unwrap().clone()
        };
        let expected = replay();
        prop_assert_eq!(&expected, &replay());
        prop_assert_eq!(&expected, &live_log(&data, &hits, &batches));
        prop_assert_eq!(&expected, &live_log(&data, &hits, &[1]));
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
fn sustain_is_checked_not_dropped() {
    // near, hold and ball_carry goals take sustain without a warning
    let mut data = input(r#"goals=[{id="stay",on="near",at="base",radius=10,sustain=1}]"#);
    data["files"]["server/places.toml"] = "[point]\nbase=[0,0]".into();
    let engine = Engine::new(&data).unwrap();
    assert!(engine.warnings.is_empty(), "{:?}", engine.warnings);
    // a sustained ball_carry needs a destination
    let carry = input(r#"goals=[{id="run",on="ball_carry",sustain=5}]"#);
    let problems = Engine::new(&carry).err().unwrap();
    assert_eq!(
        (problems[0].code, problems[0].field.as_deref()),
        ("missing_field", Some("stage[0].goals[0].to"))
    );
    // out of range is refused, not left out
    let mut long = input(r#"goals=[{id="stay",on="near",at="base",sustain=86401}]"#);
    long["files"]["server/places.toml"] = "[point]\nbase=[0,0]".into();
    let problems = Engine::new(&long).err().unwrap();
    assert_eq!(
        problems[0].field.as_deref(),
        Some("stage[0].goals[0].sustain")
    );
}

#[test]
fn tracks_are_clamped_to_the_map() {
    let mut data = input(r#"goals=[{id="stay",on="near",at="corner",radius=5}]"#);
    data["files"]["server/places.toml"] = "[point]\ncorner=[16383,0]".into();
    data["players"] = json!([{"pid":1,"track":[{"tick":0,"x":20000,"y":-400}]}]);
    let mut engine = Engine::new(&data).unwrap();
    engine.step([Trigger::Attach { pid: 1 }]);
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

const GRUNT: &str = r#"format=1
id="grunt"
name="Grunt"
attitude="hostile"
[stats]
hp=1000
ship=3
[behaviour]
initial="w"
states=[{id="w",kind="idle"}]"#;

/// An event that spawns an NPC, a group and a ball each time the `go` world flag is set.
fn spawning_event(rules: &str) -> J {
    spawning_event_with(rules, r#"{id="hit",on="hit_taken"}"#)
}

fn spawning_event_with(rules: &str, goals: &str) -> J {
    let quest = format!(
        r#"format=1
id="raid"
name="Raid"
kind="event"
who="arena"
start={{on="world",flag="go",set=true}}
[[stage]]
id="one"
on_enter=[{{do="spawn",npc="grunt",at=[100,100],ref="boss"}},{{do="spawn_group",npc="grunt",at=[100,100],size=3}},{{do="spawn_ball",at=[0,0],ref="crate"}}]
rules=[{rules}]
goals=[{goals}]"#
    );
    json!({"files":{"server/quests/raid.quest.toml":quest,"server/npcs/grunt.npc.toml":GRUNT},"players":[{"pid":1}]})
}

fn indices(events: &[Event], kind: &str) -> Vec<usize> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Action(_, v) if v["do"] == kind => Some(v["index"].clone()),
            _ => None,
        })
        .flat_map(|v| match v {
            J::Array(a) => a.iter().filter_map(J::as_u64).collect(),
            v => v.as_u64().into_iter().collect::<Vec<_>>(),
        })
        .map(|i| i as usize)
        .collect()
}

fn keys(engine: &Engine) -> Vec<usize> {
    engine.npcs.keys().copied().collect()
}

#[test]
fn quest_spawns_are_bounded_by_live_npcs_and_running_attempts() {
    // npc 0.11.0: a quest NPC is kept while alive, and forgotten once it is
    // despawned or dead and its attempt has ended. Each cycle leaves one NPC
    // alive past its attempt and kills it in the next, so memory stays bounded.
    let mut engine = Engine::new(&spawning_event("")).unwrap();
    let mut last = None;
    let mut leftover: Option<usize> = None;
    for cycle in 0..500 {
        // A world flag is seen on the tick after it changes. The last cycle's
        // leftover dies here, its attempt over, so it is forgotten as this tick ends.
        let mut first = vec![Trigger::World {
            flag: "go".into(),
            set: true,
        }];
        first.extend(leftover.map(|i| Trigger::NpcDeath { npc: Npc::Spawn(i) }));
        engine.step(first);
        assert!(engine.npcs.is_empty(), "cycle {cycle}");
        engine.step([]);
        assert_eq!(engine.npcs.len(), 4, "cycle {cycle}");
        assert_eq!(engine.balls.len(), 1, "cycle {cycle}");
        let made = keys(&engine);
        // Three die in the tick the attempt ends; the fourth lives on.
        let mut end: Vec<Trigger> = made[..3]
            .iter()
            .map(|&i| Trigger::NpcDeath { npc: Npc::Spawn(i) })
            .collect();
        end.extend([
            Trigger::NpcMove {
                npc: Npc::Id(format!("ghost{cycle}")),
                x: 1,
                y: 1,
            },
            Trigger::NpcMove {
                npc: Npc::Id("grunt".into()),
                x: 1,
                y: 1,
            },
            Trigger::HitTaken { pid: 1 },
            Trigger::World {
                flag: "go".into(),
                set: false,
            },
        ]);
        engine.step(end);
        assert!(engine.running.is_empty(), "cycle {cycle}");
        assert_eq!(keys(&engine), [made[3]], "cycle {cycle}");
        assert!(engine.balls.is_empty(), "cycle {cycle}");
        assert!(engine.named_npcs.len() <= 1, "cycle {cycle}");
        leftover = Some(made[3]);
        // Indices are never reused, so a host never confuses an old spawn with a new one.
        let events = engine.take_events();
        let spawned = indices(&events, "spawn");
        assert_eq!(spawned.len(), 1);
        assert!(last.is_none_or(|l| spawned[0] > l));
        last = indices(&events, "spawn_group").last().copied();
        assert_eq!(indices(&events, "spawn_ball"), [cycle]);
    }
}

#[test]
fn a_despawned_spawn_is_kept_until_its_attempt_ends() {
    let mut engine = Engine::new(&spawning_event(
        r#"{on="death",do=[{do="despawn",npc="@boss"}]}"#,
    ))
    .unwrap();
    engine.step([Trigger::World {
        flag: "go".into(),
        set: true,
    }]);
    engine.step([]);
    engine.step([Trigger::Death { pid: 1 }]);
    let events = engine.take_events();
    let despawn = events.iter().find_map(|e| match e {
        Event::Action(Action::Despawn { index, .. }, _) => Some(*index),
        _ => None,
    });
    assert_eq!(despawn, Some(Some(0)));
    // npc 0.11.0: its attempt still runs, so the despawned boss is still known.
    assert_eq!(engine.running.len(), 1);
    assert_eq!(keys(&engine), [0, 1, 2, 3]);
    // The attempt ends: the boss is forgotten, the live group kept.
    engine.step([Trigger::HitTaken { pid: 1 }]);
    assert!(engine.running.is_empty());
    assert_eq!(keys(&engine), [1, 2, 3]);
    // A death of a forgotten index does nothing; a leftover's death forgets it.
    engine.step([
        Trigger::NpcDeath { npc: Npc::Spawn(0) },
        Trigger::NpcDeath { npc: Npc::Spawn(1) },
    ]);
    assert_eq!(keys(&engine), [2, 3]);
}

#[test]
fn a_second_death_does_nothing() {
    // npc 0.11.0: a second death of an NPC already dead, its attempt still
    // running, counts toward no trigger.
    let mut engine = Engine::new(&spawning_event_with(
        r#"{on="kill",npc="grunt",do=[{do="signal",name="killed"}]}"#,
        r#"{id="dead",on="npc_death",npc="grunt",count=2}"#,
    ))
    .unwrap();
    engine.step([Trigger::World {
        flag: "go".into(),
        set: true,
    }]);
    engine.step([]);
    engine.take_events();
    let goal = |engine: &mut Engine| -> Vec<J> {
        engine
            .take_events()
            .into_iter()
            .map(Event::into_json)
            .filter(|e| e["ev"] == "goal" || e["ev"] == "complete" || e["name"] == "killed")
            .collect()
    };
    engine.step([Trigger::NpcDeath { npc: Npc::Spawn(0) }]);
    assert_eq!(goal(&mut engine).len(), 1);
    engine.step([Trigger::NpcDeath { npc: Npc::Spawn(0) }]);
    engine.step([Trigger::Kill {
        pid: 1,
        npc: Npc::Spawn(0),
    }]);
    assert_eq!(goal(&mut engine), Vec::<J>::new());
    assert_eq!(engine.running.len(), 1);
    engine.step([Trigger::NpcDeath { npc: Npc::Spawn(1) }]);
    let log = goal(&mut engine);
    assert!(log.iter().any(|e| e["ev"] == "complete"), "{log:?}");
}

#[test]
fn a_despawned_npc_is_seen_until_the_tick_ends() {
    // The despawn rule runs first; the later rule and the goal still see the NPC,
    // its hp and its pack id on the same event, as the reference model does.
    let mut engine = Engine::new(&spawning_event_with(
        r#"{on="npc_death",npc="@boss",do=[{do="despawn",npc="@boss"}]},{on="npc_death",npc="@boss",if="npc_hp:@boss > 0.5",do=[{do="signal",name="hp_seen"}]}"#,
        r#"{id="dead",on="npc_death",npc="grunt"}"#,
    ))
    .unwrap();
    engine.step([Trigger::World {
        flag: "go".into(),
        set: true,
    }]);
    engine.step([]);
    engine.take_events();
    engine.step([Trigger::NpcDeath { npc: Npc::Spawn(0) }]);
    let events: Vec<_> = engine
        .take_events()
        .into_iter()
        .map(Event::into_json)
        .collect();
    let has =
        |ev: &str, key: &str, value: &str| events.iter().any(|e| e["ev"] == ev && e[key] == value);
    assert!(has("action", "name", "hp_seen"), "{events:?}");
    assert!(has("goal", "goal", "dead"), "{events:?}");
    assert!(has("complete", "quest", "raid"), "{events:?}");
    // Forgotten once the tick is over, its attempt ended; the live group is
    // kept (npc 0.11.0), and the attempt's ball freed.
    assert_eq!(keys(&engine), [1, 2, 3]);
    assert!(engine.balls.is_empty());
}

#[test]
fn lerp_matches_the_floor_of_the_exact_ratio() {
    for a in -7i64..=7 {
        for b in -7i64..=7 {
            for span in 1i64..=5 {
                for step in 1..=span {
                    let want = a + ((b - a) * step).div_euclid(span);
                    assert_eq!(
                        super::arena::lerp(a, b, step.into(), span.into()),
                        want,
                        "{a} {b} {step}/{span}"
                    );
                }
            }
        }
    }
    let (lo, hi) = (i64::MIN, i64::MAX);
    let wide = i128::from(hi) - i128::from(lo);
    assert_eq!(super::arena::lerp(lo, hi, wide, wide), hi);
    assert_eq!(super::arena::lerp(hi, lo, 1, wide), hi - 1);
    assert_eq!(super::arena::lerp(lo, hi, 1, 2), -1);
}

#[test]
fn malformed_player_ledgers_do_not_panic() {
    let mut data = input(
        r#"goals=[{id="hit",on="hit_taken"}]
[rewards]
on_complete=[{do="set_flag",flag="won"},{do="give_xp",amount=10},{do="give_item",item="gem",count=1},{do="standing",faction="dock",amount=5},{do="record",board="fast"},{do="title",id="champ"},{do="look",id="shiny"}]"#,
    );
    data["files"]["server/rewards.toml"] = r#"titles=[{id="champ",text="Champ"}]
looks=[{id="shiny",name="Shiny",sheet="sheets/shiny.png",ships=[1]}]
items=[{id="gem",name="Gem"}]"#
        .into();
    // a player that is not an object is a wrong form (npc 0.9.0), refused
    for odd in [json!(7), json!("pilot")] {
        data["players"] = json!([odd]);
        data["ticks"] = 2.into();
        assert_eq!(run_quest_json(&data), json!({"error": "bad_input"}));
    }
    // malformed ledger members: run_quest refuses them (npc 0.10.0 gives each a
    // form), and the host's Engine, which does not check forms, does not panic
    data["players"] = json!([
        {"pid":1,"flags":"won","titles":7,"looks":{},"banners":null,"quests":[],"items":"x","standing":1,"records":false,"xp":i64::MAX,"level":i64::MAX},
    ]);
    data["script"] = json!([]);
    data["ticks"] = 2.into();
    assert_eq!(run_quest_json(&data), json!({"error": "bad_input"}));
    let mut engine = Engine::new(&data).unwrap();
    engine.step([Trigger::Attach { pid: 1 }]);
    engine.step([Trigger::HitTaken { pid: 1 }]);
    let log: Vec<J> = engine
        .take_events()
        .into_iter()
        .map(Event::into_json)
        .collect();
    assert!(log.iter().any(|e| e["ev"] == "complete"), "{log:?}");
    // the same ledgers, well formed, run, and an xp at the top of its range holds
    data["players"] = json!([{"pid":1,"xp":i64::MAX,"level":i64::MAX}]);
    data["script"] = json!([
        {"tick":0,"ev":"attach","pid":1},
        {"tick":1,"ev":"hit_taken","pid":1},
    ]);
    let result = run_quest_json(&data);
    let events = result["events"].as_array().unwrap();
    assert!(events.iter().any(|e| e["ev"] == "complete"), "{result}");
    let player = &result["players"][0];
    assert_eq!(player["flags"], json!(["won"]), "{result}");
    assert_eq!(player["xp"], i64::MAX, "{result}");
}

#[test]
fn huge_tick_counts_are_refused() {
    for ticks in [
        json!(i64::MAX),
        json!(u64::MAX),
        json!(1e300),
        json!(MAX_TICKS + 1),
    ] {
        let mut data = input("");
        data["ticks"] = ticks.clone();
        let result = run_quest_json(&data);
        assert_eq!(result, json!({"error": "bad_input"}), "{ticks}");
    }
    // npc 0.9.0: ticks is a whole number, 0 or more, and required
    for ticks in [json!("5"), json!(2.5), json!(-1), json!(i64::MIN), J::Null] {
        let mut data = input("");
        data["ticks"] = ticks.clone();
        assert_eq!(
            run_quest_json(&data),
            json!({"error": "bad_input"}),
            "{ticks}"
        );
    }
    let mut data = input("");
    data.as_object_mut().unwrap().remove("ticks");
    assert_eq!(run_quest_json(&data), json!({"error": "bad_input"}));
    for ticks in [0, 3, MAX_TICKS] {
        let mut data = input("");
        data["ticks"] = ticks.into();
        assert!(run_quest_json(&data)["events"].is_array(), "{ticks}");
    }
}

#[test]
fn extreme_coordinates_do_not_overflow() {
    let mut data = input(
        r#"goals=[{id="near",on="near",at="far",radius=4096},{id="in",on="enter",region="wide"},{id="hold",on="hold",region="wide",seconds=1}]"#,
    );
    data["files"]["server/places.toml"] = "[point]\nfar=[0,0]".into();
    data["regions"] = json!({"wide":{"x":i64::MIN,"y":i64::MIN,"w":i64::MAX,"h":i64::MAX}});
    let (lo, hi) = (i64::MIN, i64::MAX);
    data["players"] = json!([
        {"pid":1,"track":[{"tick":lo,"x":lo,"y":hi},{"tick":hi,"x":hi,"y":lo}]},
        {"pid":2,"track":[{"tick":0,"x":hi,"y":hi},{"tick":3,"x":lo,"y":lo}]},
        {"pid":3,"track":[{"tick":0,"x":lo,"y":lo}]},
    ]);
    data["clock"] = i64::MAX.into();
    data["script"] = json!([
        {"tick":0,"ev":"attach","pid":1},
        {"tick":0,"ev":"attach","pid":2},
        {"tick":1,"ev":"npc_move","npc":"grunt","x":lo,"y":hi},
    ]);
    data["ticks"] = 4.into();
    // npc 0.9.0: a pixel-form region off the map is refused...
    assert_eq!(run_quest_json(&data), json!({"error": "bad_input"}));
    // ...and the largest one on it runs, with the players' extreme positions
    data["regions"] = json!({"wide":{"x":0,"y":0,"w":16384,"h":16384}});
    let result = run_quest_json(&data);
    assert!(result["events"].is_array(), "{result}");

    let mut engine = Engine::new(&input(
        r#"goals=[{id="near",on="near",at="far",radius=4096}]"#,
    ))
    .unwrap();
    engine
        .places
        .insert("far".into(), ("point".into(), json!([lo, hi])));
    engine.places.insert(
        "poly".into(),
        (
            "polygon".into(),
            json!([[lo, lo], [hi, lo], [hi, hi], [lo, hi]]),
        ),
    );
    engine.places.insert(
        "disc".into(),
        ("circle".into(), json!({"x":lo,"y":lo,"r":hi})),
    );
    // input regions off the map are refused now, so a rect place takes the extremes
    engine.places.insert(
        "box".into(),
        ("rect".into(), json!({"x":lo,"y":lo,"w":hi,"h":hi})),
    );
    engine.step([Trigger::Attach { pid: 1 }]);
    for (x, y) in [(hi, lo), (lo, lo), (hi, hi), (0, 0)] {
        engine.set_position(1, x, y);
        engine.step([]);
        for name in ["poly", "disc", "far", "box"] {
            engine.contains(name, (x, y));
        }
        let a = &engine.running[0];
        assert_eq!(engine.point(a, &json!("poly")).map(|_| ()), Some(()));
        assert_eq!(engine.point(a, &json!("box")).map(|_| ()), Some(()));
    }
}

#[test]
fn a_player_is_queued_once_per_quest() {
    let mut engine = Engine::new(&input(r#"goals=[{id="hit",on="hit_taken"}]"#)).unwrap();
    engine.set_queue_limit(5);
    engine.step((1..=3).map(|pid| Trigger::Attach { pid }));
    engine.step([
        Trigger::Attach { pid: 3 },
        Trigger::StartQuest {
            pid: 3,
            quest: "demo".into(),
        },
    ]);
    assert_eq!(engine.queue.len(), 1);
    engine.step([Trigger::HitTaken { pid: 1 }]);
    engine.step([]);
    assert!(engine.queue.is_empty());
    assert_eq!(engine.running[1].members, [3]);
    let refused = engine
        .take_events()
        .into_iter()
        .map(Event::into_json)
        .filter(|e| e["ev"] == "refused")
        .count();
    assert_eq!(refused, 0);
}

#[test]
fn a_tile_region_is_entered_by_its_tiles_not_its_box() {
    // An L: a 4 x 2 tile bar over a 2 x 2 tile leg. Pixel (40, 40) is in the
    // box but in the missing quarter; (8, 40) is in the leg.
    let mut data = input(r#"goals=[{id="in",on="enter",region="ell",count=2}]"#);
    data["regions"] = json!({"ell":{"tiles":[[0,0,4,2],[0,2,2,2]]}});
    data["players"] = json!([{"pid":1,"track":[
        {"tick":0,"x":200,"y":200},{"tick":1,"x":40,"y":8},
        {"tick":2,"x":40,"y":40},{"tick":3,"x":8,"y":40}]}]);
    data["script"] = json!([{"tick":0,"ev":"attach","pid":1}]);
    data["ticks"] = 4.into();
    let result = run_quest_json(&data);
    let goal: Vec<_> = result["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["ev"] == "goal")
        .map(|e| (e["tick"].clone(), e["count"].clone()))
        .collect();
    // enter at tick 1 (the bar), leave at 2 (the notch), enter again at 3 (the leg)
    assert_eq!(
        goal,
        [(json!(1), json!(1)), (json!(3), json!(2))],
        "{result}"
    );
}

#[test]
fn a_bad_region_is_refused_and_a_pack_place_wins_over_a_region() {
    let mut data = input(r#"goals=[{id="in",on="enter",region="ell"}]"#);
    data["ticks"] = 0.into();
    data["regions"] = json!({"ell":{"tiles":[[0,0,1,1]],"x":0,"y":0,"w":16,"h":16}});
    // the run answers bad_input (npc 0.8.0); the engine says which region
    assert_eq!(run_quest_json(&data), json!({"error": "bad_input"}));
    let Err(problems) = Engine::new(&data) else {
        panic!("a bad region is refused")
    };
    assert_eq!(problems[0].code, "bad_region");
    assert_eq!(problems[0].field.as_deref(), Some("regions.ell"));
    // npc 0.9.0: the pixel form too, missing a member, with an extra one,
    // not whole, or not an object at all
    for bad in [
        json!({"x":0,"y":0,"w":16}),
        json!({"x":0,"y":0,"w":16,"h":16,"z":1}),
        json!({"x":0.5,"y":0,"w":16,"h":16}),
        json!({"x":0,"y":0,"w":0,"h":16}),
        json!([0, 0, 16, 16]),
    ] {
        data["regions"] = json!({ "ell": bad });
        assert_eq!(
            run_quest_json(&data),
            json!({"error": "bad_input"}),
            "{bad}"
        );
    }
    data["regions"] = json!({"ell":{"tiles":[[0,0,1,1]],"x":0,"y":0,"w":16,"h":16}});

    // A pack place of the same name hides the region: its form is not read,
    // and the place's own shape is the one entered, far from the tiles.
    data["files"]["server/places.toml"] = "[circle]\nell={x=1000,y=1000,r=10}".into();
    data["players"] =
        json!([{"pid":1,"track":[{"tick":0,"x":0,"y":0},{"tick":1,"x":1000,"y":1000}]}]);
    data["script"] = json!([{"tick":0,"ev":"attach","pid":1}]);
    data["ticks"] = 2.into();
    let result = run_quest_json(&data);
    let goals: Vec<_> = result["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["ev"] == "goal")
        .map(|e| e["tick"].clone())
        .collect();
    assert_eq!(goals, [json!(1)], "{result}");
}

#[test]
fn a_tile_region_is_near_its_box_centre() {
    // The L's box is pixels 0..=63 each way, so its centre (32, 32) is in the
    // missing quarter: near the region there, though not inside it.
    let mut data = input(
        r#"goals=[{id="close",on="near",at="ell",radius=1},{id="in",on="enter",region="ell"}]"#,
    );
    data["regions"] = json!({"ell":{"tiles":[[0,0,4,2],[0,2,2,2]]}});
    data["players"] =
        json!([{"pid":1,"track":[{"tick":0,"x":500,"y":500},{"tick":1,"x":32,"y":32}]}]);
    data["script"] = json!([{"tick":0,"ev":"attach","pid":1}]);
    data["ticks"] = 2.into();
    let result = run_quest_json(&data);
    let goals: Vec<_> = result["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["ev"] == "goal")
        .map(|e| e["goal"].clone())
        .collect();
    assert_eq!(goals, [json!("close")], "{result}");
}

#[test]
fn a_rect_place_centre_rounds_down() {
    // the model's `//`; truncation would round an odd negative half towards 0
    let mut engine =
        Engine::new(&input(r#"goals=[{id="near",on="near",at="far",radius=1}]"#)).unwrap();
    engine.places.insert(
        "odd".into(),
        ("rect".into(), json!({"x":10,"y":10,"w":-3,"h":5})),
    );
    engine.step([Trigger::Attach { pid: 1 }]);
    let a = &engine.running[0];
    assert_eq!(engine.point(a, &json!("odd")), Some((8, 12)));
}

/// A quest that starts on any kill and then waits.
fn hunt(script: J, players: J) -> J {
    let quest = r#"format=1
id="hunt"
name="Hunt"
start={on="kill"}
[[stage]]
id="one"
goals=[{id="wait",on="elapsed",seconds=60}]"#;
    json!({"files":{"server/quests/hunt.quest.toml":quest},"players":players,"script":script,"ticks":20})
}

#[test]
fn an_npc_index_not_yet_made_does_nothing() {
    // npc 0.10.0: a kill on an index the quests have not spawned fires no trigger,
    // though the quest starts on any kill; one naming an id the pack lacks does
    let p = json!([{"pid": 1}]);
    let starts = |npc: J| {
        let out = run_quest_json(&hunt(
            json!([{"tick": 5, "ev": "kill", "pid": 1, "npc": npc}]),
            p.clone(),
        ));
        list(&out["events"])
            .iter()
            .filter(|e| e["ev"] == "start")
            .count()
    };
    assert_eq!(starts(json!(7)), 0);
    assert_eq!(starts(json!("ghost")), 1);
    // an entry whose ev does not list npc runs whatever its npc
    let leave = |extra: J| {
        let mut l = json!({"tick": 8, "ev": "leave_arena", "pid": 1});
        if !extra.is_null() {
            l["npc"] = extra;
        }
        run_quest_json(&hunt(
            json!([{"tick": 5, "ev": "kill", "pid": 1, "npc": "ghost"}, l]),
            p.clone(),
        ))
    };
    assert_eq!(leave(json!(7)), leave(J::Null));
    // the host's step takes the same rule
    let data = hunt(json!([]), p);
    let mut engine = Engine::new(&data).unwrap();
    engine.step([Trigger::Kill {
        pid: 1,
        npc: Npc::Spawn(7),
    }]);
    let log: Vec<J> = engine
        .take_events()
        .into_iter()
        .map(Event::into_json)
        .collect();
    assert!(!log.iter().any(|e| e["ev"] == "start"), "{log:?}");
    engine.step([Trigger::Kill {
        pid: 1,
        npc: Npc::Id("ghost".into()),
    }]);
    let log: Vec<J> = engine
        .take_events()
        .into_iter()
        .map(Event::into_json)
        .collect();
    assert!(log.iter().any(|e| e["ev"] == "start"), "{log:?}");
}

#[test]
fn players_start_present() {
    // npc 0.10.0: a player's present is not read
    let p = |present: J| json!([{"pid": 1, "present": present}]);
    let run = |players: J| {
        run_quest_json(&hunt(
            json!([{"tick": 5, "ev": "kill", "pid": 1, "npc": "ghost"}]),
            players,
        ))
    };
    assert_eq!(run(p(json!(false))), run(json!([{"pid": 1}])));
    // nor are records: a run's records start empty
    let records = json!([{"pid": 1, "records": {"fast": 5}}]);
    assert_eq!(run(records), run(json!([{"pid": 1}])));
}

// The accepted run_quest vectors, vendored in oss-conformance.
fn quest_vectors() -> Vec<(String, J)> {
    let dir = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../oss-conformance/vectors/quest"
    );
    let mut names: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    names.sort();
    let mut out = vec![];
    for p in names {
        let file: J = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        for c in file["cases"].as_array().unwrap() {
            if c["expect"].get("ok").is_some() {
                out.push((c["id"].as_str().unwrap().into(), c.clone()));
            }
        }
    }
    out
}

// The same run, with its players, clock and spectator frequency (npc 0.17.0)
// given through the live-host API before the first tick instead of in the input.
fn live(case: &J, split: bool) -> J {
    let input = &case["input"];
    let mut bare = input.clone();
    bare["players"] = json!([]);
    bare["clock"] = json!(0);
    bare.as_object_mut().unwrap().remove("spec_freq");
    let mut engine = Engine::new(&bare).unwrap();
    engine.set_clock(n(&input["clock"]));
    if let Some(f) = input["spec_freq"].as_i64() {
        engine.set_spec_freq(f);
    }
    for p in list(&input["players"]) {
        let pid = n(&p["pid"]);
        if split {
            // the zone's ledger comes after the player joins with the rest
            let mut joined = p.clone();
            for k in arena::LEDGER {
                joined.as_object_mut().unwrap().remove(k);
            }
            assert!(engine.add_player(pid, &joined));
            assert!(engine.set_player_data(pid, p));
        } else {
            assert!(engine.add_player(pid, p));
        }
    }
    arena::run(engine, input, n(&input["ticks"]))
}

#[test]
fn the_live_host_api_gives_the_run_quest_result() {
    let cases = quest_vectors();
    assert_eq!(cases.len(), 255);
    for (id, case) in cases {
        let want = &case["expect"]["ok"];
        assert_eq!(&run_quest_json(&case["input"]), want, "{id}");
        assert_eq!(&live(&case, false), want, "{id}: add_player");
        assert_eq!(
            &live(&case, true),
            want,
            "{id}: add_player, then set_player_data"
        );
    }
}

#[test]
fn a_removed_player_leaves_their_attempts_and_is_forgotten() {
    let mut data = input(r#"goals=[{id="g",on="hit_taken",count=5}]"#);
    data["players"] = json!([{"pid": 1}]);
    let mut engine = Engine::new(&data).unwrap();
    engine.step([Trigger::Attach { pid: 1 }]);
    assert_eq!(engine.running.len(), 1);
    engine.take_events();
    assert!(engine.remove_player(1).is_some());
    assert!(engine.remove_player(1).is_none());
    let log: Vec<J> = engine
        .take_events()
        .into_iter()
        .map(Event::into_json)
        .collect();
    // as leave_arena: a leave, then the quest left with no member fails
    assert!(
        log.iter().any(|e| e["ev"] == "leave" && e["pid"] == 1),
        "{log:?}"
    );
    assert!(
        log.iter()
            .any(|e| e["ev"] == "fail" && e["quest"] == "demo"),
        "{log:?}"
    );
    assert!(!engine.players.contains_key(&1));
    // a trigger naming a forgotten player does nothing
    engine.step([Trigger::Attach { pid: 1 }]);
    assert!(engine.running.is_empty());
    assert!(engine.take_events().is_empty());
    // added again, they start afresh
    assert!(engine.add_player(1, &json!({})));
    assert!(!engine.add_player(1, &json!({})));
    engine.step([Trigger::Attach { pid: 1 }]);
    assert_eq!(engine.running.len(), 1);
}

#[test]
fn a_removed_player_leaves_nothing_in_a_running_attempt() {
    // An arena event with two players keeps running when one is removed; a
    // pid given back later must not inherit the old player's state.
    // one rule, then two goals: progress pairs with rules, then goals
    let mut data = spawning_event_with(
        r#"{on="near",at=[4000,4000],radius=1,do=[{do="signal",name="x"}]}"#,
        r#"{id="g",on="hit_taken",count=9},{id="n",on="near",at=[4000,4000],radius=1}"#,
    );
    data["players"] = json!([{"pid": 1}, {"pid": 2}]);
    let mut engine = Engine::new(&data).unwrap();
    engine.step([Trigger::World {
        flag: "go".into(),
        set: true,
    }]);
    engine.step([]);
    assert_eq!(engine.running.len(), 1);
    assert_eq!(engine.running[0].members, [1, 2]);
    engine.step([
        Trigger::HitTaken { pid: 1 },
        Trigger::BallCarry { pid: 1, ball: 0 },
    ]);
    engine.step([]);
    assert!(engine.running[0].stats.contains_key(&1));
    assert_eq!(engine.balls[&0].1, Some(1));
    engine.running[0].leader = Some(1);
    for g in &mut engine.running[0].progress {
        g.per.insert(1, 1);
        g.gates.insert(1, 1);
        g.streaks.insert(Some(1), (0, 1));
        g.edges.insert(1);
    }
    assert!(engine.remove_player(1).is_some());
    let a = &engine.running[0];
    assert_eq!(a.members, [2]);
    assert!(!a.stats.contains_key(&1));
    assert_eq!(a.leader, None);
    assert_eq!(a.leader(), Some(2));
    for g in &a.progress {
        assert!(!g.per.contains_key(&1) && !g.gates.contains_key(&1));
        assert!(!g.streaks.contains_key(&Some(1)));
    }
    // `near` keeps players in its edges; another trigger's edges are balls
    assert!(!a.progress[0].edges.contains(&1));
    assert!(a.progress[1].edges.contains(&1));
    assert!(!a.progress[2].edges.contains(&1));
    assert_eq!(engine.balls[&0].1, None);
    // the pid comes back for someone else, who starts with nothing
    assert!(engine.add_player(1, &json!({})));
    engine.step([Trigger::HitTaken { pid: 1 }]);
    assert!(!engine.running[0].stats.contains_key(&1));
}

#[test]
fn set_player_data_keeps_the_run_state_and_unknown_fields() {
    let mut data = input(r#"goals=[{id="g",on="hit_taken"}]"#);
    data["players"] = json!([{"pid": 1, "ship": 3, "name": "Ace", "freq": 4, "level": 2}]);
    let mut engine = Engine::new(&data).unwrap();
    engine.step([Trigger::Attach { pid: 1 }]);
    engine.step([Trigger::HitTaken { pid: 1 }]);
    let last = engine.players[&1].last.clone();
    assert!(!last.is_empty());
    assert!(!engine.set_player_data(2, &json!({"level": 5})));
    engine.players.get_mut(&1).unwrap().data["records"] = json!({"laps": 3});
    let (day, xp_day) = (
        engine.players[&1].day.clone(),
        engine.players[&1].xp_day.clone(),
    );
    assert!(engine.set_player_data(
        1,
        &json!({"level": 5, "flags": "not a list", "ship": 7, "name": "Bo", "freq": 9,
                "records": {"laps": 0}, "last": {}, "day": {}, "xp_day": {}})
    ));
    let p = &engine.players[&1];
    assert_eq!(p.data["level"], 5);
    // a field of the wrong form gets its default; one the zone does not own is kept
    assert_eq!(p.data["flags"], json!([]));
    assert_eq!(p.data["ship"], 3);
    assert_eq!(p.data["name"], "Ace");
    assert_eq!(p.data["freq"], 4);
    assert_eq!(p.data["records"], json!({"laps": 3}));
    assert_eq!(p.data["quests"]["demo"], "done");
    assert_eq!((&p.last, &p.day, &p.xp_day), (&last, &day, &xp_day));
}

#[test]
fn set_clock_reads_as_of_the_current_tick() {
    let mut engine = Engine::new(&input(r#"goals=[{id="g",on="hit_taken"}]"#)).unwrap();
    engine.set_clock(1_000);
    assert_eq!(engine.now(), 1_000);
    for _ in 0..250 {
        engine.step([]);
    }
    assert_eq!(engine.now(), 1_002);
    engine.set_clock(5_000);
    assert_eq!(engine.now(), 5_000);
    // a hostile clock saturates
    engine.set_clock(i64::MAX);
    assert_eq!(engine.now(), i64::MAX);
}

// A quest with a ten-minute cooldown, or a daily one, and once-per-day XP.
fn repeating(repeat: &str, clock: i64) -> J {
    let quest = format!(
        r#"format=1
id="demo"
name="Demo"
repeat="{repeat}"
cooldown_s=600
start={{on="attach"}}
[[stage]]
id="one"
goals=[{{id="g",on="hit_taken"}}]
[rewards]
on_complete=[{{do="give_xp",amount=5,once_per_day=true}}]"#
    );
    json!({"files":{"server/quests/demo.quest.toml":quest},"players":[{"pid":1}],"clock":clock})
}

fn why_refused(engine: &mut Engine) -> Option<J> {
    engine.step([Trigger::Attach { pid: 1 }]);
    engine
        .take_events()
        .into_iter()
        .map(Event::into_json)
        .find(|e| e["ev"] == "refused")
        .map(|e| e["why"].clone())
}

#[test]
fn the_repeat_state_is_honoured_in_another_arena() {
    for (repeat, why) in [("always", "cooldown"), ("daily", "repeat")] {
        // arena A: the player completes the quest, then leaves
        let mut a = Engine::new(&repeating(repeat, 1_000_000)).unwrap();
        a.step([Trigger::Attach { pid: 1 }]);
        a.step([Trigger::HitTaken { pid: 1 }]);
        assert_eq!(a.players[&1].data["quests"]["demo"], "done");
        let state = a.remove_player(1).unwrap();
        assert_eq!(state["last_end"]["demo"], 1_000_000);
        assert_eq!(state["day"]["demo"], 1_000_000 / 86_400);
        assert_eq!(state["xp_day"]["demo"]["0"], 1_000_000 / 86_400);
        // arena B, made a minute later: without the state they could start again
        let mut b = Engine::new(&repeating(repeat, 1_000_060)).unwrap();
        b.remove_player(1);
        b.add_player(1, &json!({"quests": {"demo": "done"}}));
        assert_eq!(why_refused(&mut b), None, "{repeat}");
        let mut b = Engine::new(&repeating(repeat, 1_000_060)).unwrap();
        b.remove_player(1);
        b.add_player(1, &json!({"quests": {"demo": "done"}}));
        assert!(b.set_run_state(1, &state));
        assert_eq!(b.run_state(1).unwrap(), state);
        assert_eq!(why_refused(&mut b), Some(json!(why)), "{repeat}");
    }
    // the once-per-day XP is not given again the same day
    let mut b = Engine::new(&repeating("always", 1_000_000)).unwrap();
    assert!(b.set_run_state(1, &json!({"xp_day": {"demo": {"0": 1_000_000 / 86_400}}})));
    b.step([Trigger::Attach { pid: 1 }]);
    b.step([Trigger::HitTaken { pid: 1 }]);
    let log: Vec<J> = b.take_events().into_iter().map(Event::into_json).collect();
    assert!(log.iter().any(|e| e["ev"] == "complete"), "{log:?}");
    assert!(!log.iter().any(|e| e["ev"] == "xp"), "{log:?}");
    // a state of the wrong form, or for a player not here, changes nothing
    assert!(!b.set_run_state(2, &json!({})));
    assert!(b.set_run_state(
        1,
        &json!({"last_end": [], "day": {"demo": "x"}, "xp_day": {"demo": {"x": 1}}})
    ));
    assert_eq!(
        b.run_state(1).unwrap(),
        json!({"last_end": {}, "day": {}, "xp_day": {}})
    );
}

#[test]
fn a_hostile_repeat_state_does_not_panic() {
    // the cooldown check saturates: a far-future end blocks, a far-past one does not
    for (end, why) in [(i64::MAX, Some(json!("cooldown"))), (i64::MIN, None)] {
        let mut engine = Engine::new(&repeating("always", 1_000_000)).unwrap();
        assert!(engine.set_run_state(1, &json!({"last_end": {"demo": end}})));
        assert_eq!(why_refused(&mut engine), why, "{end}");
    }
    // a hostile clock's state, restored into a normal engine
    let mut far = Engine::new(&repeating("always", i64::MAX)).unwrap();
    far.step([Trigger::Attach { pid: 1 }]);
    far.step([Trigger::HitTaken { pid: 1 }]);
    let state = far.remove_player(1).unwrap();
    let mut engine = Engine::new(&repeating("always", 0)).unwrap();
    assert!(engine.set_run_state(1, &state));
    assert_eq!(why_refused(&mut engine), Some(json!("cooldown")));
}

#[test]
fn leaving_and_rejoining_one_arena_keeps_the_repeat_state() {
    for (repeat, why) in [("always", "cooldown"), ("daily", "repeat")] {
        let mut engine = Engine::new(&repeating(repeat, 1_000_000)).unwrap();
        engine.step([Trigger::Attach { pid: 1 }]);
        engine.step([Trigger::HitTaken { pid: 1 }]);
        engine.take_events();
        let state = engine.remove_player(1).unwrap();
        for _ in 0..500 {
            engine.step([]);
        }
        // the host restores the state when they come back
        assert!(engine.add_player(1, &json!({"quests": {"demo": "done"}})));
        assert!(engine.set_run_state(1, &state));
        assert_eq!(why_refused(&mut engine), Some(json!(why)), "{repeat}");
    }
    // once_per_day XP: back the same day, the quest completes without XP
    let mut engine = Engine::new(&repeating("always", 1_000_000)).unwrap();
    engine.step([Trigger::Attach { pid: 1 }]);
    engine.step([Trigger::HitTaken { pid: 1 }]);
    let state = engine.remove_player(1).unwrap();
    for _ in 0..60_001 {
        engine.step([]);
    }
    assert!(engine.add_player(1, &json!({})));
    assert!(engine.set_run_state(1, &state));
    engine.take_events();
    engine.step([Trigger::Attach { pid: 1 }]);
    engine.step([Trigger::HitTaken { pid: 1 }]);
    let log: Vec<J> = engine
        .take_events()
        .into_iter()
        .map(Event::into_json)
        .collect();
    assert!(log.iter().any(|e| e["ev"] == "complete"), "{log:?}");
    assert!(!log.iter().any(|e| e["ev"] == "xp"), "{log:?}");
}

#[test]
fn a_past_end_converts_to_the_new_clock() {
    // the end was 300 s before this engine's clock: 300 s of the cooldown remain,
    // so a start is refused up to tick 29,999 and allowed at 30,000
    // (`why_refused` steps once, checking the tick it starts at)
    let mut engine = Engine::new(&repeating("always", 2_000_000)).unwrap();
    assert!(engine.set_run_state(1, &json!({"last_end": {"demo": 1_999_700}})));
    assert_eq!(engine.players[&1].last["demo"], -30_000);
    assert_eq!(engine.run_state(1).unwrap()["last_end"]["demo"], 1_999_700);
    for _ in 0..29_999 {
        engine.step([]);
    }
    assert_eq!(why_refused(&mut engine), Some(json!("cooldown")));
    assert_eq!(engine.tick, 30_000);
    assert_eq!(why_refused(&mut engine), None);
    // an end long before, beyond the cooldown, does not block
    let mut engine = Engine::new(&repeating("always", 2_000_000)).unwrap();
    assert!(engine.set_run_state(1, &json!({"last_end": {"demo": 0}})));
    assert_eq!(why_refused(&mut engine), None);
}

#[test]
fn one_ref_name_is_never_both_an_npc_and_a_ball() {
    // The engine keeps NPC and ball refs in one map; that is sound because the
    // check refuses a name bound twice in a file, in one stage or across two.
    for (one, two) in [
        (
            r#"on_enter=[{do="spawn",npc="grunt",at=[100,100],ref="x"},{do="spawn_ball",at=[0,0],ref="x"}]"#,
            "",
        ),
        (
            r#"on_enter=[{do="spawn",npc="grunt",at=[100,100],ref="x"}]
goals=[{id="g",on="signal",name="next"}]"#,
            r#"
[[stage]]
id="two"
on_enter=[{do="spawn_flag",at=[0,0],ref="x"}]"#,
        ),
    ] {
        let quest = format!(
            r#"format=1
id="raid"
name="Raid"
start={{on="attach"}}
[[stage]]
id="one"
{one}{two}"#
        );
        let data = json!({"files":{"server/quests/raid.quest.toml":quest,"server/npcs/grunt.npc.toml":GRUNT},"players":[{"pid":1}]});
        let problems = Engine::new(&data).err().expect("refused");
        assert!(
            problems.iter().any(|p| p.code == "duplicate_id"),
            "{problems:?}"
        );
    }
}

#[test]
fn only_a_kill_is_a_death_whatever_members_an_entry_carries() {
    // npc 0.12.0: a kill is also a death; no other entry is, whatever extra
    // members it carries
    let quest = r#"format=1
id="hunt"
name="The Hunt"
auto_join=true
start={on="npc_death",npc="grunt"}
[[stage]]
id="one"
goals=[{id="t",on="signal",name="never"}]"#;
    let data = |entry: J| {
        json!({"files":{"server/quests/hunt.quest.toml":quest,"server/npcs/grunt.npc.toml":GRUNT},
               "players":[{"pid":1}],"ticks":10,"script":[entry]})
    };
    let starts = |entry: J| {
        run_quest_json(&data(entry))["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["ev"] == "start")
            .count()
    };
    assert_eq!(
        starts(json!({"tick":1,"ev":"kill","pid":1,"npc":"grunt"})),
        1
    );
    assert_eq!(
        starts(json!({"tick":1,"ev":"attach","pid":1,"npc":"grunt","_death":true})),
        0
    );
    assert_eq!(
        starts(json!({"tick":1,"ev":"npc_hp","npc":"grunt","hp":0.5,"death":true})),
        0
    );
}

/// A party quest that starts on any kill and then waits, run on the live-host
/// API: three players side by side, pids 1 and 2 on frequency 0, pid 3 on 5.
fn party_engine() -> Engine {
    let quest = r#"format=1
id="hunt"
name="Hunt"
who="party"
join_range=500
party_max=4
start={on="kill"}
[[stage]]
id="one"
goals=[{id="wait",on="elapsed",seconds=60}]"#;
    let input =
        json!({"files":{"server/quests/hunt.quest.toml":quest},"players":[],"script":[],"ticks":0});
    let mut engine = Engine::new(&input).unwrap();
    for (pid, freq) in [(1, 0), (2, 0), (3, 5)] {
        assert!(engine.add_player(pid, &json!({"pid": pid, "freq": freq})));
        engine.set_position(pid, 8000 + 50 * pid, 8000);
    }
    engine
}

fn events(engine: &mut Engine) -> Vec<J> {
    engine
        .take_events()
        .into_iter()
        .map(Event::into_json)
        .collect()
}

fn party_starts(engine: &mut Engine) -> Vec<J> {
    events(engine)
        .into_iter()
        .filter(|e| e["ev"] == "start")
        .map(|e| e["pids"].clone())
        .collect()
}

fn kill_by(pid: Pid) -> Trigger {
    Trigger::Kill {
        pid,
        npc: Npc::Id("ghost".into()),
    }
}

#[test]
fn a_host_freq_change_moves_a_player_between_parties() {
    // npc 0.17.0: the party matches on the frequency the host last reported
    let mut engine = party_engine();
    engine.step([
        Trigger::FreqChange { pid: 2, freq: 5 },
        Trigger::FreqChange { pid: 3, freq: 0 },
    ]);
    engine.step([kill_by(1)]);
    assert_eq!(party_starts(&mut engine), vec![json!([1, 3])]);
    // and it is fixed for the attempt: a later change neither drops nor adds
    engine.step([
        Trigger::FreqChange { pid: 3, freq: 5 },
        Trigger::FreqChange { pid: 2, freq: 0 },
    ]);
    engine.step([]);
    let log = events(&mut engine);
    assert!(
        !log.iter().any(|e| e["ev"] == "leave" || e["ev"] == "join"),
        "{log:?}"
    );
}

#[test]
fn a_spectating_starter_takes_part_alone() {
    // npc 0.17.0: on the default spectator frequency, 8025
    let mut engine = party_engine();
    engine.step([
        Trigger::FreqChange { pid: 1, freq: 8025 },
        Trigger::FreqChange { pid: 2, freq: 8025 },
    ]);
    engine.step([kill_by(1)]);
    assert_eq!(party_starts(&mut engine), vec![json!([1])]);
    // on one the host sets live: pids 1 and 2 on 0 are now spectators
    let mut engine = party_engine();
    engine.set_spec_freq(0);
    engine.step([kill_by(1)]);
    assert_eq!(party_starts(&mut engine), vec![json!([1])]);
    // and with another spectator frequency, 8025 is a team like any other
    let mut engine = party_engine();
    engine.set_spec_freq(5);
    engine.step([
        Trigger::FreqChange { pid: 1, freq: 8025 },
        Trigger::FreqChange { pid: 2, freq: 8025 },
    ]);
    engine.step([kill_by(1)]);
    assert_eq!(party_starts(&mut engine), vec![json!([1, 2])]);
}

/// A quest that starts on any kill, spawns ball `@b` and waits for `goal`,
/// on the live-host API with player 1; `home` is the square 0–100.
fn ball_engine(goal: &str) -> Engine {
    let quest = format!(
        r#"format=1
id="drop"
name="Drop"
start={{on="kill"}}
[[stage]]
id="one"
on_enter=[{{do="spawn_ball",at=[60,60],ref="a"}},{{do="spawn_ball",at=[50,50],ref="b"}}]
goals=[{{id="g",{goal}}}]"#
    );
    let input = json!({"files":{
        "server/quests/drop.quest.toml": quest,
        "server/places.toml": "[rect]\nhome = { x = 0, y = 0, w = 100, h = 100 }\n"},
        "players":[],"script":[],"ticks":0});
    let mut engine = Engine::new(&input).unwrap();
    assert!(engine.add_player(1, &json!({"pid": 1})));
    engine.set_position(1, 500, 500);
    engine.step([kill_by(1)]);
    engine.step([Trigger::BallCarry { pid: 1, ball: 1 }]);
    engine
}

fn completes(engine: &mut Engine, t: Trigger) -> bool {
    events(engine);
    engine.step([t]);
    events(engine).iter().any(|e| e["ev"] == "complete")
}

#[test]
fn a_host_ball_drop_meets_its_goal_only_in_its_area() {
    // npc 0.18.0: at is the dropper's position
    // @b is ball 1; ball 0 is another, @a
    let mut engine = ball_engine(r#"on="ball_drop",ball="@b",at="home""#);
    assert!(!completes(
        &mut engine,
        Trigger::BallDrop { pid: 1, ball: 1 }
    ));
    engine.set_position(1, 40, 40);
    engine.step([Trigger::BallCarry { pid: 1, ball: 0 }]);
    assert!(!completes(
        &mut engine,
        Trigger::BallDrop { pid: 1, ball: 0 }
    ));
    engine.step([Trigger::BallCarry { pid: 1, ball: 1 }]);
    assert!(completes(
        &mut engine,
        Trigger::BallDrop { pid: 1, ball: 1 }
    ));
}

#[test]
fn a_host_ball_goal_meets_its_goal_only_where_it_scored() {
    // npc 0.18.0: at is where the host says it scored; without both x and y,
    // never
    let goal = |x, y| Trigger::BallGoal { ball: 1, x, y };
    let mut engine = ball_engine(r#"on="ball_goal",ball="@b",at="home""#);
    assert!(!completes(&mut engine, goal(Some(500), Some(500))));
    assert!(!completes(&mut engine, goal(None, None)));
    assert!(!completes(&mut engine, goal(Some(40), None)));
    assert!(completes(&mut engine, goal(Some(40), Some(40))));
}

#[test]
fn an_arena_ball_carried_into_to_counts_until_its_carrier_loses_it() {
    // npc 0.19.0: the host reports one of the arena's own balls at
    // ARENA_BALL + id; a death, ship or team change ends the carry
    let arena = ARENA_BALL + 3;
    for loss in [
        Trigger::Death { pid: 1 },
        Trigger::ShipChange { pid: 1, ship: 2 },
        Trigger::FreqChange { pid: 1, freq: 1 },
    ] {
        let mut engine = ball_engine(r#"on="ball_carry",to="home""#);
        engine.step([Trigger::BallCarry {
            pid: 1,
            ball: arena,
        }]);
        engine.step([loss.clone()]);
        engine.step([Trigger::Respawn { pid: 1 }]);
        engine.set_position(1, 40, 40);
        assert!(
            !completes(&mut engine, Trigger::Signal { name: "x".into() }),
            "after {loss:?}"
        );
        assert!(
            completes(
                &mut engine,
                Trigger::BallCarry {
                    pid: 1,
                    ball: arena
                }
            ),
            "carried again after {loss:?}"
        );
    }
}

#[test]
fn a_sustained_carry_reads_its_if_once_a_tick_for_two_balls() {
    // a carrier of both balls is one carrier: the chance is drawn once a tick
    let goal = r#"on="ball_carry",to="home",sustain=1,if="chance:99""#;
    let mut one = ball_engine(goal);
    let mut two = ball_engine(goal);
    one.step([]);
    two.step([Trigger::BallCarry { pid: 1, ball: 0 }]);
    for engine in [&mut one, &mut two] {
        engine.set_position(1, 40, 40);
        for _ in 0..10 {
            engine.step([]);
        }
    }
    assert_eq!(one.rng.next("chance:drop"), two.rng.next("chance:drop"));
}

#[test]
fn an_arena_ball_carry_ends_on_leaving() {
    // npc 0.19.0: leaving ends the carry; on coming back, a new attempt
    // does not count the ball until it is picked up again
    let quest = r#"format=1
id="drop"
name="Drop"
repeat="always"
start={on="kill"}
[[stage]]
id="one"
goals=[{id="g",on="ball_carry",to="home"}]"#;
    let input = json!({"files":{
        "server/quests/drop.quest.toml": quest,
        "server/places.toml": "[rect]\nhome = { x = 0, y = 0, w = 100, h = 100 }\n"},
        "players":[],"script":[],"ticks":0});
    let arena = ARENA_BALL + 7;
    for (leave, back) in [(true, false), (true, true), (false, false)] {
        let mut engine = Engine::new(&input).unwrap();
        assert!(engine.add_player(1, &json!({"pid": 1})));
        engine.set_position(1, 500, 500);
        engine.step([kill_by(1)]);
        engine.step([Trigger::BallCarry {
            pid: 1,
            ball: arena,
        }]);
        if leave {
            engine.step([Trigger::LeaveArena { pid: 1 }]);
            engine.step([Trigger::EnterArena { pid: 1 }]);
            engine.step([kill_by(1)]);
        }
        if back {
            engine.step([Trigger::BallCarry {
                pid: 1,
                ball: arena,
            }]);
        }
        engine.set_position(1, 40, 40);
        let done = completes(&mut engine, Trigger::Signal { name: "x".into() });
        assert_eq!(
            done,
            !leave || back,
            "leave {leave}, picked up again {back}"
        );
    }
}

#[test]
fn a_flag_carry_ends_on_a_death_a_ship_or_team_change() {
    // npc 0.19.0: carried stops counting a flag its carrier lost
    let quest = r#"format=1
id="hold"
name="Hold"
start={on="kill"}
[[stage]]
id="one"
on_enter=[{do="spawn_flag",at=[60,60],ref="f"}]
goals=[{id="g",on="signal",name="x",if="carried > 0.05"}]"#;
    let input = json!({"files":{"server/quests/hold.quest.toml": quest},
        "players":[],"script":[],"ticks":0});
    for loss in [
        None,
        Some(Trigger::Death { pid: 1 }),
        Some(Trigger::ShipChange { pid: 1, ship: 2 }),
        Some(Trigger::FreqChange { pid: 1, freq: 1 }),
    ] {
        let mut engine = Engine::new(&input).unwrap();
        assert!(engine.add_player(1, &json!({"pid": 1})));
        engine.step([kill_by(1)]);
        engine.step([Trigger::FlagPickup { pid: 1, flag: 0 }]);
        engine.step(loss.clone());
        for _ in 0..10 {
            engine.step([]);
        }
        let done = completes(&mut engine, Trigger::Signal { name: "x".into() });
        assert_eq!(done, loss.is_none(), "after {loss:?}");
    }
}

#[test]
fn only_arena_ball_ids_0_to_255_are_kept() {
    // a report past the 256 arena balls is no ball, so it can't grow the map
    for (ball, kept) in [
        (ARENA_BALL, true),
        (ARENA_BALL + 255, true),
        (ARENA_BALL + 256, false),
    ] {
        let mut engine = ball_engine(r#"on="ball_carry",to="home""#);
        engine.step([Trigger::BallCarry { pid: 1, ball }]);
        assert_eq!(engine.balls.contains_key(&ball), kept, "{ball}");
    }
}

#[test]
fn arena_ball_names_a_ball_only_in_a_ball_entry() {
    // npc 0.19.0: arena_ball is read on ball_carry, ball_drop and ball_goal
    // only; on a flag_pickup of no flag it names no ball either
    let quest = r#"format=1
id="run"
name="Run"
start={on="kill"}
[[stage]]
id="one"
goals=[{id="g",on="ball_carry",to="home"}]"#;
    let completes = |e: J| {
        let out = run_quest_json(&json!({
            "files": {
                "server/quests/run.quest.toml": quest,
                "server/places.toml": "[rect]\nhome = { x = 0, y = 0, w = 100, h = 100 }\n",
            },
            "players": [{"pid": 1, "track": [{"tick": 0, "x": 500, "y": 500}, {"tick": 5, "x": 40, "y": 40}]}],
            "script": [{"tick": 1, "ev": "kill", "pid": 1, "npc": "x"}, e],
            "ticks": 10,
        }));
        let events = out["events"].as_array().cloned();
        assert!(events.is_some(), "{out}");
        events.unwrap().iter().any(|e| e["ev"] == "complete")
    };
    assert!(completes(
        json!({"tick": 2, "ev": "ball_carry", "pid": 1, "arena_ball": 3})
    ));
    assert!(!completes(
        json!({"tick": 2, "ev": "flag_pickup", "pid": 1, "flag": 9, "arena_ball": 3})
    ));
}

/// A quest that starts on any kill and waits for `goal`, naming pack id
/// `grunt`, on the live-host API with player 1.
fn drone_engine(goal: &str) -> Engine {
    let quest = format!(
        r#"format=1
id="swarm"
name="Swarm"
start={{on="kill"}}
[[stage]]
id="one"
goals=[{{id="g",{goal}}}]"#
    );
    let input = json!({"files":{"server/quests/swarm.quest.toml": quest, "server/npcs/grunt.npc.toml": GRUNT},
        "players":[],"script":[],"ticks":0});
    let mut engine = Engine::new(&input).unwrap();
    assert!(engine.add_player(1, &json!({"pid": 1})));
    engine.step([kill_by(1)]);
    engine
}

fn drone(instance: u32) -> Npc {
    Npc::Instance {
        id: "grunt".into(),
        instance,
    }
}

#[test]
fn an_npc_instance_is_read_apart_on_the_live_host_api() {
    // npc 0.20.0: npc_hp reads the lowest living instance
    let mut engine = drone_engine(r#"on="npc_hp",npc="grunt",below=0.5"#);
    // the lowest goes to 0.6, above the threshold
    assert!(!completes(
        &mut engine,
        Trigger::NpcHp {
            npc: drone(1),
            hp: 0.6
        }
    ));
    assert!(!completes(
        &mut engine,
        Trigger::NpcHp {
            npc: drone(2),
            hp: 0.9
        }
    ));
    // a plain report of the id does nothing once it has instances
    assert!(!completes(
        &mut engine,
        Trigger::NpcHp {
            npc: Npc::Id("grunt".into()),
            hp: 0.1
        }
    ));
    assert!(completes(
        &mut engine,
        Trigger::NpcHp {
            npc: drone(2),
            hp: 0.3
        }
    ));
    // each instance's death counts once
    let mut engine = drone_engine(r#"on="npc_death",npc="grunt",count=2"#);
    engine.step([Trigger::NpcDeath { npc: drone(1) }]);
    assert!(!completes(&mut engine, Trigger::NpcDeath { npc: drone(1) }));
    assert!(completes(&mut engine, Trigger::NpcDeath { npc: drone(2) }));
}

#[test]
fn an_npc_gone_leaves_the_living_with_no_death_on_the_live_host_api() {
    // npc 0.24.0: a gone instance's health is no longer read
    let mut engine = drone_engine(r#"on="npc_hp",npc="grunt",above=0.5"#);
    engine.step([
        Trigger::NpcHp {
            npc: drone(1),
            hp: 0.2,
        },
        Trigger::NpcHp {
            npc: drone(2),
            hp: 0.4,
        },
    ]);
    // the others' lowest is then 0.4, crossing nothing
    assert!(!completes(&mut engine, Trigger::NpcGone { npc: drone(1) }));
    // the gone one's 0.2 no longer holds it down: the other's rise crosses
    assert!(completes(
        &mut engine,
        Trigger::NpcHp {
            npc: drone(2),
            hp: 0.6
        }
    ));
    // a gone instance is no centre for a near
    let mut engine = drone_engine(r#"on="near",npc="grunt",radius=50"#);
    engine.set_position(1, 1000, 1000);
    engine.step([
        Trigger::NpcMove {
            npc: drone(1),
            x: 1010,
            y: 1000,
        },
        Trigger::NpcGone { npc: drone(1) },
    ]);
    assert!(!completes(
        &mut engine,
        Trigger::Signal { name: "x".into() }
    ));
    // brought back by a move, it is a centre again
    assert!(completes(
        &mut engine,
        Trigger::NpcMove {
            npc: drone(1),
            x: 1000,
            y: 1010,
        }
    ));
    // gone counts no death, and a death after it does nothing
    let mut engine = drone_engine(r#"on="npc_death",npc="grunt""#);
    assert!(!completes(&mut engine, Trigger::NpcGone { npc: drone(1) }));
    assert!(!completes(&mut engine, Trigger::NpcDeath { npc: drone(1) }));
    assert!(!completes(
        &mut engine,
        Trigger::Kill {
            pid: 1,
            npc: drone(1)
        }
    ));
    assert!(completes(&mut engine, Trigger::NpcDeath { npc: drone(2) }));
}

#[test]
fn an_npc_gone_on_an_id_read_as_one_npc_on_the_live_host_api() {
    // npc 0.24.0: its health goes back to full and it is dead for the next
    // death
    let plain = || Npc::Id("grunt".into());
    let mut engine = drone_engine(r#"on="npc_hp",npc="grunt",above=0.5"#);
    engine.step([
        Trigger::NpcMove {
            npc: plain(),
            x: 10,
            y: 10,
        },
        Trigger::NpcHp {
            npc: plain(),
            hp: 0.2,
        },
    ]);
    assert!(engine.named_npcs["grunt"].pos.is_some());
    assert!(!completes(&mut engine, Trigger::NpcGone { npc: plain() }));
    assert_eq!(engine.named_npcs["grunt"].hp, crate::engine::PPM);
    assert!(engine.named_npcs["grunt"].pos.is_none());
    let mut engine = drone_engine(r#"on="npc_death",npc="grunt""#);
    assert!(!completes(&mut engine, Trigger::NpcGone { npc: plain() }));
    assert!(!completes(&mut engine, Trigger::NpcDeath { npc: plain() }));
    // brought back by a health above 0, its death counts
    engine.step([Trigger::NpcHp {
        npc: plain(),
        hp: 0.5,
    }]);
    assert!(completes(&mut engine, Trigger::NpcDeath { npc: plain() }));
    // a plain gone does nothing once the id is read by instances
    let mut engine = drone_engine(r#"on="npc_death",npc="grunt""#);
    engine.step([Trigger::NpcHp {
        npc: drone(1),
        hp: 0.5,
    }]);
    engine.step([Trigger::NpcGone { npc: plain() }]);
    assert!(completes(&mut engine, Trigger::NpcDeath { npc: drone(1) }));
    // and an id the pack lacks is no NPC the run keeps
    let mut engine = drone_engine(r#"on="npc_death",npc="grunt""#);
    engine.step([Trigger::NpcGone {
        npc: Npc::Id("nobody".into()),
    }]);
    assert!(!engine.named_npcs.contains_key("nobody"));
}

#[test]
fn an_npc_gone_is_given_its_instance() {
    let gone = Trigger::NpcGone { npc: drone(7) }.into_row();
    assert_eq!(
        (&gone["ev"], &gone["npc"], &gone["instance"]),
        (&json!("npc_gone"), &json!("grunt"), &json!(7))
    );
}

#[test]
fn an_npc_instance_is_given_only_where_it_is_read() {
    let row = |t: Trigger| t.into_row();
    let hp = row(Trigger::NpcHp {
        npc: drone(4),
        hp: 0.5,
    });
    assert_eq!((&hp["npc"], &hp["instance"]), (&json!("grunt"), &json!(4)));
    let state = row(Trigger::NpcState {
        npc: drone(4),
        state: "w".into(),
    });
    assert_eq!(
        (&state["npc"], &state["instance"]),
        (&json!("grunt"), &J::Null)
    );
}

#[test]
fn dead_instance_numbers_are_kept_as_ranges() {
    // a host numbering every spawn afresh: 5000 spawns, each dying
    let mut engine = drone_engine(r#"on="signal",name="never""#);
    for k in 0..5000 {
        engine.step([
            Trigger::NpcMove {
                npc: drone(k),
                x: 10,
                y: 10,
            },
            Trigger::NpcDeath { npc: drone(k) },
        ]);
    }
    let insts = engine.named_npcs["grunt"].insts.as_ref().unwrap();
    assert!(insts.living.is_empty());
    assert_eq!(insts.dead.0.iter().collect::<Vec<_>>(), vec![(&0, &4999)]);
    // one brought back splits its range, and leaves it whole on its death
    engine.step([Trigger::NpcHp {
        npc: drone(2500),
        hp: 0.5,
    }]);
    let insts = engine.named_npcs["grunt"].insts.as_ref().unwrap();
    assert_eq!(insts.living.len(), 1);
    assert_eq!(
        insts.dead.0.iter().collect::<Vec<_>>(),
        vec![(&0, &2499), (&2501, &4999)]
    );
    engine.step([Trigger::NpcDeath { npc: drone(2500) }]);
    let insts = engine.named_npcs["grunt"].insts.as_ref().unwrap();
    assert!(insts.living.is_empty());
    assert_eq!(insts.dead.0.iter().collect::<Vec<_>>(), vec![(&0, &4999)]);
}

#[test]
fn a_near_and_a_kill_read_npc_instances_on_the_live_host_api() {
    // npc 0.20.0: near any living instance
    let mut engine = drone_engine(r#"on="near",npc="grunt",radius=50"#);
    engine.set_position(1, 1000, 1000);
    engine.step([Trigger::NpcMove {
        npc: drone(1),
        x: 0,
        y: 0,
    }]);
    // close, but dead before the tick reads it
    engine.step([
        Trigger::NpcMove {
            npc: drone(2),
            x: 1010,
            y: 1000,
        },
        Trigger::NpcDeath { npc: drone(2) },
    ]);
    assert!(
        !completes(&mut engine, Trigger::Signal { name: "x".into() }),
        "not near a dead one"
    );
    assert!(
        completes(
            &mut engine,
            Trigger::NpcMove {
                npc: drone(3),
                x: 1000,
                y: 1020,
            }
        ),
        "near a living one"
    );
    // a kill of each instance counts once
    let mut engine = drone_engine(r#"on="kill",npc="grunt",count=2"#);
    let kill = |k| Trigger::Kill {
        pid: 1,
        npc: drone(k),
    };
    engine.step([kill(1)]);
    assert!(!completes(&mut engine, kill(1)));
    assert!(completes(&mut engine, kill(2)));
}

#[test]
fn a_ball_report_naming_a_flag_or_an_unspawned_index_does_nothing() {
    // npc 0.21.0 and 0.22.0, on the live-host API: ball 0, flag 1
    let quest = r#"format=1
id="grab"
name="Grab"
start={on="kill"}
[[stage]]
id="one"
on_enter=[{do="spawn_ball",at=[60,60],ref="b"},{do="spawn_flag",at=[50,50],ref="f"}]
goals=[{id="g",on="ball_carry"}]"#;
    let input = json!({"files":{"server/quests/grab.quest.toml": quest},
        "players":[],"script":[],"ticks":0});
    let mut engine = Engine::new(&input).unwrap();
    assert!(engine.add_player(1, &json!({"pid": 1})));
    engine.step([kill_by(1)]);
    for ball in [1, 2, ARENA_BALL + 256] {
        assert!(
            !completes(&mut engine, Trigger::BallCarry { pid: 1, ball }),
            "{ball}"
        );
        assert_eq!(engine.balls.get(&1).map(|b| b.1), Some(None), "{ball}");
    }
    assert!(completes(
        &mut engine,
        Trigger::BallCarry {
            pid: 1,
            ball: ARENA_BALL
        }
    ));
}

/// The dead instance ranges of `grunt` after `steps`, each a move (true)
/// or a death (false) of an instance number.
fn ranges_after(steps: &[(u32, bool)]) -> Vec<(i64, i64)> {
    let mut engine = drone_engine(r#"on="signal",name="never""#);
    for &(k, alive) in steps {
        engine.step([if alive {
            Trigger::NpcMove {
                npc: drone(k),
                x: 0,
                y: 0,
            }
        } else {
            Trigger::NpcDeath { npc: drone(k) }
        }]);
    }
    let insts = engine.named_npcs["grunt"].insts.as_ref().unwrap();
    insts.dead.0.iter().map(|(&a, &b)| (a, b)).collect()
}

#[test]
fn a_death_just_before_a_range_merges_on_the_right() {
    assert_eq!(
        ranges_after(&[(5, false), (6, false), (4, false)]),
        vec![(4, 6)]
    );
}

#[test]
fn a_death_between_two_ranges_joins_them() {
    assert_eq!(
        ranges_after(&[(3, false), (5, false), (4, false)]),
        vec![(3, 5)]
    );
}

#[test]
fn reviving_a_range_edge_trims_it() {
    let dead = [(3, false), (4, false), (5, false)];
    assert_eq!(
        ranges_after(&[&dead[..], &[(3, true)]].concat()),
        vec![(4, 5)]
    );
    assert_eq!(
        ranges_after(&[&dead[..], &[(5, true)]].concat()),
        vec![(3, 4)]
    );
}

#[test]
fn a_single_number_range_comes_and_goes() {
    assert_eq!(ranges_after(&[(9, false)]), vec![(9, 9)]);
    assert_eq!(ranges_after(&[(9, false), (9, true)]), vec![]);
    assert_eq!(
        ranges_after(&[(9, false), (9, true), (9, false)]),
        vec![(9, 9)]
    );
}

#[test]
fn a_flag_report_naming_a_ball_or_an_unspawned_index_does_nothing() {
    // npc 0.23.0, on the live-host API: ball 0, flag 1
    let quest = r#"format=1
id="grab"
name="Grab"
start={on="kill"}
[[stage]]
id="one"
on_enter=[{do="spawn_ball",at=[60,60],ref="b"},{do="spawn_flag",at=[50,50],ref="f"}]
goals=[{id="g",on="flag_pickup"}]"#;
    let input = json!({"files":{"server/quests/grab.quest.toml": quest},
        "players":[],"script":[],"ticks":0});
    let mut engine = Engine::new(&input).unwrap();
    assert!(engine.add_player(1, &json!({"pid": 1})));
    engine.step([kill_by(1)]);
    engine.step([Trigger::BallCarry { pid: 1, ball: 0 }]);
    for flag in [0, 2, ARENA_BALL] {
        assert!(
            !completes(&mut engine, Trigger::FlagPickup { pid: 1, flag }),
            "{flag}"
        );
    }
    // a flag_drop naming the ball ends no carry of it
    engine.step([Trigger::FlagDrop { pid: 1, flag: 0 }]);
    assert_eq!(engine.balls.get(&0).map(|b| b.1), Some(Some(1)));
    assert_eq!(engine.balls.get(&1).map(|b| b.1), Some(None));
    assert!(completes(
        &mut engine,
        Trigger::FlagPickup { pid: 1, flag: 1 }
    ));
}

#[test]
fn a_flag_drop_naming_an_arena_ball_does_nothing_on_the_live_host_api() {
    // npc 0.23.0: a flag report naming a ball does nothing, an arena ball
    // (ARENA_BALL + id) as well as a spawned one, so its carrier keeps it
    let ball = ARENA_BALL + 5;
    let mut engine = grab_engine(r#"on="ball_carry""#);
    engine.step([Trigger::BallCarry { pid: 1, ball }]);
    assert_eq!(engine.balls.get(&ball).map(|b| b.1), Some(Some(1)));
    engine.step([Trigger::FlagDrop { pid: 1, flag: ball }]);
    assert_eq!(engine.balls.get(&ball).map(|b| b.1), Some(Some(1)));
    // a ball drop of it does end the carry
    engine.step([Trigger::BallDrop { pid: 1, ball }]);
    assert_eq!(engine.balls.get(&ball).map(|b| b.1), Some(None));
}

/// The "grab" quest's engine, started: ball 0 and flag 1 spawned, `goal`
/// its one goal, player 1 at 500,500 with "home" the square 0–100.
fn grab_engine(goal: &str) -> Engine {
    let quest = format!(
        r#"format=1
id="grab"
name="Grab"
start={{on="kill"}}
[[stage]]
id="one"
on_enter=[{{do="spawn_ball",at=[60,60],ref="b"}},{{do="spawn_flag",at=[50,50],ref="f"}}]
goals=[{{id="g",{goal}}}]"#
    );
    let input = json!({"files":{
        "server/quests/grab.quest.toml": quest,
        "server/places.toml": "[rect]\nhome = { x = 0, y = 0, w = 100, h = 100 }\n"},
        "players":[],"script":[],"ticks":0});
    let mut engine = Engine::new(&input).unwrap();
    assert!(engine.add_player(1, &json!({"pid": 1})));
    engine.set_position(1, 500, 500);
    engine.step([kill_by(1)]);
    engine
}

#[test]
fn an_arena_flag_meets_the_flag_goals_without_a_flag_on_the_live_host_api() {
    // npc 0.25.0: always valid, whatever the quest spawned
    let flag = ARENA_FLAG + 1;
    let mut engine = grab_engine(r#"on="flag_pickup""#);
    assert!(completes(&mut engine, Trigger::FlagPickup { pid: 1, flag }));
    // a drop meets a flag_drop with at only inside it
    let mut engine = grab_engine(r#"on="flag_drop",at="home""#);
    engine.step([Trigger::FlagPickup { pid: 1, flag }]);
    assert!(!completes(&mut engine, Trigger::FlagDrop { pid: 1, flag }));
    engine.set_position(1, 40, 40);
    engine.step([Trigger::FlagPickup { pid: 1, flag }]);
    assert!(completes(&mut engine, Trigger::FlagDrop { pid: 1, flag }));
    // and the arena's ids end at 255
    let mut engine = grab_engine(r#"on="flag_pickup""#);
    assert!(!completes(
        &mut engine,
        Trigger::FlagPickup {
            pid: 1,
            flag: ARENA_FLAG + 256
        }
    ));
    assert!(completes(
        &mut engine,
        Trigger::FlagPickup {
            pid: 1,
            flag: ARENA_FLAG + 255
        }
    ));
}

#[test]
fn an_arena_flag_is_no_flag_ref_and_no_arena_ball_on_the_live_host_api() {
    // npc 0.25.0: @f is flag 1; arena flag 1 is not it
    let mut engine = grab_engine(r#"on="flag_pickup",flag="@f""#);
    assert!(!completes(
        &mut engine,
        Trigger::FlagPickup {
            pid: 1,
            flag: ARENA_FLAG + 1
        }
    ));
    assert!(completes(
        &mut engine,
        Trigger::FlagPickup { pid: 1, flag: 1 }
    ));
    // a ball report can't name an arena flag, and the arena ball of the same
    // id is a ball of its own: dropping the flag ends no carry of it
    let mut engine = grab_engine(r#"on="ball_carry""#);
    assert!(!completes(
        &mut engine,
        Trigger::BallCarry {
            pid: 1,
            ball: ARENA_FLAG + 3
        }
    ));
    engine.step([
        Trigger::BallCarry {
            pid: 1,
            ball: ARENA_BALL + 3,
        },
        Trigger::FlagPickup {
            pid: 1,
            flag: ARENA_FLAG + 3,
        },
        Trigger::FlagDrop {
            pid: 1,
            flag: ARENA_FLAG + 3,
        },
    ]);
    assert_eq!(
        engine.balls.get(&(ARENA_BALL + 3)).map(|b| b.1),
        Some(Some(1))
    );
    assert_eq!(engine.balls.get(&(ARENA_FLAG + 3)).map(|b| b.1), Some(None));
}

#[test]
fn an_arena_flag_carried_into_to_counts_until_its_carrier_loses_it() {
    // npc 0.25.0: its carrier counts as a spawned flag's does
    let flag = ARENA_FLAG + 2;
    for loss in [
        Trigger::FlagDrop { pid: 1, flag },
        Trigger::Death { pid: 1 },
        Trigger::ShipChange { pid: 1, ship: 2 },
        Trigger::FreqChange { pid: 1, freq: 1 },
    ] {
        let mut engine = grab_engine(r#"on="ball_carry",to="home""#);
        engine.step([Trigger::FlagPickup { pid: 1, flag }]);
        engine.step([loss.clone()]);
        engine.step([Trigger::Respawn { pid: 1 }]);
        engine.set_position(1, 40, 40);
        assert!(
            !completes(&mut engine, Trigger::Signal { name: "x".into() }),
            "after {loss:?}"
        );
        assert!(
            completes(&mut engine, Trigger::FlagPickup { pid: 1, flag }),
            "carried again after {loss:?}"
        );
    }
}

/// Steps `engine` up to `ticks` times with no trigger; whether a quest
/// completed on one of them.
fn completes_within(engine: &mut Engine, ticks: usize) -> bool {
    events(engine);
    (0..ticks).any(|_| {
        engine.step(Vec::<Trigger>::new());
        events(engine).iter().any(|e| e["ev"] == "complete")
    })
}

#[test]
fn a_flag_lost_ends_any_carry_of_the_flag_and_fires_nothing_on_the_live_host_api() {
    // npc 0.26.0: for an arena flag and a spawned one (flag 1)
    for flag in [ARENA_FLAG + 2, 1] {
        // it ends the carry, even when it names another player
        let mut engine = grab_engine(r#"on="ball_carry",to="home""#);
        engine.step([Trigger::FlagPickup { pid: 1, flag }]);
        engine.step([Trigger::FlagLost { pid: 2, flag }]);
        engine.set_position(1, 40, 40);
        assert!(!completes_within(&mut engine, 3), "flag {flag}");
        assert!(
            completes(&mut engine, Trigger::FlagPickup { pid: 1, flag }),
            "carried again: flag {flag}"
        );
        // and it is no drop, even inside the goal's area
        let mut engine = grab_engine(r#"on="flag_drop",at="home""#);
        engine.set_position(1, 40, 40);
        engine.step([Trigger::FlagPickup { pid: 1, flag }]);
        assert!(
            !completes(&mut engine, Trigger::FlagLost { pid: 1, flag }),
            "flag {flag}"
        );
        assert!(
            completes(&mut engine, Trigger::FlagDrop { pid: 1, flag }),
            "flag {flag}"
        );
    }
    // naming a ball's index, or the arena flag of an arena ball's id, it
    // ends no ball's carry (the carrier stays outside `to`, so the attempt
    // and its spawns go on)
    let mut engine = grab_engine(r#"on="ball_carry",to="home""#);
    engine.step([
        Trigger::BallCarry { pid: 1, ball: 0 },
        Trigger::BallCarry {
            pid: 1,
            ball: ARENA_BALL + 3,
        },
        Trigger::FlagLost { pid: 1, flag: 0 },
        Trigger::FlagLost {
            pid: 1,
            flag: ARENA_FLAG + 3,
        },
    ]);
    assert_eq!(engine.balls.get(&0).map(|b| b.1), Some(Some(1)));
    assert_eq!(
        engine.balls.get(&(ARENA_BALL + 3)).map(|b| b.1),
        Some(Some(1))
    );
}

#[test]
fn a_ball_lost_ends_any_carry_of_the_ball_and_fires_nothing_on_the_live_host_api() {
    // npc 0.27.0: for an arena ball and a spawned one (ball 0)
    for ball in [ARENA_BALL + 2, 0] {
        // it ends the carry, even when it names another player
        let mut engine = grab_engine(r#"on="ball_carry",to="home""#);
        engine.step([Trigger::BallCarry { pid: 1, ball }]);
        engine.step([Trigger::BallLost { pid: 2, ball }]);
        engine.set_position(1, 40, 40);
        assert!(!completes_within(&mut engine, 3), "ball {ball}");
        assert!(
            completes(&mut engine, Trigger::BallCarry { pid: 1, ball }),
            "carried again: ball {ball}"
        );
        // and it is no drop, even inside the goal's area, and no goal
        for goal in [r#"on="ball_drop",at="home""#, r#"on="ball_goal""#] {
            let mut engine = grab_engine(goal);
            engine.set_position(1, 40, 40);
            engine.step([Trigger::BallCarry { pid: 1, ball }]);
            assert!(
                !completes(&mut engine, Trigger::BallLost { pid: 1, ball }),
                "ball {ball}: {goal}"
            );
        }
    }
    // naming a flag's index, or the arena ball of an arena flag's id, it
    // ends no flag's carry
    let mut engine = grab_engine(r#"on="ball_carry",to="home""#);
    engine.step([
        Trigger::FlagPickup { pid: 1, flag: 1 },
        Trigger::FlagPickup {
            pid: 1,
            flag: ARENA_FLAG + 3,
        },
        Trigger::BallLost { pid: 1, ball: 1 },
        Trigger::BallLost {
            pid: 1,
            ball: ARENA_BALL + 3,
        },
    ]);
    assert_eq!(engine.balls.get(&1).map(|b| b.1), Some(Some(1)));
    assert_eq!(
        engine.balls.get(&(ARENA_FLAG + 3)).map(|b| b.1),
        Some(Some(1))
    );
}

#[test]
fn a_ship_change_to_the_spectator_ship_ends_a_carry() {
    // npc 0.27.0: going into spectator mode is a ship_change to 9
    let mut engine = grab_engine(r#"on="ball_carry",to="home""#);
    engine.step([Trigger::BallCarry { pid: 1, ball: 0 }]);
    engine.step([Trigger::ShipChange { pid: 1, ship: 9 }]);
    engine.set_position(1, 40, 40);
    assert!(!completes_within(&mut engine, 3));
    // and a run input's ship_change may give 9, but not 10
    let (input, want) = vector("ship-change-to-spectator-ship-atom");
    assert_eq!(run_quest_json(&input), want);
    let mut input = input;
    let at = list(&input["script"])
        .iter()
        .position(|e| e["ev"] == "ship_change")
        .unwrap();
    input["script"][at]["ship"] = 10.into();
    assert!(arena::run_quest_json(&input).get("error").is_some());
}

#[test]
fn an_arena_flag_counts_for_sustain_and_carried_until_its_carrier_leaves() {
    // npc 0.25.0: a sustain counts an arena flag's carrier inside `to`
    let flag = ARENA_FLAG + 4;
    let mut engine = grab_engine(r#"on="ball_carry",to="home",sustain=1"#);
    engine.set_position(1, 40, 40);
    engine.step([Trigger::FlagPickup { pid: 1, flag }]);
    assert!(completes_within(&mut engine, 300));
    // so does `carried`
    let mut engine = grab_engine(r#"on="enter",region="home",if="carried > 0""#);
    engine.step([Trigger::FlagPickup { pid: 1, flag }]);
    engine.set_position(1, 40, 40);
    assert!(completes_within(&mut engine, 2));
    let mut engine = grab_engine(r#"on="enter",region="home",if="carried > 0""#);
    engine.set_position(1, 40, 40);
    assert!(!completes_within(&mut engine, 2));
    // leaving the arena ends the carry
    let mut engine = grab_engine(r#"on="ball_carry",to="home""#);
    engine.step([Trigger::FlagPickup { pid: 1, flag }]);
    assert_eq!(engine.balls.get(&flag).map(|b| b.1), Some(Some(1)));
    engine.step([Trigger::LeaveArena { pid: 1 }]);
    assert_eq!(engine.balls.get(&flag).map(|b| b.1), Some(None));
}

#[test]
fn carried_counts_a_carrier_of_two_flags_once_on_the_live_host_api() {
    // npc 0.26.0: about 0.08 s of carrying two flags is about 0.08 s
    for (cond, met) in [("carried > 0.12", false), ("carried > 0.05", true)] {
        let mut engine = grab_engine(&format!(r#"on="enter",region="home",if="{cond}""#));
        engine.step([
            Trigger::FlagPickup {
                pid: 1,
                flag: ARENA_FLAG + 1,
            },
            Trigger::FlagPickup { pid: 1, flag: 1 },
        ]);
        for _ in 0..7 {
            engine.step(Vec::<Trigger>::new());
        }
        engine.set_position(1, 40, 40);
        assert_eq!(completes_within(&mut engine, 1), met, "{cond}");
    }
}

/// The accepted vector `id`'s input and expected result.
fn vector(id: &str) -> (J, J) {
    let (_, case) = quest_vectors()
        .into_iter()
        .find(|(i, _)| i == id)
        .unwrap_or_else(|| panic!("no vector {id}"));
    (case["input"].clone(), case["expect"]["ok"].clone())
}

#[test]
fn an_entry_reads_only_its_kinds_member_in_run_quest() {
    // npc 0.27.0: a stray `ball` on a flag entry is no ball, so arena ball
    // 2's carry survives the drop and the loss of arena flag 2
    for (id, entry) in [
        ("arena-flag-drop-keeps-arena-ball", 1),
        ("flag-lost-keeps-arena-ball", 1),
    ] {
        let (mut input, want) = vector(id);
        input["script"][entry]["ball"] = (ARENA_BALL as u64 + 2).into();
        assert_eq!(run_quest_json(&input), want, "{id}");
    }
    // and a pickup of arena flag 7 with a stray `ball` of an index no spawn
    // reported is still a pickup: its carrier counts for `carried`
    let (mut input, want) = vector("carried-arena-flag");
    input["script"][0]["ball"] = 0.into();
    assert_eq!(run_quest_json(&input), want);
    // and so for a spawned flag named by `flag` (npc 0.26.0's model read
    // its `ball` first): a stray ball 5 leaves flag-carry-to's pickup a
    // pickup, so its goal is met as without it
    let (mut input, want) = vector("flag-carry-to");
    assert!(events_of(&want).any(|e| e["ev"] == "goal"));
    input["script"][0]["ball"] = 5.into();
    assert_eq!(run_quest_json(&input), want);
    // the mirror: a stray `flag` on a ball entry is no flag; a lost spawned
    // ball 0 with a stray flag 1 still ends the ball's carry
    let (mut input, want) = vector("ball-lost-spawned-ends-carry");
    let lost = list(&input["script"])
        .iter()
        .position(|e| e["ev"] == "ball_lost")
        .unwrap();
    input["script"][lost]["flag"] = 1.into();
    assert_eq!(run_quest_json(&input), want);
}

fn events_of(result: &J) -> impl Iterator<Item = &J> {
    result["events"].as_array().into_iter().flatten()
}

#[test]
fn a_raw_arena_index_in_run_quest_names_nothing() {
    // only `arena_ball` and `arena_flag` name the arena's own: a raw index
    // there is one no spawn reported, as the spec reads it
    for (id, kind, own) in [
        ("carried-arena-ball", "arena_ball", ("ball", ARENA_BALL)),
        ("carried-arena-flag", "arena_flag", ("flag", ARENA_FLAG)),
    ] {
        let (mut input, want) = vector(id);
        assert!(
            want["events"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["ev"] == "goal")
        );
        let e = &mut input["script"][0];
        let n = e[kind].as_u64().unwrap();
        e.as_object_mut().unwrap().remove(kind);
        e[own.0] = (own.1 as u64 + n).into();
        let got = run_quest_json(&input);
        assert!(
            !got["events"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["ev"] == "goal"),
            "{id}: {got}"
        );
    }
}

#[test]
fn removing_an_index_splits_its_range() {
    let ranges = |r: &IndexRanges<i64>| r.0.iter().map(|(&a, &b)| (a, b)).collect::<Vec<_>>();
    let mut r = IndexRanges::<i64>::default();
    for k in 0..=9 {
        r.insert(k);
    }
    // from the middle: two ranges
    assert!(r.remove(5));
    assert_eq!(ranges(&r), vec![(0, 4), (6, 9)]);
    // from either end: the range shrinks
    assert!(r.remove(0) && r.remove(9));
    assert_eq!(ranges(&r), vec![(1, 4), (6, 8)]);
    // one not in it, between ranges or past them, changes nothing
    assert!(!r.remove(5) && !r.remove(12) && !r.remove(-1));
    assert_eq!(ranges(&r), vec![(1, 4), (6, 8)]);
    // a range of one goes
    r.insert(20);
    assert!(r.remove(20));
    assert_eq!(ranges(&r), vec![(1, 4), (6, 8)]);
    // and putting it back joins them again
    r.insert(5);
    assert_eq!(ranges(&r), vec![(1, 8)]);
    // at the type's ends, no overflow
    let mut r = IndexRanges::<i64>::default();
    for k in [i64::MIN, i64::MIN + 1, i64::MAX - 1, i64::MAX] {
        r.insert(k);
    }
    assert!(r.remove(i64::MIN) && r.remove(i64::MAX));
    assert_eq!(
        ranges(&r),
        vec![(i64::MIN + 1, i64::MIN + 1), (i64::MAX - 1, i64::MAX - 1)]
    );
}

#[test]
fn reviving_an_instance_not_dead_changes_nothing() {
    let mut insts = Instances::default();
    insts.living.insert(3, (Some((10, 20)), 400_000));
    insts.die(4);
    // number 3 is living: it keeps its position and health
    insts.revive(3);
    assert_eq!(insts.living.get(&3), Some(&(Some((10, 20)), 400_000)));
    // number 9 was never seen: it stays unknown
    insts.revive(9);
    assert!(!insts.living.contains_key(&9));
    // number 4, dead, comes back afresh and leaves the dead ranges
    insts.revive(4);
    assert_eq!(insts.living.get(&4), Some(&(None, crate::engine::PPM)));
    assert!(!insts.is_dead(4));
}

#[test]
fn spawned_flag_indices_are_kept_as_ranges() {
    let mut r = IndexRanges::<usize>::default();
    for k in [0, 1, 2, 5, 7, 6] {
        r.insert(k);
    }
    assert_eq!(
        r.0.iter().map(|(&a, &b)| (a, b)).collect::<Vec<_>>(),
        vec![(0, 2), (5, 7)]
    );
    r.insert(4);
    r.insert(3);
    assert_eq!(
        r.0.iter().map(|(&a, &b)| (a, b)).collect::<Vec<_>>(),
        vec![(0, 7)]
    );
    assert!(r.contains(0) && r.contains(7) && !r.contains(8));
    // a quest that spawns a flag at a time, many times over, keeps one range
    let quest = r#"format=1
id="many"
name="Many"
repeat="always"
start={on="kill"}
[[stage]]
id="one"
on_enter=[{do="spawn_flag",at=[50,50]}]
goals=[{id="g",on="signal",name="done"}]"#;
    let input = json!({"files":{"server/quests/many.quest.toml": quest},
        "players":[],"script":[],"ticks":0});
    let mut engine = Engine::new(&input).unwrap();
    assert!(engine.add_player(1, &json!({"pid": 1})));
    for _ in 0..200 {
        engine.step([kill_by(1)]);
        engine.step([Trigger::Signal {
            name: "done".into(),
        }]);
    }
    assert_eq!(engine.balls_made, 200);
    assert_eq!(engine.flags_made.0.len(), 1);
}

/// Two quests from two packs merged into one engine
/// ([`Engine::set_file_packs`]): each keys a bare faction and flag by its
/// own file's pack.
fn two_pack_input(goal_if: &str) -> J {
    let cond = if goal_if.is_empty() {
        String::new()
    } else {
        format!(",if=\"{goal_if}\"")
    };
    let quest = |id: &str, amount: i64| {
        format!(
            r#"format=1
id="{id}"
name="Dock run"
start={{on="attach"}}
[[stage]]
id="one"
goals=[{{id="g",on="hit_taken"{cond}}}]
[rewards]
on_complete=[{{do="standing",faction="dock",amount={amount}}},{{do="set_flag",flag="met_captain"}}]"#
        )
    };
    json!({
        "pack_id": "example.harbour",
        "files": {
            "server/quests/harbour-run.quest.toml": quest("harbour-run", 10),
            "server/quests/reef-run.quest.toml": quest("reef-run", 25),
        },
        "players": [{"pid": 1}],
    })
}

fn two_pack_engine(goal_if: &str, file_packs: bool) -> Engine {
    let mut engine = Engine::new(&two_pack_input(goal_if)).unwrap();
    if file_packs {
        engine
            .set_file_packs(Map::from([(
                "server/quests/reef-run.quest.toml".to_string(),
                "example.reef".to_string(),
            )]))
            .unwrap();
    }
    engine
}

fn flags_and_standing(engine: &Engine, pid: Pid) -> (Vec<String>, J) {
    let data = &engine.players[&pid].data;
    let mut flags: Vec<String> = list(&data["flags"]).iter().map(|f| s(f).into()).collect();
    flags.sort();
    (flags, data["standing"].clone())
}

#[test]
fn two_packs_quests_write_their_own_dock_standing_and_met_captain_flag() {
    let mut engine = two_pack_engine("", true);
    engine.step([Trigger::Attach { pid: 1 }, Trigger::HitTaken { pid: 1 }]);
    let (flags, standing) = flags_and_standing(&engine, 1);
    assert_eq!(flags, ["example.reef/met_captain", "met_captain"]);
    assert_eq!(
        standing,
        json!({"example.harbour/dock": 10, "example.reef/dock": 25})
    );
    let log: Vec<J> = engine
        .take_events()
        .into_iter()
        .map(Event::into_json)
        .collect();
    let flag_events: Vec<&J> = log
        .iter()
        .filter(|e| e["ev"] == "flag")
        .map(|e| &e["flag"])
        .collect();
    assert_eq!(
        flag_events,
        [&json!("met_captain"), &json!("example.reef/met_captain")]
    );
}

#[test]
fn another_pack_s_quest_grants_its_title_and_look_by_pack_on_the_live_host_api() {
    // npc 0.36.0: bare for the input's pack, <pack_id>:<id> for another's,
    // in the grant rows and the player's pools, and title: reads it so
    let quest = |id: &str, grants: &str, goal_if: &str| {
        format!(
            r#"format=1
id="{id}"
name="Dock run"
start={{on="attach"}}
[[stage]]
id="one"
on_enter=[{grants}]
goals=[{{id="g",on="hit_taken",if="{goal_if}"}}]"#
        )
    };
    let input = json!({
        "pack_id": "example.harbour",
        "files": {
            "server/rewards.toml": "titles = [\n  { id = \"deckhand\", text = \"Deckhand\" },\n  { id = \"captain\", text = \"Captain\" },\n]\nlooks = [\n  { id = \"needle\", name = \"Needle\", sheet = \"sheets/needle.png\", ships = [1] },\n]\n",
            "server/quests/harbour-run.quest.toml":
                quest("harbour-run", r#"{do="title",id="deckhand"}"#, "title:deckhand"),
            "server/quests/reef-run.quest.toml": quest(
                "reef-run",
                r#"{do="title",id="captain"},{do="look",id="needle"}"#,
                "title:captain"
            ),
        },
        "players": [{"pid": 1}],
    });
    let mut engine = Engine::new(&input).unwrap();
    engine
        .set_file_packs(Map::from([(
            "server/quests/reef-run.quest.toml".to_string(),
            "example.reef".to_string(),
        )]))
        .unwrap();
    engine.step([Trigger::Attach { pid: 1 }]);
    engine.step([Trigger::HitTaken { pid: 1 }]);
    let data = &engine.players[&1].data;
    assert_eq!(data["titles"], json!(["deckhand", "example.reef:captain"]));
    assert_eq!(data["looks"], json!(["example.reef:needle"]));
    let log: Vec<J> = engine
        .take_events()
        .into_iter()
        .map(Event::into_json)
        .collect();
    let grants: Vec<(&J, &J)> = log
        .iter()
        .filter(|e| e["ev"] == "grant")
        .map(|e| (&e["kind"], &e["item"]))
        .collect();
    assert_eq!(
        grants,
        [
            (&json!("title"), &json!("deckhand")),
            (&json!("title"), &json!("example.reef:captain")),
            (&json!("skin"), &json!("example.reef:needle")),
        ]
    );
    // each quest's title: condition reads its own pack's name, so both end
    let mut done: Vec<&str> = log
        .iter()
        .filter(|e| e["ev"] == "complete")
        .map(|e| s(&e["quest"]))
        .collect();
    done.sort_unstable();
    assert_eq!(done, ["harbour-run", "reef-run"]);
}

#[test]
fn without_file_packs_both_quests_are_the_input_pack_s() {
    let mut engine = two_pack_engine("", false);
    engine.step([Trigger::Attach { pid: 1 }, Trigger::HitTaken { pid: 1 }]);
    let (flags, standing) = flags_and_standing(&engine, 1);
    assert_eq!(flags, ["met_captain"]);
    assert_eq!(standing, json!({"example.harbour/dock": 35}));
}

#[test]
fn a_quest_reads_its_own_pack_s_flag_and_standing() {
    for (cond, data, done) in [
        // the harbour's flag and standing are not the reef's
        (
            "flag:met_captain",
            json!({"flags": ["met_captain"]}),
            ["harbour-run"].as_slice(),
        ),
        (
            "flag:met_captain",
            json!({"flags": ["example.reef/met_captain"]}),
            ["reef-run"].as_slice(),
        ),
        (
            "standing:dock >= 5",
            json!({"standing": {"example.harbour/dock": 5}}),
            ["harbour-run"].as_slice(),
        ),
        (
            "standing:dock >= 5",
            json!({"standing": {"example.reef/dock": 5}}),
            ["reef-run"].as_slice(),
        ),
        // another pack's standing, named in full
        (
            "standing:example.reef/dock >= 5",
            json!({"standing": {"example.reef/dock": 5}}),
            ["harbour-run", "reef-run"].as_slice(),
        ),
    ] {
        let mut engine = two_pack_engine(cond, true);
        let mut d = json!({"flags": [], "standing": {}});
        for (k, v) in data.as_object().unwrap() {
            d[k] = v.clone();
        }
        assert!(engine.set_player_data(1, &d), "{cond}");
        engine.step([Trigger::Attach { pid: 1 }]);
        engine.take_events();
        engine.step([Trigger::HitTaken { pid: 1 }]);
        let mut ended: Vec<String> = engine
            .take_events()
            .into_iter()
            .map(Event::into_json)
            .filter(|e| e["ev"] == "complete")
            .map(|e| s(&e["quest"]).to_string())
            .collect();
        ended.sort();
        assert_eq!(ended, done, "{cond} with {data}");
    }
}

#[test]
fn set_file_packs_refuses_a_value_that_is_not_a_pack_id() {
    let mut engine = two_pack_engine("", false);
    assert!(
        engine
            .set_file_packs(Map::from([(
                "server/quests/reef-run.quest.toml".to_string(),
                "Not A Pack".to_string(),
            )]))
            .is_err()
    );
    engine.step([Trigger::Attach { pid: 1 }, Trigger::HitTaken { pid: 1 }]);
    assert_eq!(flags_and_standing(&engine, 1).0, ["met_captain"]);
}

/// [`two_pack_engine`]'s two quests with `stage` as their one stage's body,
/// the reef's quest from the reef pack.
fn two_pack_stage(stage: &str) -> Engine {
    let quest = |id: &str| {
        format!(
            "format=1\nid=\"{id}\"\nname=\"Dock run\"\nstart={{on=\"attach\"}}\n[[stage]]\nid=\"one\"\n{stage}"
        )
    };
    let mut engine = Engine::new(&json!({
        "pack_id": "example.harbour",
        "files": {
            "server/quests/harbour-run.quest.toml": quest("harbour-run"),
            "server/quests/reef-run.quest.toml": quest("reef-run"),
        },
        "players": [{"pid": 1}],
    }))
    .unwrap();
    engine
        .set_file_packs(Map::from([(
            "server/quests/reef-run.quest.toml".to_string(),
            "example.reef".to_string(),
        )]))
        .unwrap();
    engine
}

#[test]
fn two_packs_quests_clear_and_unlock_their_own_flags() {
    let mut engine = two_pack_stage(
        r#"goals=[{id="g",on="hit_taken"}]
[rewards]
on_complete=[{do="clear_flag",flag="met_captain"},{do="unlock",flag="dock_gate"}]"#,
    );
    assert!(engine.set_player_data(
        1,
        &json!({"flags": ["met_captain", "example.reef/met_captain", "example.other/met_captain"]}),
    ));
    engine.step([Trigger::Attach { pid: 1 }, Trigger::HitTaken { pid: 1 }]);
    assert_eq!(
        flags_and_standing(&engine, 1).0,
        [
            "dock_gate",
            "example.other/met_captain",
            "example.reef/dock_gate"
        ]
    );
    let flag_events: Vec<J> = engine
        .take_events()
        .into_iter()
        .map(Event::into_json)
        .filter(|e| e["ev"] == "flag")
        .map(|e| json!([e["flag"], e["set"]]))
        .collect();
    assert_eq!(
        flag_events,
        [
            json!(["met_captain", false]),
            json!(["dock_gate", true]),
            json!(["example.reef/met_captain", false]),
            json!(["example.reef/dock_gate", true]),
        ]
    );
}

#[test]
fn an_npc_attitude_by_faction_names_the_quest_s_own_pack_s_faction() {
    let mut engine = two_pack_stage(
        r#"rules=[{on="hit_taken",do=[{do="npc_attitude",faction="dock",attitude="hostile"}]}]"#,
    );
    engine.step([Trigger::Attach { pid: 1 }, Trigger::HitTaken { pid: 1 }]);
    // the attempts in start order: the harbour's quest, then the reef's
    let factions: Vec<J> = engine
        .take_events()
        .into_iter()
        .map(Event::into_json)
        .filter(|e| e["ev"] == "action" && e["do"] == "npc_attitude")
        .map(|e| e["faction"].clone())
        .collect();
    assert_eq!(factions, [json!("dock"), json!("example.reef/dock")]);
}
