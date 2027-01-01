use super::*;

/// The longest `run_quest` accepted: one day of ticks.
pub const MAX_TICKS: i64 = 8_640_000;

// Interpolate from a to b at step/span of the way, rounding down, without overflow.
// 0 < step <= span, so the result lies between a and b.
pub(super) fn lerp(a: i64, b: i64, step: i128, span: i128) -> i64 {
    let d = i128::from(b) - i128::from(a);
    let (mag, span) = (d.unsigned_abs() * step as u128, span as u128);
    let q = if d >= 0 {
        (mag / span) as i128
    } else {
        -(mag.div_ceil(span) as i128)
    };
    (i128::from(a) + q) as i64
}

impl Player {
    fn new(pid: Pid, mut data: J) -> Self {
        if !data.is_object() {
            data = json!({ "pid": pid });
        }
        let mut track: Vec<_> = list(&data["track"])
            .iter()
            .map(|v| {
                // positions are clamped to the map, as `run_npc` clamps them
                let on_map = |c: &J| n(c).clamp(0, crate::engine::MAP_PX - 1);
                (n(&v["tick"]), (on_map(&v["x"]), on_map(&v["y"])))
            })
            .collect();
        track.sort_by_key(|x| x.0);
        // A ledger of the wrong shape is replaced by its default.
        for (k, v) in fields(
            &json!({"level":1,"ship":1,"xp":0,"credits":0,"flags":[],"titles":[],"looks":[],"banners":[],"wearing":"still","quests":{},"standing":{},"items":{},"records":{},"name":format!("pilot{}",data["pid"])}),
        ) {
            let have = &data[k];
            if have.is_null()
                || (v.is_array() && !have.is_array())
                || (v.is_object() && !have.is_object())
            {
                data[k] = v.clone()
            }
        }
        // records are the run's own: the input gives none, as in the model
        data["records"] = json!({});
        Self {
            // a player starts present (npc 0.10.0: `present` is not read)
            present: true,
            alive: true,
            track,
            pos: (0, 0),
            data,
            last: Map::new(),
            day: Map::new(),
            xp_day: Map::new(),
        }
    }
    fn update(&mut self, t: i64) {
        let i = self.track.partition_point(|(time, _)| *time < t);
        let Some(&(start, a)) = self.track.get(i.saturating_sub(1)) else {
            return;
        };
        self.pos = match self.track.get(i) {
            Some(&(end, b)) if end > start => {
                let step = i128::from(t) - i128::from(start);
                let span = i128::from(end) - i128::from(start);
                (lerp(a.0, b.0, step, span), lerp(a.1, b.1, step, span))
            }
            _ => a,
        };
    }
    fn summary(&self) -> J {
        let mut v = self.data.clone();
        let Some(fields) = v.as_object_mut() else {
            return v;
        };
        fields.retain(|k, _| {
            matches!(
                k.as_str(),
                "pid"
                    | "level"
                    | "xp"
                    | "credits"
                    | "flags"
                    | "items"
                    | "standing"
                    | "titles"
                    | "looks"
                    | "banners"
                    | "wearing"
                    | "records"
                    | "quests"
            )
        });
        for key in ["flags", "titles", "looks", "banners"] {
            if let Some(arr) = v[key].as_array_mut() {
                arr.sort_by(|a, b| s(a).cmp(s(b)));
                arr.dedup()
            }
        }
        if let Some(items) = v["items"].as_object_mut() {
            items.retain(|_, v| n(v) != 0);
        }
        v
    }
}

/// The spectator frequency when the input gives none (npc 0.17.0).
const SPEC_FREQ: i64 = 8025;

