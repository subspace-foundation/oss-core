//! The checker on whole packs: names that must match their whole text, deep
//! conditions, and the pack format's limits.

use oss_npc::{CheckContext, PACK_MAX_FILES, check, parse_pack};

const PATH: &str = "server/npcs/drone.npc.toml";

/// A minimal valid NPC, with `top` added before `[stats]` and `extra` at the end.
fn npc(top: &str, extra: &str) -> String {
    format!(
        "format = 1\nid = \"drone\"\nname = \"Drone\"\nattitude = \"hostile\"\n{top}\n\
         [stats]\nhp = 1000\nship = 3\nspeed = 200\n\
         [behaviour]\ninitial = \"idle\"\nstates = [ {{ id = \"idle\", kind = \"idle\" }} ]\n{extra}"
    )
}

fn codes(files: &[(&str, String)]) -> Vec<(&'static str, Option<String>)> {
    let pack = parse_pack(files.iter().map(|(p, t)| (p.to_string(), t.clone())));
    check(&pack, &CheckContext::default())
        .into_iter()
        .map(|p| (p.code, p.field))
        .collect()
}

#[test]
fn the_minimal_npc_is_valid() {
    assert_eq!(codes(&[(PATH, npc("", ""))]), vec![]);
}

#[test]
fn a_trailing_newline_is_not_part_of_a_valid_name() {
    // TOML basic strings write the newline as \n
    let c = codes(&[(PATH, npc("faction = \"guild\\n\"", ""))]);
    assert_eq!(c, vec![("bad_id", Some("faction".to_string()))]);
    let c = codes(&[(PATH, npc("faction = \"guild\"", ""))]);
    assert_eq!(c, vec![]);
    // the NPC's own id, and a state id
    let text = npc("", "").replace("id = \"drone\"", "id = \"drone\\n\"");
    assert_eq!(codes(&[(PATH, text)])[0].0, "bad_id");
    let text = npc("", "").replace("id = \"idle\", kind", "id = \"idle\\n\", kind");
    assert_eq!(codes(&[(PATH, text)])[0].0, "bad_id");
}

#[test]
fn a_deeply_nested_condition_is_a_problem_not_a_crash() {
    let deep = format!("{}hp < 0.5{}", "(".repeat(10_000), ")".repeat(10_000));
    let skill = format!(
        "\n[[skill]]\nid = \"zap\"\nwhen = \"{deep}\"\nsteps = [ {{ at_ms = 0, do = \"emit\", pattern = \"aimed\", target = \"nearest\" }} ]\n"
    );
    let c = codes(&[(PATH, npc("", &skill))]);
    assert!(c.iter().any(|(code, _)| *code == "bad_condition"), "{c:?}");
    let nots = format!("{}hp < 0.5", "not ".repeat(20_000));
    let skill = skill.replace(&deep, &nots);
    let c = codes(&[(PATH, npc("", &skill))]);
    assert!(c.iter().any(|(code, _)| *code == "bad_condition"), "{c:?}");
}

#[test]
fn pack_limits() {
    let files = |n: usize, size: usize| {
        parse_pack((0..n).map(|k| (format!("server/scripts/f{k}.lua"), "-".repeat(size))))
    };
    assert!(files(PACK_MAX_FILES - 1, 10).within_limits().is_ok());
    let e = files(PACK_MAX_FILES, 10).within_limits().unwrap_err();
    assert_eq!(e.code, "too_many_files");
    assert_eq!(
        e.message,
        "The pack has 257 files; packs may have at most 256."
    );
    assert!(files(16, 1024 * 1024).within_limits().is_ok());
    let e = files(17, 1024 * 1024).within_limits().unwrap_err();
    assert_eq!(e.code, "too_large_unpacked");
}

