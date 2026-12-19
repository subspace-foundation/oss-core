//! The building blocks: value checks, places, conditions, events and tables.

use std::collections::BTreeMap;
use std::rc::Rc;

use super::{File, R, kw};
use crate::value::Value;

// ---------------------------------------------------------------- names

fn all_in(s: &str, ok: impl Fn(char) -> bool) -> bool {
    s.chars().all(ok)
}

fn lower_digit(c: char) -> bool {
    c.is_ascii_lowercase() || c.is_ascii_digit()
}

/// `^[a-z0-9_-]{1,32}$`
pub(crate) fn is_id(s: &str) -> bool {
    (1..=32).contains(&s.len()) && all_in(s, |c| lower_digit(c) || c == '_' || c == '-')
}

/// `^\$[a-z0-9_]{1,32}$`
pub(crate) fn is_param(s: &str) -> bool {
    s.strip_prefix('$').is_some_and(is_param_name)
}

/// `^[a-z0-9_]{1,32}$`
pub(crate) fn is_param_name(s: &str) -> bool {
    (1..=32).contains(&s.len()) && all_in(s, |c| lower_digit(c) || c == '_')
}

/// `^[A-Za-z_][A-Za-z0-9_]{0,63}$`
pub(crate) fn is_fn(s: &str) -> bool {
    let mut cs = s.chars();
    match cs.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    s.len() <= 64 && cs.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `^[a-z0-9._-]{1,64}$`
pub(crate) fn is_pack_id(s: &str) -> bool {
    (1..=64).contains(&s.len()) && all_in(s, |c| lower_digit(c) || matches!(c, '.' | '_' | '-'))
}

/// `^[a-z0-9._-]+$`
fn is_path_component(s: &str) -> bool {
    !s.is_empty() && all_in(s, |c| lower_digit(c) || matches!(c, '.' | '_' | '-'))
}

/// `^-?[0-9]+(\.[0-9]+)?$`
pub(crate) fn is_num_text(s: &str) -> bool {
    let s = s.strip_prefix('-').unwrap_or(s);
    let (int, frac) = match s.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (s, None),
    };
    let digits = |x: &str| !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit());
    digits(int) && frac.is_none_or(digits)
}

/// `^(?:[a-z0-9]+(?:[.-][a-z0-9]+)*/)?[a-z0-9_-]{1,32}$`
pub(crate) fn is_standing_arg(s: &str) -> bool {
    match s.split_once('/') {
        None => is_id(s),
        Some((pack, key)) => {
            is_id(key)
                && !pack.is_empty()
                && pack
                    .split(['.', '-'])
                    .all(|w| !w.is_empty() && all_in(w, lower_digit))
        }
    }
}

/// `^@[a-z0-9_-]{1,32}$`
pub(crate) fn is_at_ref(s: &str) -> bool {
    s.strip_prefix('@').is_some_and(is_id)
}

/// Whole numbers of ASCII digits (Python's `isdigit` on the texts that matter).
pub(crate) fn is_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// The `$tokens` of a text: `\$[a-z_]+`.
fn tokens(s: &str) -> Vec<&str> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'$' {
            let mut j = i + 1;
            while j < b.len() && (b[j].is_ascii_lowercase() || b[j] == b'_') {
                j += 1;
            }
            if j > i + 1 {
                out.push(&s[i..j]);
                i = j;
                continue;
            }
        }
        i += 1;
    }
    out
}

pub(crate) fn join(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_string()
    } else {
        format!("{path}.{key}")
    }
}

pub(crate) fn idx(path: &str, i: usize) -> String {
    format!("{path}[{i}]")
}

// ---------------------------------------------------------------- checks

/// A field check: the file, the value, the field's path; the checked value.
pub(crate) type Chk = Rc<dyn Fn(&mut File, &Value, &str) -> R<Value>>;

pub(crate) fn ck(f: impl Fn(&mut File, &Value, &str) -> R<Value> + 'static) -> Chk {
    Rc::new(f)
}

/// Takes the value as it is.
pub(crate) fn same() -> Chk {
    ck(|_, v, _| Ok(v.clone()))
}

pub(crate) fn is_int(v: &Value) -> bool {
    matches!(v, Value::Int(_))
}

pub(crate) fn is_num(v: &Value) -> bool {
    matches!(v, Value::Int(_) | Value::Float(_))
}

fn in_range(v: &Value, lo: f64, hi: f64) -> bool {
    v.num().is_some_and(|x| lo <= x && x <= hi)
}

