//! Two packs merged into one world (`WorldOptions::file_packs`): an NPC's
//! dialogue keys a bare faction and flag by the pack of the NPC's file, so
//! two packs that both have a `dock` faction keep two standings, and two
//! packs that both set `met_captain` keep two flags.

use std::collections::{BTreeMap, BTreeSet};

use oss_npc::engine::{Event, PlayerData, PlayerState, WorldOptions};
use oss_npc::{CheckContext, World, parse_pack};
use serde_json::Value;

const HARBOUR: &str = "example.harbour";
const REEF: &str = "example.reef";

/// A friendly NPC whose dialogue raises `dock`, sets `met_captain`, and
/// offers a third option only to a player with both.
fn npc(id: &str) -> String {
    format!(
        r#"format = 1
id = "{id}"
name = "Captain {id}"
level = 5
attitude = "friendly"
faction = "dock"
prominence = 1

[stats]
hp = 1000
ship = 3
invulnerable = true

[behaviour]
initial = "idle"
states = [ {{ id = "idle", kind = "hold" }} ]

[dialogue]
talk_range = 400
start = "root"

[[dialogue.node]]
id = "root"
text = "Ahoy."
options = [
  {{ text = "Help the dock.", do = "standing", arg = "dock", amount = 10 }},
  {{ text = "Pleased to meet you.", do = "set_flag", arg = "met_captain" }},
  {{ text = "The dock's own run.", go = "root", if = "flag:met_captain and standing:dock >= 10", else_text = "Not yet." }},
  {{ text = "Forget we met.", do = "clear_flag", arg = "met_captain" }},
]
"#
    )
}

/// `ann` from the harbour pack, `bea` from the reef pack, merged; the world's
/// own pack is the harbour's.
fn world(file_packs: bool) -> World {
    let pack = parse_pack([
        ("server/npcs/ann.npc.toml".to_string(), npc("ann")),
        ("server/npcs/bea.npc.toml".to_string(), npc("bea")),
    ]);
    let opts = WorldOptions {
        pack_id: HARBOUR.into(),
        file_packs: if file_packs {
            BTreeMap::from([
                ("server/npcs/ann.npc.toml".into(), HARBOUR.into()),
                ("server/npcs/bea.npc.toml".into(), REEF.into()),
            ])
        } else {
            BTreeMap::new()
        },
        reap: false,
        ..WorldOptions::default()
    };
    let mut w = World::new(&pack, &CheckContext::default(), opts).expect("world");
    assert_eq!(w.spawn("ann", (1000, 1000), BTreeMap::new()), Some(0));
    assert_eq!(w.spawn("bea", (1100, 1000), BTreeMap::new()), Some(1));
    w.set_player(
        1,
        PlayerState {
            name: "Pilot".into(),
            x: 1050,
            y: 1000,
            ship: 1,
            freq: 0,
            level: 10,
            alive: true,
            present: true,
        },
    );
    w.step(1);
    w
}

struct T {
    w: World,
    t: i64,
}

impl T {
    fn step(&mut self) -> Vec<Value> {
        self.t += 1;
        self.w.step(self.t);
        self.w.take_events().iter().map(Event::to_json).collect()
    }

    /// Opens NPC `npc`'s root node: whether its third option is enabled.
    fn gated(&mut self, npc: usize) -> bool {
        self.w.open_dialog(npc, 1);
        let log = self.step();
        let node = log
            .iter()
            .rfind(|e| e["ev"] == "dialog" && e["npc"] == npc as i64)
            .unwrap_or_else(|| panic!("no dialog: {log:?}"));
        let enabled = node["options"][2]["enabled"].as_bool().expect("enabled");
        self.w.close_dialog(npc, 1, None);
        self.step();
        enabled
    }

