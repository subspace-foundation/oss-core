//! The host calls behind a quest's `npc_state`, `npc_path` and
//! `npc_attitude` actions (`World::set_state`, `set_path` and
//! `set_attitude`), each checked by stepping a world built from a pack and
//! seeing what its NPCs then do.

use std::collections::BTreeMap;

use oss_npc::engine::{
    Attitude, AttitudeOf, AttitudeTo, Event, KillMode, NpcCallError, PlayerState, WorldOptions,
};
use oss_npc::{CheckContext, World, parse_pack};
use serde_json::Value;

const PLACES: &str = r#"[path]
route = [[1000, 1000], [1400, 1000], [1400, 1400]]
away = [[1200, 1000], [1600, 1200], [1600, 1600]]

[circle]
yard = { x = 3000, y = 3000, r = 100 }
"#;

/// An NPC with a `hold` state and a `walk` state that patrols `route` once.
fn npc(id: &str, attitude: &str, faction: &str) -> String {
    format!(
        r#"format = 1
id = "{id}"
name = "{id}"
level = 5
attitude = "{attitude}"
faction = "{faction}"
prominence = 1

[stats]
hp = 1000
ship = 1
speed = 600

[behaviour]
initial = "hold"
aggro_radius = 300
states = [
  {{ id = "hold", kind = "hold" }},
  {{ id = "walk", kind = "patrol", path = "route", speed = 600, loop = "once" }},
]
"#
    )
}

/// A neutral NPC that talks to a player within 400 pixels.
fn clerk() -> String {
    npc("clerk", "neutral", "reef")
        + r#"
[dialogue]
talk_range = 400
start = "root"

[[dialogue.node]]
id = "root"
text = "Next, please."
options = [{ text = "Again.", go = "root" }]
"#
}

/// A hostile NPC whose phase flies a square path, and whose one skill,
/// 3 s after it starts, moves it to (1200, 1200) in the square's middle.
fn pacer() -> String {
    npc("pacer", "hostile", "dock")
        + r#"
[[skill]]
id = "cut"
cooldown_ms = 600000
steps = [{ at_ms = 3000, do = "move", kind = "to", to = [1200, 1200], speed = 600 }]

[[phase]]
id = "pace"
move = { kind = "path", path = [[1000, 1000], [1400, 1000], [1400, 1400], [1000, 1400]], speed = 600 }
skills = ["cut"]
"#
}

fn world_with(file_packs: BTreeMap<String, String>) -> World {
    let pack = parse_pack([
        ("server/places.toml".to_string(), PLACES.to_string()),
        (
            "server/npcs/warden.npc.toml".to_string(),
            npc("warden", "hostile", "dock"),
        ),
        (
            "server/npcs/keeper.npc.toml".to_string(),
            npc("keeper", "neutral", "reef"),
        ),
        (
            "server/npcs/porter.npc.toml".to_string(),
            npc("porter", "hostile", "dock"),
        ),
        ("server/npcs/clerk.npc.toml".to_string(), clerk()),
        ("server/npcs/pacer.npc.toml".to_string(), pacer()),
    ]);
    let opts = WorldOptions {
        pack_id: "example.harbour".into(),
        file_packs,
        reap: false,
        ..WorldOptions::default()
    };
    World::new(&pack, &CheckContext::default(), opts).expect("world")
}

fn world() -> World {
    world_with(BTreeMap::new())
}

fn player(w: &mut World, pid: i64, freq: i64, x: i64, y: i64) {
    w.set_player(
        pid,
        PlayerState {
            name: format!("Pilot{pid}"),
            x,
            y,
            ship: 1,
            freq,
            level: 10,
            alive: true,
            present: true,
        },
    );
}

struct T {
    w: World,
    t: i64,
}

impl T {
    fn new(w: World) -> T {
        T { w, t: 0 }
    }

    /// Steps `n` ticks: their events.
    fn step(&mut self, n: i64) -> Vec<Value> {
        let mut log = Vec::new();
        for _ in 0..n {
            self.t += 1;
            self.w.step(self.t);
            log.extend(self.w.take_events().iter().map(Event::to_json));
        }
        log
    }

