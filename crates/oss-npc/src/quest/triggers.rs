use super::*;

impl Engine {
    pub(super) fn point(&self, a: &Attempt, at: &J) -> Option<Point> {
        if at.is_array() {
            return Some((n(&at[0]), n(&at[1])));
        }
        let name = a.area(s(at));
        let Some((kind, v)) = self.places.get(name) else {
            return self.regions.get(name).map(|r| r.centre());
        };
        Some(match kind.as_str() {
            "point" => (n(&v[0]), n(&v[1])),
            "polygon" => {
                let pts = list(v);
                // The mean of i64 values fits in i64; the sum is taken in i128.
                let avg = |i: usize| {
                    let sum: i128 = pts.iter().map(|p| i128::from(n(&p[i]))).sum();
                    (sum / pts.len().max(1) as i128) as i64
                };
                (avg(0), avg(1))
            }
            // the centre rounds down, as the model's `//` does
            _ => (
                n(&v["x"]).saturating_add(n(&v["w"]).div_euclid(2)),
                n(&v["y"]).saturating_add(n(&v["h"]).div_euclid(2)),
            ),
        })
    }
    pub(super) fn contains(&self, name: &str, pos: Point) -> bool {
        let Some((kind, v)) = self.places.get(name) else {
            return self
                .regions
                .get(name)
                .is_some_and(|r| r.contains(pos.0, pos.1));
        };
        let (x, y) = pos;
        let origin = (n(&v["x"]), n(&v["y"]));
        match kind.as_str() {
            "circle" => close(pos, origin, n(&v["r"])),
            "polygon" => {
                let pts = list(v);
                let mut inside = false;
                // Clamped to ±2^61, a cross product fits in i128. Map coordinates are far smaller.
                let wide = |v: i64| i128::from(v.clamp(-(1 << 61), 1 << 61));
                let (x, y) = (wide(x), wide(y));
                for (a, b) in pts.iter().zip(pts.iter().cycle().skip(1)) {
                    let (ax, ay, bx, by) = (
                        wide(n(&a[0])),
                        wide(n(&a[1])),
                        wide(n(&b[0])),
                        wide(n(&b[1])),
                    );
                    if (ay > y) != (by > y) {
                        let cross = (x - ax) * (by - ay) - (y - ay) * (bx - ax);
                        if (by > ay && cross < 0) || (by < ay && cross > 0) {
                            inside = !inside
                        }
                    }
                }
                inside
            }
            _ => {
                let offset = |p: i64, o: i64| i128::from(p) - i128::from(o);
                x >= origin.0
                    && y >= origin.1
                    && offset(x, origin.0) < i128::from(n(&v["w"]))
                    && offset(y, origin.1) < i128::from(n(&v["h"]))
            }
        }
    }
    pub(super) fn nearby(&self, a: &Attempt, p: &Player) -> bool {
        p.alive
            && (a.anchor.is_empty()
                || self.contains(&a.anchor, p.pos)
                || self
                    .point(a, &json!(a.anchor))
                    .is_some_and(|c| close(c, p.pos, n(&a.q["join_range"]))))
    }
    pub(super) fn matches(&self, a: Option<&Attempt>, t: &J, e: &J) -> bool {
        // npc 0.12.0: a kill is also the NPC's death, one event that npc_death
        // triggers match too, crediting no one; a kill reaching here names an
        // NPC not already dead
        if t["on"] != e["ev"] && !(t["on"] == "npc_death" && e["ev"] == "kill") {
            return false;
        }
        let reference = |key: &str| {
            a.and_then(|a| a.refs.get(s(&t[key])))
                .is_some_and(|&i| e[key] == i)
        };
        if let Some(id) = t["npc"].as_str() {
            let ok = if id.starts_with('@') {
                reference("npc")
            } else {
                e["npc"] == id
                    || e["npc"]
                        .as_u64()
                        .and_then(|i| self.npcs.get(&(i as usize)))
                        .is_some_and(|x| x.id == id)
            };
            if !ok {
                return false;
            }
        }
        for key in ["node", "option", "phase", "state", "ship", "kind", "name"] {
            if !t[key].is_null() && t[key] != e[key] {
                return false;
            }
        }
        let area = |key: &str| {
            let name = s(&t[key]);
            a.map_or(name, |a| a.area(name))
        };
        match s(&t["on"]) {
            "enter" | "leave" => e["region"] == area("region"),
            "npc_arrive" => e["at"] == area("at"),
            "npc_hp" => {
                let (old, new) = (n(&e["old"]), n(&e["new"]));
                if !t["below"].is_null() {
                    let x = fixed(&t["below"]);
                    old >= x && new < x
                } else {
                    let x = fixed(&t["above"]);
                    old <= x && new > x
                }
            }
            "world" => e["flag"] == t["flag"] && e["set"] == t["set"],
            "ball_carry" => t["ball"].is_null() || reference("ball"),
            // npc 0.18.0: a goal's at is where it scored, the centre of the
            // goal tile the host reports; with no such place it never matches
            "ball_goal" => {
                (t["ball"].is_null() || reference("ball"))
                    && (t["at"].is_null()
                        || matches!((e["x"].as_i64(), e["y"].as_i64()),
                            (Some(x), Some(y)) if self.contains(area("at"), (x, y))))
            }
            // npc 0.18.0: a ball_drop's at is the dropper's position, as a flag_drop's
            "flag_pickup" | "flag_drop" | "ball_drop" => {
                let key = if t["on"] == "ball_drop" {
                    "ball"
                } else {
                    "flag"
                };
                (t[key].is_null() || reference(key))
                    && (t["at"].is_null()
                        || self
                            .players
                            .get(&n(&e["pid"]))
                            .is_some_and(|p| self.contains(area("at"), p.pos)))
            }
            _ => true,
        }
    }