impl Engine {
    /// Check a pack and initialize an arena from the run_quest input.
    ///
    /// It does not check the input's form ([run_quest_json] does), but the
    /// pack check reports the pack inputs' form (npc 0.9.0), so a file that is
    /// not text, or a malformed `settings` or `npc_emit_budget`, makes the pack
    /// invalid; and a region no pack place hides must be in either form.
    pub fn new(input: &J) -> Result<Self, Vec<Problem>> {
        // a file that is not text is the check's wrong_type, not an empty file
        let files = crate::parse_pack(
            fields(&input["files"]).filter_map(|(k, v)| v.as_str().map(|t| (k.clone(), t.into()))),
        );
        files.within_limits().map_err(|e| vec![e])?;
        // npc 0.39.0: the check leaves another pack's bare banner keys to the host
        let mut cx = CheckContext::from_json(input);
        let own = input["pack_id"].as_str().unwrap_or("example.pack");
        cx.foreign_files = fields(&input["file_packs"])
            .filter(|(_, v)| v.as_str() != Some(own))
            .map(|(k, _)| k.clone())
            .collect();
        let (report, pack) = crate::check::check_pack(&files, &cx);
        if !report.valid {
            return Err(report.problems);
        }
        let pack = pack.borrow();
        let mut known_npcs: Set<String> = report.npcs.iter().map(|x| x.id.clone()).collect();
        let mut banners = Map::new();
        for id in pack.uses_banners.iter().flatten() {
            if let Some(keys) = pack.banner_packs.as_ref().and_then(|b| b.get(id)) {
                for key in keys {
                    banners.insert(key.clone(), format!("{id}/{key}"));
                }
            }
        }
        let places: Map<_, _> = pack
            .place_geo
            .iter()
            .map(|(id, (kind, v))| (id.clone(), (kind.clone(), v.to_json())))
            .collect();
        // The map's regions, for names no pack place takes; a hidden one is
        // not read (npc 0.9.0). Either form, the pixel form `{ x, y, w, h }`
        // with its limits (npc 0.9.0) or the tile form (npc 0.7.0), is a
        // `Region`.
        let mut regions = Map::new();
        for (k, v) in fields(&input["regions"]) {
            if places.contains_key(k) {
                continue;
            }
            match crate::engine::Region::from_value(&Value::from_json(v)) {
                Ok(r) => {
                    regions.insert(k.clone(), r);
                }
                Err(e) => {
                    return Err(vec![Problem {
                        code: "bad_region",
                        severity: Severity::Error,
                        file: None,
                        field: Some(format!("regions.{k}")),
                        message: format!("region {k}: {e}"),
                    }]);
                }
            }
        }
        let mut engine = Self {
            tick: 0,
            clock: n(&input["clock"]),
            spec_freq: input["spec_freq"].as_i64().unwrap_or(SPEC_FREQ),
            pack: input["pack_id"].as_str().unwrap_or("example.pack").into(),
            // npc 0.36.0: checked by run_input as pack path to pack id
            file_packs: fields(&input["file_packs"])
                .map(|(k, v)| (k.clone(), s(v).to_string()))
                .collect(),
            rng: Rng::new(input["seed"].as_u64().unwrap_or_default()),
            scripts: Box::new(JsonScripts(
                fields(&input["scripts"])
                    .map(|(k, v)| (k.clone(), Value::from_json(v)))
                    .collect(),
            )),
            players: list(&input["players"])
                .iter()
                .map(|p| (n(&p["pid"]), Player::new(n(&p["pid"]), p.clone())))
                .collect(),
            world: list(&input["world"])
                .iter()
                .map(|v| (s(v).to_string(), None))
                .collect(),
            values: fields(&input["values"])
                .map(|(k, v)| (k.to_lowercase(), v.clone()))
                .collect(),
            loot: pack
                .loot_data
                .iter()
                .map(|(k, v)| (k.clone(), v.to_json()))
                .collect(),
            places,
            regions,
            banners,
            warnings: report.problems,
            quests: Map::new(),
            running: vec![],
            serial: 0,
            areas: Set::new(),
            inside: Set::new(),
            npcs: Map::new(),
            spawned: 0,
            named_npcs: Map::new(),
            known_npcs: Set::new(),
            balls: Map::new(),
            balls_made: 0,
            flags_made: super::IndexRanges::default(),
            ended: vec![],
            schedule: Map::new(),
            until: Map::new(),
            next: vec![],
            log: vec![],
            queue: VecDeque::new(),
            queue_limit: 0,
        };
        for (id, data) in &pack.quest_data {
            let q = data.to_json();
            let start = &q["start"];
            if start["on"] == "schedule" {
                engine.schedule(id, start)
            }
            let stages = list(&q["stage"]);
            for trig in std::iter::once(start).chain(
                stages
                    .iter()
                    .flat_map(|st| list(&st["goals"]).iter().chain(list(&st["rules"]))),
            ) {
                if let Some(id) = trig["npc"].as_str().filter(|id| !id.starts_with('@')) {
                    known_npcs.insert(id.into());
                }
                match s(&trig["on"]) {
                    "enter" | "leave" => {
                        engine.areas.insert(s(&trig["region"]).into());
                    }
                    "gate" => engine
                        .areas
                        .extend(list(&trig["gates"]).iter().map(|v| s(v).to_string())),
                    _ => (),
                }
            }
            for (i, st) in stages.iter().enumerate() {
                for (j, g) in list(&st["goals"]).iter().enumerate() {
                    let rewards = &q["rewards"];
                    if s(&g["if"]).contains("hits_taken")
                        && list(&rewards["on_goal"][s(&g["id"])])
                            .iter()
                            .chain(
                                list(&rewards["on_complete"])
                                    .iter()
                                    .filter(|_| !yes(&g["optional"])),
                            )
                            .any(|a| {
                                matches!(
                                    s(&a["do"]),
                                    "give_xp"
                                        | "give_credits"
                                        | "give_item"
                                        | "loot"
                                        | "standing"
                                        | "unlock"
                                        | "prize"
                                )
                            })
                    {
                        engine.warnings.push(Problem {
                            code: "untrusted_hits",
                            severity: Severity::Warning,
                            file: Some(format!("server/quests/{id}.quest.toml")),
                            field: Some(format!("stage[{i}].goals[{j}]")),
                            message: "Client-reported hits should only gate cosmetic rewards."
                                .into(),
                        })
                    }
                }
            }
            engine.quests.insert(id.clone(), Rc::new(q));
        }
        engine.known_npcs = known_npcs;
        Ok(engine)
    }

