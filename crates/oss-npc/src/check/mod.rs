//! `check_npc_pack`: the pack checker of the npc page (spec/npc.md), ported
//! from the reference model the npc conformance vectors are generated from.
//!
//! The checker reads each file of a pack, in a fixed order (places, rewards,
//! loot tables, NPCs, spawners, quests), and reports the first error of each
//! file or else its warnings. It never stops at a broken file: the others are
//! still checked, against what the valid files define.

pub(crate) mod fields;
mod npc;
mod quest;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use serde_json::json;

use crate::value::{Value, fmt, fmt_num};

/// How bad a [`Problem`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    /// The pack is not valid.
    Error,
    /// The pack is valid, but something in it is probably a mistake.
    Warning,
}

impl Severity {
    /// `"error"` or `"warning"`.
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
        }
    }
}

/// One problem the checker found.
#[derive(Debug, Clone, PartialEq)]
pub struct Problem {
    /// The problem's code, such as `missing_field`.
    pub code: &'static str,
    /// Error or warning.
    pub severity: Severity,
    /// The pack path of the file, or `None` for a problem of the input.
    pub file: Option<String>,
    /// The field, such as `skill[0].steps[1].weapon`, when there is one.
    pub field: Option<String>,
    /// The message the npc page gives for the code.
    pub message: String,
}

impl Problem {
    /// The problem as the conformance vectors write it.
    pub fn to_json(&self) -> serde_json::Value {
        json!({
            "code": self.code,
            "severity": self.severity.as_str(),
            "file": self.file,
            "where": self.field,
            "message": self.message,
        })
    }
}

/// A pack's files: pack path (such as `server/npcs/drone.npc.toml`) to text.
#[derive(Debug, Clone, Default)]
pub struct NpcPack {
    /// The files, by pack path.
    pub files: BTreeMap<String, String>,
}

/// The most a pack archive may hold, compressed: 4 MiB (the pack format's `too_large`).
pub const PACK_MAX_BYTES: u64 = 4 * 1024 * 1024;
/// The most files a pack may hold, counting `manifest.toml` (`too_many_files`).
pub const PACK_MAX_FILES: usize = 256;
/// The most a pack may unpack to: 16 MiB (`too_large_unpacked`).
pub const PACK_MAX_UNPACKED: u64 = 16 * 1024 * 1024;

impl NpcPack {
    /// Checks the pack format's limits on extracted files: at most
    /// [`PACK_MAX_FILES`] files (the files given, plus the archive's
    /// `manifest.toml`) and at most [`PACK_MAX_UNPACKED`] bytes in all.
    ///
    /// The checker reads files that are already extracted, so it cannot see the
    /// archive: refusing an archive over [`PACK_MAX_BYTES`], and stopping an
    /// unpack before it passes these limits, is the caller's job (the pack
    /// format's reader does it). This helper is for callers that are handed
    /// files some other way, and should run before [`check()`].
    pub fn within_limits(&self) -> Result<(), Problem> {
        let n = self.files.len() + 1;
        if n > PACK_MAX_FILES {
            return Err(limit_problem(
                "too_many_files",
                format!("The pack has {n} files; packs may have at most {PACK_MAX_FILES}."),
            ));
        }
        let bytes: u64 = self.files.values().map(|t| t.len() as u64).sum();
        if bytes > PACK_MAX_UNPACKED {
            return Err(limit_problem(
                "too_large_unpacked",
                format!(
                    "The pack unpacks to {bytes} bytes; packs may unpack to at most 16 MiB ({PACK_MAX_UNPACKED} bytes)."
                ),
            ));
        }
        Ok(())
    }
}

fn limit_problem(code: &'static str, message: String) -> Problem {
    Problem {
        code,
        severity: Severity::Error,
        file: None,
        field: None,
        message,
    }
}

/// Reads a pack from its files. Nothing is checked until [`check()`], and the
/// pack format's size limits are checked only by [`NpcPack::within_limits`].
pub fn parse_pack(files: impl IntoIterator<Item = (String, String)>) -> NpcPack {
    NpcPack {
        files: files.into_iter().collect(),
    }
}