    fn fires(&self, a: &mut Attempt, i: usize, t: &J, e: &J) -> Vec<Option<Pid>> {
        // npc 0.12.0: a kill's death credits no one
        let pid = e["pid"].as_i64().filter(|_| t["on"] != "npc_death");
        if pid.is_some_and(|m| !a.members.contains(&m)) {
            return vec![];
        }
        let tick = e.is_null();
        let seconds = n(&t["seconds"]) * 100;
        match s(&t["on"]) {
            "gate" => {
                if e["ev"] == "enter"
                    && let Some(m) = pid
                {
                    let gates = list(&t["gates"]);
                    let next = a.progress[i].gates.get(&m).copied().unwrap_or_default();
                    if e["region"] == a.area(s(&gates[next])) {
                        a.progress[i].gates.insert(m, (next + 1) % gates.len());
                        if next + 1 == gates.len() {
                            return vec![pid];
                        }
                    }
                }
            }
            "hold" if tick => {
                let area = a.area(s(&t["region"]));
                let here = a.members.iter().any(|m| {
                    let p = &self.players[m];
                    p.alive && self.contains(area, p.pos)
                });
                let held = &mut a.progress[i].held;
                if t["sustain"].is_number() && here {
                    *held += 1;
                    if *held >= seconds {
                        return vec![None];
                    }
                } else if *held < seconds {
                    if here {
                        *held += 1
                    } else if !yes(&t["total"]) {
                        *held = 0
                    }
                    if *held == seconds {
                        return vec![None];
                    }
                }
            }
            "elapsed" if tick && self.tick - a.since == seconds => return vec![None],
            "near" if tick => {
                let centres: Vec<Point> = if let Some(id) = t["npc"].as_str() {
                    // npc 0.12.0: a quest spawn by its @ref; an NPC id is the
                    // host's last npc_move for it, never a quest spawn of that id
                    match a.refs.get(id) {
                        Some(i) => self.npcs.get(i).map(|x| x.pos).into_iter().collect(),
                        None => match self.named_npcs.get(id) {
                            // npc 0.20.0: any living instance with a position
                            Some(Named {
                                insts: Some(insts), ..
                            }) => insts.living.values().filter_map(|&(pos, _)| pos).collect(),
                            x => x.and_then(|x| x.pos).into_iter().collect(),
                        },
                    }
                } else {
                    self.point(a, &t["at"]).into_iter().collect()
                };
                let mut out = vec![];
                for &m in &a.members {
                    let p = &self.players[&m];
                    let radius = n(&t["radius"]);
                    if p.alive && centres.iter().any(|&c| close(c, p.pos, radius)) {
                        if t["sustain"].is_number() || a.progress[i].edges.insert(m) {
                            out.push(Some(m))
                        }
                    } else {
                        a.progress[i].edges.remove(&m);
                    }
                }
                return out;
            }
            "ball_carry" if !t["to"].is_null() => {
                let mut out = vec![];
                if tick {
                    for (&b, (_, c)) in &self.balls {
                        if !t["ball"].is_null() && a.refs.get(s(&t["ball"])) != Some(&b) {
                            continue;
                        }
                        if c.is_some_and(|m| {
                            a.members.contains(&m)
                                && self.contains(a.area(s(&t["to"])), self.players[&m].pos)
                        }) {
                            // a sustain counts each carrier once a tick, however many
                            // balls they carry, so its `if` is read once
                            if t["sustain"].is_number() {
                                if !out.contains(c) {
                                    out.push(*c)
                                }
                            } else if a.progress[i].edges.insert(b as i64) {
                                out.push(*c)
                            }
                        } else {
                            a.progress[i].edges.remove(&(b as i64));
                        }
                    }
                }
                return out;
            }
            _ if !tick && self.matches(Some(a), t, e) => return vec![pid],
            _ => (),
        }
        vec![]
    }

