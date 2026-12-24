use super::*;

/// A pack NPC id or a quest spawn index.
#[derive(Debug, Clone)]
pub enum Npc {
    /// Named pack NPC.
    Id(String),
    /// Index returned by a spawn action.
    Spawn(usize),
    /// One of several NPCs of a pack id, by the host's number for it, which
    /// no other living NPC of the id has (npc 0.20.0). Read on
    /// [`Trigger::NpcMove`], [`Trigger::NpcHp`], [`Trigger::Kill`],
    /// [`Trigger::NpcDeath`] and [`Trigger::NpcGone`]; elsewhere it is the id. Once one is given for
    /// an id, those triggers naming the id without one do nothing.
    Instance {
        /// The pack NPC id.
        id: String,
        /// The host's number for this NPC of the id. The spec's form is 0 to
        /// 2147483647 (a `run_quest` input refuses more); the engine keeps
        /// any `u32` apart, so a host should keep to that range for its runs
        /// to replay as input.
        instance: u32,
    },
}
impl From<Npc> for J {
    fn from(npc: Npc) -> J {
        match npc {
            Npc::Id(id) => id.into(),
            Npc::Spawn(i) => i.into(),
            Npc::Instance { id, instance } => json!({ "id": id, "instance": instance }),
        }
    }
}

/// A resolved spawn or display location.
#[derive(Debug, Clone)]
pub enum Spot {
    /// Pack place or map region.
    Place(String),
    /// Pixel coordinates.
    Pixels(i64, i64),
}