#[test]
fn input_problems_come_in_the_spec_order_and_the_check_goes_on() {
    // npc 0.9.0: the settings' form, then any setting_clash, then regions,
    // files, reserved_ships, npc_emit_budget and banner_packs, then the files
    let inp = serde_json::json!({
        "files": { PATH: npc("", ""), "server/b.toml": 1, "server/a.toml": [] },
        "settings": [7, { "type": "int" }, { "key": "HpScale", "type": "number", "min": "0" },
                     { "key": "Difficulty", "type": "int" }],
        "regions": 5,
        "reserved_ships": [3, "2"],
        "npc_emit_budget": null,
        "banner_packs": { "z": "k", "a": ["k", 1] },
    });
    let out = oss_npc::check_npc_pack_json(&inp);
    let got: Vec<(String, String, String)> = out["problems"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            let s = |k: &str| p[k].as_str().unwrap_or("-").to_string();
            (s("code"), s("file"), s("where"))
        })
        .collect();
    let want = [
        ("wrong_type", "-", "settings[0]"),
        ("missing_field", "-", "settings[1].key"),
        ("wrong_type", "-", "settings[2].min"),
        ("setting_clash", "-", "settings"),
        ("wrong_type", "-", "regions"),
        ("wrong_type", "server/a.toml", "-"),
        ("wrong_type", "server/b.toml", "-"),
        ("wrong_type", "-", "reserved_ships[1]"),
        ("wrong_type", "-", "npc_emit_budget"),
        ("wrong_type", "-", "banner_packs.a[1]"),
        ("wrong_type", "-", "banner_packs.z"),
    ];
    let want: Vec<(String, String, String)> = want
        .iter()
        .map(|(a, b, c)| (a.to_string(), b.to_string(), c.to_string()))
        .collect();
    assert_eq!(got, want, "{out}");
    assert_eq!(out["valid"], false);
    // the file that is text was still checked, and its NPC summarised
    assert_eq!(out["npcs"][0]["id"], "drone", "{out}");
    let p = &out["problems"][5];
    assert_eq!(p["message"], "server/a.toml must be text.");
}

#[test]
fn a_well_formed_input_has_no_input_problems() {
    let inp = serde_json::json!({
        "files": { PATH: npc("", "") },
        "settings": [{ "key": "BossHp", "type": "int", "min": 1, "max": 9 }],
        "regions": ["home"],
        "reserved_ships": [3],
        "npc_emit_budget": 60,
        "banner_packs": null,
    });
    let out = oss_npc::check_npc_pack_json(&inp);
    assert_eq!(out["valid"], true, "{out}");
    assert_eq!(out["problems"], serde_json::json!([]), "{out}");
}

fn quest_action(action: &str, ctx: &CheckContext) -> Vec<oss_npc::Problem> {
    let quest = format!(
        r#"format = 1
id = "q"
name = "Test"
start = {{ on = "enter", region = "home" }}
[[stage]]
id = "one"
on_enter = [ {{ {action} }} ]
"#
    );
    let pack = parse_pack([
        ("server/quests/q.quest.toml".to_string(), quest),
        (
            "server/places.toml".to_string(),
            "[path]\nvault_door = [[9900, 1880], [10100, 1880]]".to_string(),
        ),
        (PATH.to_string(), npc("", "")),
    ]);
    check(&pack, ctx)
}

fn quest_goal(goal: &str) -> Vec<oss_npc::Problem> {
    let quest = format!(
        r#"format = 1
id = "q"
name = "Test"
start = {{ on = "enter", region = "home" }}
[[stage]]
id = "one"
goals = [ {{ {goal} }} ]
"#
    );
    let pack = parse_pack([
        ("server/quests/q.quest.toml".to_string(), quest),
        (
            "server/places.toml".to_string(),
            "[circle]\nhome = { x = 1000, y = 1000, r = 100 }\n".to_string(),
        ),
        (PATH.to_string(), npc("", "")),
    ]);
    check(&pack, &CheckContext::default())
}

