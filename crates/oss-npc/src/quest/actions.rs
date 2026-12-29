use super::*;
use crate::engine::PPM;

fn size(v: &J, party: usize) -> i64 {
    if let Some(n) = v.as_i64() {
        return n;
    }
    let op = s(v).trim().trim_start_matches("party").trim();
    let n = party as i64;
    let k = op
        .get(1..)
        .unwrap_or_default()
        .trim()
        .parse::<i64>()
        .unwrap_or_default();
    match op.as_bytes().first() {
        Some(b'+') => n.saturating_add(k),
        Some(b'-') => n.saturating_sub(k),
        Some(b'*') => n.saturating_mul(k),
        _ => n,
    }
    .clamp(1, 16)
}

impl Engine {
    fn subst(&self, a: &Attempt, v: &J) -> J {
        let names = a
            .members
            .iter()
            .map(|m| s(&self.players[m].data["name"]))
            .collect::<Vec<_>>()
            .join(", ");
        s(v).replace("$player", &names).into()
    }
    pub(super) fn actions(&mut self, a: &mut Attempt, actions: &J) {
        for (i, x) in list(actions).iter().enumerate() {
            let kind = s(&x["do"]);
            if a.done && matches!(kind, "stage" | "complete" | "fail") {
                continue;
            }
            let mut row = x.clone();
            if let Some(fields) = row.as_object_mut() {
                fields.retain(|_, v| !v.is_null());
            }
            row["inst"] = a.id.into();
            let reference = format!("@{}", s(&x["ref"]));
            match kind {
                "complete" => return self.end(a, true, J::Null),
                "fail" => {
                    let extra = if yes(&x["silent"]) {
                        json!({"silent":true})
                    } else if !s(&x["text"]).is_empty() {
                        json!({"text":self.subst(a,&x["text"])})
                    } else {
                        J::Null
                    };
                    return self.end(a, false, extra);
                }
                "stage" => {
                    self.emit("action", row);
                    return self.goto(a, s(&x["to"]));
                }
                "start" => {
                    self.emit("action", row);
                    if let Some(q) = self.quests.get(s(&x["quest"])).cloned() {
                        for &m in &a.members {
                            self.start(q.clone(), Some(m))
                        }
                    }
                    continue;
                }
                "spawn" | "spawn_group" => {
                    let first = self.spawned;
                    let count = if kind == "spawn" {
                        1
                    } else {
                        size(&x["size"], a.members.len())
                    };
                    let pos = self.point(a, &x["at"]).unwrap_or_default();
                    for _ in 0..count {
                        let spawn = Spawn {
                            pos,
                            id: s(&x["npc"]).into(),
                            hp: PPM,
                            inst: Some(a.id),
                            gone: false,
                            dead: false,
                        };
                        self.npcs.insert(self.spawned, spawn);
                        self.spawned += 1;
                    }
                    if kind == "spawn_group" {
                        row["size"] = count.into();
                        row["index"] = json!((first..self.spawned).collect::<Vec<_>>())
                    } else {
                        row["index"] = first.into();
                        if x["ref"].is_string() {
                            a.refs.insert(reference, first);
                        }
                    }
                }
                "spawn_ball" | "spawn_flag" => {
                    let index = self.balls_made;
                    self.balls.insert(index, (a.id, None));
                    self.balls_made += 1;
                    if kind == "spawn_flag" {
                        self.flags_made.insert(index);
                    }
                    row["index"] = index.into();
                    if x["ref"].is_string() {
                        a.refs.insert(reference, index);
                    }
                }
                "timer" => {
                    let name = s(&x["name"]);
                    let delay = 100 * n(&x["s"]);
                    if yes(&x["stop"]) {
                        a.timers.remove(name);
                    } else {
                        a.timers.insert(
                            name.into(),
                            (self.tick + delay, if yes(&x["repeat"]) { delay } else { 0 }),
                        );
                    }
                }
                "world_flag" => {
                    let flag = s(&x["flag"]);
                    self.flag(
                        flag,
                        yes(&x["set"]),
                        x["for"].as_i64().map(|dt| self.tick + 100 * dt),
                    );
                    if x["until"] == "next_event" {
                        self.until
                            .entry(a.name().into())
                            .or_default()
                            .push(flag.into())
                    }
                }
                "signal" => self.next.push(json!({"ev":"signal","name":x["name"]})),
                "banner" | "message" => row["text"] = self.subst(a, &x["text"]),
                "despawn" | "npc_path" | "npc_state" | "bark" | "npc_attitude" => {
                    // a faction is the quest's pack's, keyed as a flag is
                    if kind == "npc_attitude"
                        && let Some(f) = x["faction"].as_str()
                    {
                        row["faction"] = self.flag_key(a, f).into();
                    }
                    if s(&x["npc"]).starts_with('@') {
                        let index = a.refs.get(s(&x["npc"])).copied();
                        row["index"] = json!(index);
                        if kind == "despawn"
                            && let Some(i) = index
                            && let Some(npc) = self.npcs.get_mut(&i)
                        {
                            npc.gone = true;
                        }
                    }
                }
                "set_flag" | "clear_flag" | "unlock" | "give_xp" | "give_credits" | "give_item"
                | "take_item" | "standing" | "title" | "look" | "grant_banner" | "loot"
                | "record" => {
                    for &pid in &a.members {
                        self.reward(a, x, i, pid)
                    }
                    continue;
                }
                _ => (),
            }
            for k in ["at", "to"] {
                if s(&row[k]).starts_with('@') {
                    row[k] = a.anchor.clone().into()
                }
            }
            self.emit("action", row)
        }
    }