pub(crate) fn check_unknown(fl: &mut File, table: &Value, known: &[&str], path: &str) {
    if let Some(d) = table.as_dict() {
        for k in d.keys() {
            if !known.contains(&k.as_str()) {
                fl.warn("unknown_key", kw!(f = join(path, k)));
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Int,
    Number,
    Region,
    Point,
    Path,
}

/// A `{ setting = "Key", default = ... }` table.
pub(crate) fn setting_ref(
    fl: &mut File,
    v: &Value,
    f: &str,
    kind: Kind,
    lo: f64,
    hi: f64,
    need_default: bool,
) -> R<Value> {
    let known: &[&str] = if need_default {
        &["setting", "default"]
    } else {
        &["setting"]
    };
    check_unknown(fl, v, known, f);
    let key = match v.get("setting") {
        Value::Str(s) => s.clone(),
        Value::Null => return fl.err("missing_field", kw!(f = join(f, "setting"))),
        _ => return fl.err("wrong_type", kw!(f = join(f, "setting"), t = "text")),
    };
    let mut default = Value::Null;
    if need_default {
        if !v.has("default") {
            return fl.err("missing_field", kw!(f = join(f, "default")));
        }
        default = v.get("default").clone();
        let df = join(f, "default");
        if kind == Kind::Int {
            if !is_int(&default) {
                return fl.err("wrong_type", kw!(f = df, t = "a whole number"));
            }
        } else if !is_num(&default) {
            return fl.err("wrong_type", kw!(f = df, t = "a number"));
        }
        if !in_range(&default, lo, hi) {
            return fl.err("out_of_range", kw!(f = df, lo = lo, hi = hi));
        }
    }
    fl.setting_refs.insert(key.clone());
    if need_default {
        default = arena_value(fl, &key, kind, lo, hi, default);
    }
    let (fs, k2) = (f.to_string(), key.clone());
    fl.later(move |fl| {
        let s = fl.pk().settings.get(&k2.to_lowercase()).cloned();
        let Some(s) = s else {
            fl.warn("unknown_setting", kw!(f = &fs, v = &k2));
            return Ok(());
        };
        let ok: &[&str] = match kind {
            Kind::Int => &["int"],
            Kind::Number => &["int", "number"],
            Kind::Region => &["region"],
            Kind::Point => &["point"],
            Kind::Path => &["path"],
        };
        if !ok.contains(&s.kind.as_str()) {
            let w = match kind {
                Kind::Int => "an int setting",
                Kind::Number => "an int or number setting",
                Kind::Region => "a region setting",
                Kind::Point => "a point setting",
                Kind::Path => "a path setting",
            };
            return fl.err("setting_type", kw!(f = &fs, t = &s.kind, v = &k2, w = w));
        }
        Ok(())
    });
    if !need_default {
        let mut d = BTreeMap::new();
        d.insert("setting".to_string(), Value::Str(key));
        return Ok(Value::Dict(d));
    }
    Ok(default)
}

/// The arena's value for a declared setting, if valid for it and for the field.
fn arena_value(fl: &File, key: &str, kind: Kind, lo: f64, hi: f64, default: Value) -> Value {
    let pk = fl.pk();
    let lk = key.to_lowercase();
    let (Some(s), Some(v)) = (pk.settings.get(&lk), pk.values.get(&lk)) else {
        return default;
    };
    if v.is_null() || !(s.kind == "int" || s.kind == "number") {
        return default;
    }
    if kind == Kind::Int && (!is_int(v) || s.kind != "int") {
        return default;
    }
    if !is_num(v) {
        return default;
    }
    let x = v.num().unwrap_or(f64::NAN);
    let (smin, smax) = (s.min.unwrap_or(-1e18), s.max.unwrap_or(1e18));
    if !(smin <= x && x <= smax) || !(lo <= x && x <= hi) {
        return default;
    }
    v.clone()
}

pub(crate) fn c_int(lo: f64, hi: f64) -> Chk {
    c_int_r(lo, hi, true)
}

pub(crate) fn c_int_r(lo: f64, hi: f64, refs: bool) -> Chk {
    ck(move |fl, v, f| {
        if refs && v.as_dict().is_some() {
            return setting_ref(fl, v, f, Kind::Int, lo, hi, true);
        }
        if !is_int(v) {
            let t = if refs {
                "a whole number or a setting reference"
            } else {
                "a whole number"
            };
            return fl.err("wrong_type", kw!(f = f, t = t));
        }
        if !in_range(v, lo, hi) {
            return fl.err("out_of_range", kw!(f = f, lo = lo, hi = hi));
        }
        Ok(v.clone())
    })
}

pub(crate) fn c_num(lo: f64, hi: f64) -> Chk {
    c_num_r(lo, hi, true)
}

pub(crate) fn c_num_r(lo: f64, hi: f64, refs: bool) -> Chk {
    ck(move |fl, v, f| {
        if refs && v.as_dict().is_some() {
            return setting_ref(fl, v, f, Kind::Number, lo, hi, true);
        }
        if !is_num(v) {
            let t = if refs {
                "a number or a setting reference"
            } else {
                "a number"
            };
            return fl.err("wrong_type", kw!(f = f, t = t));
        }
        if !in_range(v, lo, hi) {
            return fl.err("out_of_range", kw!(f = f, lo = lo, hi = hi));
        }
        Ok(v.clone())
    })
}

pub(crate) fn c_bool() -> Chk {
    ck(|fl, v, f| {
        if !matches!(v, Value::Bool(_)) {
            return fl.err("wrong_type", kw!(f = f, t = "true or false"));
        }
        Ok(v.clone())
    })
}

const TEXT_TOKENS: &[&str] = &["$player", "$level", "$name", "$greeting"];

fn check_tokens(fl: &mut File, v: &str, f: &str) {
    for tok in tokens(v) {
        if !TEXT_TOKENS.contains(&tok) {
            fl.warn("unknown_token", kw!(f = f, v = tok));
        }
    }
}

pub(crate) fn c_text(lo: usize, hi: usize) -> Chk {
    c_text_t(lo, hi, false)
}

pub(crate) fn c_text_t(lo: usize, hi: usize, toks: bool) -> Chk {
    ck(move |fl, v, f| {
        let Some(s) = v.as_str() else {
            return fl.err("wrong_type", kw!(f = f, t = "text"));
        };
        if !(lo..=hi).contains(&s.len()) {
            return fl.err("bad_length", kw!(f = f, lo = lo, hi = hi));
        }
        if toks {
            check_tokens(fl, s, f);
        }
        Ok(v.clone())
    })
}

/// The text of a value, or a `wrong_type` error.
pub(crate) fn text<'a>(fl: &File, v: &'a Value, f: &str) -> R<&'a str> {
    match v.as_str() {
        Some(s) => Ok(s),
        None => fl.err("wrong_type", kw!(f = f, t = "text")),
    }
}

pub(crate) fn id_of(fl: &File, v: &Value, f: &str) -> R<String> {
    let s = text(fl, v, f)?;
    if !is_id(s) {
        return fl.err("bad_id", kw!(f = f, v = s));
    }
    Ok(s.to_string())
}

pub(crate) fn c_id() -> Chk {
    ck(|fl, v, f| id_of(fl, v, f).map(Value::Str))
}

pub(crate) fn c_enum(values: &'static [&'static str]) -> Chk {
    ck(move |fl, v, f| {
        let s = text(fl, v, f)?;
        if !values.contains(&s) {
            return fl.err("bad_value", kw!(f = f, v = s, list = values.join(", ")));
        }
        Ok(v.clone())
    })
}