    /// NPC `npc`'s position in pixels.
    fn at(&self, npc: usize) -> (i64, i64) {
        let m = self.w.motion(npc).expect("npc");
        (m.x / 1000, m.y / 1000)
    }

    /// The damage a hit of 100 from `pid` does to NPC `npc`.
    fn hit(&mut self, npc: usize, pid: i64) -> i64 {
        self.w.hit(npc, pid, None, "bullet", 100);
        let log = self.step(1);
        log.iter()
            .find(|e| e["ev"] == "hit" && e["npc"] == npc as i64 && e["pid"] == pid)
            .unwrap_or_else(|| panic!("no hit: {log:?}"))["amount"]
            .as_i64()
            .expect("amount")
    }
}

fn near(a: (i64, i64), b: (i64, i64)) -> bool {
    (a.0 - b.0).abs() <= 24 && (a.1 - b.1).abs() <= 24
}

#[test]
fn set_state_enters_the_state_and_the_npc_then_moves_as_it_says() {
    let mut t = T::new(world());
    assert_eq!(t.w.spawn("warden", (1000, 1000), BTreeMap::new()), Some(0));
    t.step(50);
    assert!(near(t.at(0), (1000, 1000)), "holding");
    t.w.set_state(0, "walk").expect("walk");
    let log = t.step(1);
    let st: Vec<&Value> = log.iter().filter(|e| e["ev"] == "state").collect();
    assert_eq!(st.len(), 1, "{log:?}");
    assert_eq!(
        (&st[0]["from"], &st[0]["to"], &st[0]["why"]),
        (&"hold".into(), &"walk".into(), &"host".into())
    );
    t.step(1500);
    assert!(
        near(t.at(0), (1400, 1400)),
        "walked the route: {:?}",
        t.at(0)
    );
}

#[test]
fn set_state_refuses_an_unknown_state_or_npc_and_changes_nothing() {
    let mut t = T::new(world());
    t.w.spawn("warden", (1000, 1000), BTreeMap::new());
    t.step(1);
    assert_eq!(t.w.set_state(0, "dance"), Err(NpcCallError::UnknownState));
    assert_eq!(t.w.set_state(7, "walk"), Err(NpcCallError::UnknownNpc));
    let log = t.step(200);
    assert!(log.iter().all(|e| e["ev"] != "state"), "{log:?}");
    assert!(near(t.at(0), (1000, 1000)));
    t.w.kill(0, None, KillMode::NoRewards);
    t.step(1);
    assert_eq!(t.w.set_state(0, "walk"), Err(NpcCallError::UnknownNpc));
}

#[test]
fn set_path_flies_the_path_once_and_then_the_state_s_movement() {
    let mut t = T::new(world());
    t.w.spawn("warden", (1000, 1000), BTreeMap::new());
    t.step(1);
    t.w.set_path(0, "route").expect("route");
    let mut seen_corner = false;
    for _ in 0..300 {
        t.step(5);
        seen_corner |= near(t.at(0), (1400, 1000));
    }
    assert!(seen_corner, "went by the route's second point");
    assert!(
        near(t.at(0), (1400, 1400)),
        "at the route's end: {:?}",
        t.at(0)
    );
    // then it holds there: the path is not flown again
    t.step(300);
    assert!(near(t.at(0), (1400, 1400)), "{:?}", t.at(0));
}

#[test]
fn set_path_refuses_an_unknown_path_or_npc() {
    let mut t = T::new(world());
    t.w.spawn("warden", (1000, 1000), BTreeMap::new());
    t.step(1);
    assert_eq!(t.w.set_path(0, "nowhere"), Err(NpcCallError::UnknownPath));
    // a place that is not a path
    assert_eq!(t.w.set_path(0, "yard"), Err(NpcCallError::UnknownPath));
    assert_eq!(t.w.set_path(3, "route"), Err(NpcCallError::UnknownNpc));
    t.step(300);
    assert!(near(t.at(0), (1000, 1000)));
}