/// A setting a pack declares in its module schema, as far as the checker reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct SettingDecl {
    /// The key, such as `BossHp`.
    pub key: String,
    /// The type: `int`, `number`, `bool`, `choice`, `text`, `region`, `point` or `path`.
    pub kind: String,
    /// The lowest value, for number settings.
    pub min: Option<f64>,
    /// The highest value, for number settings.
    pub max: Option<f64>,
}

/// What the zone and the arena tell the checker beyond the pack's files.
#[derive(Debug, Clone)]
pub struct CheckContext {
    /// The settings the pack declares.
    pub settings: Vec<SettingDecl>,
    /// The map's region names, or `None` when there is no map to check against.
    pub regions: Option<BTreeSet<String>>,
    /// The arena's reserved ship types (empty: no check).
    pub reserved_ships: Vec<Value>,
    /// The most projectiles an NPC may fire in one second before a warning.
    pub npc_emit_budget: Value,
    /// The banner packs the zone has, each with its keys, or `None` when unknown.
    pub banner_packs: Option<BTreeMap<String, BTreeSet<String>>>,
    /// The arena's values for declared settings (used by the engine).
    pub values: BTreeMap<String, Value>,
    /// The problems with the input's `settings` (npc 0.9.0), reported first.
    /// [`CheckContext::from_json`] fills it; the malformed entries are left
    /// out of `settings`.
    pub settings_problems: Vec<Problem>,
    /// The problems with the input's other members (npc 0.9.0): `regions`,
    /// then `files`, `reserved_ships`, `npc_emit_budget` and `banner_packs`,
    /// reported after any `setting_clash`. [`CheckContext::from_json`] fills
    /// it; a malformed value is left out, as if absent.
    pub input_problems: Vec<Problem>,
    /// The quest files of another pack than the arena's, in a pack that is
    /// several packs merged (npc 0.39.0): a bare banner key in one has only
    /// its form checked, not resolved against this pack's `uses_banners`,
    /// since the engine grants it as `<pack_id>:<key>` for the host to
    /// resolve. Empty for a pack checked on its own. `quest::Engine::new`
    /// fills it from its input's `file_packs`.
    pub foreign_files: BTreeSet<String>,
}

impl Default for CheckContext {
    fn default() -> Self {
        CheckContext {
            settings: Vec::new(),
            regions: None,
            reserved_ships: Vec::new(),
            npc_emit_budget: Value::Int(60),
            banner_packs: None,
            values: BTreeMap::new(),
            settings_problems: Vec::new(),
            input_problems: Vec::new(),
            foreign_files: BTreeSet::new(),
        }
    }
}

