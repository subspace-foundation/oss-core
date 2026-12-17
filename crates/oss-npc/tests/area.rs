//! `World::area_tiles`: an NPC's area field as map tiles, resolved as the
//! engine resolves it, for a host to brick an encounter's locks.

use std::collections::BTreeMap;

use oss_npc::engine::{Region, WorldOptions};
use oss_npc::{CheckContext, Value, World, parse_pack};

const PLACES: &str = r#"
[circle]
pool = { x = 1000, y = 1000, r = 20 }
edge_pool = { x = 4, y = 40, r = 20 }

[rect]
gate = { x = 160, y = 320, w = 48, h = 16 }
corner = { x = 16300, y = 16300, w = 200, h = 200 }
sliver = { x = 0, y = 100, w = 8, h = 8 }
hall = { x = 0, y = 0, w = 32, h = 32 }

[polygon]
wedge = [[400, 400], [464, 400], [400, 464]]

[point]
beacon = [500, 500]
"#;

const WARDEN: &str = r#"format = 1
id = "warden"
name = "Warden"
attitude = "hostile"
[stats]
hp = 1000
ship = 3
[behaviour]
initial = "i"
states = [ { id = "i", kind = "idle" } ]
[encounter]
trigger = "command"
lock = ["$gate", "gate", { setting = "SideGate" }]
"#;

/// A world with one warden spawned with `$gate` = `gate_param`, the map
/// regions `hall` (which the pack's place of that name hides) and `vault`,
/// and the setting `SideGate` = `pool`.
fn world(gate_param: &str) -> World {
    let pack = parse_pack([
        ("server/places.toml".to_string(), PLACES.to_string()),
        (
            "server/npcs/warden.npc.toml".to_string(),
            WARDEN.to_string(),
        ),
    ]);
    let mut regions = BTreeMap::new();
    regions.insert(
        "vault".to_string(),
        Region::from_tile_rects(&[(10, 10, 3, 2), (10, 12, 1, 1)]).unwrap(),
    );
    regions.insert(
        "hall".to_string(),
        Region::from_tile_rects(&[(50, 50, 4, 4)]).unwrap(),
    );
    regions.insert(
        "dais".to_string(),
        Region::from_pixel_rect(800, 800, 40, 24).unwrap(),
    );
    let mut values = BTreeMap::new();
    values.insert("SideGate".to_string(), Value::Str("pool".to_string()));
    let opts = WorldOptions {
        regions,
        values,
        ..WorldOptions::default()
    };
    let mut w = World::new(&pack, &CheckContext::default(), opts).unwrap_or_else(|e| panic!("{e}"));
    let mut params = BTreeMap::new();
    params.insert("gate".to_string(), Value::Str(gate_param.to_string()));
    assert_eq!(w.spawn("warden", (2000, 2000), params), Some(0));
    w
}

fn name(s: &str) -> Value {
    Value::Str(s.to_string())
}

/// Every tile of `rects`, row by row.
fn tiles(rects: &[(i64, i64, i64, i64)]) -> Vec<(i64, i64)> {
    let mut out: Vec<(i64, i64)> = rects
        .iter()
        .flat_map(|&(x, y, w, h)| (y..y + h).flat_map(move |ty| (x..x + w).map(move |tx| (tx, ty))))
        .collect();
    out.sort_by_key(|&(x, y)| (y, x));
    out
}

#[test]
fn a_rect_covers_the_tiles_whose_centres_are_inside() {
    let w = world("gate");
    // 160..208 × 320..336: tiles 10, 11, 12 of row 20
    assert_eq!(w.area_tiles(0, &name("gate")), Some(vec![(10, 20, 3, 1)]));
}

#[test]
fn a_circle_is_one_run_per_row() {
    let w = world("gate");
    // centre (1000, 1000), radius 20: tile centres (8 + 16k) within 20
    let got = w.area_tiles(0, &name("pool")).unwrap();
    let want: Vec<(i64, i64)> = (0..1024_i64)
        .flat_map(|ty| (0..1024_i64).map(move |tx| (tx, ty)))
        .filter(|&(tx, ty)| {
            let (cx, cy) = (tx * 16 + 8, ty * 16 + 8);
            (cx - 1000).pow(2) + (cy - 1000).pow(2) <= 400
        })
        .collect();
    assert_eq!(tiles(&got), want);
    // tile centres 16 px from the centre are in, 22.6 px are out: a plus
    assert_eq!(got, vec![(62, 61, 1, 1), (61, 62, 3, 1), (62, 63, 1, 1)]);
    // rows in order, each one rectangle of height 1
    assert!(got.windows(2).all(|p| p[0].1 < p[1].1));
}