    fn handle(&mut self, a: &mut Attempt, e: &J) {
        let q = a.q.clone();
        let stage = &q["stage"][a.stage];
        let entries = a.entries;
        let rules = list(&stage["rules"]);
        let goals = list(&stage["goals"]);
        let mut first = None;
        for (i, t) in rules.iter().chain(goals).enumerate() {
            if a.progress[i].met
                || t["within"]
                    .as_i64()
                    .is_some_and(|w| self.tick - a.since > w * 100)
            {
                continue;
            }
            for pid in self.fires(a, i, t, e) {
                if !self.condition(s(&t["if"]), a, pid.or_else(|| a.leader())) {
                    continue;
                }
                if let Some(seconds) = t["sustain"].as_i64()
                    && !a.progress[i].sustained(pid, self.tick, seconds)
                {
                    continue;
                }
                if i < rules.len() {
                    self.actions(a, &t["do"])
                } else {
                    let g = &mut a.progress[i];
                    let target = n(&t["count"]);
                    let count = if yes(&t["together"]) {
                        for m in &a.members {
                            if pid.is_none() || pid == Some(*m) {
                                *g.per.entry(*m).or_default() += 1
                            }
                        }
                        g.met = a
                            .members
                            .iter()
                            .all(|m| g.per.get(m).copied().unwrap_or_default() >= target);
                        pid.and_then(|m| g.per.get(&m)).copied().unwrap_or_default()
                    } else {
                        g.count += 1;
                        g.met = g.count >= target;
                        g.count
                    };
                    let id = s(&t["id"]);
                    let mut row =
                        json!({"inst":a.id,"goal":id,"pid":pid,"count":count,"met":g.met});
                    for key in ["hidden", "optional"] {
                        if yes(&t[key]) {
                            row[key] = true.into()
                        }
                    }
                    let met = g.met;
                    self.emit("goal", row);
                    if met {
                        if !yes(&t["optional"]) {
                            first.get_or_insert(id);
                        }
                        self.actions(a, &q["rewards"]["on_goal"][id]);
                        if a.done || a.pending.is_some() || entries != a.entries {
                            return;
                        }
                        break;
                    }
                }
                if a.done || a.pending.is_some() || entries != a.entries {
                    return;
                }
            }
        }
        if let Some(id) = first
            && (stage["need"] == "any"
                || goals
                    .iter()
                    .enumerate()
                    .all(|(i, g)| yes(&g["optional"]) || a.progress[rules.len() + i].met))
        {
            self.goto(a, stage["branch"][id].as_str().unwrap_or(s(&stage["next"])))
        }
    }
    pub(super) fn advance(&mut self, a: &mut Attempt, events: &[J]) {
        if a.q["who"] == "nearby" {
            let joins: Vec<_> = self
                .players
                .iter()
                .filter(|(m, p)| p.present && !a.members.contains(m) && self.nearby(a, p))
                .map(|(&m, _)| m)
                .collect();
            for m in joins {
                a.members.push(m);
                self.players.get_mut(&m).unwrap().data["quests"][a.name()] = "active".into();
                self.emit("join", json!({"inst":a.id,"pid":m}))
            }
        }
        // npc 0.26.0: one tick of `carried` per carrier, however many balls
        // or flags they carry
        let carriers: std::collections::BTreeSet<_> =
            self.balls.values().filter_map(|(_, c)| *c).collect();
        for m in carriers {
            if a.members.contains(&m) {
                a.stats.entry(m).or_default()[2] += 1
            }
        }
        for e in events {
            if let Some(m) = e["pid"].as_i64()
                && a.members.contains(&m)
            {
                match s(&e["ev"]) {
                    "hit_taken" => a.stats.entry(m).or_default()[0] += 1,
                    "death" => a.stats.entry(m).or_default()[1] += 1,
                    _ => (),
                }
            }
        }
        if let Some(index) = a.pending.take() {
            self.enter(a, index)
        } else {
            let mut timers = vec![];
            a.timers.retain(|name, (at, every)| {
                if *at == self.tick {
                    timers.push(json!({"ev":"timer","name":name}));
                    *at += *every;
                    return *every != 0;
                }
                true
            });
            let entries = a.entries;
            for e in events
                .iter()
                .chain(&timers)
                .chain(std::iter::once(&J::Null))
            {
                self.handle(a, e);
                if a.done || a.entries != entries || a.pending.is_some() {
                    break;
                }
            }
        }
        let limit = n(&a.q["time_limit"]);
        if !a.done && limit > 0 && self.tick - a.start >= limit * 100 {
            self.end(a, false, json!({"why":"time"}))
        }
    }
}