impl CheckContext {
    /// Reads the `check_npc_pack` input of the conformance vectors. The
    /// files themselves are the caller's; this reports the problems with their
    /// form, as with every other member, in the order npc 0.9.0 gives them.
    pub fn from_json(inp: &serde_json::Value) -> CheckContext {
        use serde_json::Value as J;
        let mut cx = CheckContext::default();
        let wrong = |f: &str, t: &str| make_problem("wrong_type", None, kw!(f = f, t = t));
        let whole = |v: &J| v.is_i64() || v.is_u64();
        // settings: a list of objects with text key and type, numbers min and max
        match inp.get("settings") {
            None => {}
            Some(J::Array(list)) => {
                for (i, s) in list.iter().enumerate() {
                    let w = format!("settings[{i}]");
                    let Some(o) = s.as_object() else {
                        cx.settings_problems.push(wrong(&w, "an object"));
                        continue;
                    };
                    let mut ok = true;
                    for m in ["key", "type"] {
                        match o.get(m) {
                            None => {
                                let f = format!("{w}.{m}");
                                cx.settings_problems.push(make_problem(
                                    "missing_field",
                                    None,
                                    kw!(f = f),
                                ));
                                ok = false;
                            }
                            Some(v) if !v.is_string() => {
                                cx.settings_problems
                                    .push(wrong(&format!("{w}.{m}"), "text"));
                                ok = false;
                            }
                            Some(_) => {}
                        }
                    }
                    for m in ["min", "max"] {
                        if o.get(m).is_some_and(|v| !v.is_number()) {
                            cx.settings_problems
                                .push(wrong(&format!("{w}.{m}"), "a number"));
                            ok = false;
                        }
                    }
                    if ok {
                        let text = |m: &str| o[m].as_str().unwrap_or_default().to_string();
                        cx.settings.push(SettingDecl {
                            key: text("key"),
                            kind: text("type"),
                            min: o.get("min").and_then(J::as_f64),
                            max: o.get("max").and_then(J::as_f64),
                        });
                    }
                }
            }
            Some(_) => cx.settings_problems.push(wrong("settings", "a list")),
        }
        // The names of the map's regions: a list, or (as run_npc gives them) an object by name.
        match inp.get("regions") {
            None | Some(J::Null) => {}
            Some(J::Array(r)) => {
                cx.regions = Some(
                    r.iter()
                        .filter_map(|x| x.as_str().map(String::from))
                        .collect(),
                );
            }
            Some(J::Object(r)) => cx.regions = Some(r.keys().cloned().collect()),
            Some(_) => cx
                .input_problems
                .push(wrong("regions", "a list of names or an object")),
        }
        // files: an object of texts, each other value reported by its path, in byte order
        match inp.get("files") {
            None => {}
            Some(J::Object(files)) => {
                let mut paths: Vec<&String> = files.keys().collect();
                paths.sort();
                for path in paths.into_iter().filter(|p| !files[*p].is_string()) {
                    let mut p = make_problem("wrong_type", Some(path), kw!(f = path, t = "text"));
                    p.field = None;
                    cx.input_problems.push(p);
                }
            }
            Some(_) => cx.input_problems.push(wrong("files", "an object")),
        }
        match inp.get("reserved_ships") {
            None => {}
            Some(J::Array(r)) => {
                for (i, v) in r.iter().enumerate() {
                    if whole(v) {
                        cx.reserved_ships.push(Value::from_json(v));
                    } else {
                        cx.input_problems
                            .push(wrong(&format!("reserved_ships[{i}]"), "a whole number"));
                    }
                }
            }
            Some(_) => cx.input_problems.push(wrong("reserved_ships", "a list")),
        }
        match inp.get("npc_emit_budget") {
            None => {}
            Some(b) if whole(b) => cx.npc_emit_budget = Value::from_json(b),
            Some(_) => cx
                .input_problems
                .push(wrong("npc_emit_budget", "a whole number")),
        }
        match inp.get("banner_packs") {
            None | Some(J::Null) => {}
            Some(J::Object(bp)) => {
                let mut ids: Vec<&String> = bp.keys().collect();
                ids.sort();
                let mut packs = BTreeMap::new();
                for id in ids {
                    let Some(keys) = bp[id].as_array() else {
                        cx.input_problems
                            .push(wrong(&format!("banner_packs.{id}"), "a list"));
                        continue;
                    };
                    let mut good = BTreeSet::new();
                    for (i, k) in keys.iter().enumerate() {
                        match k.as_str() {
                            Some(k) => {
                                good.insert(k.to_string());
                            }
                            None => cx
                                .input_problems
                                .push(wrong(&format!("banner_packs.{id}[{i}]"), "text")),
                        }
                    }
                    packs.insert(id.clone(), good);
                }
                cx.banner_packs = Some(packs);
            }
            Some(_) => cx.input_problems.push(wrong("banner_packs", "an object")),
        }
        if let Some(vals) = inp.get("values").and_then(|v| v.as_object()) {
            cx.values = vals
                .iter()
                .map(|(k, v)| (k.clone(), Value::from_json(v)))
                .collect();
        }
        cx
    }
}

/// An NPC file that passed the check.
#[derive(Debug, Clone, PartialEq)]
pub struct NpcSummary {
    /// The NPC's id.
    pub id: String,
    /// Its file.
    pub file: String,
    /// Its prominence, 0–4.
    pub prominence: i64,
    /// The spawn parameters it uses, without `$`, sorted.
    pub params: Vec<String>,
    /// The settings it refers to, sorted.
    pub settings: Vec<String>,
}