    // The player leaves every attempt they are in, as `leave_arena` does.
    fn leave(&mut self, pid: Pid) {
        let Some(p) = self.players.get_mut(&pid) else {
            return;
        };
        p.present = false;
        for i in 0..self.running.len() {
            if !self.running[i].members.contains(&pid) || self.running[i].done {
                continue;
            }
            let mut a = std::mem::take(&mut self.running[i]);
            a.members.retain(|&m| m != pid);
            self.emit("leave", json!({"inst":a.id,"pid":pid,"why":"left"}));
            if let Some(p) = self.players.get_mut(&pid) {
                p.data["quests"][a.name()] = "failed".into();
                p.last.insert(a.name().into(), self.tick);
            }
            if a.members.is_empty() && a.q["kind"] == "quest" {
                self.end(&mut a, false, json!({"silent":true}))
            }
            self.running[i] = a;
        }
    }

    /// Add a player who joins the arena, with the same form and defaults as a
    /// `run_quest` input player: `name`, `ship`, `freq`, an optional `track`,
    /// and the ledger fields [Engine::set_player_data] can later replace.
    /// A player added before the first [Engine::step] is the same as one given
    /// in the input. Returns `false`, changing nothing, if `pid` is already
    /// here: a host replaces a player's data with [Engine::set_player_data].
    pub fn add_player(&mut self, pid: i64, data: &J) -> bool {
        if self.players.contains_key(&pid) {
            return false;
        }
        let mut data = data.clone();
        if data.is_object() {
            data["pid"] = pid.into();
        }
        self.players.insert(pid, Player::new(pid, data));
        true
    }