pub(crate) fn fn_name(fl: &File, v: &Value, f: &str) -> R<Value> {
    let s = text(fl, v, f)?;
    if !is_fn(s) {
        return fl.err("bad_fn", kw!(f = f, v = s));
    }
    Ok(v.clone())
}

pub(crate) fn c_fn() -> Chk {
    ck(|fl, v, f| fn_name(fl, v, f))
}

pub(crate) fn c_pair(lo: f64, hi: f64) -> Chk {
    ck(move |fl, v, f| {
        let Some(l) = v.as_list().filter(|l| l.len() == 2) else {
            return fl.err("wrong_type", kw!(f = f, t = "a pair [low, high]"));
        };
        let c = c_int(lo, hi);
        let mut out = Vec::new();
        for (i, x) in l.iter().enumerate() {
            out.push(c(fl, x, &idx(f, i))?);
        }
        if out[0].num() > out[1].num() {
            return fl.err("min_over_max", kw!(f = idx(f, 0), g = idx(f, 1)));
        }
        Ok(Value::List(out))
    })
}

pub(crate) const COORD: (f64, f64) = (0.0, 16383.0);
pub(crate) const SPEED: (f64, f64) = (0.0, 5000.0);

pub(crate) fn raw_point(fl: &File, v: &Value, f: &str, lo: f64, hi: f64, word: &str) -> R<Value> {
    let Some(l) = v.as_list().filter(|l| l.len() == 2 && l.iter().all(is_int)) else {
        return fl.err("wrong_type", kw!(f = f, t = word));
    };
    for (i, x) in l.iter().enumerate() {
        if !in_range(x, lo, hi) {
            return fl.err("out_of_range", kw!(f = idx(f, i), lo = lo, hi = hi));
        }
    }
    Ok(v.clone())
}

pub(crate) fn c_offset() -> Chk {
    ck(|fl, v, f| raw_point(fl, v, f, -1024.0, 1024.0, "an offset [x, y]"))
}

pub(crate) fn c_point_raw() -> Chk {
    ck(|fl, v, f| raw_point(fl, v, f, COORD.0, COORD.1, "a point [x, y]"))
}

pub(crate) fn packpath(fl: &File, v: &Value, f: &str, prefix: &str, suffix: &str) -> R<Value> {
    let s = text(fl, v, f)?;
    let ok = s.len() <= 128
        && s.split('/')
            .all(|p| is_path_component(p) && p != "." && p != "..")
        && s.starts_with(prefix)
        && s.ends_with(suffix)
        && s.chars().count() > prefix.len() + suffix.len();
    if !ok {
        return fl.err("bad_path", kw!(f = f, v = s));
    }
    Ok(v.clone())
}

pub(crate) fn c_packpath(prefix: &'static str, suffix: &'static str) -> Chk {
    ck(move |fl, v, f| packpath(fl, v, f, prefix, suffix))
}

pub(crate) fn list_of(
    fl: &mut File,
    item: &Chk,
    v: &Value,
    f: &str,
    lo: usize,
    hi: usize,
) -> R<Vec<Value>> {
    let Some(l) = v.as_list() else {
        return fl.err("wrong_type", kw!(f = f, t = "a list"));
    };
    if l.len() > hi {
        return fl.err("too_many", kw!(f = f, n = hi));
    }
    if l.len() < lo {
        return fl.err("too_few", kw!(f = f, n = lo));
    }
    let mut out = Vec::with_capacity(l.len());
    for (i, x) in l.iter().enumerate() {
        out.push(item(fl, x, &idx(f, i))?);
    }
    Ok(out)
}

pub(crate) fn c_list(item: Chk, lo: usize, hi: usize) -> Chk {
    ck(move |fl, v, f| list_of(fl, &item, v, f, lo, hi).map(Value::List))
}

/// A list without repeats.
pub(crate) fn c_unique_ids(item: Chk, lo: usize, hi: usize) -> Chk {
    ck(move |fl, v, f| {
        let out = list_of(fl, &item, v, f, lo, hi)?;
        for (i, x) in out.iter().enumerate() {
            if out[..i].contains(x) {
                return fl.err("duplicate_id", kw!(f = idx(f, i), v = x));
            }
        }
        Ok(Value::List(out))
    })
}

// ---------------------------------------------------------------- references