/// A quest or world event file that passed the check.
#[derive(Debug, Clone, PartialEq)]
pub struct QuestSummary {
    /// The quest's id.
    pub id: String,
    /// Its file.
    pub file: String,
    /// `quest` or `event`.
    pub kind: String,
}

/// Everything `check_npc_pack` returns.
#[derive(Debug, Clone)]
pub struct Report {
    /// No problem is an error.
    pub valid: bool,
    /// The problems, in the order the files were checked.
    pub problems: Vec<Problem>,
    /// The valid NPC files.
    pub npcs: Vec<NpcSummary>,
    /// The valid quest files.
    pub quests: Vec<QuestSummary>,
    /// The settings the pack adds to the arena: the standard block, then
    /// `Prominence.<id>` and `Enabled.<id>` for each valid NPC.
    pub settings: Vec<serde_json::Value>,
}

impl Report {
    /// The report as the conformance vectors write it.
    pub fn to_json(&self) -> serde_json::Value {
        json!({
            "valid": self.valid,
            "problems": self.problems.iter().map(Problem::to_json).collect::<Vec<_>>(),
            "npcs": self.npcs.iter().map(|n| json!({
                "id": n.id, "file": n.file, "prominence": n.prominence,
                "params": n.params, "settings": n.settings,
            })).collect::<Vec<_>>(),
            "quests": self.quests.iter().map(|q| json!({
                "id": q.id, "file": q.file, "kind": q.kind,
            })).collect::<Vec<_>>(),
            "settings": self.settings,
        })
    }
}

/// Checks a pack: its problems only. See [`check_report`] for the rest.
pub fn check(pack: &NpcPack, cx: &CheckContext) -> Vec<Problem> {
    check_report(pack, cx).problems
}

/// Checks a pack: the whole result of `check_npc_pack`.
pub fn check_report(pack: &NpcPack, cx: &CheckContext) -> Report {
    check_pack(pack, cx).0
}

/// `check_npc_pack` on the JSON input of the conformance vectors.
pub fn check_npc_pack_json(inp: &serde_json::Value) -> serde_json::Value {
    let files = inp
        .get("files")
        .and_then(|f| f.as_object())
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| v.as_str().map(|t| (k.clone(), t.to_string())));
    check_report(&parse_pack(files), &CheckContext::from_json(inp)).to_json()
}

/// The standard settings every NPC pack has.
pub fn standard_settings() -> Vec<serde_json::Value> {
    vec![
        json!({"key": "Difficulty", "type": "choice", "default": "normal",
               "choices": ["story", "normal", "hard", "heroic"]}),
        json!({"key": "HpScale", "type": "number", "default": 1, "min": 0.1, "max": 10}),
        json!({"key": "PlayerScaling", "type": "bool", "default": true}),
        json!({"key": "RespawnScale", "type": "number", "default": 1, "min": 0, "max": 10}),
        json!({"key": "LootTable", "type": "choice", "default": "normal",
               "choices": ["normal", "generous", "off"]}),
        json!({"key": "LootScale", "type": "number", "default": 1, "min": 0, "max": 5}),
        json!({"key": "XpScale", "type": "number", "default": 1, "min": 0, "max": 5}),
        json!({"key": "LateJoin", "type": "choice", "default": "locked", "choices": ["locked", "open"]}),
    ]
}

// ---------------------------------------------------------------- messages