    /// Picks option `option` of NPC `npc`'s root node.
    fn pick(&mut self, npc: usize, option: i64) {
        self.w.open_dialog(npc, 1);
        self.step();
        self.w.pick(npc, 1, 0, option);
        let log = self.step();
        assert!(
            log.iter()
                .any(|e| e["ev"] == "action" && e["npc"] == npc as i64),
            "{log:?}"
        );
    }
}

fn data(flags: &[&str], standing: &[(&str, i64)]) -> PlayerData {
    PlayerData {
        flags: flags
            .iter()
            .map(|f| (*f).to_string())
            .collect::<BTreeSet<_>>(),
        standing: standing
            .iter()
            .map(|(k, v)| ((*k).to_string(), *v))
            .collect(),
        ..PlayerData::default()
    }
}

#[test]
fn each_pack_writes_its_own_dock_standing_and_met_captain_flag() {
    let mut t = T {
        w: world(true),
        t: 1,
    };
    t.step();
    assert!(!t.gated(0));
    assert!(!t.gated(1));
    // the harbour's captain: the harbour's standing and flag
    t.pick(0, 0);
    t.pick(0, 1);
    assert!(t.gated(0), "the harbour's dock and met_captain");
    assert!(!t.gated(1), "the reef keeps its own dock and met_captain");
    // the reef's captain writes the reef's
    t.pick(1, 0);
    assert!(!t.gated(1), "the reef's dock, but not its flag");
    t.pick(1, 1);
    assert!(t.gated(1));
    assert!(t.gated(0));
}

#[test]
fn the_host_gives_each_pack_s_standing_and_flags_under_its_key() {
    let mut t = T {
        w: world(true),
        t: 1,
    };
    // the reef's: a standing under its id, a flag as <pack_id>/<flag>
    t.w.set_player_data(
        1,
        data(&["example.reef/met_captain"], &[("example.reef/dock", 10)]),
    );
    t.step();
    assert!(!t.gated(0));
    assert!(t.gated(1));
    // the harbour's, the world's own pack: its flag bare
    t.w.set_player_data(1, data(&["met_captain"], &[("example.harbour/dock", 10)]));
    t.step();
    assert!(t.gated(0));
    assert!(!t.gated(1));
}

#[test]
fn another_pack_s_npc_clears_only_its_own_flag() {
    let mut t = T {
        w: world(true),
        t: 1,
    };
    t.w.set_player_data(
        1,
        data(
            &["met_captain", "example.reef/met_captain"],
            &[("example.harbour/dock", 10), ("example.reef/dock", 10)],
        ),
    );
    t.step();
    assert!(t.gated(0));
    assert!(t.gated(1));
    // the reef's captain clears the reef's met_captain, not the harbour's
    t.pick(1, 3);
    assert!(!t.gated(1));
    assert!(t.gated(0));
    // and the harbour's captain the harbour's
    t.pick(0, 3);
    assert!(!t.gated(0));
}

#[test]
fn without_file_packs_every_npc_is_the_world_s_pack() {
    let mut t = T {
        w: world(false),
        t: 1,
    };
    t.step();
    t.pick(0, 0);
    t.pick(0, 1);
    assert!(t.gated(0));
    assert!(t.gated(1), "one pack: one dock, one met_captain");
    t.w.set_player_data(1, data(&["met_captain"], &[("example.harbour/dock", 10)]));
    t.step();
    assert!(t.gated(1));
}

#[test]
fn a_file_pack_that_is_not_a_pack_id_is_refused() {
    let pack = parse_pack([("server/npcs/ann.npc.toml".to_string(), npc("ann"))]);
    let opts = WorldOptions {
        pack_id: HARBOUR.into(),
        file_packs: BTreeMap::from([("server/npcs/ann.npc.toml".into(), "Not A Pack".into())]),
        ..WorldOptions::default()
    };
    assert!(matches!(
        World::new(&pack, &CheckContext::default(), opts),
        Err(oss_npc::engine::WorldError::BadPackId)
    ));
}