/// What a reference names.
#[derive(Clone, Copy)]
pub(crate) enum Pool {
    /// One of the file's own id spaces (state, part, skill, node, ...).
    Ids(&'static str),
    Npcs,
    Loot,
    Quests,
    NpcRefs,
    BallRefs,
    RegionRefs,
    Stages,
}

pub(crate) fn in_pool(fl: &File, pool: Pool, v: &str) -> bool {
    match pool {
        Pool::Ids(space) => fl.has_id(space, v),
        Pool::Npcs => fl.pk().npcs.iter().any(|x| x == v),
        Pool::Loot => fl.pk().loot.iter().any(|x| x == v),
        Pool::Quests => fl.pk().quests.iter().any(|x| x == v),
        Pool::NpcRefs => fl.q.npc_refs.contains(v),
        Pool::BallRefs => fl.q.ball_refs.contains(v),
        Pool::RegionRefs => fl.q.region_refs.contains(v),
        Pool::Stages => fl.q.stages.contains(v),
    }
}

/// A reference to an id, resolved once the file has been read.
pub(crate) fn refer(fl: &mut File, v: &str, f: &str, kind: &str, pool: Pool) {
    let (v, f, kind) = (v.to_string(), f.to_string(), kind.to_string());
    fl.later(move |fl| {
        if !in_pool(fl, pool, &v) {
            return fl.err("unknown_ref", kw!(f = &f, v = &v, k = &kind));
        }
        Ok(())
    });
}

pub(crate) fn c_ref(kind: &'static str, pool: Pool) -> Chk {
    ck(move |fl, v, f| {
        let s = id_of(fl, v, f)?;
        refer(fl, &s, f, kind, pool);
        Ok(v.clone())
    })
}

// ---------------------------------------------------------------- places

pub(crate) const AREA_KINDS: &[&str] = &["circle", "rect", "polygon", "region"];
pub(crate) const POINT_KINDS: &[&str] = &["point", "circle", "rect", "polygon", "region"];
pub(crate) const PATH_KINDS: &[&str] = &["path"];

fn kind_word(kind: &str) -> &'static str {
    match kind {
        "point" => "point place",
        "circle" => "circle place",
        "rect" => "rect place",
        "polygon" => "polygon place",
        "path" => "path place",
        "region" => "map region",
        _ => "place",
    }
}

pub(crate) fn resolve_place(
    fl: &mut File,
    name: &str,
    f: &str,
    kinds: &'static [&'static str],
    want: &'static str,
) {
    let (name, f) = (name.to_string(), f.to_string());
    fl.later(move |fl| {
        let kind = {
            let pk = fl.pk();
            match &pk.places {
                Some(p) if p.contains_key(&name) => Some(p[&name].clone()),
                _ => match &pk.regions {
                    Some(r) if r.contains(&name) => Some("region".to_string()),
                    _ => None,
                },
            }
        };
        let Some(kind) = kind else {
            if fl.pk().regions.is_some() {
                fl.warn("unknown_place", kw!(f = &f, v = &name));
            }
            return Ok(());
        };
        if !kinds.contains(&kind.as_str()) {
            return fl.err(
                "place_kind",
                kw!(f = &f, v = &name, k = kind_word(&kind), w = want),
            );
        }
        Ok(())
    });
}

pub(crate) fn param(fl: &mut File, v: &str, f: &str) -> R<Value> {
    if !is_param(v) {
        return fl.err("bad_param", kw!(f = f, v = v));
    }
    fl.params.insert(v[1..].to_string());
    Ok(Value::from(v))
}

pub(crate) fn place_name(
    fl: &mut File,
    v: &str,
    f: &str,
    kinds: &'static [&'static str],
    want: &'static str,
) -> R<Value> {
    if v.starts_with('$') {
        return param(fl, v, f);
    }
    if !is_id(v) {
        return fl.err("bad_id", kw!(f = f, v = v));
    }
    resolve_place(fl, v, f, kinds, want);
    Ok(Value::from(v))
}

pub(crate) fn area(fl: &mut File, v: &Value, f: &str) -> R<Value> {
    if v.as_dict().is_some() {
        return setting_ref(fl, v, f, Kind::Region, 0.0, 0.0, false);
    }
    let Some(s) = v.as_str() else {
        return fl.err(
            "wrong_type",
            kw!(f = f, t = "a place name or a setting reference"),
        );
    };
    place_name(fl, s, f, AREA_KINDS, "an area")
}

pub(crate) fn c_area() -> Chk {
    ck(area)
}

pub(crate) fn c_point(words: &'static [&'static str]) -> Chk {
    ck(move |fl, v, f| {
        if v.as_dict().is_some() {
            return setting_ref(fl, v, f, Kind::Point, 0.0, 0.0, false);
        }
        if v.as_list().is_some() {
            return raw_point(fl, v, f, COORD.0, COORD.1, "a point [x, y]");
        }
        let Some(s) = v.as_str() else {
            return fl.err(
                "wrong_type",
                kw!(
                    f = f,
                    t = "a place name, a point [x, y] or a setting reference"
                ),
            );
        };
        if words.contains(&s) {
            return Ok(v.clone());
        }
        place_name(fl, s, f, POINT_KINDS, "a point or an area")
    })
}

pub(crate) fn c_path() -> Chk {
    ck(|fl, v, f| {
        if v.as_dict().is_some() {
            return setting_ref(fl, v, f, Kind::Path, 0.0, 0.0, false);
        }
        if let Some(l) = v.as_list() {
            if !(2..=64).contains(&l.len()) {
                return if l.len() > 64 {
                    fl.err("too_many", kw!(f = f, n = 64usize))
                } else {
                    fl.err("too_few", kw!(f = f, n = 2usize))
                };
            }
            let mut out = Vec::new();
            for (i, p) in l.iter().enumerate() {
                out.push(raw_point(
                    fl,
                    p,
                    &idx(f, i),
                    COORD.0,
                    COORD.1,
                    "a point [x, y]",
                )?);
            }
            return Ok(Value::List(out));
        }
        let Some(s) = v.as_str() else {
            return fl.err(
                "wrong_type",
                kw!(
                    f = f,
                    t = "a place name, a list of points or a setting reference"
                ),
            );
        };
        place_name(fl, s, f, PATH_KINDS, "a path")
    })
}

pub(crate) fn c_who() -> Chk {
    ck(|fl, v, f| {
        let s = text(fl, v, f)?;
        if s.starts_with('$') {
            return param(fl, s, f);
        }
        if s == "leader" {
            return Ok(v.clone());
        }
        if !is_id(s) {
            return fl.err("bad_id", kw!(f = f, v = s));
        }
        refer(fl, s, f, "NPC", Pool::Npcs);
        Ok(v.clone())
    })
}