fn message(code: &str) -> &'static str {
    match code {
        "toml_syntax" => "{p} is not valid TOML.",
        "missing_field" => "{f} is required.",
        "wrong_type" => "{f} must be {t}.",
        "out_of_range" => "{f} must be from {lo} to {hi}.",
        "bad_length" => "{f} must be {lo} to {hi} bytes long.",
        "too_many" => "{f} may have at most {n} entries.",
        "too_few" => "{f} has too few entries: it needs at least {n}.",
        "bad_id" => {
            "{f} \"{v}\" is not a valid id: use 1 to 32 lowercase letters, digits, \"_\" or \"-\"."
        }
        "bad_value" => "{f} \"{v}\" is not one of: {list}.",
        "duplicate_id" => "{f} \"{v}\" is used more than once.",
        "unsupported_format" => "format {v} is not supported: this checker reads format 1.",
        "id_mismatch" => "id \"{v}\" does not match the file name \"{s}\".",
        "bad_name" => {
            "name \"{v}\" must be 1 to 20 printable ASCII characters, without a space at either end."
        }
        "bad_path" => "{f} \"{v}\" is not a valid pack path for this field.",
        "bad_pack_id" => "{f} \"{v}\" is not a valid pack id.",
        "bad_param" => {
            "{f} \"{v}\" is not a valid parameter: use \"$\" and 1 to 32 lowercase letters, digits or \"_\"."
        }
        "bad_fn" => "{f} \"{v}\" is not a valid script function name.",
        "conflict" => "{f} and {g} cannot both be set.",
        "needs_one" => "{f} needs one of: {list}.",
        "min_over_max" => "{f} is above {g}.",
        "not_below" => "{f} must be below {g}.",
        "unknown_ref" => "{f} names \"{v}\", but there is no {k} with that id.",
        "not_emitter" => "{f} names \"{v}\", which is a part without emitter = true.",
        "missing_file" => "{f} names \"{v}\", but the pack has no file server/{v}.",
        "bad_condition" => "{f} \"{v}\" is not a valid condition: {why}.",
        "bad_event" => "{f} \"{v}\" is not a valid event.",
        "place_kind" => "{f} names \"{v}\", which is a {k}, but it must be {w}.",
        "setting_type" => "{f} refers to the {t} setting \"{v}\", but it must be {w}.",
        "setting_clash" => "The pack setting \"{v}\" has the name of a standard NPC setting.",
        "needs_hooks" => "{f} uses a script function, but its file names no hooks file.",
        "bad_weapon" => "{f} \"{v}\" cannot be used with the pattern \"{s}\".",
        "missing_param" => "{f} spawns \"{v}\" without its parameter \"{s}\".",
        "phase_no_end" => {
            "{f} needs until_hp, until_parts or until_ms: only the last phase may run to the end."
        }
        "bad_number" => "{f} \"{v}\" must be a whole number from {lo} to {hi}, written as text.",
        "bad_size" => {
            "{f} \"{v}\" is not a size: use a whole number, or \"party\" with +, - or * and a whole number."
        }
        "bad_banner" => "{f} \"{v}\" is not a banner id: use <pack_id>/<key> or a bare key.",
        "unknown_banner" => {
            "{f} \"{v}\" is a key in none of the banner packs the pack uses that the zone has ({list})."
        }
        "banner_pack_not_used" => {
            "{f} \"{v}\" names the banner pack {p}, which uses_banners does not list ({list})."
        }
        "unknown_banner_pack" => {
            "{f} \"{v}\" names the banner pack {p}, which the zone does not have."
        }
        "unknown_banner_key" => "{f} \"{v}\": the banner pack {p} has no key \"{k}\".",
        "stage_loop" => "{f} enters stage \"{v}\" again with no event between: {list}.",
        "ambiguous_banner" => {
            "{f} \"{v}\" is a key in more than one banner pack the pack uses ({list}): write <pack_id>/<key>."
        }
        // warnings
        "unknown_key" => "{f} is not a key this format defines.",
        "unknown_setting" => "{f} refers to the setting \"{v}\", which the pack does not declare.",
        "unknown_place" => {
            "{f} names \"{v}\", which is neither a place of the pack nor a region of the map."
        }
        "unknown_item" => "{f} names the item \"{v}\", which rewards.toml does not list.",
        "unknown_token" => {
            "{f} has the token \"{v}\", which is not one of $player, $level, $name and $greeting."
        }
        "unfair_skill" => {
            "{f} can hit less than 300 ms after it starts with no telegraph before it."
        }
        "emit_budget" => "{f} can fire {n} projectiles in one second, above the NPC budget of {m}.",
        "ship_not_reserved" => "stats.ship {v} is not one of the arena's reserved ship types.",
        "hostile_talk" => "dialogue has nodes, but a hostile NPC talks only through barks.",
        "stat_item" => {
            "{f} is not cosmetic: a zone gives it only where its operator allows items with effects."
        }
        _ => "{f}",
    }
}

