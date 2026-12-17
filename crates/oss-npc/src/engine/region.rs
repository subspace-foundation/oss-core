//! Map regions: sets of 16-pixel tiles.

use std::collections::BTreeMap;

use crate::value::Value;

/// The size of a map tile, in pixels.
pub const TILE_PX: i64 = 16;
/// The most tile rectangles a region given as rectangles may have.
pub const MAX_REGION_RECTS: usize = 1024;
/// The map's size in tiles, each way.
pub const MAP_TILES: i64 = 1024;

/// A region of the arena's map: a set of 16-pixel tiles. A point is inside
/// when the tile under it, `(x ÷ 16, y ÷ 16)` rounded down, is in the set. Its
/// bounding box is the box around its tiles, in pixels, and its centre the
/// middle of that box. Random points in it are drawn inside the box until one
/// is inside the region, at most 64 times, then the centre, as for every
/// place on the npc page.
///
/// The tiles are kept as rectangles that do not overlap, in a canonical order,
/// so two regions with the same tiles are equal however they were made.
///
/// A region read from a `run_npc` input's older pixel form, `{ x, y, w, h }`,
/// is a single pixel rectangle instead, with the npc page's rectangle rules,
/// so inputs written that way give the same results as before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Region(Shape);

#[derive(Debug, Clone, PartialEq, Eq)]
enum Shape {
    /// `{ x, y, w, h }` in pixels.
    Pixels { x: i64, y: i64, w: i64, h: i64 },
    /// Tile rectangles `(tx, ty, tw, th)` that do not overlap, sorted by row
    /// then column; the bounding box in tiles, inclusive; the tile count.
    Tiles {
        rects: Vec<(i64, i64, i64, i64)>,
        bbox: (i64, i64, i64, i64),
        tiles: i64,
    },
}

/// Whether the span `start .. start + len` is at least 1 long and inside
/// `0 .. size`, without arithmetic that can overflow.
fn inside_map(start: i64, len: i64, size: i64) -> bool {
    (1..=size).contains(&len) && (0..=size - len).contains(&start)
}

/// Why a region could not be made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegionError {
    /// No tiles.
    Empty,
    /// More than [`MAX_REGION_RECTS`] rectangles.
    TooManyRects,
    /// A rectangle with a width or height below 1, or not inside the map.
    BadRect,
    /// An eLVL region's tile data could not be decoded.
    BadTiles,
    /// A `run_npc` or `run_quest` input's region that is in neither form: not
    /// an object; a tile form with a member besides `tiles`, `tiles` not a
    /// list, or a rectangle that is not a list of exactly four whole numbers;
    /// or a pixel form whose members are not exactly `x`, `y`, `w` and `h`,
    /// each a whole number.
    BadForm,
}

impl std::fmt::Display for RegionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            RegionError::Empty => "a region needs at least one tile",
            RegionError::TooManyRects => "a region may have at most 1024 rectangles",
            RegionError::BadRect => "a rectangle must be at least 1×1 and inside the map",
            RegionError::BadTiles => "an eLVL region's tiles could not be decoded",
            RegionError::BadForm => {
                "a region is an object, { \"tiles\": [[tx, ty, tw, th], ...] } or { \"x\", \"y\", \"w\", \"h\" }, in whole numbers, with no other member"
            }
        })
    }
}

impl std::error::Error for RegionError {}

impl Region {
    /// A region from tile rectangles `(tx, ty, tw, th)`, in tiles. Rectangles
    /// may overlap; the region is their union.
    pub fn from_tile_rects(rects: &[(i64, i64, i64, i64)]) -> Result<Region, RegionError> {
        if rects.is_empty() {
            return Err(RegionError::Empty);
        }
        if rects.len() > MAX_REGION_RECTS {
            return Err(RegionError::TooManyRects);
        }
        for &(tx, ty, tw, th) in rects {
            if !inside_map(tx, tw, MAP_TILES) || !inside_map(ty, th, MAP_TILES) {
                return Err(RegionError::BadRect);
            }
        }
        Ok(Region::disjoint(rects.to_vec()))
    }