// ---------------------------------------------------------------- conditions and events

const OPS: &[&str] = &["<", "<=", ">", ">=", "=", "!="];
const NPC_NUMERIC: &[&str] = &["hp", "phase", "players", "elapsed"];
const NPC_BOOL: &[&str] = &["shielded", "enraged"];
const PLAYER_NUMERIC: &[&str] = &["level", "ship"];
const PLAYER_PREFIX_NUMERIC: &[&str] = &["items", "standing"];
const PLAYER_PREFIX_BOOL: &[&str] = &["flag", "title", "world"];
const QUEST_STATES: &[&str] = &["none", "active", "done", "failed"];
const QUEST_NUMERIC: &[&str] = &[
    "level",
    "ship",
    "hits_taken",
    "deaths",
    "elapsed",
    "carried",
    "party",
    "hour",
];
const QUEST_PREFIX_NUMERIC: &[&str] = &["items", "standing", "team_count", "npc_hp"];
const QUEST_PREFIX_BOOL: &[&str] = &["flag", "title", "world", "in"];

/// Which kind of condition: an NPC's, a dialogue option's, or a quest's.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ctx {
    Npc,
    Player,
    Quest,
}

fn is_tok_special(c: char) -> bool {
    c.is_whitespace() || matches!(c, '(' | ')' | '<' | '>' | '=' | '!')
}

/// `\(|\)|<=|>=|!=|<|>|=|[^\s()<>=!]+`, as `findall` reads it.
pub(crate) fn tok_find(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < text.len() {
        let rest = &text[i..];
        let two = ["<=", ">=", "!="].into_iter().find(|p| rest.starts_with(p));
        if rest.starts_with('(') || rest.starts_with(')') {
            out.push(&rest[..1]);
            i += 1;
        } else if let Some(p) = two {
            out.push(&rest[..2]);
            i += p.len();
        } else if rest.starts_with('<') || rest.starts_with('>') || rest.starts_with('=') {
            out.push(&rest[..1]);
            i += 1;
        } else {
            let n: usize = rest
                .chars()
                .take_while(|c| !is_tok_special(*c))
                .map(char::len_utf8)
                .sum();
            if n > 0 {
                out.push(&rest[..n]);
                i += n;
            } else {
                i += rest.chars().next().map_or(1, char::len_utf8);
            }
        }
    }
    out
}

fn cond_tokens(text: &str) -> Result<Vec<&str>, String> {
    let toks = tok_find(text);
    let joined: String = toks.concat();
    let stripped: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    if joined != stripped {
        let bad = text
            .chars()
            .find(|c| !c.is_whitespace() && !joined.contains(*c))
            .unwrap_or('!');
        return Err(format!(
            "\"{bad}\" is not a name, a number, a comparison or a parenthesis"
        ));
    }
    if toks.is_empty() {
        return Err("it is empty".into());
    }
    Ok(toks)
}

struct CondParser<'a> {
    toks: Vec<&'a str>,
    pos: usize,
    refs: Vec<(&'static str, String)>,
    ctx: Ctx,
    depth: usize,
}

/// The most `not`s and `(`s a condition may nest. The reference model sets no
/// limit, but a parse this deep would overflow the stack; no real condition
/// comes near it.
pub(crate) const MAX_CONDITION_DEPTH: usize = 64;

fn show(t: Option<&str>) -> String {
    t.unwrap_or("None").to_string()
}