#[test]
fn quest_action_numbers_are_decimal_text() {
    let problems = |action| quest_action(action, &CheckContext::default());
    for action in [
        "do='lvz', show='0'",
        "do='lvz', hide='32767'",
        "do='spawn_ball', at=[1,2], lvz='1'",
        "do='sound', id='1'",
        "do='sound', id='255'",
        "do='music', id='theme'",
    ] {
        assert!(problems(action).is_empty(), "{action}");
    }
    for action in [
        "do='lvz', show='00'",
        "do='lvz', hide='32768'",
        "do='spawn_ball', at=[1,2], lvz='-1'",
        "do='sound', id='+1'",
        "do='sound', id='０'",
        "do='sound', id='256'",
    ] {
        assert_eq!(problems(action)[0].code, "bad_number");
    }
    assert_eq!(problems("do='sound', id=1")[0].code, "wrong_type");
    assert_eq!(
        problems("do='sound', id='0'")[0].message,
        r#"stage[0].on_enter[0].id "0" must be a whole number from 1 to 255, written as text."#
    );
}

#[test]
fn bricks_require_a_path() {
    let mut ctx = CheckContext::default();
    for name in ["bricks", "clear_bricks"] {
        let action = format!("do='{name}', id='door'");
        ctx.regions = None;
        assert!(quest_action(&action, &ctx).is_empty());
        ctx.regions = Some(["home".to_string()].into());
        let valid = format!("do='{name}', id='vault_door'");
        assert!(quest_action(&valid, &ctx).is_empty());
        let p = quest_action(&action, &ctx);
        assert_eq!(
            (p[0].code, &p[0].severity),
            ("unknown_place", &oss_npc::Severity::Warning)
        );
        ctx.regions.as_mut().unwrap().insert("door".to_string());
        let p = quest_action(&action, &ctx);
        assert_eq!(
            (p[0].code, &p[0].severity),
            ("place_kind", &oss_npc::Severity::Error)
        );
    }
}

#[test]
fn party_size_ignores_leading_zeros() {
    let size = |n| {
        quest_action(
            &format!(
                "do='spawn_group', npc='drone', at=[1,2], size='party + {}{n}'",
                "0".repeat(10000)
            ),
            &CheckContext::default(),
        )
    };
    assert!(size(0).is_empty());
    assert!(size(16).is_empty());
    assert_eq!(size(17)[0].code, "bad_size");
}

#[test]
fn ball_drop_and_ball_goal_at_areas() {
    let goal_codes = |goal: &str| {
        quest_goal(goal)
            .into_iter()
            .map(|p| (p.code, p.field))
            .collect::<Vec<_>>()
    };
    // ball_drop is valid with and without an at area
    assert!(goal_codes(r#"id = "g", on = "ball_drop""#).is_empty());
    assert!(goal_codes(r#"id = "g", on = "ball_drop", at = "home""#).is_empty());
    // ball_goal takes an at area
    assert!(goal_codes(r#"id = "g", on = "ball_goal", at = "home""#).is_empty());
    // a bad at ref is refused with the usual code
    assert_eq!(
        goal_codes(r#"id = "g", on = "ball_drop", at = "@missing""#),
        vec![("unknown_ref", Some("stage[0].goals[0].at".to_string()))]
    );
    // the ball field is an at-ref bound by a spawn_ball action
    let quest = r#"format = 1
id = "q"
name = "Test"
start = { on = "enter", region = "home" }
[[stage]]
id = "one"
on_enter = [ { do = "spawn_ball", at = [1000, 1000], ref = "crate" } ]
goals = [ { id = "g", on = "ball_drop", ball = "@crate", at = "home" } ]
"#
    .to_string();
    let pack = parse_pack([
        ("server/quests/q.quest.toml".to_string(), quest),
        (
            "server/places.toml".to_string(),
            "[circle]\nhome = { x = 1000, y = 1000, r = 100 }\n".to_string(),
        ),
        (PATH.to_string(), npc("", "")),
    ]);
    assert!(check(&pack, &CheckContext::default()).is_empty());
}