    /// A region from single tiles `(tx, ty)`, such as an eLVL region's. Any
    /// number of tiles; repeats are ignored.
    pub fn from_tiles(tiles: impl IntoIterator<Item = (i64, i64)>) -> Result<Region, RegionError> {
        let mut rows: BTreeMap<i64, Vec<i64>> = BTreeMap::new();
        for (x, y) in tiles {
            if !(0..MAP_TILES).contains(&x) || !(0..MAP_TILES).contains(&y) {
                return Err(RegionError::BadRect);
            }
            rows.entry(y).or_default().push(x);
        }
        if rows.is_empty() {
            return Err(RegionError::Empty);
        }
        // runs along each row become one-row rectangles
        let mut rects = Vec::new();
        for (y, mut xs) in rows {
            xs.sort_unstable();
            xs.dedup();
            let mut start = xs[0];
            for k in 1..=xs.len() {
                if k == xs.len() || xs[k] != xs[k - 1] + 1 {
                    rects.push((start, y, xs[k - 1] - start + 1, 1));
                    if k < xs.len() {
                        start = xs[k];
                    }
                }
            }
        }
        Ok(Region::disjoint(rects))
    }

    /// A region from an eLVL region's decoded tiles.
    pub fn from_bitmap(tiles: &oss_formats::RegionBitmap) -> Result<Region, RegionError> {
        Region::from_tiles(tiles.iter().map(|(x, y)| (i64::from(x), i64::from(y))))
    }

    /// A region of the older pixel form: one rectangle, `x ≤ px < x + w` and
    /// `y ≤ py < y + h`. It must be at least 1×1 and inside the map.
    pub fn from_pixel_rect(x: i64, y: i64, w: i64, h: i64) -> Result<Region, RegionError> {
        let map = MAP_TILES * TILE_PX;
        if !inside_map(x, w, map) || !inside_map(y, h, map) {
            return Err(RegionError::BadRect);
        }
        Ok(Region(Shape::Pixels { x, y, w, h }))
    }

    /// The union of `rects` as rectangles that do not overlap: the map is cut
    /// into horizontal bands where some rectangle starts or ends, the covered
    /// columns of each band are merged into runs, and a run is joined to the
    /// run of the same columns directly above it.
    fn disjoint(rects: Vec<(i64, i64, i64, i64)>) -> Region {
        let mut edges: Vec<i64> = rects.iter().flat_map(|r| [r.1, r.1 + r.3]).collect();
        edges.sort_unstable();
        edges.dedup();
        let mut by_top = rects;
        by_top.sort_by_key(|r| r.1);
        let mut next = 0;
        let mut active: Vec<(i64, i64, i64, i64)> = Vec::new();
        let mut out: Vec<(i64, i64, i64, i64)> = Vec::new();
        // the runs of the band above: (x0, x1) → index in `out`
        let mut open: BTreeMap<(i64, i64), usize> = BTreeMap::new();
        for band in edges.windows(2) {
            let (y0, y1) = (band[0], band[1]);
            active.retain(|r| r.1 + r.3 > y0);
            while next < by_top.len() && by_top[next].1 == y0 {
                active.push(by_top[next]);
                next += 1;
            }
            let mut spans: Vec<(i64, i64)> = active.iter().map(|r| (r.0, r.0 + r.2)).collect();
            spans.sort_unstable();
            let mut runs: Vec<(i64, i64)> = Vec::new();
            for (a, b) in spans {
                match runs.last_mut() {
                    Some(last) if a <= last.1 => last.1 = last.1.max(b),
                    _ => runs.push((a, b)),
                }
            }
            let mut now = BTreeMap::new();
            for (a, b) in runs {
                let k = match open.get(&(a, b)) {
                    Some(&k) if out[k].1 + out[k].3 == y0 => {
                        out[k].3 += y1 - y0;
                        k
                    }
                    _ => {
                        out.push((a, y0, b - a, y1 - y0));
                        out.len() - 1
                    }
                };
                now.insert((a, b), k);
            }
            open = now;
        }
        out.sort_unstable_by_key(|r| (r.1, r.0));
        let bbox = out
            .iter()
            .fold((i64::MAX, i64::MAX, i64::MIN, i64::MIN), |b, r| {
                (
                    b.0.min(r.0),
                    b.1.min(r.1),
                    b.2.max(r.0 + r.2 - 1),
                    b.3.max(r.1 + r.3 - 1),
                )
            });
        let tiles = out.iter().map(|r| r.2 * r.3).sum();
        Region(Shape::Tiles {
            rects: out,
            bbox,
            tiles,
        })
    }