    /// Remove a player who left the arena. They leave every attempt they are
    /// in, as with a `leave_arena` trigger (events come from the next
    /// [Engine::take_events]), and then are forgotten, so a later trigger
    /// naming them does nothing and a pid given back later starts afresh.
    ///
    /// Returns their [Engine::run_state] as it stood after they left, or
    /// `None` if `pid` is not here. Cooldowns, `daily` repeats and
    /// `once_per_day` XP last between sessions and across the zone's arenas,
    /// so a host keeps this under the player's own identity and gives it to
    /// [Engine::set_run_state] when they join an arena again; otherwise leaving
    /// and coming back clears them.
    pub fn remove_player(&mut self, pid: i64) -> Option<J> {
        if !self.players.contains_key(&pid) {
            return None;
        }
        self.leave(pid);
        let state = self.run_state(pid);
        self.players.remove(&pid);
        self.inside.retain(|(p, _)| *p != pid);
        self.queue.retain(|(_, p)| *p != pid);
        // A pid may be given to someone else later: nothing of this player's
        // stays in a running attempt or on a ball they carried.
        for a in &mut self.running {
            a.stats.remove(&pid);
            if a.leader == Some(pid) {
                a.leader = None;
            }
            let stage = &a.q["stage"][a.stage];
            let triggers = list(&stage["rules"]).iter().chain(list(&stage["goals"]));
            for (g, t) in a.progress.iter_mut().zip(triggers) {
                g.per.remove(&pid);
                g.gates.remove(&pid);
                g.streaks.remove(&Some(pid));
                // `near` keeps players in `edges`; `ball_carry` keeps balls there
                if t["on"] == "near" {
                    g.edges.remove(&pid);
                }
            }
        }
        for (_, carrier) in self.balls.values_mut() {
            if *carrier == Some(pid) {
                *carrier = None;
            }
        }
        state
    }

    /// A player's repeat state, which the engine keeps and a host carries
    /// between arenas and sessions: `{ "last_end": { quest: unix_seconds },
    /// "day": { quest: day }, "xp_day": { quest: { reward_index: day } } }`.
    /// `last_end` is when each quest last ended for them (for `cooldown_s`),
    /// in whole seconds; `day` the day of its last completion (for `daily`);
    /// `xp_day` the day each `once_per_day` XP reward was last given. A day
    /// is the clock's seconds divided by 86,400. `None` if `pid` is not here.
    pub fn run_state(&self, pid: i64) -> Option<J> {
        let p = self.players.get(&pid)?;
        let base = self.clock;
        let mut xp_day = serde_json::Map::new();
        for ((quest, i), day) in &p.xp_day {
            let e = xp_day.entry(quest.clone()).or_insert_with(|| json!({}));
            e[i.to_string()] = (*day).into();
        }
        Some(json!({
            "last_end": p.last.iter().map(|(q, t)| (q.clone(), json!(base.saturating_add(t.div_euclid(100))))).collect::<serde_json::Map<_, _>>(),
            "day": p.day.iter().map(|(q, d)| (q.clone(), json!(d))).collect::<serde_json::Map<_, _>>(),
            "xp_day": xp_day,
        }))
    }

    /// Restore a player's repeat state from [Engine::run_state] or
    /// [Engine::remove_player], typically just after [Engine::add_player].
    /// It replaces what the engine had. A `last_end` is read as the start of
    /// its second, so a cooldown may end up to a second sooner than in the
    /// arena it came from. Entries of the wrong form are left out. Returns
    /// `false` if `pid` is not here.
    pub fn set_run_state(&mut self, pid: i64, state: &J) -> bool {
        let clock = self.clock;
        let Some(p) = self.players.get_mut(&pid) else {
            return false;
        };
        p.last = fields(&state["last_end"])
            .filter_map(|(q, v)| {
                let t = v.as_i64()?.saturating_sub(clock).saturating_mul(100);
                Some((q.clone(), t))
            })
            .collect();
        p.day = fields(&state["day"])
            .filter_map(|(q, v)| Some((q.clone(), v.as_i64()?)))
            .collect();
        p.xp_day = fields(&state["xp_day"])
            .flat_map(|(q, rewards)| {
                fields(rewards)
                    .filter_map(move |(i, v)| Some(((q.clone(), i.parse().ok()?), v.as_i64()?)))
            })
            .collect();
        true
    }

    /// Replace the ledger fields the zone owns: `level`, `xp`, `credits`,
    /// `flags`, `standing`, `quests`, `titles`, `looks`, `banners`, `wearing`
    /// and `items`. Only the fields `data` has are replaced, and one of the
    /// wrong form gets its default, as in an input player. The engine's own
    /// run state (repeat times, daily XP and `records`) is kept. Returns
    /// `false` if `pid` is not here.
    pub fn set_player_data(&mut self, pid: i64, data: &J) -> bool {
        let Some(p) = self.players.get_mut(&pid) else {
            return false;
        };
        let defaults = Player::new(pid, json!({ "pid": pid })).data;
        for k in LEDGER {
            if let Some(v) = data.get(k) {
                let d = &defaults[k];
                p.data[k] = if v.is_null()
                    || (d.is_array() && !v.is_array())
                    || (d.is_object() && !v.is_object())
                {
                    d.clone()
                } else {
                    v.clone()
                };
            }
        }
        true
    }