impl<'a> CondParser<'a> {
    fn peek(&self) -> Option<&'a str> {
        self.toks.get(self.pos).copied()
    }

    fn take(&mut self) -> Result<&'a str, String> {
        let t = self.peek().ok_or("it ends too early")?;
        self.pos += 1;
        Ok(t)
    }

    fn op_number(&mut self, name: &str) -> Result<(), String> {
        if !self.peek().is_some_and(|t| OPS.contains(&t)) {
            return Err(format!(
                "\"{name}\" needs a comparison and a number, such as {name} >= 1"
            ));
        }
        self.take()?;
        let Some(t) = self.peek() else {
            return Err(format!("it ends where a number should follow \"{name}\""));
        };
        if !is_num_text(t) {
            return Err(format!("\"{t}\" should be a number"));
        }
        self.take()?;
        Ok(())
    }

    fn quest_state(&mut self, t: &str) -> Result<(), String> {
        if !matches!(self.peek(), Some("=" | "!=")) {
            return Err(format!(
                "\"{t}\" takes = or != and a state ({})",
                QUEST_STATES.join(", ")
            ));
        }
        self.take()?;
        let x = self.peek();
        if !x.is_some_and(|x| QUEST_STATES.contains(&x)) {
            return Err(format!(
                "\"{}\" is not a quest state: use {}",
                show(x),
                QUEST_STATES.join(", ")
            ));
        }
        self.take()?;
        Ok(())
    }

    fn name_token(&mut self) -> Result<&'a str, String> {
        let Some(t) = self.peek() else {
            return Err("it ends where a name should be".into());
        };
        if matches!(t, "and" | "or" | "not" | ")" | "(") || OPS.contains(&t) {
            return Err(format!("\"{t}\" is where a name should be"));
        }
        self.take()
    }

    fn factor(&mut self) -> Result<(), String> {
        match self.peek() {
            None => Err("it ends where a name should be".into()),
            Some(t @ ("not" | "(")) => {
                if self.depth >= MAX_CONDITION_DEPTH {
                    return Err(format!(
                        "it nests not and ( more than {MAX_CONDITION_DEPTH} deep"
                    ));
                }
                self.depth += 1;
                self.take()?;
                let r = if t == "not" {
                    self.factor()
                } else {
                    self.expr().and_then(|()| {
                        if self.peek() != Some(")") {
                            return Err("a \"(\" is not closed".into());
                        }
                        self.take().map(|_| ())
                    })
                };
                self.depth -= 1;
                r
            }
            Some(_) => self.atom(),
        }
    }

    fn term(&mut self) -> Result<(), String> {
        self.factor()?;
        while self.peek() == Some("and") {
            self.take()?;
            self.factor()?;
        }
        Ok(())
    }

    fn expr(&mut self) -> Result<(), String> {
        self.term()?;
        while self.peek() == Some("or") {
            self.take()?;
            self.term()?;
        }
        Ok(())
    }

    fn parse(mut self) -> Result<Vec<(&'static str, String)>, String> {
        self.expr()?;
        if self.pos != self.toks.len() {
            let t = self.toks[self.pos];
            if t == ")" {
                return Err("a \")\" has no \"(\" before it".into());
            }
            return Err(format!(
                "\"{t}\" follows a complete condition: join them with and or or"
            ));
        }
        Ok(self.refs)
    }

    fn atom(&mut self) -> Result<(), String> {
        let t = self.name_token()?;
        let (name, colon, arg) = match t.split_once(':') {
            Some((n, a)) => (n, true, a),
            None => (t, false, ""),
        };
        if name == "script" {
            if !is_fn(arg) {
                return Err(format!("\"{arg}\" is not a function name"));
            }
            self.refs.push(("script", arg.to_string()));
            return Ok(());
        }
        match self.ctx {
            Ctx::Quest => self.quest_atom(t, name, colon, arg),
            Ctx::Npc => {
                if !colon && NPC_NUMERIC.contains(&name) {
                    return self.op_number(name);
                }
                if !colon && NPC_BOOL.contains(&name) {
                    return Ok(());
                }
                if name == "part" && is_id(arg) {
                    self.refs.push(("part", arg.to_string()));
                    return Ok(());
                }
                Err(format!(
                    "\"{t}\" is not something an NPC condition can read"
                ))
            }
            Ctx::Player => {
                if !colon && PLAYER_NUMERIC.contains(&name) {
                    return self.op_number(name);
                }
                if name == "standing" && is_standing_arg(arg) {
                    return self.op_number(t);
                }
                if PLAYER_PREFIX_NUMERIC.contains(&name) && is_id(arg) {
                    self.op_number(t)?;
                    self.refs.push((static_name(name), arg.to_string()));
                    return Ok(());
                }
                if PLAYER_PREFIX_BOOL.contains(&name) && is_id(arg) {
                    self.refs.push((static_name(name), arg.to_string()));
                    return Ok(());
                }
                if name == "quest" && is_id(arg) {
                    self.quest_state(t)?;
                    self.refs.push(("quest", arg.to_string()));
                    return Ok(());
                }
                Err(format!(
                    "\"{t}\" is not something a dialogue condition can read"
                ))
            }
        }
    }

    fn quest_atom(&mut self, t: &str, name: &str, colon: bool, arg: &str) -> Result<(), String> {
        if !colon && QUEST_NUMERIC.contains(&name) {
            return self.op_number(name);
        }
        if !colon && name == "alive" {
            return Ok(());
        }
        if name == "npc_hp" && is_at_ref(arg) {
            self.op_number(t)?;
            self.refs.push(("npc_ref", arg.to_string()));
            return Ok(());
        }
        if name == "team_count" && (arg == "arena" || is_id(arg) || is_at_ref(arg)) {
            self.op_number(t)?;
            self.refs.push(("region", arg.to_string()));
            return Ok(());
        }
        if name == "standing" && is_standing_arg(arg) {
            return self.op_number(t);
        }
        if name == "items" && is_id(arg) {
            self.op_number(t)?;
            self.refs.push(("items", arg.to_string()));
            return Ok(());
        }
        if name == "in" && (is_id(arg) || is_at_ref(arg)) {
            self.refs.push(("region", arg.to_string()));
            return Ok(());
        }
        if matches!(name, "flag" | "title" | "world") && is_id(arg) {
            self.refs.push((static_name(name), arg.to_string()));
            return Ok(());
        }
        if name == "chance" {
            let ok = is_digits(arg)
                && arg
                    .parse::<u64>()
                    .is_ok_and(|n| (1..=99).contains(&n) && n.to_string() == arg);
            if ok {
                return Ok(());
            }
            return Err(format!(
                "\"{t}\" is not a chance: use chance: and a whole number from 1 to 99"
            ));
        }
        if name == "quest" && is_id(arg) {
            return self.quest_state(t);
        }
        if colon
            && (QUEST_PREFIX_NUMERIC.contains(&name)
                || QUEST_PREFIX_BOOL.contains(&name)
                || name == "quest")
        {
            return Err(format!("\"{arg}\" is not a valid name after {name}:"));
        }
        Err(format!(
            "\"{t}\" is not something a quest condition can read"
        ))
    }
}

fn static_name(name: &str) -> &'static str {
    match name {
        "items" => "items",
        "standing" => "standing",
        "flag" => "flag",
        "title" => "title",
        "world" => "world",
        _ => "other",
    }
}

/// The references of a condition, or why the text is not one.
pub(crate) fn condition_problem(
    text: &str,
    ctx: Ctx,
) -> Result<Vec<(&'static str, String)>, String> {
    let toks = cond_tokens(text)?;
    CondParser {
        toks,
        pos: 0,
        refs: Vec::new(),
        ctx,
        depth: 0,
    }
    .parse()
}

const EVENT_WORDS: &[&str] = &[
    "aggro",
    "hit",
    "attacked",
    "no_target",
    "leash",
    "home_reached",
    "ally_attacked",
];