#[test]
fn a_polygon_keeps_only_the_tiles_inside() {
    let w = world("gate");
    // the right triangle (400, 400), (464, 400), (400, 464): tile centres
    // 408, 424, 440, 456; a centre on the long side (x + y = 864) is out,
    // by the engine's even-odd test, so each row is one tile shorter
    assert_eq!(
        w.area_tiles(0, &name("wedge")),
        Some(vec![(25, 25, 3, 1), (25, 26, 2, 1), (25, 27, 1, 1)])
    );
}

#[test]
fn a_tile_region_gives_its_own_tiles() {
    let w = world("gate");
    assert_eq!(
        w.area_tiles(0, &name("vault")),
        Some(vec![(10, 10, 3, 2), (10, 12, 1, 1)])
    );
}

#[test]
fn a_place_of_the_pack_hides_a_region_of_the_same_name() {
    let w = world("gate");
    // the pack's rect hall (0..32 square), not the region at tiles 50..54
    assert_eq!(
        w.area_tiles(0, &name("hall")),
        Some(vec![(0, 0, 2, 1), (0, 1, 2, 1)])
    );
}

#[test]
fn a_spawn_parameter_and_a_setting_resolve_as_the_engine_does() {
    let w = world("vault");
    assert_eq!(
        w.area_tiles(0, &name("$gate")),
        w.area_tiles(0, &name("vault"))
    );
    let mut setting = BTreeMap::new();
    setting.insert("setting".to_string(), name("sidegate"));
    assert_eq!(
        w.area_tiles(0, &Value::Dict(setting)),
        w.area_tiles(0, &name("pool"))
    );
    // the encounter's own lock list, entry by entry
    let w = world("gate");
    let lock = [
        name("$gate"),
        name("gate"),
        Value::Dict(BTreeMap::from([("setting".to_string(), name("SideGate"))])),
    ];
    let got: Vec<_> = lock.iter().map(|a| w.area_tiles(0, a)).collect();
    assert!(got.iter().all(Option::is_some), "{got:?}");
    assert_eq!(got[0], got[1]);
}

#[test]
fn an_area_reaching_off_the_map_is_clipped() {
    let w = world("gate");
    // 16300..16500 square: the tiles whose centre is inside run 1019..1030
    // (the centre of 1018 is 16296, outside), but the map ends at tile 1023
    let got = w.area_tiles(0, &name("corner")).unwrap();
    assert_eq!(got.first(), Some(&(1019, 1019, 5, 1)));
    assert_eq!(got.len(), 5);
    assert!(got.iter().all(|&(x, y, wd, _)| x + wd <= 1024 && y < 1024));
    // a circle over the left edge keeps the tiles at x ≥ 0
    let got = w.area_tiles(0, &name("edge_pool")).unwrap();
    assert!(!got.is_empty());
    assert!(got.iter().all(|&(x, ..)| x == 0));
}

#[test]
fn what_is_not_an_area_gives_none() {
    let w = world("beacon");
    for v in [
        name("beacon"),  // a point
        name("$gate"),   // a parameter naming a point
        name("nowhere"), // no such place or region
        name("$unset"),  // no such parameter
        Value::Int(5),
        Value::Null,
        Value::List(vec![Value::Int(1), Value::Int(2)]),
        Value::Dict(BTreeMap::from([("setting".to_string(), name("NoSuch"))])),
    ] {
        assert_eq!(w.area_tiles(0, &v), None, "{v:?}");
    }
}

#[test]
fn an_npc_the_world_does_not_hold_gives_none() {
    let w = world("gate");
    assert_eq!(w.area_tiles(1, &name("gate")), None);
    assert_eq!(w.area_tiles(usize::MAX, &name("gate")), None);
}

#[test]
fn an_area_that_covers_no_tile_centre_gives_no_rectangles() {
    // 0..8 wide: tile 0's centre is at 8
    let w = world("gate");
    assert_eq!(w.area_tiles(0, &name("sliver")), Some(vec![]));
}

#[test]
fn a_region_in_pixels_gives_the_tiles_whose_centre_is_inside() {
    // 800..840 by 800..824: centres 808, 824 across (840 is outside) and
    // 808 down (824 is outside)
    let w = world("gate");
    assert_eq!(w.area_tiles(0, &name("dais")), Some(vec![(50, 50, 2, 1)]));
}