#[test]
fn a_friendly_attitude_toward_one_player_blocks_only_their_hits_until_it_runs_out() {
    let mut t = T::new(world());
    t.w.spawn("keeper", (1000, 1000), BTreeMap::new());
    player(&mut t.w, 1, 0, 5000, 5000);
    player(&mut t.w, 2, 0, 5000, 5100);
    t.step(1);
    assert!(t.hit(0, 1) > 0, "neutral: hits land");
    t.w.set_attitude(
        AttitudeOf::Npc(0),
        Attitude::Friendly,
        AttitudeTo::Player(1),
        Some(100),
    )
    .expect("friendly");
    t.step(1);
    assert_eq!(t.hit(0, 1), 0, "friendly toward 1");
    assert!(t.hit(0, 2) > 0, "not toward 2");
    t.step(100);
    assert!(t.hit(0, 1) > 0, "run out");
}

#[test]
fn a_hostile_attitude_toward_a_team_aggroes_only_that_team() {
    let mut t = T::new(world());
    t.w.spawn("keeper", (1000, 1000), BTreeMap::new());
    player(&mut t.w, 1, 0, 1100, 1000);
    player(&mut t.w, 2, 1, 1000, 1150);
    let log = t.step(50);
    assert!(log.iter().all(|e| e["ev"] != "aggro"), "neutral: no aggro");
    t.w.set_attitude(
        AttitudeOf::Npc(0),
        Attitude::Hostile,
        AttitudeTo::Team(1),
        None,
    )
    .expect("hostile");
    let log = t.step(20);
    let aggro: Vec<&Value> = log.iter().filter(|e| e["ev"] == "aggro").collect();
    assert_eq!(aggro.len(), 1, "{log:?}");
    assert_eq!(aggro[0]["pid"], 2);
}

#[test]
fn a_friendly_attitude_toward_everyone_stops_aggro_and_forgets_threat() {
    let mut t = T::new(world());
    t.w.spawn("warden", (1000, 1000), BTreeMap::new());
    player(&mut t.w, 1, 0, 1100, 1000);
    let log = t.step(20);
    assert!(
        log.iter().any(|e| e["ev"] == "aggro" && e["pid"] == 1),
        "hostile: aggro"
    );
    t.w.set_attitude(
        AttitudeOf::Npc(0),
        Attitude::Friendly,
        AttitudeTo::Everyone,
        None,
    )
    .expect("friendly");
    let log = t.step(200);
    assert!(
        log.iter()
            .any(|e| e["ev"] == "target" && e["npc"] == 0 && e["pid"].is_null()),
        "threat forgotten: {log:?}"
    );
    assert!(log.iter().all(|e| e["ev"] != "aggro"), "{log:?}");
    assert_eq!(t.hit(0, 1), 0);
}

#[test]
fn a_faction_s_attitude_turns_every_living_npc_of_it_and_no_other() {
    let mut t = T::new(world());
    t.w.spawn("warden", (1000, 1000), BTreeMap::new());
    t.w.spawn("keeper", (2000, 2000), BTreeMap::new());
    t.w.spawn("porter", (3000, 1000), BTreeMap::new());
    player(&mut t.w, 1, 0, 5000, 5000);
    t.step(1);
    t.w.set_attitude(
        AttitudeOf::Faction("dock".into()),
        Attitude::Friendly,
        AttitudeTo::Everyone,
        None,
    )
    .expect("dock");
    t.step(1);
    assert_eq!(t.hit(0, 1), 0, "warden is dock");
    assert_eq!(t.hit(2, 1), 0, "porter is dock");
    assert!(t.hit(1, 1) > 0, "keeper is reef");
    // an NPC spawned later keeps its file's attitude
    t.w.spawn("porter", (3000, 2000), BTreeMap::new());
    t.step(1);
    assert!(t.hit(3, 1) > 0);
}