pub(crate) fn valid_event(text: &str) -> bool {
    let parts: Vec<&str> = text.split_whitespace().collect();
    if parts.len() == 1 && EVENT_WORDS.contains(&parts[0]) {
        return true;
    }
    if parts.len() == 3
        && parts[0] == "hp"
        && matches!(parts[1], "<" | "<=" | ">" | ">=")
        && is_num_text(parts[2])
    {
        return parts[2]
            .parse::<f64>()
            .is_ok_and(|x| (0.0..=1.0).contains(&x));
    }
    if parts.len() == 2 {
        let (word, arg) = (parts[0], parts[1]);
        let n = || arg.parse::<u64>().unwrap_or(u64::MAX);
        match word {
            "player_near" | "player_far" if is_digits(arg) => return (1..=4096).contains(&n()),
            "timer" if is_digits(arg) => return (1..=3_600_000).contains(&n()),
            "phase" if is_digits(arg) => return (1..=8).contains(&n()),
            "signal" => return is_id(arg),
            _ => {}
        }
    }
    false
}

pub(crate) fn c_event() -> Chk {
    ck(|fl, v, f| {
        let s = text(fl, v, f)?;
        if !valid_event(s) {
            return fl.err("bad_event", kw!(f = f, v = s));
        }
        Ok(v.clone())
    })
}

pub(crate) fn c_condition(ctx: Ctx) -> Chk {
    ck(move |fl, v, f| {
        let s = text(fl, v, f)?;
        let refs = match condition_problem(s, ctx) {
            Ok(r) => r,
            Err(why) => return fl.err("bad_condition", kw!(f = f, v = s, why = why)),
        };
        for (kind, arg) in refs {
            match kind {
                "script" => needs_hooks(fl, f),
                "part" => refer(fl, &arg, f, "part", Pool::Ids("part")),
                "items" => item_ref(fl, &arg, f),
                _ => {}
            }
        }
        Ok(v.clone())
    })
}

pub(crate) fn needs_hooks(fl: &mut File, f: &str) {
    let f = f.to_string();
    fl.later(move |fl| {
        if fl.hooks.is_none() {
            return fl.err("needs_hooks", kw!(f = &f));
        }
        Ok(())
    });
}

pub(crate) fn item_ref(fl: &mut File, v: &str, f: &str) {
    let (v, f) = (v.to_string(), f.to_string());
    fl.later(move |fl| {
        let unknown = fl.pk().items.as_ref().is_some_and(|i| !i.contains(&v));
        if unknown {
            fl.warn("unknown_item", kw!(f = &f, v = &v));
        }
        Ok(())
    });
}

// ---------------------------------------------------------------- tables

/// One field of a table.
#[derive(Clone)]
pub(crate) struct F {
    pub key: &'static str,
    pub check: Chk,
    pub required: bool,
    pub default: Value,
}

pub(crate) fn fd(key: &'static str, check: Chk) -> F {
    F {
        key,
        check,
        required: false,
        default: Value::Null,
    }
}

impl F {
    pub(crate) fn req(mut self) -> F {
        self.required = true;
        self
    }

    pub(crate) fn def(mut self, v: impl Into<Value>) -> F {
        self.default = v.into();
        self
    }

    pub(crate) fn def_v(mut self, v: Value) -> F {
        self.default = v;
        self
    }
}

/// A rule over a whole table: the file, the table as written, the checked table, its path.
pub(crate) type Rule = Rc<dyn Fn(&mut File, &Value, &mut Value, &str) -> R<()>>;

pub(crate) fn rule(
    f: impl Fn(&mut File, &Value, &mut Value, &str) -> R<()> + 'static,
) -> Option<Rule> {
    Some(Rc::new(f))
}

fn read_fields(
    fl: &mut File,
    v: &Value,
    f: &str,
    fields: &[F],
    out: &mut BTreeMap<String, Value>,
) -> R<()> {
    for x in fields {
        let p = join(f, x.key);
        match v.as_dict().and_then(|d| d.get(x.key)) {
            None => {
                if x.required {
                    return fl.err("missing_field", kw!(f = p));
                }
                out.insert(x.key.to_string(), x.default.clone());
            }
            Some(val) => {
                let c = (x.check)(fl, val, &p)?;
                out.insert(x.key.to_string(), c);
            }
        }
    }
    Ok(())
}

pub(crate) fn table_x(
    fl: &mut File,
    v: &Value,
    f: &str,
    fields: &[F],
    extra_known: &[&str],
) -> R<Value> {
    if v.as_dict().is_none() {
        return fl.err("wrong_type", kw!(f = f, t = "a table"));
    }
    let mut known: Vec<&str> = fields.iter().map(|x| x.key).collect();
    known.extend_from_slice(extra_known);
    check_unknown(fl, v, &known, f);
    let mut out = BTreeMap::new();
    read_fields(fl, v, f, fields, &mut out)?;
    Ok(Value::Dict(out))
}

pub(crate) fn table(fl: &mut File, v: &Value, f: &str, fields: &[F]) -> R<Value> {
    table_x(fl, v, f, fields, &[])
}

/// The top level of a file.
pub(crate) fn walk(fl: &mut File, data: &Value, fields: &[F]) -> R<Value> {
    let known: Vec<&str> = fields.iter().map(|x| x.key).collect();
    check_unknown(fl, data, &known, "");
    let mut out = BTreeMap::new();
    read_fields(fl, data, "", fields, &mut out)?;
    Ok(Value::Dict(out))
}

pub(crate) fn c_table(fields: Vec<F>, rule: Option<Rule>) -> Chk {
    ck(move |fl, v, f| {
        let mut out = table(fl, v, f, &fields)?;
        if let Some(r) = &rule {
            r(fl, v, &mut out, f)?;
        }
        Ok(out)
    })
}