const WARNINGS: &[&str] = &[
    "unknown_key",
    "unknown_setting",
    "unknown_place",
    "unknown_item",
    "unknown_token",
    "unfair_skill",
    "emit_budget",
    "ship_not_reserved",
    "hostile_talk",
    "stat_item",
];

/// A message argument, already written as text.
pub(crate) struct A(pub(crate) String);

impl From<&str> for A {
    fn from(s: &str) -> A {
        A(s.to_string())
    }
}
impl From<String> for A {
    fn from(s: String) -> A {
        A(s)
    }
}
impl From<&String> for A {
    fn from(s: &String) -> A {
        A(s.clone())
    }
}
impl From<f64> for A {
    fn from(x: f64) -> A {
        A(fmt_num(x))
    }
}
impl From<i64> for A {
    fn from(x: i64) -> A {
        A(x.to_string())
    }
}
impl From<usize> for A {
    fn from(x: usize) -> A {
        A(x.to_string())
    }
}
impl From<&Value> for A {
    fn from(v: &Value) -> A {
        A(fmt(v))
    }
}

/// Message arguments: `kw!(f = path, v = value)`.
macro_rules! kw {
    ($($k:ident = $v:expr),* $(,)?) => {
        &[$((stringify!($k), $crate::check::A::from($v))),*][..]
    };
}
pub(crate) use kw;