    /// Set the arena's clock, in whole seconds since the Unix epoch, as of the
    /// current tick; it then advances with the ticks, one second per 100 ticks
    /// counted from the engine's start, so the next second may come sooner
    /// than 100 ticks after the call. A host sets it before the first
    /// [Engine::step], as `run_quest`'s `clock`, and may set it again to
    /// follow the real time for `daily` repeats. A value within `tick / 100`
    /// of `i64::MIN` saturates, as a hostile `clock` input does.
    pub fn set_clock(&mut self, unix_seconds: i64) {
        self.clock = unix_seconds.saturating_sub(self.tick / 100);
    }

    /// Sets the arena's spectator frequency (npc 0.17.0), as `run_quest`'s
    /// `spec_freq`; 8025 until set. A host sets it from the arena's settings
    /// and again when they change. A party starting from then on picks no
    /// player on it, and a starter on it takes part alone.
    pub fn set_spec_freq(&mut self, freq: i64) {
        self.spec_freq = freq;
    }

    fn update_input(&mut self, e: &mut J) -> bool {
        let pid = n(&e["pid"]);
        let kind = s(&e["ev"]);
        // npc 0.10.0: an entry whose ev lists npc, naming an index the run has
        // not made yet, does nothing; npc 0.11.0: nor does one naming an index
        // it has forgotten, or a second death of an NPC already dead
        if crate::run_input::quest_needs(kind).contains(&"npc")
            && let Some(i) = e["npc"].as_u64()
        {
            let Some(x) = usize::try_from(i).ok().and_then(|i| self.npcs.get_mut(&i)) else {
                return false;
            };
            if matches!(kind, "npc_death" | "kill") {
                if x.dead {
                    return false;
                }
                x.dead = true;
                x.gone = true;
            }
        }
        // npc 0.20.0: with instance the run keeps each NPC of an id apart; the
        // first entry with one ends the reading of the id as one NPC, and an
        // entry without one naming it then does nothing
        let instance = e["instance"].as_i64();
        // npc 0.24.0: an NPC removed without dying counts no death and fires
        // no trigger; naming a quest spawn's index, or an id the run does
        // not keep, it does nothing
        if kind == "npc_gone" {
            if let Some(id) = e["npc"].as_str()
                && self.known_npcs.contains(id)
            {
                let x = self.named_npcs.entry(id.into()).or_default();
                if let Some(k) = instance {
                    // leaves the living as after a death, until a move or a
                    // health above 0 brings it back afresh
                    x.insts.get_or_insert_default().die(k);
                } else if x.insts.is_none() {
                    // an id read as one NPC: full health, no position, and
                    // dead for the next death
                    x.hp = crate::engine::PPM;
                    x.pos = None;
                    x.dead = true;
                }
            }
            return false;
        }
        if matches!(kind, "npc_move" | "npc_hp" | "kill" | "npc_death")
            && let Some(id) = e["npc"].as_str()
            && self.known_npcs.contains(id)
        {
            let x = self.named_npcs.entry(id.into()).or_default();
            if let Some(k) = instance {
                let insts = x.insts.get_or_insert_default();
                let old = insts.lowest();
                let dead = insts.is_dead(k);
                match kind {
                    "npc_move" => {
                        // brought back, it starts afresh, as a new NPC with that number
                        if dead {
                            insts.revive(k);
                        }
                        let one = insts.living.entry(k).or_insert((None, crate::engine::PPM));
                        one.0 = Some((n(&e["x"]), n(&e["y"])));
                        return false;
                    }
                    "npc_hp" => {
                        let new = fixed(&e["hp"]);
                        if dead && new > 0 {
                            insts.revive(k);
                        }
                        // a dead one's health is not read
                        if !insts.is_dead(k) {
                            insts
                                .living
                                .entry(k)
                                .or_insert((None, crate::engine::PPM))
                                .1 = new;
                        }
                        e["old"] = old.into();
                        e["new"] = insts.lowest().into();
                        return true;
                    }
                    _ => {
                        // each instance's death counts once
                        if dead {
                            return false;
                        }
                        insts.die(k);
                    }
                }
            } else if x.insts.is_some() {
                return false;
            }
        }
        // npc 0.13.0: an NPC id the run keeps is dead after a death, and a
        // second one does nothing until a report brings it back; entries apply
        // in input order, within a tick too
        if matches!(kind, "npc_death" | "kill")
            && instance.is_none()
            && let Some(id) = e["npc"].as_str()
            && self.known_npcs.contains(id)
        {
            let x = self.named_npcs.entry(id.into()).or_default();
            if x.dead {
                return false;
            }
            x.dead = true;
        }
        if let Some(p) = self.players.get_mut(&pid) {
            match kind {
                "death" => p.alive = false,
                "respawn" => p.alive = true,
                "ship_change" => p.data["ship"] = e["ship"].clone(),
                // npc 0.17.0: matched on from now on; an attempt's party stays
                "freq_change" => p.data["freq"] = e["freq"].clone(),
                "enter_arena" => p.present = true,
                "leave_arena" => self.leave(pid),
                _ => (),
            }
        }
        // npc 0.19.0: a death, a ship or team change and leaving end the
        // player's carry of any ball or flag, with no ball_drop or flag_drop
        if matches!(
            kind,
            "death" | "ship_change" | "freq_change" | "leave_arena"
        ) {
            for (_, c) in self.balls.values_mut() {
                if *c == Some(pid) {
                    *c = None;
                }
            }
        }
        match kind {
            "world" => {
                self.flag(s(&e["flag"]), e["set"] != false, None);
                return false;
            }
            "npc_move" | "npc_hp" => {
                // npc 0.12.0: an NPC reported by id is kept only for the ids
                // the pack defines or its quests name; an npc_hp gives it no
                // position, and one for any other id reads its old health as full
                let mut other = Named::default();
                let hp = if let Some(id) = e["npc"].as_str() {
                    let x = if self.known_npcs.contains(id) {
                        self.named_npcs.entry(id.into()).or_default()
                    } else {
                        &mut other
                    };
                    // npc 0.13.0: a move, or health above 0, brings a dead id back
                    if kind == "npc_move" {
                        x.pos = Some((n(&e["x"]), n(&e["y"])));
                        x.dead = false;
                        return false;
                    }
                    let new = fixed(&e["hp"]);
                    if new > 0 {
                        x.dead = false;
                    }
                    &mut x.hp
                } else if let Some(x) = e["npc"]
                    .as_u64()
                    .and_then(|i| self.npcs.get_mut(&(i as usize)))
                {
                    if kind == "npc_move" {
                        x.pos = (n(&e["x"]), n(&e["y"]));
                        return false;
                    }
                    &mut x.hp
                } else {
                    return false;
                };
                e["old"] = (*hp).into();
                *hp = fixed(&e["hp"]);
                e["new"] = (*hp).into();
            }
            "ball_carry" | "flag_pickup" | "ball_drop" | "flag_drop" | "ball_goal"
            | "flag_lost" | "ball_lost" => {
                // a ball entry is checked by its `ball`, a flag entry by its
                // `flag`
                let flag = matches!(kind, "flag_pickup" | "flag_drop" | "flag_lost");
                let index = if flag { &e["flag"] } else { &e["ball"] };
                // npc 0.21.0: a ball entry naming a spawned flag's index does
                // nothing; npc 0.22.0: nor one naming an index no spawn has
                // reported. The arena's own balls are reported apart.
                if !flag && let Some(i) = index.as_u64() {
                    let i = usize::try_from(i).unwrap_or(usize::MAX);
                    let arena = (super::ARENA_BALL..super::ARENA_BALL + 256).contains(&i);
                    if !arena && (i >= self.balls_made || self.flags_made.contains(i)) {
                        return false;
                    }
                }
                // npc 0.23.0: the mirror for flags; a flag entry naming a
                // spawned ball's index, or an index no spawn has made, does
                // nothing; npc 0.25.0: the arena's own flags are always valid
                if flag && let Some(i) = index.as_u64() {
                    let i = usize::try_from(i).unwrap_or(usize::MAX);
                    let arena = (super::ARENA_FLAG..super::ARENA_FLAG + 256).contains(&i);
                    if !arena && (i >= self.balls_made || !self.flags_made.contains(i)) {
                        return false;
                    }
                }
                // npc 0.19.0: the arena's own ball, kept from its first report;
                // npc 0.25.0: and its own flag; only ids 0–255, so no report
                // can grow the map without bound
                let own = if flag {
                    super::ARENA_FLAG
                } else {
                    super::ARENA_BALL
                };
                if let Some(i) = index.as_u64().and_then(|i| usize::try_from(i).ok())
                    && (own..own + 256).contains(&i)
                {
                    self.balls.entry(i).or_insert((super::NO_ATTEMPT, None));
                }
                // npc 0.27.0: the carry moved is that of the member the entry's
                // kind reads, whatever else it gives.
                // npc 0.26.0: a flag_lost ends the flag's carry, whoever
                // carries it, as a flag_drop does, and fires no trigger;
                // npc 0.27.0: so does a ball_lost for a ball
                if let Some((_, b)) = index
                    .as_u64()
                    .and_then(|i| self.balls.get_mut(&(i as usize)))
                {
                    *b = matches!(kind, "ball_carry" | "flag_pickup").then_some(pid);
                }
                if matches!(kind, "flag_lost" | "ball_lost") {
                    return false;
                }
            }
            _ => (),
        }
        true
    }
    pub(super) fn flag(&mut self, key: &str, set: bool, end: Option<i64>) {
        let changed = if set {
            self.world.insert(key.into(), end).is_none()
        } else {
            self.world.remove(key).is_some()
        };
        if changed {
            self.emit("world", json!({"flag":key,"set":set}));
            self.next.push(json!({"ev":"world","flag":key,"set":set}))
        }
    }
    /// Advance one tick, consuming the supplied trigger fields in input order.
    pub fn step(&mut self, inputs: impl IntoIterator<Item = Trigger>) {
        self.step_rows(inputs.into_iter().map(Trigger::into_row))
    }