    /// A region from a `run_npc` or `run_quest` input: `{ "tiles": [[tx, ty,
    /// tw, th], ...] }` or the older `{ "x", "y", "w", "h" }` in pixels. A
    /// value that is not an object, a form with any other member, or one whose
    /// numbers are not whole, is [`RegionError::BadForm`]: the npc page (0.9.0)
    /// says it is not valid input.
    pub fn from_value(v: &Value) -> Result<Region, RegionError> {
        if let Value::Dict(members) = v
            && members.contains_key("tiles")
        {
            if members.len() != 1 {
                return Err(RegionError::BadForm);
            }
            let rects = v
                .get("tiles")
                .as_list()
                .ok_or(RegionError::BadForm)?
                .iter()
                .map(|r| match r.as_list() {
                    Some([tx, ty, tw, th]) => {
                        match (tx.as_int(), ty.as_int(), tw.as_int(), th.as_int()) {
                            (Some(tx), Some(ty), Some(tw), Some(th)) => Ok((tx, ty, tw, th)),
                            _ => Err(RegionError::BadForm),
                        }
                    }
                    _ => Err(RegionError::BadForm),
                })
                .collect::<Result<Vec<_>, _>>()?;
            return Region::from_tile_rects(&rects);
        }
        // npc 0.9.0: the pixel form is exactly { x, y, w, h }, whole numbers
        let Value::Dict(members) = v else {
            return Err(RegionError::BadForm);
        };
        let [Some(x), Some(y), Some(w), Some(h)] = ["x", "y", "w", "h"].map(|k| v.get(k).as_int())
        else {
            return Err(RegionError::BadForm);
        };
        if members.len() != 4 {
            return Err(RegionError::BadForm);
        }
        Region::from_pixel_rect(x, y, w, h)
    }

    /// The tile rectangles `(tx, ty, tw, th)` of the region, which do not
    /// overlap, sorted by row then column; for the pixel form, `None`.
    pub fn tile_rects(&self) -> Option<&[(i64, i64, i64, i64)]> {
        match &self.0 {
            Shape::Tiles { rects, .. } => Some(rects),
            Shape::Pixels { .. } => None,
        }
    }

    /// The number of tiles; for the pixel form, `None`.
    pub fn tile_count(&self) -> Option<i64> {
        match &self.0 {
            Shape::Tiles { tiles, .. } => Some(*tiles),
            Shape::Pixels { .. } => None,
        }
    }

    /// Whether the point (`x`, `y`) in pixels is inside.
    pub fn contains(&self, x: i64, y: i64) -> bool {
        match &self.0 {
            Shape::Pixels { x: rx, y: ry, w, h } => {
                *rx <= x && x < rx + w && *ry <= y && y < ry + h
            }
            Shape::Tiles { rects, bbox, .. } => {
                let (tx, ty) = (x.div_euclid(TILE_PX), y.div_euclid(TILE_PX));
                if tx < bbox.0 || tx > bbox.2 || ty < bbox.1 || ty > bbox.3 {
                    return false;
                }
                // sorted by top row: none from the first that starts below `ty` on
                let end = rects.partition_point(|r| r.1 <= ty);
                rects[..end]
                    .iter()
                    .any(|r| ty < r.1 + r.3 && r.0 <= tx && tx < r.0 + r.2)
            }
        }
    }

    /// The inclusive bounding box `(x0, y0, x1, y1)` in pixels.
    pub fn bbox(&self) -> (i64, i64, i64, i64) {
        match &self.0 {
            Shape::Pixels { x, y, w, h } => (*x, *y, x + w - 1, y + h - 1),
            Shape::Tiles { bbox, .. } => (
                bbox.0 * TILE_PX,
                bbox.1 * TILE_PX,
                (bbox.2 + 1) * TILE_PX - 1,
                (bbox.3 + 1) * TILE_PX - 1,
            ),
        }
    }

    /// The centre in pixels: `(x0 + w ÷ 2, y0 + h ÷ 2)` of the bounding box,
    /// rounded down. It may lie outside a region that is not convex.
    pub fn centre(&self) -> (i64, i64) {
        match &self.0 {
            Shape::Pixels { x, y, w, h } => (x + w.div_euclid(2), y + h.div_euclid(2)),
            Shape::Tiles { .. } => {
                let (x0, y0, x1, y1) = self.bbox();
                (x0 + (x1 - x0 + 1) / 2, y0 + (y1 - y0 + 1) / 2)
            }
        }
    }
}