#[test]
fn a_keyed_faction_names_one_pack_s_npcs() {
    // warden is the harbour's (the world's own pack), porter the reef's
    let mut t = T::new(world_with(BTreeMap::from([(
        "server/npcs/porter.npc.toml".to_string(),
        "example.reef".to_string(),
    )])));
    t.w.spawn("warden", (1000, 1000), BTreeMap::new());
    t.w.spawn("porter", (3000, 1000), BTreeMap::new());
    player(&mut t.w, 1, 0, 5000, 5000);
    t.step(1);
    // as a quest of the reef pack's emits it
    t.w.set_attitude(
        AttitudeOf::Faction("example.reef/dock".into()),
        Attitude::Friendly,
        AttitudeTo::Everyone,
        None,
    )
    .expect("reef dock");
    t.step(1);
    assert!(t.hit(0, 1) > 0, "the harbour's dock is not the reef's");
    assert_eq!(t.hit(1, 1), 0);
    // bare: the world's own pack's
    t.w.set_attitude(
        AttitudeOf::Faction("dock".into()),
        Attitude::Friendly,
        AttitudeTo::Everyone,
        None,
    )
    .expect("dock");
    t.step(1);
    assert_eq!(t.hit(0, 1), 0);
}

#[test]
fn set_attitude_refuses_an_unknown_npc_or_a_duration_below_a_tick() {
    let mut t = T::new(world());
    t.w.spawn("keeper", (1000, 1000), BTreeMap::new());
    player(&mut t.w, 1, 0, 5000, 5000);
    t.step(1);
    assert_eq!(
        t.w.set_attitude(
            AttitudeOf::Npc(4),
            Attitude::Friendly,
            AttitudeTo::Everyone,
            None
        ),
        Err(NpcCallError::UnknownNpc)
    );
    assert_eq!(
        t.w.set_attitude(
            AttitudeOf::Npc(0),
            Attitude::Friendly,
            AttitudeTo::Everyone,
            Some(0)
        ),
        Err(NpcCallError::BadDuration)
    );
    t.step(1);
    assert!(t.hit(0, 1) > 0, "nothing changed");
}

#[test]
fn a_reset_ends_the_host_s_path_and_attitudes() {
    let mut t = T::new(world());
    t.w.spawn("keeper", (1000, 1000), BTreeMap::new());
    player(&mut t.w, 1, 0, 5000, 5000);
    t.step(1);
    t.w.set_attitude(
        AttitudeOf::Npc(0),
        Attitude::Friendly,
        AttitudeTo::Everyone,
        None,
    )
    .expect("friendly");
    t.w.set_path(0, "route").expect("route");
    t.step(30);
    assert_eq!(t.hit(0, 1), 0);
    t.w.reset(0);
    t.step(300);
    assert!(
        near(t.at(0), (1000, 1000)),
        "home, not on the route: {:?}",
        t.at(0)
    );
    assert!(t.hit(0, 1) > 0, "its file's attitude again");
}

#[test]
fn set_state_to_the_state_it_is_in_is_no_change_and_no_event() {
    let mut t = T::new(world());
    t.w.spawn("warden", (1000, 1000), BTreeMap::new());
    t.step(1);
    t.w.set_state(0, "walk").expect("walk");
    t.step(150);
    let from_start = |a: (i64, i64)| (a.0 - 1000).abs() + (a.1 - 1000).abs();
    let before = from_start(t.at(0));
    assert!(before > 40, "under way: {:?}", t.at(0));
    t.w.set_state(0, "walk").expect("walk again");
    let log = t.step(20);
    assert!(log.iter().all(|e| e["ev"] != "state"), "{log:?}");
    assert!(
        from_start(t.at(0)) > before,
        "kept going, not back to the route's start: {:?}",
        t.at(0)
    );
}

#[test]
fn the_longest_duration_saturates_and_the_attitude_holds() {
    let mut t = T::new(world());
    t.w.spawn("keeper", (1000, 1000), BTreeMap::new());
    player(&mut t.w, 1, 0, 5000, 5000);
    t.step(5);
    t.w.set_attitude(
        AttitudeOf::Npc(0),
        Attitude::Friendly,
        AttitudeTo::Player(1),
        Some(i64::MAX),
    )
    .expect("friendly");
    t.step(1);
    assert_eq!(t.hit(0, 1), 0);
    t.step(100);
    assert_eq!(t.hit(0, 1), 0);
}