    /// Set a live player's pixel position, replacing any prerecorded track.
    pub fn set_position(&mut self, pid: Pid, x: i64, y: i64) {
        if let Some(p) = self.players.get_mut(&pid) {
            p.track.clear();
            p.pos = (x, y);
        }
    }

    fn step_rows(&mut self, inputs: impl IntoIterator<Item = J>) {
        for a in &mut self.running {
            a.entries = 0;
        }
        let mut events = std::mem::take(&mut self.next);
        events.sort_by_key(|e| e["ev"] == "world");
        for p in self.players.values_mut() {
            p.update(self.tick)
        }
        for mut e in inputs {
            if self.update_input(&mut e) {
                events.push(e)
            }
        }
        let expired: Vec<_> = self
            .world
            .iter()
            .filter(|(_, t)| t.is_some_and(|t| t <= self.tick))
            .map(|(k, _)| k.clone())
            .collect();
        for f in expired {
            self.flag(&f, false, None)
        }
        let mut areas: Set<_> = self.areas.iter().filter(|k| !k.starts_with('@')).collect();
        for a in &self.running {
            if !a.anchor.is_empty() {
                areas.insert(&a.anchor);
            }
        }
        for (&pid, p) in &self.players {
            if !p.present {
                continue;
            }
            for &area in &areas {
                let now = p.alive && self.contains(area, p.pos);
                let key = (pid, area.clone());
                let changed = if now {
                    self.inside.insert(key)
                } else {
                    self.inside.remove(&key)
                };
                if changed {
                    events.push(json!({"ev":if now{"enter"}else{"leave"},"pid":pid,"region":area}))
                }
            }
        }
        for _ in 0..self.queue.len() {
            if let Some((id, m)) = self.queue.pop_front()
                && let Some(q) = self.quests.get(&id).cloned()
            {
                self.start(q, Some(m))
            }
        }
        let quests: Vec<_> = self.quests.values().cloned().collect();
        for q in quests {
            let start = &q["start"];
            if start["on"] == "schedule" {
                let id = s(&q["id"]);
                if self.schedule[id] == self.tick {
                    self.schedule(id, start);
                    self.start(q, None)
                }
                continue;
            }
            for e in &events {
                let matches = if start["talk"].is_string() {
                    e["ev"] == "talk" && e["npc"] == start["talk"] && e["node"] == start["node"]
                } else {
                    self.matches(None, start, e)
                };
                if matches {
                    // npc 0.12.0: a kill's death, like an npc_death entry, has no player
                    let pid = e["pid"].as_i64().filter(|_| start["on"] != "npc_death");
                    if pid.is_none() && yes(&q["auto_join"]) {
                        let ids: Vec<_> = self
                            .players
                            .iter()
                            .filter(|(_, p)| p.present && p.alive)
                            .map(|(&m, _)| m)
                            .collect();
                        for m in ids {
                            self.start(q.clone(), Some(m))
                        }
                    } else {
                        self.start(q.clone(), pid)
                    }
                }
            }
            for e in &events {
                if e["ev"] == "start_quest" && e["quest"] == q["id"] {
                    self.start(q.clone(), e["pid"].as_i64())
                }
            }
        }
        for i in 0..self.running.len() {
            let slot = self.running[i].reservation();
            let mut a = std::mem::replace(&mut self.running[i], slot);
            if !a.done {
                self.advance(&mut a, &events)
            }
            self.running[i] = a;
        }
        self.running.retain(|a| !a.done);
        self.free();
        self.tick += 1;
    }
}