    fn reward(&mut self, a: &Attempt, x: &J, i: usize, pid: Pid) {
        let quest = a.name();
        let day = self.day();
        let kind = s(&x["do"]);
        let amount = n(&x["amount"]);
        let self_flag = self.flag_key(a, s(&x["flag"]));
        let Some(p) = self.players.get_mut(&pid) else {
            return;
        };
        match kind {
            "set_flag" | "clear_flag" | "unlock" => {
                let Some(flags) = p.data["flags"].as_array_mut() else {
                    return;
                };
                let flag = &J::from(self_flag);
                let set = kind != "clear_flag";
                if flags.contains(flag) == set {
                    return;
                }
                if set {
                    flags.push(flag.clone())
                } else {
                    flags.retain(|v| v != flag)
                }
                self.emit("flag", json!({"pid":pid,"flag":flag,"set":set}))
            }
            "give_xp" | "give_credits" => {
                if yes(&x["once_per_day"]) && p.xp_day.insert((quest.into(), i), day) == Some(day) {
                    return;
                }
                let key = &kind[5..];
                let total = n(&p.data[key]).saturating_add(amount);
                p.data[key] = total.into();
                self.emit(
                    key,
                    json!({"pid":pid,"amount":amount,"quest":quest,"total":total}),
                )
            }
            "take_item" | "give_item" => {
                let item = s(&x["item"]);
                let have = n(&p.data["items"][item]);
                let count = n(&x["count"]);
                let (count, total) = if kind == "take_item" {
                    let take = have.min(count);
                    (take.saturating_neg(), have.saturating_sub(take))
                } else {
                    (count, have.saturating_add(count))
                };
                p.data["items"][item] = total.into();
                self.emit("item", json!({"pid":pid,"item":item,"count":count}))
            }
            "standing" => {
                let faction = self.faction(a, s(&x["faction"]));
                let Some(p) = self.players.get_mut(&pid) else {
                    return;
                };
                let v = &mut p.data["standing"][&faction];
                let value = n(v).saturating_add(amount).clamp(-1000, 1000);
                *v = value.into();
                self.emit(
                    "standing",
                    json!({"pid":pid,"faction":faction,"amount":amount,"value":value}),
                )
            }
            "record" => {
                let board = s(&x["board"]);
                let ms = (self.tick - a.start) * 10;
                let v = &mut p.data["records"][board];
                let best = v.as_i64().unwrap_or(ms).min(ms);
                *v = best.into();
                self.emit(
                    "record",
                    json!({"pid":pid,"quest":quest,"board":board,"ms":ms,"best":best}),
                )
            }
            "loot" => self.loot(a, pid, s(&x["table"])),
            "look" => {
                let item = self.item_key(a, s(&x["id"]));
                self.grant(pid, "skin", "looks", &item)
            }
            "title" | "grant_banner" => {
                if kind == "title" {
                    let item = self.item_key(a, s(&x["id"]));
                    self.grant(pid, "title", "titles", &item)
                }
                if let Some(key) = x["banner"].as_str() {
                    let item = self.banners.get(key).cloned().unwrap_or_else(|| key.into());
                    self.grant(pid, "banner", "banners", &item)
                }
            }
            _ => (),
        }
    }
    fn grant(&mut self, pid: Pid, kind: &str, pool: &str, item: &str) {
        let Some(p) = self.players.get_mut(&pid).map(|p| &mut p.data) else {
            return;
        };
        let Some(items) = p[pool].as_array_mut() else {
            return;
        };
        if items.iter().any(|v| v == item) {
            return;
        }
        items.push(item.into());
        let mut row = json!({"pid":pid,"kind":kind,"item":item});
        if kind == "banner" && p["wearing"] == "still" {
            p["wearing"] = item.into();
            row["worn"] = true.into()
        }
        self.emit("grant", row)
    }
    fn loot(&mut self, a: &Attempt, pid: Pid, table: &str) {
        let mode = self.values.get("loottable").map_or("", s);
        if mode == "off" {
            return;
        }
        let data = self.loot[table].clone();
        let variant = if mode == "generous" {
            &data["variants"]["generous"]
        } else {
            &J::Null
        };
        let scale = |key: &str| {
            if variant[key].is_null() {
                PPM
            } else {
                fixed(&variant[key])
            }
        };
        let ls = self
            .values
            .get("lootscale")
            .filter(|v| v.is_number() && (0..=5 * PPM).contains(&fixed(v)))
            .map_or(PPM, fixed);
        for d in list(&data["drops"]) {
            let need =
                (fixed(&d["chance"]) * ls / PPM * scale("chance_scale") / PPM).min(PPM) * 100 / PPM;
            let roll = 1 + self.rng.below(&format!("loot:{}", a.name()), 100);
            let won = roll <= need;
            let (kind, amount) = if !d["points"].is_null() {
                ("points", n(&d["points"]) * scale("points_scale") / PPM)
            } else if !d["credits"].is_null() {
                ("credits", n(&d["credits"]) * scale("credits_scale") / PPM)
            } else {
                ("item", n(&d["count"]))
            };
            let mut row = json!({"pid":pid,"quest":a.name(),"table":table,"roll":roll,"need":need,"won":won,"kind":kind,"amount":amount});
            if kind == "item" {
                row["item"] = d["item"].clone()
            }
            self.emit("loot", row);
            if won && kind != "points" {
                self.reward(a,&json!({"do":if kind=="item"{"give_item"}else{"give_credits"},"amount":amount,"count":amount,"item":d["item"]}),0,pid)
            }
        }
    }
}