#[test]
fn an_older_longer_attitude_counts_again_when_a_shorter_one_runs_out() {
    let mut t = T::new(world());
    t.w.spawn("keeper", (1000, 1000), BTreeMap::new());
    player(&mut t.w, 1, 0, 5000, 5000);
    t.step(1);
    t.w.set_attitude(
        AttitudeOf::Npc(0),
        Attitude::Friendly,
        AttitudeTo::Player(1),
        None,
    )
    .expect("friendly");
    t.w.set_attitude(
        AttitudeOf::Npc(0),
        Attitude::Neutral,
        AttitudeTo::Player(1),
        Some(50),
    )
    .expect("neutral");
    t.step(1);
    assert!(t.hit(0, 1) > 0, "neutral for now");
    t.step(60);
    assert_eq!(t.hit(0, 1), 0, "friendly again");
}

#[test]
fn a_hostile_attitude_refuses_to_talk_and_a_friendly_one_talks_again() {
    let mut t = T::new(world());
    t.w.spawn("clerk", (1000, 1000), BTreeMap::new());
    // within talk range (400) but out of aggro range (300): no threat
    player(&mut t.w, 1, 0, 1350, 1000);
    t.step(1);
    let talks = |t: &mut T| {
        t.w.open_dialog(0, 1);
        let opened = t
            .step(1)
            .iter()
            .any(|e| e["ev"] == "dialog" && e["npc"] == 0);
        t.w.close_dialog(0, 1, None);
        t.step(1);
        opened
    };
    assert!(talks(&mut t), "neutral: talks");
    t.w.set_attitude(
        AttitudeOf::Npc(0),
        Attitude::Hostile,
        AttitudeTo::Player(1),
        None,
    )
    .expect("hostile");
    t.step(1);
    assert!(!talks(&mut t), "hostile toward 1: no dialogue");
    t.w.set_attitude(
        AttitudeOf::Npc(0),
        Attitude::Friendly,
        AttitudeTo::Player(1),
        None,
    )
    .expect("friendly");
    t.step(1);
    assert!(talks(&mut t), "friendly toward 1: talks again");
}

#[test]
fn a_phase_path_resumes_at_its_waypoint_after_a_skill_s_move() {
    let mut t = T::new(world());
    t.w.spawn("pacer", (1000, 1000), BTreeMap::new());
    player(&mut t.w, 1, 0, 1000, 1200);
    // engaged: the phase's path, then the skill's move 3 s after the skill
    let mut skill_at = None;
    let mut track = Vec::new();
    for _ in 0..3000 {
        let log = t.step(1);
        if skill_at.is_none() && log.iter().any(|e| e["ev"] == "skill") {
            skill_at = Some(t.t);
        }
        track.push((t.t, t.at(0)));
    }
    let skill_at = skill_at.expect("the skill started");
    // where it was when the move cut in: past the path's first point
    let cut = track
        .iter()
        .find(|(tt, _)| *tt >= skill_at + 300)
        .map(|(_, a)| *a)
        .expect("cut");
    assert!(cut.0 > 1050, "under way along the path: {cut:?}");
    // the move ends at (1200, 1200); from there it flies on to x = 1400
    // (the waypoint it was flying to), not back to the path's start
    let at_mid = track
        .iter()
        .position(|(tt, a)| *tt > skill_at + 300 && near(*a, (1200, 1200)))
        .expect("reached the move's end");
    let after = track[(at_mid + 200).min(track.len() - 1)].1;
    assert!(after.0 > 1220, "resumed toward its waypoint: {after:?}");
}

#[test]
fn a_host_path_cut_off_and_set_again_starts_from_its_own_first_point() {
    let mut t = T::new(world());
    t.w.spawn("warden", (1000, 1000), BTreeMap::new());
    t.step(1);
    t.w.set_path(0, "route").expect("route");
    // past the route's second point, then cut off by a reset
    let mut passed = false;
    for _ in 0..400 {
        t.step(5);
        passed |= near(t.at(0), (1400, 1000));
        if passed && t.at(0).1 > 1100 {
            break;
        }
    }
    assert!(
        passed && t.at(0).1 > 1100,
        "on the route's last leg: {:?}",
        t.at(0)
    );
    t.w.reset(0);
    t.step(1);
    t.w.set_path(0, "away").expect("away");
    let mut first = false;
    for _ in 0..400 {
        t.step(5);
        first |= near(t.at(0), (1200, 1000));
    }
    assert!(first, "went by away's first point");
    assert!(near(t.at(0), (1600, 1600)), "at away's end: {:?}", t.at(0));
}
