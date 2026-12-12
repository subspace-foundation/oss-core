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