/// The named regions of a map's eLVL data, as [`Region`]s: every region with a
/// name and at least one tile. A later region with the same name replaces an
/// earlier one, as servers read them.
pub fn map_regions(level: &oss_formats::Level) -> Result<BTreeMap<String, Region>, RegionError> {
    let mut out = BTreeMap::new();
    for r in level.metadata.iter().flat_map(|m| m.regions()) {
        let Some(name) = r.name() else { continue };
        let tiles = r.tiles().map_err(|_| RegionError::BadTiles)?;
        if tiles.is_empty() {
            continue;
        }
        out.insert(name.to_string(), Region::from_bitmap(&tiles)?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_l_shape_leaves_out_its_notch() {
        // a 4×4 box with its top-right 2×2 quarter missing
        let r = Region::from_tile_rects(&[(0, 0, 2, 2), (0, 2, 4, 2)]).unwrap();
        assert_eq!(r.bbox(), (0, 0, 63, 63));
        assert_eq!(r.centre(), (32, 32));
        assert_eq!(r.tile_count(), Some(12));
        assert!(r.contains(5, 5));
        assert!(!r.contains(40, 10)); // the notch
        assert!(r.contains(40, 40));
        assert!(!r.contains(64, 40)); // past the box
        assert!(!r.contains(-1, 40));
    }

    #[test]
    fn a_ring_has_a_hole() {
        let r = Region::from_tile_rects(&[(0, 0, 5, 1), (0, 4, 5, 1), (0, 1, 1, 3), (4, 1, 1, 3)])
            .unwrap();
        assert!(!r.contains(40, 40)); // tile (2, 2)
        assert!(r.contains(8, 40)); // tile (0, 2)
        assert_eq!(r.bbox(), (0, 0, 79, 79));
        assert_eq!(r.tile_count(), Some(16));
    }

    #[test]
    fn overlaps_count_once_and_the_shape_is_canonical() {
        let a = Region::from_tile_rects(&[(3, 3, 2, 2), (3, 5, 4, 1), (4, 3, 1, 1)]).unwrap();
        let tiles = [
            (3, 3),
            (4, 3),
            (3, 4),
            (4, 4),
            (3, 5),
            (4, 5),
            (5, 5),
            (6, 5),
            (6, 5),
        ];
        let b = Region::from_tiles(tiles).unwrap();
        assert_eq!(a, b);
        assert_eq!(a.tile_rects().unwrap(), &[(3, 3, 2, 2), (3, 5, 4, 1)]);
        assert_eq!(a.tile_count(), Some(8));
        let c = Region::from_tile_rects(&[(0, 0, 10, 10), (5, 5, 10, 10)]).unwrap();
        assert_eq!(c.tile_count(), Some(175));
    }

    #[test]
    fn the_whole_map_is_one_rectangle() {
        let r = Region::from_tile_rects(&[(0, 0, MAP_TILES, MAP_TILES)]).unwrap();
        assert_eq!(r.tile_rects().unwrap(), &[(0, 0, MAP_TILES, MAP_TILES)]);
        assert!(r.contains(16383, 16383) && !r.contains(16384, 0));
    }

    #[test]
    fn the_pixel_form_keeps_the_rectangle_rules() {
        let r = Region::from_pixel_rect(100, 200, 50, 41).unwrap();
        assert_eq!(r.bbox(), (100, 200, 149, 240));
        assert_eq!(r.centre(), (125, 220));
        assert!(r.contains(149, 240) && !r.contains(150, 240));
    }

    #[test]
    fn huge_or_outside_rectangles_are_refused_without_overflow() {
        for r in [
            (i64::MAX, 0, 5, 1),
            (0, i64::MAX, 1, 5),
            (0, 0, i64::MAX, 1),
            (1, 0, MAP_TILES, 1),
            (i64::MIN, 0, 1, 1),
            (0, 0, 1, i64::MIN),
        ] {
            assert_eq!(
                Region::from_tile_rects(&[r]),
                Err(RegionError::BadRect),
                "{r:?}"
            );
        }
        let px = MAP_TILES * TILE_PX;
        for (x, y, w, h) in [
            (i64::MAX, 0, 5, 1),
            (0, i64::MAX, 1, 5),
            (0, 0, i64::MAX, 1),
            (i64::MIN, 0, 1, 1),
            (1, 0, px, 1),
            (0, 0, 0, 1),
            (-1, 0, 2, 1),
        ] {
            assert_eq!(
                Region::from_pixel_rect(x, y, w, h),
                Err(RegionError::BadRect),
                "{x} {y} {w} {h}"
            );
        }
        assert!(Region::from_pixel_rect(0, 0, px, px).is_ok());
        // and through a run_npc input's either form
        let tiles = Value::from_json(&serde_json::json!({ "tiles": [[i64::MAX, 0, 5, 1]] }));
        assert_eq!(Region::from_value(&tiles), Err(RegionError::BadRect));
        let pixels =
            Value::from_json(&serde_json::json!({ "x": i64::MAX, "y": 0, "w": 5, "h": 1 }));
        assert_eq!(Region::from_value(&pixels), Err(RegionError::BadRect));
    }

    #[test]
    fn a_tile_form_that_is_not_one_is_refused() {
        use serde_json::json;
        let form = |j| Region::from_value(&Value::from_json(&j));
        for bad in [
            json!({ "tiles": [[0, 0, 1, 1]], "x": 0, "y": 0, "w": 16, "h": 16 }),
            json!({ "tiles": [[0, 0, 1, 1]], "name": "yard" }),
            json!({ "tiles": "0 0 1 1" }),
            json!({ "tiles": null }),
            json!({ "tiles": [[0, 0, 1]] }),
            json!({ "tiles": [[0, 0, 1, 1, 1]] }),
            json!({ "tiles": [[0, 0, 1, 1], 5] }),
            json!({ "tiles": [["a", 0, 1, 1]] }),
            json!({ "tiles": [[0, null, 1, 1]] }),
            json!({ "tiles": [[0, 0, true, 1]] }),
            json!({ "tiles": [[0, 0, 1.0, 1]] }),
            json!({ "tiles": [[0, 0, 1, 1.5]] }),
        ] {
            assert_eq!(form(bad.clone()), Err(RegionError::BadForm), "{bad}");
        }
        assert_eq!(form(json!({ "tiles": [] })), Err(RegionError::Empty));
        assert_eq!(
            form(json!({ "tiles": [[0, 0, 0, 1]] })),
            Err(RegionError::BadRect)
        );
        let one = form(json!({ "tiles": [[2, 3, 1, 1]] })).unwrap();
        assert_eq!(one.bbox(), (32, 48, 47, 63));
        let most = vec![json!([1023, 1023, 1, 1]); MAX_REGION_RECTS];
        assert!(form(json!({ "tiles": most })).is_ok());
        let over = vec![json!([1023, 1023, 1, 1]); MAX_REGION_RECTS + 1];
        assert_eq!(
            form(json!({ "tiles": over })),
            Err(RegionError::TooManyRects)
        );
    }

    #[test]
    fn bad_regions_are_refused() {
        assert_eq!(Region::from_tile_rects(&[]), Err(RegionError::Empty));
        assert_eq!(
            Region::from_tile_rects(&[(0, 0, 0, 1)]),
            Err(RegionError::BadRect)
        );
        assert_eq!(
            Region::from_tile_rects(&[(1020, 0, 5, 1)]),
            Err(RegionError::BadRect)
        );
        assert_eq!(Region::from_tiles([(-1, 0)]), Err(RegionError::BadRect));
        assert_eq!(
            Region::from_tiles(std::iter::empty()),
            Err(RegionError::Empty)
        );
        // npc 0.9.0: the pixel form is exactly { x, y, w, h } of whole numbers, on the map
        let from = |v: serde_json::Value| Region::from_value(&Value::from_json(&v));
        assert!(from(serde_json::json!({"x": 0, "y": 0, "w": 16384, "h": 16384})).is_ok());
        for bad in [
            serde_json::json!({"x": 0, "y": 0, "w": 16}),
            serde_json::json!({"x": 0, "y": 0, "w": 16, "h": 16, "z": 0}),
            serde_json::json!({"x": 0, "y": 0, "w": 16.5, "h": 16}),
            serde_json::json!({"x": 0, "y": 0, "w": true, "h": 16}),
            serde_json::json!([0, 0, 16, 16]),
            serde_json::json!(null),
        ] {
            assert_eq!(from(bad.clone()), Err(RegionError::BadForm), "{bad}");
        }
        for off in [
            serde_json::json!({"x": -1, "y": 0, "w": 16, "h": 16}),
            serde_json::json!({"x": 0, "y": 0, "w": 0, "h": 16}),
            serde_json::json!({"x": 16380, "y": 0, "w": 5, "h": 16}),
        ] {
            assert_eq!(from(off.clone()), Err(RegionError::BadRect), "{off}");
        }
        let many = vec![(0, 0, 1, 1); MAX_REGION_RECTS + 1];
        assert_eq!(
            Region::from_tile_rects(&many),
            Err(RegionError::TooManyRects)
        );
    }
}
