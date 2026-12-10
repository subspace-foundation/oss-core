//! The matchmaking page's conformance vectors (`tests/vectors/matchmaking/`,
//! vendored from subspace-extensions; see the README there), run against
//! `oss_proto::ext::matchmaking`.

use oss_proto::ext::ExtError;
use oss_proto::ext::matchmaking::{
    Action, GroupOp, GroupState, MatchEnd, MatchState, MatchmakingMessage as M, MmResult, Phase,
    Queue, QueueState, Queues, RatingChange, Slot, SubOffer, Team,
};
use serde_json::{Value, json};

const MESSAGES: &str = include_str!("vectors/matchmaking/messages.json");
const ERRORS: &str = include_str!("vectors/matchmaking/errors.json");

fn hex(s: &str) -> Vec<u8> {
    assert!(s.len().is_multiple_of(2), "odd hex {s:?}");
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn to_hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn cases(file: &str) -> Vec<Value> {
    let v: Value = serde_json::from_str(file).unwrap();
    assert_eq!(v["spec"], "matchmaking");
    assert_eq!(v["spec_version"], "0.2.0");
    v["cases"].as_array().unwrap().clone()
}

// ---- Rust to the vectors' JSON ----------------------------------------------

fn opt<T: Into<Value>>(v: Option<T>) -> Value {
    v.map_or(Value::Null, Into::into)
}

fn queue_json(q: &Queue) -> Value {
    json!({
        "name": q.name, "description": q.description, "solo": q.solo, "groups": q.groups,
        "queued": q.queued, "est_wait": opt(q.est_wait), "state": q.state.name(), "wait": q.wait,
    })
}

fn slot_json(s: &Slot) -> Value {
    json!({
        "name": s.name, "ship": s.ship, "lives": opt(s.lives), "ready": s.ready,
        "lagged_out": s.lagged_out, "sub_wanted": s.sub_wanted, "lagouts": s.lagouts,
        "rating": opt(s.rating),
    })
}

fn to_json(m: &M) -> Value {
    match m {
        M::StatusReq => json!({"msg": "status_req"}),
        M::Join { req, queue } => json!({"msg": "join", "req": req, "queue": queue}),
        M::Leave { req, queue } => json!({"msg": "leave", "req": req, "queue": queue}),
        M::SubAccept { req, match_id } => {
            json!({"msg": "sub_accept", "req": req, "match_id": match_id})
        }
        M::Ready { req, ready } => json!({"msg": "ready", "req": req, "ready": ready}),
        M::Group { req, op, name } => {
            json!({"msg": "group", "req": req, "op": op.name(), "name": name})
        }
        M::Queues(q) => json!({
            "msg": "queues",
            "queues": q.queues.iter().map(queue_json).collect::<Vec<_>>(),
            "hold": opt(q.hold),
        }),
        M::MatchState(m) => json!({
            "msg": "match_state", "match_id": m.match_id, "match_type": m.match_type,
            "phase": m.phase.name(), "ticks_left": opt(m.ticks_left),
            "teams": m.teams.iter().map(|t| json!({
                "freq": t.freq, "score": t.score, "rating": opt(t.rating),
                "win_pct": opt(t.win_pct),
                "slots": t.slots.iter().map(slot_json).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
        }),
        M::MatchEnd(e) => json!({
            "msg": "match_end", "match_id": e.match_id, "winner": opt(e.winner),
            "reason": e.reason, "game_id": opt(e.game_id),
            "changes": e.changes.iter().map(|c| json!({
                "name": c.name, "freq": c.freq, "change": c.change,
            })).collect::<Vec<_>>(),
        }),
        M::SubOffer(o) => json!({
            "msg": "sub_offer", "match_id": o.match_id, "match_type": o.match_type,
            "freq": o.freq, "ship": opt(o.ship), "expires": opt(o.expires),
        }),
        M::Result(r) => json!({
            "msg": "result", "req": r.req, "action": r.action.name(), "status": r.status,
            "message": r.message,
        }),
        M::GroupState(g) => json!({
            "msg": "group_state", "members": g.members,
            "invite_from": opt(g.invite_from.clone()), "invite_ticks": opt(g.invite_ticks),
        }),
    }
}

// ---- the vectors' JSON to Rust ----------------------------------------------

/// A JSON message the Rust types can't hold (an op the page doesn't name, a
/// number out of its type's range): the encoder can never be asked for it,
/// so it counts as refused.
#[derive(Debug)]
struct Unrepresentable;

type R<T> = Result<T, Unrepresentable>;

fn int<T: TryFrom<i64>>(v: &Value) -> R<T> {
    v.as_i64()
        .and_then(|n| T::try_from(n).ok())
        .ok_or(Unrepresentable)
}

fn opt_int<T: TryFrom<i64>>(v: &Value) -> R<Option<T>> {
    if v.is_null() {
        Ok(None)
    } else {
        int(v).map(Some)
    }
}

fn text(v: &Value) -> R<String> {
    v.as_str().map(str::to_owned).ok_or(Unrepresentable)
}

fn flag(v: &Value) -> R<bool> {
    v.as_bool().ok_or(Unrepresentable)
}

fn list(v: &Value) -> R<&Vec<Value>> {
    v.as_array().ok_or(Unrepresentable)
}

fn named<T: Copy>(v: &Value, all: &[T], name: fn(T) -> &'static str) -> R<T> {
    let s = v.as_str().ok_or(Unrepresentable)?;
    all.iter()
        .copied()
        .find(|t| name(*t) == s)
        .ok_or(Unrepresentable)
}

const STATES: [QueueState; 3] = [QueueState::None, QueueState::Searching, QueueState::Playing];
const PHASES: [Phase; 4] = [
    Phase::Arriving,
    Phase::ReadyCheck,
    Phase::Countdown,
    Phase::Playing,
];
const ACTIONS: [Action; 5] = [
    Action::Join,
    Action::Leave,
    Action::Sub,
    Action::Ready,
    Action::Group,
];
const OPS: [GroupOp; 5] = [
    GroupOp::Invite,
    GroupOp::Accept,
    GroupOp::Decline,
    GroupOp::Leave,
    GroupOp::Disband,
];

fn from_json(v: &Value) -> R<M> {
    Ok(match v["msg"].as_str().unwrap() {
        "status_req" => M::StatusReq,
        "join" => M::Join {
            req: int(&v["req"])?,
            queue: text(&v["queue"])?,
        },
        "leave" => M::Leave {
            req: int(&v["req"])?,
            queue: text(&v["queue"])?,
        },
        "sub_accept" => M::SubAccept {
            req: int(&v["req"])?,
            match_id: int(&v["match_id"])?,
        },
        "ready" => M::Ready {
            req: int(&v["req"])?,
            ready: flag(&v["ready"])?,
        },
        "group" => M::Group {
            req: int(&v["req"])?,
            op: named(&v["op"], &OPS, GroupOp::name)?,
            name: text(&v["name"])?,
        },
        "queues" => M::Queues(Queues {
            queues: list(&v["queues"])?
                .iter()
                .map(|q| {
                    Ok(Queue {
                        name: text(&q["name"])?,
                        description: text(&q["description"])?,
                        solo: flag(&q["solo"])?,
                        groups: flag(&q["groups"])?,
                        queued: int(&q["queued"])?,
                        est_wait: opt_int(&q["est_wait"])?,
                        state: named(&q["state"], &STATES, QueueState::name)?,
                        wait: int(&q["wait"])?,
                    })
                })
                .collect::<R<_>>()?,
            // absent, as from a 0.1.0 server, or null: no hold field
            hold: opt_int(&v["hold"])?,
        }),
        "match_state" => M::MatchState(MatchState {
            match_id: int(&v["match_id"])?,
            match_type: text(&v["match_type"])?,
            phase: named(&v["phase"], &PHASES, Phase::name)?,
            ticks_left: opt_int(&v["ticks_left"])?,
            teams: list(&v["teams"])?
                .iter()
                .map(|t| {
                    Ok(Team {
                        freq: int(&t["freq"])?,
                        score: int(&t["score"])?,
                        rating: opt_int(&t["rating"])?,
                        win_pct: opt_int(&t["win_pct"])?,
                        slots: list(&t["slots"])?
                            .iter()
                            .map(|s| {
                                Ok(Slot {
                                    name: text(&s["name"])?,
                                    ship: int(&s["ship"])?,
                                    lives: opt_int(&s["lives"])?,
                                    ready: flag(&s["ready"])?,
                                    lagged_out: flag(&s["lagged_out"])?,
                                    sub_wanted: flag(&s["sub_wanted"])?,
                                    lagouts: int(&s["lagouts"])?,
                                    rating: opt_int(&s["rating"])?,
                                })
                            })
                            .collect::<R<_>>()?,
                    })
                })
                .collect::<R<_>>()?,
        }),
        "match_end" => M::MatchEnd(MatchEnd {
            match_id: int(&v["match_id"])?,
            winner: opt_int(&v["winner"])?,
            reason: int(&v["reason"])?,
            game_id: if v["game_id"].is_null() {
                None
            } else {
                Some(v["game_id"].as_u64().ok_or(Unrepresentable)?)
            },
            changes: list(&v["changes"])?
                .iter()
                .map(|c| {
                    Ok(RatingChange {
                        name: text(&c["name"])?,
                        freq: int(&c["freq"])?,
                        change: int(&c["change"])?,
                    })
                })
                .collect::<R<_>>()?,
        }),
        "sub_offer" => M::SubOffer(SubOffer {
            match_id: int(&v["match_id"])?,
            match_type: text(&v["match_type"])?,
            freq: int(&v["freq"])?,
            ship: opt_int(&v["ship"])?,
            expires: opt_int(&v["expires"])?,
        }),
        "result" => M::Result(MmResult {
            req: int(&v["req"])?,
            action: named(&v["action"], &ACTIONS, Action::name)?,
            status: int(&v["status"])?,
            message: text(&v["message"])?,
        }),
        "group_state" => M::GroupState(GroupState {
            members: list(&v["members"])?.iter().map(text).collect::<R<_>>()?,
            invite_from: if v["invite_from"].is_null() {
                None
            } else {
                Some(text(&v["invite_from"])?)
            },
            invite_ticks: opt_int(&v["invite_ticks"])?,
        }),
        other => panic!("unknown msg {other:?}"),
    })
}

/// Runs one case; returns its op.
fn run(c: &Value) -> &str {
    let id = c["id"].as_str().unwrap();
    let op = c["op"].as_str().unwrap();
    let expect = &c["expect"];
    match op {
        "decode" => {
            let bytes = hex(c["input"]["payload_hex"].as_str().unwrap());
            let got = M::decode(&bytes);
            if let Some(err) = expect["error"].as_str() {
                let e = got.expect_err(id);
                assert_eq!(e.code(), err, "{id}: {e:?}");
            } else {
                let m = got.unwrap_or_else(|e| panic!("{id}: {e:?}"));
                assert_eq!(to_json(&m), expect["ok"], "{id}");
            }
        }
        "encode" => {
            let msg = from_json(&c["input"]["message"]);
            if let Some(err) = expect["error"].as_str() {
                assert_eq!(
                    err, "malformed",
                    "{id}: the encoder only refuses as malformed"
                );
                if let Ok(m) = msg {
                    let e = m.encode().expect_err(id);
                    assert!(matches!(e, ExtError::Malformed(_)), "{id}: {e:?}");
                }
            } else {
                let m = msg.unwrap_or_else(|e| panic!("{id}: {e:?}"));
                let b = m.encode().unwrap_or_else(|e| panic!("{id}: {e:?}"));
                assert_eq!(to_hex(&b), expect["ok"]["payload_hex"], "{id}");
                assert_eq!(M::decode(&b).unwrap(), m, "{id}: round trip");
            }
        }
        other => panic!("{id}: unknown op {other}"),
    }
    op
}

fn counts(cases: &[Value]) -> (usize, usize) {
    let ops: Vec<&str> = cases.iter().map(run).collect();
    let dec = ops.iter().filter(|o| **o == "decode").count();
    (dec, ops.len() - dec)
}

#[test]
fn every_message_vector_passes() {
    assert_eq!(counts(&cases(MESSAGES)), (47, 43));
}

#[test]
fn every_error_vector_passes() {
    assert_eq!(counts(&cases(ERRORS)), (55, 8));
}

#[test]
fn the_unrepresentable_encode_vectors_are_the_ones_expected() {
    // These are refused before the encoder: Rust's types can't hold them.
    let refused: Vec<String> = cases(ERRORS)
        .iter()
        .filter(|c| c["op"] == "encode" && from_json(&c["input"]["message"]).is_err())
        .map(|c| c["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(refused, ["encode-group-unknown-op"]);
}