macro_rules! triggers {
    ($($(#[doc = $doc:literal])* $name:ident = $tag:literal { $($key:ident: $ty:ty),* }),* $(,)?) => {
        /// Arena inputs. The engine derives gate, near, hold, elapsed and timer events itself.
        #[derive(Clone,Debug)]
        pub enum Trigger {
            $(#[doc = $tag] $(#[doc = ""] #[doc = $doc])*
            $name { $(#[doc = stringify!($key)] $key: $ty),* }),*
        }
        impl Trigger {
            pub(super) fn into_row(self) -> J {
                let mut row = match self {
                    $(Self::$name { $($key),* } => json!({
                        "ev": $tag, $(stringify!($key): J::from($key)),*
                    })),*
                };
                // an Npc::Instance gives the id as npc and its number as instance
                if let Some(o) = row["npc"].as_object().cloned() {
                    row["npc"] = o["id"].clone();
                    if matches!(row["ev"].as_str(), Some("npc_move" | "npc_hp" | "kill" | "npc_death" | "npc_gone")) {
                        row["instance"] = o["instance"].clone();
                    }
                }
                row
            }
        }
    }
}

triggers! {
    Enter = "enter" { pid: Pid, region: String },
    Leave = "leave" { pid: Pid, region: String },
    /// `ball` is a spawned ball's index or an arena ball's
    /// ([`ARENA_BALL`](super::ARENA_BALL) + id); any other index does
    /// nothing (npc 0.21.0, 0.22.0). So for `BallGoal` and `BallDrop`.
    BallCarry = "ball_carry" { pid: Pid, ball: usize },
    /// `x` and `y` are the pixel centre of the goal tile the ball scored
    /// in, 16 × tile + 8 on each axis. A `ball_goal` with `at` fires only
    /// when both are given and inside it (npc 0.18.0).
    BallGoal = "ball_goal" { ball: usize, x: Option<i64>, y: Option<i64> },
    BallDrop = "ball_drop" { pid: Pid, ball: usize },
    /// A ball's carry ended with no drop (npc 0.27.0): a ball game ended, a
    /// ball count lowered, or a ball the zone moves. It ends the ball's carry
    /// whoever carries it and fires no trigger: it meets no `ball_drop` or
    /// `ball_goal` goal, and `carried`, a `sustain` and `ball_carry` with `to`
    /// stop counting the ball. `ball` as for [`Trigger::BallCarry`].
    BallLost = "ball_lost" { pid: Pid, ball: usize },
    /// `flag` is a spawned flag's index (npc 0.23.0) or an arena flag's
    /// ([`ARENA_FLAG`](super::ARENA_FLAG) + id, npc 0.25.0); any other
    /// index does nothing. So for `FlagDrop`.
    FlagPickup = "flag_pickup" { pid: Pid, flag: usize },
    /// Any drop the carrier's client reports, by hand or when its drop timer
    /// runs out, is an ordinary `FlagDrop` (said outright in npc 0.26.0); a
    /// death, a ship or team change, or leaving is none.
    FlagDrop = "flag_drop" { pid: Pid, flag: usize },
    /// A flag's carry ended with no drop (npc 0.26.0): a flag game reset, a
    /// game won, or a flag another module takes back. It ends the flag's
    /// carry whoever carries it and fires no trigger: it meets no
    /// `flag_drop` goal, and `carried`, a `sustain` and `ball_carry` with
    /// `to` stop counting the flag. `flag` as for [`Trigger::FlagPickup`].
    FlagLost = "flag_lost" { pid: Pid, flag: usize },
    Prize = "prize" { pid: Pid, kind: String },
    Attach = "attach" { pid: Pid },
    NpcArrive = "npc_arrive" { npc: Npc, at: String },
    NpcHp = "npc_hp" { npc: Npc, hp: f64 },
    NpcDeath = "npc_death" { npc: Npc },
    /// An NPC of a pack id gone without dying, such as one despawned or one
    /// removed right after its spawn (npc 0.24.0): it counts no death and
    /// fires no trigger. With an [`Npc::Instance`] that instance leaves the
    /// living; on an id read as one NPC, its health goes back to full, its
    /// position is forgotten and it is dead for the next death. A quest
    /// spawn's index does nothing: the quest's own `despawn` takes those.
    NpcGone = "npc_gone" { npc: Npc },
    NpcPhase = "npc_phase" { npc: Npc, phase: String },
    NpcState = "npc_state" { npc: Npc, state: String },
    Talk = "talk" { pid: Pid, npc: String, node: String },
    Choice = "choice" { pid: Pid, npc: String, node: String, option: usize },
    HitTaken = "hit_taken" { pid: Pid },
    Death = "death" { pid: Pid },
    Kill = "kill" { pid: Pid, npc: Npc },
    /// `ship` is 1 (Warbird) to 8 (Shark), one more than the game's 0–7, or
    /// 9, the spectator ship (npc 0.27.0): going into spectator mode.
    ShipChange = "ship_change" { pid: Pid, ship: i64 },
    FreqChange = "freq_change" { pid: Pid, freq: i64 },
    World = "world" { flag: String, set: bool },
    Signal = "signal" { name: String },
    StartQuest = "start_quest" { pid: Pid, quest: String },
    Respawn = "respawn" { pid: Pid },
    LeaveArena = "leave_arena" { pid: Pid },
    EnterArena = "enter_arena" { pid: Pid },
    NpcMove = "npc_move" { npc: Npc, x: i64, y: i64 },
}

impl From<&J> for Spot {
    fn from(at: &J) -> Self {
        if let Some(name) = at.as_str() {
            Self::Place(name.to_owned())
        } else {
            Self::Pixels(n(&at[0]), n(&at[1]))
        }
    }
}

macro_rules! actions {
    ($($name:ident = $tag:literal { $($key:ident: $ty:ty),* }),* $(,)?) => {
        /// Requests for the arena host, with resolved spawn indices and locations.
        #[derive(Debug)]
        pub enum Action {
            $(#[doc = $tag]
            $name { $(#[doc = stringify!($key)] $key: $ty),* }),*
        }
        impl Action {
            pub(super) fn from_row(row:&J) -> Option<Self> {
                match s(&row["do"]) {
                    $($tag => Some(Self::$name {
                        $($key: field!(row, $key)),*
                    })),*,
                    _ => None,
                }
            }
        }
    }
}
macro_rules! field {
    ($row:ident, at) => {
        Spot::from(&$row["at"])
    };
    ($row:ident, duration) => {
        $row["for"].as_i64()
    };
    ($row:ident, function) => {
        s(&$row["fn"]).to_owned()
    };
    ($row:ident, location) => {
        $row.get("at").map(Spot::from)
    };
    ($row:ident, $key:ident) => {
        serde_json::from_value($row[stringify!($key)].clone()).expect("checked action field")
    };
}

actions! {
    Signal = "signal" { name:String },
    Spawn = "spawn" { npc:String, at:Spot, index:usize },
    SpawnGroup = "spawn_group" { npc:String, at:Spot, index:Vec<usize> },
    Despawn = "despawn" { npc:String, index:Option<usize> },
    NpcState = "npc_state" { npc:String, index:Option<usize>, state:String },
    NpcPath = "npc_path" { npc:String, index:Option<usize>, path:String },
    Bark = "bark" { npc:String, index:Option<usize>, text:String },
    NpcAttitude = "npc_attitude" { npc:Option<String>, faction:Option<String>, index:Option<usize>, attitude:String, to:String, duration:Option<i64> },
    Bricks = "bricks" { id:String },
    ClearBricks = "clear_bricks" { id:String },
    Lvz = "lvz" { show:Option<String>, hide:Option<String>, location:Option<Spot>, to:String },
    WorldFlag = "world_flag" { flag:String, set:bool, duration:Option<i64>, until:Option<String> },
    SpawnBall = "spawn_ball" { at:Spot, index:usize, lvz:Option<String> },
    SpawnFlag = "spawn_flag" { at:Spot, index:usize },
    Prize = "prize" { kind:String },
    Warp = "warp" { to:String },
    Stage = "stage" { to:String },
    Timer = "timer" { name:String, s:Option<i64>, repeat:bool, stop:bool },
    Start = "start" { quest:String },
    Banner = "banner" { text:String, style:String, to:String },
    Message = "message" { text:String, to:String },
    Sound = "sound" { id:String, to:String },
    Music = "music" { id:String, to:String },
    Script = "script" { function:String },
}