/// A list of tables; `idspace` records their ids and refuses repeats.
pub(crate) fn array_of(entry: Chk, lo: usize, hi: usize, idspace: Option<&'static str>) -> Chk {
    ck(move |fl, v, f| {
        let out = list_of(fl, &entry, v, f, lo, hi)?;
        if let Some(space) = idspace {
            fl.ids.entry(space).or_default();
            for (i, e) in out.iter().enumerate() {
                let id = crate::value::fmt(e.get("id"));
                if fl.has_id(space, &id) {
                    return fl.err(
                        "duplicate_id",
                        kw!(f = format!("{f}[{i}].id"), v = e.get("id")),
                    );
                }
                fl.ids.entry(space).or_default().insert(id, e.clone());
            }
        }
        Ok(Value::List(out))
    })
}

/// The kinds of a keyed table: its kind's own fields.
pub(crate) type Kinds = Rc<dyn Fn(&str) -> Vec<F>>;
/// A rule over a keyed table, which also gets the kind.
pub(crate) type KRule = Rc<dyn Fn(&mut File, &Value, &mut Value, &str, &str) -> R<()>>;

/// A table whose fields depend on one discriminating field.
pub(crate) fn keyed(
    kind_key: &'static str,
    common: Vec<F>,
    kinds: Kinds,
    rule: Option<KRule>,
) -> Chk {
    ck(move |fl, v, f| {
        if v.as_dict().is_none() {
            return fl.err("wrong_type", kw!(f = f, t = "a table"));
        }
        let lead = common
            .iter()
            .find(|x| x.key == kind_key)
            .expect("the kind field");
        let kp = join(f, kind_key);
        if !v.has(kind_key) {
            return fl.err("missing_field", kw!(f = kp));
        }
        let kind = (lead.check)(fl, v.get(kind_key), &kp)?;
        let kind = kind.as_str().unwrap_or("").to_string();
        let mut fields = common.clone();
        fields.extend(kinds(&kind));
        let mut out = table(fl, v, f, &fields)?;
        if let Some(r) = &rule {
            r(fl, v, &mut out, f, &kind)?;
        }
        Ok(out)
    })
}

pub(crate) fn conflict(fl: &File, v: &Value, f: &str, a: &str, b: &str) -> R<()> {
    if v.has(a) && v.has(b) {
        return fl.err("conflict", kw!(f = join(f, a), g = join(f, b)));
    }
    Ok(())
}

pub(crate) fn needs_one(fl: &File, v: &Value, f: &str, keys: &[&str]) -> R<()> {
    if !keys.iter().any(|k| v.has(k)) {
        return fl.err("needs_one", kw!(f = f, list = keys.join(", ")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(is_id("drone_1-a") && !is_id("") && !is_id("Drone") && !is_id(&"a".repeat(33)));
        assert!(is_param("$spot") && !is_param("$") && !is_param("spot"));
        assert!(is_fn("_onTick2") && !is_fn("2x") && !is_fn(&"a".repeat(65)));
        assert!(
            is_num_text("-1.5") && is_num_text("3") && !is_num_text("1.") && !is_num_text(".5")
        );
        assert!(is_standing_arg("guild") && is_standing_arg("dare.npc-pack/guild"));
        assert!(
            !is_standing_arg("/guild")
                && !is_standing_arg("a..b/guild")
                && !is_standing_arg("a/b/c")
        );
        assert!(is_at_ref("@barge") && !is_at_ref("barge"));
        assert_eq!(tokens("hi $player, $x1 $ $Level"), ["$player", "$x"]);
    }

    #[test]
    fn condition_tokens() {
        assert_eq!(
            tok_find("hp<=0.5 and(not part:core)"),
            ["hp", "<=", "0.5", "and", "(", "not", "part:core", ")"]
        );
        assert_eq!(tok_find("a ! b"), ["a", "b"]);
        assert!(condition_problem("hp < 0.5 and not shielded", Ctx::Npc).is_ok());
        assert_eq!(
            condition_problem("hp", Ctx::Npc).unwrap_err(),
            "\"hp\" needs a comparison and a number, such as hp >= 1"
        );
        assert_eq!(
            condition_problem("a ! b", Ctx::Npc)
                .unwrap_err()
                .chars()
                .nth(1),
            Some('!')
        );
        assert_eq!(
            condition_problem("  ", Ctx::Npc).unwrap_err(),
            "it is empty"
        );
        assert!(condition_problem("chance:50 and quest:intro = done", Ctx::Quest).is_ok());
        assert!(condition_problem("chance:050", Ctx::Quest).is_err());
    }

    #[test]
    fn deep_conditions_are_refused_not_overflowed() {
        let parens = |n: usize| format!("{}hp < 0.5{}", "(".repeat(n), ")".repeat(n));
        let nots = |n: usize| format!("{}hp < 0.5", "not ".repeat(n));
        assert!(condition_problem(&parens(MAX_CONDITION_DEPTH), Ctx::Npc).is_ok());
        assert!(condition_problem(&nots(MAX_CONDITION_DEPTH), Ctx::Npc).is_ok());
        for text in [
            parens(MAX_CONDITION_DEPTH + 1),
            nots(MAX_CONDITION_DEPTH + 1),
            parens(8000),
            nots(16000),
        ] {
            let e = condition_problem(&text, Ctx::Npc).unwrap_err();
            assert!(e.contains("more than 64 deep"), "{e}");
        }
        // depth counts nesting, not how many groups follow one another
        let wide = vec!["(hp < 0.5)"; 200].join(" or ");
        assert!(condition_problem(&wide, Ctx::Npc).is_ok());
    }

    #[test]
    fn events() {
        assert!(valid_event("aggro") && valid_event("hp < 0.5") && valid_event("timer 1000"));
        assert!(!valid_event("hp < 2") && !valid_event("phase 9") && !valid_event("signal Bad"));
    }
}