/// Run a checked pack through the inclusive final tick.
///
/// `file_packs` (npc 0.36.0) is [`Engine::set_file_packs`] for the run.
///
/// An input that is not in the forms npc 0.9.0 gives, a pack that is not
/// valid, a malformed region no pack place hides, or `ticks` above
/// [MAX_TICKS], is refused with `{ "error": "bad_input" }` (npc 0.8.0).
pub fn run_quest_json(input: &J) -> J {
    let refused = || json!({ "error": "bad_input" });
    if crate::run_input::check(input, true).is_err() {
        return refused();
    }
    let ticks = match input["ticks"].as_i64().filter(|&t| t <= MAX_TICKS) {
        Some(t) => t,
        None => return refused(),
    };
    let Ok(engine) = Engine::new(input) else {
        return refused();
    };
    run(engine, input, ticks)
}

// The ledger fields the zone owns, which [Engine::set_player_data] replaces.
pub(super) const LEDGER: [&str; 11] = [
    "level", "xp", "credits", "flags", "standing", "quests", "titles", "looks", "banners",
    "wearing", "items",
];

// Step an engine through a run input's script for `ticks`, and give the
// run_quest output.
pub(super) fn run(mut engine: Engine, input: &J, ticks: i64) -> J {
    let mut script = list(&input["script"]).to_vec();
    script.sort_by_key(|e| n(&e["tick"]));
    // npc 0.19.0: an arena ball by its id, as a host gives it, in the
    // entries that may name one. A raw `ball` or `flag` at or past
    // ARENA_BALL is only an index no spawn has reported, as the spec reads
    // it: only `arena_ball` and `arena_flag` name the arena's own. (The host
    // API, with no such members, passes the arena's own by those indices.)
    for e in &mut script {
        let kind = s(&e["ev"]).to_owned();
        for m in ["ball", "flag"] {
            if e[m].as_u64().is_some_and(|i| i >= super::ARENA_BALL as u64) {
                e[m] = u64::MAX.into();
            }
        }
        // npc 0.27.0: and in a ball_lost
        if matches!(
            kind.as_str(),
            "ball_carry" | "ball_drop" | "ball_goal" | "ball_lost"
        ) && let Some(id) = e["arena_ball"].as_u64()
        {
            e["ball"] = (super::ARENA_BALL as u64 + id).into();
        }
        // npc 0.25.0: and an arena flag by its id; npc 0.26.0: and in a flag_lost
        if matches!(kind.as_str(), "flag_pickup" | "flag_drop" | "flag_lost")
            && let Some(id) = e["arena_flag"].as_u64()
        {
            e["flag"] = (super::ARENA_FLAG as u64 + id).into();
        }
    }
    let mut entries = script.into_iter().peekable();
    for t in 0..=ticks {
        engine.step_rows(std::iter::from_fn(|| {
            entries.next_if(|e| n(&e["tick"]) == t)
        }));
    }
    json!({"events":engine.log.into_iter().map(Event::into_json).collect::<Vec<_>>(),"players":engine.players.values().map(Player::summary).collect::<Vec<_>>(),"world":engine.world.keys().collect::<Vec<_>>()})
}
