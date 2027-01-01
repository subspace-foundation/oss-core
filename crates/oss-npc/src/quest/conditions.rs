use super::*;
use crate::engine::PPM;

fn tokens(mut text: &str) -> Vec<&str> {
    let mut out = vec![];
    while !text.trim_start().is_empty() {
        text = text.trim_start();
        let end = text
            .find(['(', ')', ' ', '<', '>', '=', '!', '\t', '\n', '\r'])
            .unwrap_or(text.len());
        let len = if end > 0 {
            end
        } else if ["!=", "<=", ">="].iter().any(|op| text.starts_with(op)) {
            2
        } else {
            1
        };
        out.push(&text[..len]);
        text = &text[len..];
    }
    out
}

impl Engine {
    /// Sets the pack each pack path belongs to, when the pack is several
    /// packs merged: pack path (such as `server/quests/patrol.quest.toml`)
    /// to pack id; a path not in it is the input's `pack_id`'s. A quest keys
    /// a bare faction and flag, in its conditions and rewards, by the pack
    /// of its file: a standing as `<pack_id>/<faction>`, a flag bare for the
    /// input's `pack_id` and as `<pack_id>/<flag>` for any other pack, in the
    /// players' data and in the events. The faction an `npc_attitude` action
    /// names is keyed as a flag is, in its `action` event, so the host turns
    /// only that pack's NPCs of the faction. A title or look it grants, and
    /// a title its `title:` condition reads, is bare for the input's
    /// `pack_id` and `<pack_id>:<id>` for any other pack (npc 0.36.0). A
    /// banner it grants by a full `<banner pack>/<key>` is given as it is; by
    /// a bare key, it is resolved among the pack's `uses_banners` for the
    /// input's `pack_id`, and given as `<pack_id>:<key>` for any other pack,
    /// for the host to resolve among that pack's `uses_banners` (npc
    /// 0.38.0). When none of them has the key, or more than one does, it
    /// names no banner, and the host grants nothing for that `grant` event
    /// (npc 0.39.0). The pack check in [`Engine::new`] leaves such a key
    /// unresolved only when the input's own `file_packs` names the file
    /// ([`crate::check::CheckContext::foreign_files`]): it runs before this
    /// is called. Fails, changing nothing, if a value is not a pack id.
    pub fn set_file_packs(&mut self, file_packs: Map<String, String>) -> Result<(), &'static str> {
        if !file_packs
            .values()
            .all(|p| crate::check::fields::is_pack_id(p))
        {
            return Err("pack_id must be a pack id");
        }
        self.file_packs = file_packs;
        Ok(())
    }
    /// The pack of attempt `a`'s quest file.
    fn quest_pack(&self, a: &Attempt) -> &str {
        self.file_packs
            .get(&format!("server/quests/{}.quest.toml", a.name()))
            .unwrap_or(&self.pack)
    }
    pub(super) fn faction(&self, a: &Attempt, arg: &str) -> String {
        if arg.contains('/') {
            arg.into()
        } else {
            format!("{}/{arg}", self.quest_pack(a))
        }
    }
    /// The key of `a`'s quest's flag `flag`, or of the faction an
    /// `npc_attitude` names: bare for the input's own pack, `<pack_id>/<name>`
    /// for another.
    pub(super) fn flag_key(&self, a: &Attempt, flag: &str) -> String {
        let pack = self.quest_pack(a);
        if pack == self.pack {
            flag.into()
        } else {
            format!("{pack}/{flag}")
        }
    }
    /// The name of `a`'s quest's title or look `id` (npc 0.36.0): bare for
    /// the input's own pack, `<pack_id>:<id>` for another.
    pub(super) fn item_key(&self, a: &Attempt, id: &str) -> String {
        let pack = self.quest_pack(a);
        if pack == self.pack {
            id.into()
        } else {
            format!("{pack}:{id}")
        }
    }
    /// The name of banner `key` that `a`'s quest grants (npc 0.38.0): a full
    /// `<banner pack>/<key>` as it is; a bare key resolved among the pack's
    /// `uses_banners` in the input's own pack's quest, else bare; in another
    /// pack's quest `<pack_id>:<key>`, for the host to resolve among that
    /// pack's `uses_banners`.
    pub(super) fn banner_key(&self, a: &Attempt, key: &str) -> String {
        if key.contains('/') {
            return key.into();
        }
        let pack = self.quest_pack(a);
        if pack == self.pack {
            self.banners.get(key).cloned().unwrap_or_else(|| key.into())
        } else {
            format!("{pack}:{key}")
        }
    }
    /// Evaluate a checked dialogue condition outside an attempt. It has no
    /// quest file, so a bare faction or flag in it is the input's `pack_id`'s
    /// whatever [`Engine::set_file_packs`] says.
    pub fn dialogue_condition(&mut self, text: &str, pid: i64) -> bool {
        self.condition(
            text,
            &Attempt {
                q: Rc::new(json!({"id":"none"})),
                since: self.tick,
                ..Default::default()
            },
            Some(pid),
        )
    }
    pub(super) fn condition(&mut self, text: &str, a: &Attempt, pid: Option<Pid>) -> bool {
        if text.is_empty() {
            return true;
        }
        let words = tokens(text);
        let mut rest = words.as_slice();
        self.expression(&mut rest, a, pid, 0)
    }
    fn expression(
        &mut self,
        words: &mut &[&str],
        a: &Attempt,
        pid: Option<Pid>,
        priority: u8,
    ) -> bool {
        let Some((&word, tail)) = words.split_first() else {
            return false;
        };
        *words = tail;
        let mut value = match word {
            "not" => !self.expression(words, a, pid, 3),
            "(" => {
                let v = self.expression(words, a, pid, 0);
                if words.first() == Some(&")") {
                    *words = &words[1..]
                }
                v
            }
            _ => {
                let (name, arg) = word.split_once(':').unwrap_or((word, ""));
                let p = pid.and_then(|m| self.players.get(&m));
                let data = p.map_or(&J::Null, |p| &p.data);
                let stats = pid
                    .and_then(|m| a.stats.get(&m))
                    .copied()
                    .unwrap_or_default();
                match name {
                    "alive" => p.is_some_and(|p| p.alive),
                    "flag" => {
                        let flag = self.flag_key(a, arg);
                        list(&data["flags"]).iter().any(|v| *v == flag)
                    }
                    "title" => {
                        let title = self.item_key(a, arg);
                        list(&data["titles"]).iter().any(|v| *v == title)
                    }
                    "world" => self.world.contains_key(arg),
                    "in" => p.is_some_and(|p| self.contains(a.area(arg), p.pos)),
                    "chance" => {
                        self.rng.below(&format!("chance:{}", a.name()), 100)
                            < arg.parse().unwrap_or(0)
                    }
                    "script" => self.scripts.condition(arg).unwrap_or(false),
                    _ => {
                        let [op, rhs, tail @ ..] = *words else {
                            return false;
                        };
                        *words = tail;
                        if name == "quest" {
                            (data["quests"][arg].as_str().unwrap_or("none") == *rhs) == (*op == "=")
                        } else {
                            let lhs = match name {
                                "level" | "ship" => n(&data[name]).saturating_mul(PPM),
                                "items" => n(&data["items"][arg]).saturating_mul(PPM),
                                "standing" => {
                                    n(&data["standing"][self.faction(a, arg)]).saturating_mul(PPM)
                                }
                                "hits_taken" => stats[0] * PPM,
                                "deaths" => stats[1] * PPM,
                                "carried" => stats[2] * 10000,
                                "elapsed" => (self.tick - a.since) * 10000,
                                "party" => a.members.len() as i64 * PPM,
                                "hour" => self.now().div_euclid(3600).rem_euclid(24) * PPM,
                                "team_count" => {
                                    self.players
                                        .values()
                                        .filter(|p| {
                                            p.present
                                                && p.alive
                                                && (arg == "arena"
                                                    || self.contains(a.area(arg), p.pos))
                                        })
                                        .count() as i64
                                        * PPM
                                }
                                "npc_hp" => a
                                    .refs
                                    .get(arg)
                                    .and_then(|i| self.npcs.get(i))
                                    .map_or(0, |x| x.hp),
                                _ => return false,
                            };
                            let rhs = ppm(&Value::Str((*rhs).into()));
                            match *op {
                                "<" => lhs < rhs,
                                ">" => lhs > rhs,
                                "<=" => lhs <= rhs,
                                ">=" => lhs >= rhs,
                                "!=" => lhs != rhs,
                                _ => lhs == rhs,
                            }
                        }
                    }
                }
            }
        };
        // Evaluate both sides even when the left side determines the result.
        while let Some(&op) = words.first() {
            let prec = match op {
                "or" => 1,
                "and" => 2,
                _ => break,
            };
            if prec <= priority {
                break;
            }
            *words = &words[1..];
            let rhs = self.expression(words, a, pid, prec);
            value = if op == "and" {
                value && rhs
            } else {
                value || rhs
            };
        }
        value
    }
}