fn render(template: &str, kw: &[(&str, A)]) -> String {
    let mut out = String::with_capacity(template.len() + 32);
    let mut rest = template;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after.find('}') {
            Some(j) if kw.iter().any(|(k, _)| *k == &after[..j]) => {
                let name = &after[..j];
                out.push_str(
                    kw.iter()
                        .find(|(k, _)| *k == name)
                        .map(|(_, a)| a.0.as_str())
                        .unwrap_or(""),
                );
                rest = &after[j + 1..];
            }
            _ => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

pub(crate) fn make_problem(code: &'static str, file: Option<&str>, kw: &[(&str, A)]) -> Problem {
    Problem {
        code,
        severity: if WARNINGS.contains(&code) {
            Severity::Warning
        } else {
            Severity::Error
        },
        file: file.map(String::from),
        field: kw.iter().find(|(k, _)| *k == "f").map(|(_, a)| a.0.clone()),
        message: render(message(code), kw),
    }
}

// ---------------------------------------------------------------- the context

/// The result of a check that may stop at the file's first error.
pub(crate) type R<T> = Result<T, Problem>;

/// What the files of one pack can refer to, filled in as the valid files are read.
pub(crate) struct Pack {
    pub files: BTreeMap<String, String>,
    pub settings: BTreeMap<String, SettingDecl>,
    pub regions: Option<BTreeSet<String>>,
    pub reserved: Vec<Value>,
    pub budget: Value,
    /// name -> kind, when places.toml is valid
    pub places: Option<BTreeMap<String, String>>,
    pub items: Option<BTreeSet<String>>,
    pub titles: Option<BTreeSet<String>>,
    pub looks: Option<BTreeSet<String>>,
    pub uses_banners: Option<Vec<String>>,
    pub banner_packs: Option<BTreeMap<String, BTreeSet<String>>>,
    /// [`CheckContext::foreign_files`] (npc 0.39.0)
    pub foreign: BTreeSet<String>,
    pub quests: Vec<String>,
    pub npcs: Vec<String>,
    pub loot: Vec<String>,
    pub npc_params: BTreeMap<String, Vec<String>>,
    pub values: BTreeMap<String, Value>,
    pub npc_data: BTreeMap<String, Value>,
    pub loot_data: BTreeMap<String, Value>,
    pub place_geo: BTreeMap<String, (String, Value)>,
    pub spawner_data: Value,
    pub quest_data: BTreeMap<String, Value>,
}

fn stems(files: &BTreeMap<String, String>, prefix: &str, suffix: &str) -> Vec<String> {
    let mut v: Vec<String> = files
        .keys()
        .filter(|p| p.starts_with(prefix) && p.ends_with(suffix) && p.matches('/').count() == 2)
        .map(|p| p[prefix.len()..p.len() - suffix.len()].to_string())
        .collect();
    v.sort();
    v
}

impl Pack {
    fn new(np: &NpcPack, cx: &CheckContext) -> Pack {
        let files = np.files.clone();
        Pack {
            settings: cx
                .settings
                .iter()
                .map(|s| (s.key.to_lowercase(), s.clone()))
                .collect(),
            regions: cx.regions.clone(),
            reserved: cx.reserved_ships.clone(),
            budget: cx.npc_emit_budget.clone(),
            places: None,
            items: None,
            titles: None,
            looks: None,
            uses_banners: None,
            banner_packs: cx.banner_packs.clone(),
            foreign: cx.foreign_files.clone(),
            quests: stems(&files, "server/quests/", ".quest.toml"),
            npcs: stems(&files, "server/npcs/", ".npc.toml"),
            loot: stems(&files, "server/loot/", ".toml"),
            npc_params: BTreeMap::new(),
            values: cx
                .values
                .iter()
                .map(|(k, v)| (k.to_lowercase(), v.clone()))
                .collect(),
            npc_data: BTreeMap::new(),
            loot_data: BTreeMap::new(),
            place_geo: BTreeMap::new(),
            spawner_data: Value::List(Vec::new()),
            quest_data: BTreeMap::new(),
            files,
        }
    }
}

/// The names one quest file binds, for its references.
#[derive(Default)]
pub(crate) struct Q {
    pub bound: BTreeSet<String>,
    pub npc_refs: BTreeSet<String>,
    pub ball_refs: BTreeSet<String>,
    pub region_refs: BTreeSet<String>,
    pub stages: BTreeSet<String>,
    pub goals: BTreeMap<usize, Vec<String>>,
}

/// A check that runs once the whole file has been read.
pub(crate) type Deferred = Box<dyn FnOnce(&mut File) -> R<()>>;

/// The file being checked.
pub(crate) struct File {
    pub pack: Rc<RefCell<Pack>>,
    pub path: String,
    pub warnings: Vec<Problem>,
    pub deferred: Vec<Deferred>,
    pub params: BTreeSet<String>,
    pub setting_refs: BTreeSet<String>,
    pub hooks: Option<String>,
    /// namespace -> id -> entry
    pub ids: BTreeMap<&'static str, BTreeMap<String, Value>>,
    pub q: Q,
}

impl File {
    pub(crate) fn new(pack: &Rc<RefCell<Pack>>, path: &str) -> File {
        File {
            pack: pack.clone(),
            path: path.to_string(),
            warnings: Vec::new(),
            deferred: Vec::new(),
            params: BTreeSet::new(),
            setting_refs: BTreeSet::new(),
            hooks: None,
            ids: BTreeMap::new(),
            q: Q::default(),
        }
    }

    pub(crate) fn problem(&self, code: &'static str, kw: &[(&str, A)]) -> Problem {
        make_problem(code, Some(&self.path), kw)
    }

    /// The file's first error: the caller returns it.
    pub(crate) fn err<T>(&self, code: &'static str, kw: &[(&str, A)]) -> R<T> {
        Err(self.problem(code, kw))
    }

    pub(crate) fn warn(&mut self, code: &'static str, kw: &[(&str, A)]) {
        let p = self.problem(code, kw);
        self.warnings.push(p);
    }

    pub(crate) fn later(&mut self, f: impl FnOnce(&mut File) -> R<()> + 'static) {
        self.deferred.push(Box::new(f));
    }

    pub(crate) fn pk(&self) -> std::cell::Ref<'_, Pack> {
        self.pack.borrow()
    }

    pub(crate) fn has_id(&self, space: &str, id: &str) -> bool {
        self.ids.get(space).is_some_and(|m| m.contains_key(id))
    }
}

/// Parses, walks, resolves references: the file's warnings and its value, or its first error.
pub(crate) fn run_file(
    fl: &mut File,
    body: impl FnOnce(&mut File, &Value) -> R<Value>,
) -> (Vec<Problem>, Option<Value>) {
    let text = fl.pk().files.get(&fl.path).cloned().unwrap_or_default();
    let data = match text.parse::<toml::Table>() {
        Ok(t) => Value::from_toml(toml::Value::Table(t)),
        Err(_) => {
            let path = fl.path.clone();
            return (vec![fl.problem("toml_syntax", kw!(p = path))], None);
        }
    };
    let result = (|| {
        let out = body(fl, &data)?;
        let mut i = 0;
        while i < fl.deferred.len() {
            let d = std::mem::replace(&mut fl.deferred[i], Box::new(|_| Ok(())));
            d(fl)?;
            i += 1;
        }
        Ok(out)
    })();
    match result {
        Ok(out) => (std::mem::take(&mut fl.warnings), Some(out)),
        Err(p) => (vec![p], None),
    }
}

/// The check's result, and the pack with the valid files' contents (for the engine).
pub(crate) fn check_pack(np: &NpcPack, cx: &CheckContext) -> (Report, Rc<RefCell<Pack>>) {
    let pack = Rc::new(RefCell::new(Pack::new(np, cx)));
    // npc 0.9.0: the settings' form, any setting_clash, then the other inputs' form
    let mut problems = cx.settings_problems.clone();
    let standard: Vec<String> = standard_settings()
        .iter()
        .map(|s| s["key"].as_str().unwrap_or("").to_lowercase())
        .collect();
    for s in &cx.settings {
        let k = s.key.to_lowercase();
        if standard.contains(&k) || k.starts_with("prominence.") || k.starts_with("enabled.") {
            let mut p = make_problem("setting_clash", None, kw!(v = &s.key));
            p.field = Some("settings".into());
            problems.push(p);
        }
    }
    problems.extend(cx.input_problems.iter().cloned());
    let has = |p: &str| pack.borrow().files.contains_key(p);
    if has("server/places.toml") {
        problems.extend(npc::check_places(&pack, "server/places.toml"));
    }
    if has("server/rewards.toml") {
        problems.extend(npc::check_rewards(&pack, "server/rewards.toml"));
    }
    let loot = pack.borrow().loot.clone();
    for stem in loot {
        problems.extend(npc::check_loot(&pack, &format!("server/loot/{stem}.toml")));
    }
    let mut npcs = Vec::new();
    let npc_stems = pack.borrow().npcs.clone();
    for stem in npc_stems {
        let (probs, summary) = npc::check_npc_file(&pack, &format!("server/npcs/{stem}.npc.toml"));
        problems.extend(probs);
        if let Some(s) = summary {
            pack.borrow_mut()
                .npc_params
                .insert(s.id.clone(), s.params.clone());
            npcs.push(s);
        }
    }
    if has("server/spawners.toml") {
        problems.extend(npc::check_spawners(&pack, "server/spawners.toml"));
    }
    let mut quests = Vec::new();
    let quest_stems = pack.borrow().quests.clone();
    for stem in quest_stems {
        let (probs, summary) =
            quest::check_quest_file(&pack, &format!("server/quests/{stem}.quest.toml"));
        problems.extend(probs);
        quests.extend(summary);
    }
    let mut settings = standard_settings();
    for n in &npcs {
        settings.push(json!({"key": format!("Prominence.{}", n.id), "type": "int",
                             "default": n.prominence, "min": 0, "max": 4}));
    }
    for n in &npcs {
        settings.push(json!({"key": format!("Enabled.{}", n.id), "type": "bool", "default": true}));
    }
    let report = Report {
        valid: !problems.iter().any(|p| p.severity == Severity::Error),
        problems,
        npcs,
        quests,
        settings,
    };
    (report, pack)
}
