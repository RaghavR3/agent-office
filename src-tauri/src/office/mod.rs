//! The office model. With Orca, rooms are Orca's repos and folder workspaces and agents are its
//! Claude terminals. With cmux, rooms are folders and agents are the Claude sessions our hook
//! hears from in cmux terminals. Status comes from Orca's feed and our hook, whichever is newer.

use crate::brief::{self, clip, Brief};
use crate::hooks::{HookCache, Session};
use crate::status::{PaneStatus, StatusCache};
use crate::transcript;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

mod cos;
mod sync;

pub use cos::Action;

pub const DEFAULT_COS_NAME: &str = "Raggy";
pub const HQ: &str = "hq";

const NAMES: &[&str] = &[
    "Otto", "Wren", "Iris", "Hugo", "Mabel", "Ada", "Bea", "Cleo", "Dex", "Elio", "Faye", "Gus",
    "Hazel", "Ivo", "June", "Kit", "Lark", "Milo", "Nell", "Odile", "Pip", "Quill", "Rosa", "Saul",
    "Tess", "Uma", "Vera", "Wes", "Yara", "Zeno", "Arlo", "Bram", "Cass", "Dora", "Edie", "Finn",
    "Greta", "Hal", "Inez", "Jude", "Koa", "Lulu", "Mae", "Nico", "Orla", "Pax", "Remy", "Sage",
    "Theo", "Una", "Vida", "Wynn", "Alma", "Bo", "Clem", "Dot", "Esme", "Fern", "Gil", "Hollis",
];

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default, rename_all = "camelCase")]
pub struct Persisted {
    pub names: HashMap<String, String>,
    pub managed: HashMap<String, Managed>,
    pub cos_handle: Option<String>,
    pub cos_processed_at: i64,
    pub seen: HashMap<String, i64>,
    pub requests: Vec<CosRequest>,
    pub next_ref: u32,
    pub cos_name: String,
    /// Set on first start, until you've named the chief of staff.
    pub ask_cos_name: bool,
    /// Office-only room names, keyed by room id. Orca keeps its own names.
    pub room_names: HashMap<String, String>,
    /// Rooms left out of the office. They stay in Orca.
    pub hidden_rooms: Vec<String>,
    /// The order rooms go round the ring, clockwise from the top left.
    pub room_order: Vec<String>,
    /// The session title an agent had when you cleared it, so the stale title isn't shown as its task.
    pub cleared_titles: HashMap<String, String>,
    pub notifications_off: bool,
    /// With Summer as chief of staff, keep the normal office instead of the dream house.
    pub dream_house_off: bool,
    /// Which terminal app to show: "auto" (Orca when it's running, else cmux), "orca" or "cmux".
    pub host: String,
    pub cmux_password: String,
    /// Where `claude` is, when it isn't on your login PATH.
    pub claude_path: String,
    /// The rooms when the office runs on cmux, as folder paths.
    pub folders: Vec<String>,
    /// Names you gave sessions, by agent; shown as what they're on.
    pub session_names: HashMap<String, String>,
    /// Sessions you named, so you can bring them back after their tab is gone.
    pub saved: Vec<SavedSession>,
    /// The chief of staff's latest rundown of what needs you.
    pub briefing: Option<Briefing>,
    /// What the last rundown was asked about, so an unchanged office isn't asked about again.
    pub briefing_key: String,
    pub briefing_sent_at: i64,
    pub briefing_pending: bool,
    pub next_brief: u32,
    pub briefs_since_clear: u32,
    /// The instructions the running chief of staff was started with.
    pub cos_contract: u32,
    /// Desks you picked for agents when hiring them, by agent.
    pub desks: HashMap<String, u32>,
    /// Each terminal's session title, so an agent can be recognised if its terminal changes.
    pub titles: HashMap<String, String>,
    /// Agents whose terminal went away (Orca restarting, say), kept a week in case the same
    /// session comes back in a new terminal.
    pub retired: Vec<Retired>,
    /// Terminals you removed that Orca couldn't close; kept off the floor until they're gone.
    pub ignored: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Retired {
    pub title: String,
    pub name: String,
    pub managed: Option<Managed>,
    pub desk: Option<u32>,
    pub session_name: Option<String>,
    pub was_cos: bool,
    pub at: i64,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct Briefing {
    pub summary: String,
    pub items: Vec<BriefItem>,
    pub at: i64,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct BriefItem {
    /// decide | unblock | review | connect | next
    pub kind: String,
    pub text: String,
    pub agents: Vec<String>,
    pub action: Option<BriefAction>,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default)]
pub struct BriefAction {
    /// open | mcp | tell | handoff
    #[serde(rename = "type")]
    pub kind: String,
    pub agent: String,
    pub text: String,
    pub server: String,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct SavedSession {
    /// Claude's session id.
    pub id: String,
    pub name: String,
    pub room_id: String,
    pub cwd: String,
    pub saved_at: i64,
    /// Whether an agent has it open right now (worked out for each snapshot).
    pub open: bool,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Managed {
    pub session_id: String,
    pub role: String,
    pub task: Option<String>,
    pub created_at: i64,
    pub cwd: String,
    /// The cmux workspace opened for this agent, closed again when it's removed.
    pub workspace: Option<String>,
    /// Orca's id for the process it launched. A new one means Orca relaunched the session
    /// itself (after a restart), without the settings the office started it with.
    pub incarnation: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct CosRequest {
    pub id: String,
    pub text: String,
    pub created_at: i64,
    pub sent_at: i64,
    /// queued → sent → (asking → sent) → routed | replied | failed
    pub state: String,
    pub question: Option<String>,
    pub options: Vec<RouteOption>,
    pub result: Option<String>,
    pub agent_id: Option<String>,
    pub dismissed: bool,
    /// Files you attached. They go to whoever takes the task; the chief of staff only sees names.
    pub files: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct RouteOption {
    pub label: String,
    pub room: String,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Room {
    pub id: String,
    pub name: String,
    /// The name Orca uses, shown when the office name differs.
    pub original: String,
    pub path: String,
    pub kind: String,
    pub color: Option<String>,
    /// Workspaces in this repo that you've named in Orca (Building, GTM/Ops...). Branch-named ones don't count.
    pub areas: Vec<Area>,
    #[serde(skip)]
    pub selector: String,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Area {
    pub id: String,
    pub name: String,
    #[serde(skip)]
    pub path: String,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AgentView {
    pub id: String,
    pub name: String,
    pub room_id: String,
    pub role: String,
    pub managed: bool,
    pub title: String,
    /// What the agent was given to do, in a few words, so you can tell who's on what.
    pub task: String,
    /// starting | working | waiting | needs_you | done | idle
    pub state: String,
    pub brief: Option<Brief>,
    pub activity: Option<String>,
    pub prompt: Option<String>,
    pub updated_at: i64,
    pub unread: bool,
    pub area: Option<String>,
    /// Subagents this agent is running right now.
    pub helpers: Vec<transcript::Helper>,
    /// Questions from Claude's own question box, waiting for an answer.
    pub ask: Option<Vec<transcript::AskQuestion>>,
    /// The desk you picked for them, if you did.
    pub desk: Option<u32>,
    /// Tool calls in its current session: how much paper is on the desk.
    pub work: u32,
    /// Claude is on a screen only you can answer in its terminal, like trusting a folder.
    pub blocked: bool,
    /// Pages the agent built for its work, the most recently changed first.
    pub screens: Vec<crate::screens::Screen>,
    #[serde(skip)]
    pub transcript: Option<PathBuf>,
}

impl AgentView {
    /// Claude's id for the session, which names its transcript.
    pub fn session_id(&self) -> Option<String> {
        Some(self.transcript.as_ref()?.file_stem()?.to_str()?.to_string())
    }
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub connected: bool,
    pub error: Option<String>,
    pub rooms: Vec<Room>,
    pub hidden_rooms: Vec<Room>,
    pub agents: Vec<AgentView>,
    pub requests: Vec<CosRequest>,
    pub cos_name: String,
    pub ask_cos_name: bool,
    pub notifications: bool,
    pub dream_house: bool,
    pub setup: Setup,
    pub usage: Option<crate::usage::Usage>,
    pub mcp: Vec<crate::mcp::Server>,
    pub saved: Vec<SavedSession>,
    pub briefing: Option<Briefing>,
    pub briefing_busy: bool,
    /// Screens whose agent isn't in the office any more, newest first.
    pub earlier_screens: Vec<crate::screens::Screen>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Setup {
    /// The terminal app the office is showing.
    pub host: &'static str,
    pub preference: String,
    pub orca: bool,
    pub cmux: bool,
    /// Whether our status hook is in ~/.claude/settings.json.
    pub hooks: bool,
    /// Why the office can't drive cmux, when it can't.
    pub cmux_access: Option<String>,
    pub cmux_password: bool,
    /// Whether Claude Code was found, for the office's own terminals.
    pub claude: bool,
    pub claude_path: String,
    /// Agents still running in the office's own terminals while it shows another app, out of sight.
    pub elsewhere: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Host {
    #[default]
    Orca,
    Cmux,
    /// The office's own terminals, so nothing but Claude Code is needed.
    Builtin,
}

/// Which terminal app an agent's id belongs to.
pub fn host_of(handle: &str) -> Host {
    if handle.starts_with("cmux:") {
        Host::Cmux
    } else if handle.starts_with(crate::pty::PREFIX) {
        Host::Builtin
    } else {
        Host::Orca
    }
}

pub struct Pending {
    pub id: String,
    pub name: String,
    pub room_id: String,
    pub role: String,
    pub area: Option<String>,
    /// Set once Orca has made the terminal. The placeholder stays until Orca lists it, so the
    /// new agent never vanishes between the two.
    pub handle: Option<String>,
    pub desk: Option<u32>,
    /// When the hire started; a placeholder whose terminal never shows up is let go.
    pub since: i64,
}

#[derive(Default)]
pub struct Live {
    pub repos: Vec<Value>,
    pub worktrees: Vec<Value>,
    pub folders: Vec<Value>,
    pub terminals: Vec<Value>,
    pub status: StatusCache,
    pub error: Option<String>,
    pub pending: Vec<Pending>,
    /// Terminals created by us that haven't received their first prompt yet.
    pub starting: HashSet<String>,
    /// Agents being restarted on a newly chosen Claude account.
    pub restarting: HashSet<String>,
    pub descriptions: HashMap<String, String>,
    /// Running subagents per agent, with the transcript's length and last-changed time when read.
    pub helpers: HashMap<String, (u64, Vec<transcript::Helper>, i64)>,
    /// Each session's helpers, read from Claude Code's subagents folder.
    pub subagents: transcript::Subagents,
    /// The last thing you said to each agent, from its transcript.
    pub prompts: HashMap<String, String>,
    /// Per agent, a fingerprint of its state and message, and when that last changed.
    pub stable: HashMap<String, (u64, i64)>,
    /// Tool calls each agent's current session has made.
    pub work: HashMap<String, u32>,
    pub asks: HashMap<String, Vec<transcript::AskQuestion>>,
    /// Agents whose last turn was cut short (Esc), whatever a status feed still says.
    pub interrupted: HashSet<String>,
    pub host: Host,
    pub orca_up: bool,
    pub cmux_up: bool,
    pub cmux_access: Option<String>,
    /// Claude Code, for the office's own terminals.
    pub claude: Option<PathBuf>,
    /// Whether agents left running in the office's own terminals have been started again.
    pub builtin_resumed: bool,
    /// Agents whose Claude is stuck on a screen only you can answer (trusting a folder,
    /// signing in), with why and since when.
    pub blocked: HashMap<String, (String, i64)>,
    pub hooks_installed: bool,
    pub hooks: HookCache,
    /// Our hook's view of each agent, keyed like agents are (Orca handle or "cmux:<surface>").
    pub hook_status: HashMap<String, PaneStatus>,
    /// Per transcript: the length and time it was last read at, and what it said.
    pub digests: HashMap<PathBuf, (u64, i64, transcript::Latest)>,
    /// Claude plan usage and accounts, from Orca.
    pub usage: Option<crate::usage::Usage>,
    pub mcp: crate::mcp::Reader,
    /// MCP servers from ~/.claude.json, as (name, scope).
    pub mcp_known: Vec<(String, String)>,
    pub mcp_servers: Vec<crate::mcp::Server>,
    /// Per agent, the servers (by name) its session needs signed in, couldn't reach, or saw fail.
    pub mcp_trouble: HashMap<String, HashSet<String>>,
    /// Terminals the office opened to sign in to a server, and whether they've shown up yet.
    pub signins: HashMap<String, (String, bool)>,
    /// Servers each agent should reconnect once it's free.
    pub reconnect: HashMap<String, HashSet<String>>,
    /// Other commands to type into an agent once it's free, like `/rename`.
    pub later: HashMap<String, Vec<String>>,
    /// The office as last summarised for a rundown, and when it last changed.
    pub brief_seen: (String, i64),
    pub brief_now: bool,
}

pub struct Office {
    pub p: Persisted,
    pub live: Live,
    pub data_dir: PathBuf,
}

impl Office {
    pub fn load(data_dir: PathBuf) -> Self {
        let p = match std::fs::read_to_string(data_dir.join("office.json")) {
            Ok(s) => serde_json::from_str(&s).unwrap_or_default(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Persisted { ask_cos_name: true, ..Default::default() },
            Err(_) => Persisted::default(),
        };
        Office { p, live: Live::default(), data_dir }
    }

    pub fn save(&self) {
        let _ = std::fs::create_dir_all(&self.data_dir);
        let tmp = self.data_dir.join("office.json.tmp");
        if let Ok(s) = serde_json::to_string_pretty(&self.p) && std::fs::write(&tmp, s).is_ok() {
            let _ = std::fs::rename(tmp, self.data_dir.join("office.json"));
        }
    }

    pub fn cos_name(&self) -> String {
        let n = self.p.cos_name.trim();
        if n.is_empty() { DEFAULT_COS_NAME.into() } else { n.to_string() }
    }

    pub fn write_contracts(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(self.attachments_dir())?;
        std::fs::write(self.contract_path("worker"), crate::contract::WORKER)?;
        std::fs::write(self.contract_path("cos"), crate::contract::cos(&self.cos_name()))
    }

    /// Where images you attach are saved. Agents started here can read it without asking.
    pub fn attachments_dir(&self) -> PathBuf {
        self.data_dir.join("attachments")
    }

    pub fn contract_path(&self, role: &str) -> PathBuf {
        self.data_dir.join(format!("{role}-contract.md"))
    }

    // ---- rooms -------------------------------------------------------------------------------

    /// The rooms in the office: your names, your order, hidden ones left out.
    pub fn rooms(&self) -> Vec<Room> {
        let mut rooms: Vec<Room> = self.all_rooms().into_iter().filter(|r| !self.p.hidden_rooms.contains(&r.id)).collect();
        for r in &mut rooms {
            if let Some(n) = self.p.room_names.get(&r.id) {
                r.name = n.clone();
            }
        }
        // Stable, so rooms you haven't placed keep Orca's order after the ones you have.
        rooms.sort_by_key(|r| self.p.room_order.iter().position(|x| x == &r.id).unwrap_or(usize::MAX));
        rooms
    }

    pub fn hidden_rooms(&self) -> Vec<Room> {
        self.all_rooms().into_iter().filter(|r| self.p.hidden_rooms.contains(&r.id)).collect()
    }

    /// Every room the terminal app knows, under its own names.
    fn all_rooms(&self) -> Vec<Room> {
        if self.live.host != Host::Orca {
            return self.folder_rooms();
        }
        let mut out = vec![];
        for r in &self.live.repos {
            let id = r["id"].as_str().unwrap_or_default();
            let path = r["path"].as_str().unwrap_or_default();
            if id.is_empty() || path.starts_with("/private/") || path.starts_with("/tmp/") {
                continue;
            }
            let main = self.live.worktrees.iter().find(|w| {
                w["repoId"] == id && (w["isMainWorktree"] == true || w["path"] == path)
            });
            let Some(main) = main else { continue };
            let mut areas: Vec<Area> = self
                .live
                .worktrees
                .iter()
                .filter(|w| w["repoId"] == id && w["displayNameMode"] == "fixed")
                .filter(|w| !w["path"].as_str().unwrap_or("").starts_with("/private/"))
                .map(|w| Area {
                    id: w["id"].as_str().unwrap_or_default().to_string(),
                    name: w["displayName"].as_str().unwrap_or_default().to_string(),
                    path: w["path"].as_str().unwrap_or_default().to_string(),
                })
                .collect();
            // The main workspace first, so it's the default when hiring.
            areas.sort_by_key(|a| a.id != main["id"].as_str().unwrap_or_default());
            out.push(Room {
                id: id.to_string(),
                name: r["displayName"].as_str().unwrap_or(id).to_string(),
                original: r["displayName"].as_str().unwrap_or(id).to_string(),
                path: path.to_string(),
                kind: "repo".into(),
                color: r["badgeColor"].as_str().map(str::to_string),
                areas,
                selector: format!("id:{}", main["id"].as_str().unwrap_or_default()),
            });
        }
        for f in &self.live.folders {
            if f["isArchived"] == true {
                continue;
            }
            let id = format!("folder:{}", f["id"].as_str().unwrap_or_default());
            let name = f["name"].as_str().unwrap_or("folder");
            out.push(Room {
                id: id.clone(),
                name: name.trim_end_matches(" workspace").to_string(),
                original: name.trim_end_matches(" workspace").to_string(),
                path: f["folderPath"].as_str().unwrap_or_default().to_string(),
                kind: "folder".into(),
                color: None,
                areas: vec![],
                selector: id,
            });
        }
        out
    }

    /// With cmux or the office's own terminals, rooms are folders: ones you added, and ones
    /// Claude has run in. A repo's git worktrees are its areas.
    fn folder_rooms(&self) -> Vec<Room> {
        self.p
            .folders
            .iter()
            .map(|path| {
                let name = Path::new(path).file_name().and_then(|n| n.to_str()).unwrap_or(path).to_string();
                Room {
                    id: format!("dir:{path}"),
                    name: name.clone(),
                    original: name,
                    path: path.clone(),
                    kind: if Path::new(path).join(".git").exists() { "repo" } else { "folder" }.into(),
                    color: None,
                    areas: worktree_areas(path),
                    selector: String::new(),
                }
            })
            .collect()
    }

    pub fn add_folder(&mut self, path: &str) {
        if !self.p.folders.iter().any(|f| f == path) {
            self.p.folders.push(path.to_string());
        }
        let id = format!("dir:{path}");
        self.p.hidden_rooms.retain(|h| h != &id);
        self.save();
    }

    /// Where the chief of staff sits in the terminal app. Its room in the office is always HQ.
    pub fn hq_room(&self) -> Option<Room> {
        if self.live.host != Host::Orca {
            let home = dirs::home_dir().unwrap_or_default();
            let docs = home.join("Documents");
            let path = if docs.is_dir() { docs } else { home };
            return Some(Room {
                id: HQ.into(),
                name: "HQ".into(),
                original: "HQ".into(),
                path: path.display().to_string(),
                kind: "folder".into(),
                color: None,
                areas: vec![],
                selector: String::new(),
            });
        }
        let home_docs = dirs::home_dir().map(|h| h.join("Documents").display().to_string());
        let rooms = self.all_rooms();
        rooms
            .iter()
            .find(|r| Some(&r.path) == home_docs.as_ref())
            .or_else(|| rooms.iter().find(|r| r.kind == "folder"))
            .or_else(|| rooms.first())
            .cloned()
    }

    fn room_of_worktree(&self, worktree_id: &str) -> String {
        if worktree_id.starts_with("folder:") || worktree_id.starts_with("dir:") {
            return worktree_id.to_string();
        }
        worktree_id.split("::").next().unwrap_or_default().to_string()
    }

    /// The area an agent works in: the name you gave its Orca workspace, if you named it.
    fn area_of(&self, worktree_id: &str) -> Option<String> {
        self.live
            .worktrees
            .iter()
            .find(|w| w["id"] == worktree_id && w["displayNameMode"] == "fixed")
            .and_then(|w| w["displayName"].as_str())
            .map(str::to_string)
    }

    pub fn refresh_descriptions(&mut self) {
        for room in self.rooms() {
            self.live.descriptions.entry(room.id).or_insert_with(|| describe_folder(Path::new(&room.path)));
        }
    }

    // ---- agents ------------------------------------------------------------------------------

    pub fn pick_name(&self) -> String {
        let taken: HashSet<&str> = self
            .p
            .names
            .values()
            .map(String::as_str)
            .chain(self.live.pending.iter().map(|p| p.name.as_str()))
            .collect();
        let cos = self.cos_name();
        let free: Vec<&&str> = NAMES.iter().filter(|n| !taken.contains(**n) && **n != cos).collect();
        let seed = uuid::Uuid::new_v4().as_u128() as usize;
        match free.len() {
            0 => format!("{} {}", NAMES[seed % NAMES.len()], 2 + seed % 97),
            n => free[seed % n].to_string(),
        }
    }

    /// Orca's status for the pane, unless our hook heard something clearly later that Orca missed.
    fn pane_status(&self, t: &Value) -> Option<&PaneStatus> {
        let key = format!(
            "{}:{}",
            t["tabId"].as_str().unwrap_or_default(),
            t["leafId"].as_str().unwrap_or_default()
        );
        let orca = self.live.status.panes.get(&key);
        let ours = t["handle"].as_str().and_then(|h| self.live.hook_status.get(h));
        match (orca, ours) {
            // Both see the same events a few ms apart; only a real gap means Orca missed one.
            (Some(o), Some(m)) => Some(if m.updated_at > o.updated_at + 1500 { m } else { o }),
            (o, m) => o.or(m),
        }
    }

    /// The folder an agent's session runs in, which Claude files its transcript under.
    pub fn agent_cwd(&self, id: &str) -> Option<String> {
        if let Some(m) = self.p.managed.get(id).filter(|m| !m.cwd.is_empty()) {
            return Some(m.cwd.clone());
        }
        let t = self.live.terminals.iter().find(|t| t["handle"] == id)?;
        if let Some(c) = t["cwd"].as_str() {
            return Some(c.to_string());
        }
        let wt = t["worktreeId"].as_str()?;
        if let Some(f) = wt.strip_prefix("folder:") {
            return self.live.folders.iter().find(|x| x["id"] == f).and_then(|x| x["folderPath"].as_str()).map(str::to_string);
        }
        self.live.worktrees.iter().find(|w| w["id"] == wt).and_then(|w| w["path"].as_str()).map(str::to_string)
    }

    /// The cmux workspace an agent's terminal is in.
    pub fn cmux_workspace(&self, id: &str) -> Option<String> {
        self.live
            .terminals
            .iter()
            .find(|t| t["handle"] == id)
            .and_then(|t| t["workspace"].as_str())
            .map(str::to_string)
            .or_else(|| self.p.managed.get(id).and_then(|m| m.workspace.clone()))
    }

    pub fn agents(&self) -> Vec<AgentView> {
        let mut out = vec![];
        for t in self.live.terminals.iter().filter(|t| self.is_agent(t)) {
            let handle = t["handle"].as_str().unwrap_or_default().to_string();
            let is_cos = self.p.cos_handle.as_deref() == Some(&handle);
            let managed = self.p.managed.get(&handle);
            let worktree_id = t["worktreeId"].as_str().unwrap_or_default();
            let status = self.pane_status(t);
            let title = clean_title(t["title"].as_str().unwrap_or_default());
            let quiet_ms = now_ms() - t["lastOutputAt"].as_i64().unwrap_or(0);
            let (mut state, mut brief, mut activity) = derive(status, t["title"].as_str().unwrap_or_default(), quiet_ms);
            // An interrupted turn sends no stop event, so a feed can be stuck on working or waiting.
            if matches!(state.as_str(), "working" | "waiting") && self.live.interrupted.contains(&handle) {
                state = "idle".into();
                brief = None;
                activity = None;
            }
            if self.live.starting.contains(&handle) {
                state = "starting".into();
            }
            if self.live.restarting.contains(&handle) {
                state = "starting".into();
                brief = None;
                activity = Some("Switching account".into());
            }
            // Claude is stuck on a screen only you can answer, like trusting a new folder.
            let blocked = self.live.blocked.get(&handle);
            if let Some((why, _)) = blocked {
                state = "needs_you".into();
                activity = None;
                brief = Some(Brief { status: "needs_input".into(), headline: why.clone(), ..Default::default() });
            }
            // Claude's question box shows as a permission wait; it's really a question for you.
            let ask = self.live.asks.get(&handle).filter(|_| state == "waiting").cloned();
            if let Some(qs) = &ask {
                state = "needs_you".into();
                brief = Some(Brief {
                    status: "needs_input".into(),
                    headline: if qs.len() == 1 { qs[0].question.clone() } else { format!("{} questions for you", qs.len()) },
                    ..Default::default()
                });
            }
            // A turn that ends while its helpers are still at work isn't finished; it's waiting on them.
            let running = self
                .live
                .helpers
                .get(&handle)
                .filter(|(_, h, changed)| !h.is_empty() && now_ms() - changed < 3_600_000)
                .map(|(_, h, _)| h.len())
                .unwrap_or(0);
            if state == "done" && running > 0 {
                state = "working".into();
                activity = Some(format!("Waiting on {running} {}", if running == 1 { "helper" } else { "helpers" }));
                brief = None;
            }
            // Status feeds re-stamp the time on every event, a helper's included; only a new state
            // or message counts as something new.
            let raw_at = blocked.map(|(_, at)| *at).unwrap_or_else(|| status.map(|s| s.updated_at).unwrap_or(0));
            let updated_at = match self.live.stable.get(&handle) {
                Some((sig, at)) if *sig == signature(&state, brief.as_ref()) => *at,
                _ => raw_at,
            };
            let seen = self.p.seen.get(&handle).copied().unwrap_or(0);
            // Orca's hook knows the current session (it moves on after a /clear); ours is the fallback.
            let transcript = status
                .and_then(|s| s.transcript_path.clone())
                .map(PathBuf::from)
                .or_else(|| managed.filter(|m| !m.session_id.is_empty()).map(|m| transcript::path_for(&m.cwd, &m.session_id)));
            let stale_title = self.p.cleared_titles.get(&handle).is_some_and(|t| t == &title);
            out.push(AgentView {
                name: if is_cos {
                    self.cos_name()
                } else {
                    self.p.names.get(&handle).cloned().unwrap_or_else(|| "New hire".into())
                },
                room_id: if is_cos { HQ.into() } else { self.room_of_worktree(worktree_id) },
                role: if is_cos { "cos".into() } else { "worker".into() },
                managed: managed.is_some(),
                unread: matches!(state.as_str(), "done" | "needs_you" | "waiting") && updated_at > seen,
                // Background helpers keep going after the turn ends, so these show in any state.
                helpers: self.live.helpers.get(&handle).map(|(_, h, _)| h.clone()).unwrap_or_default(),
                ask,
                desk: self.p.desks.get(&handle).copied(),
                work: self.live.work.get(&handle).copied().unwrap_or(0),
                blocked: blocked.is_some(),
                screens: match self.p.names.get(&handle) {
                    Some(n) if !is_cos => crate::screens::list(&self.data_dir, n),
                    _ => vec![],
                },
                prompt: self
                    .live
                    .prompts
                    .get(&handle)
                    .cloned()
                    .or_else(|| status.and_then(|s| s.prompt.clone()))
                    .or_else(|| managed.and_then(|m| m.task.clone()))
                    .map(|p| clip(&p, 400)),
                task: if let Some(n) = self.p.session_names.get(&handle) {
                    n.clone()
                } else if stale_title {
                    String::new()
                } else {
                    // cmux doesn't share terminal titles, so its sessions go by what you last asked.
                    let asked = managed.and_then(|m| m.task.clone()).or_else(|| status.and_then(|s| s.prompt.clone()).filter(|_| title.is_empty()));
                    task_label(asked.as_deref(), &title, self.p.names.get(&handle))
                },
                area: if is_cos { None } else { self.area_of(worktree_id).or_else(|| t["area"].as_str().map(str::to_string)) },
                title,
                state,
                brief,
                activity,
                updated_at,
                transcript,
                id: handle,
            });
        }
        for p in &self.live.pending {
            out.push(AgentView {
                id: p.id.clone(),
                name: p.name.clone(),
                room_id: p.room_id.clone(),
                role: p.role.clone(),
                managed: true,
                title: String::new(),
                task: String::new(),
                state: "starting".into(),
                brief: None,
                activity: None,
                prompt: None,
                updated_at: now_ms(),
                unread: false,
                helpers: vec![],
                ask: None,
                desk: p.desk,
                work: 0,
                screens: vec![],
                blocked: false,
                area: p.area.clone(),
                transcript: None,
            });
        }
        out
    }

    pub fn agent(&self, id: &str) -> Option<AgentView> {
        self.agents().into_iter().find(|a| a.id == id)
    }

    /// A Claude terminal that's an agent, not one the office opened to sign in to a server.
    fn is_agent(&self, t: &Value) -> bool {
        let h = t["handle"].as_str().unwrap_or_default();
        is_agent_terminal(t)
            && t["connected"] != false
            && !self.live.signins.contains_key(h)
            && !self.p.ignored.iter().any(|x| x == h)
    }

    pub fn snapshot(&self) -> Snapshot {
        let mut requests: Vec<CosRequest> =
            self.p.requests.iter().filter(|r| !r.dismissed).cloned().collect();
        requests.reverse();
        requests.truncate(12);
        let agents = self.agents();
        let open: HashSet<String> = agents.iter().filter_map(AgentView::session_id).collect();
        let mut saved: Vec<SavedSession> = self.p.saved.iter().cloned().map(|mut s| { s.open = open.contains(&s.id); s }).collect();
        saved.sort_by_key(|s| -s.saved_at);
        Snapshot {
            connected: match self.live.host {
                Host::Cmux => self.live.cmux_up,
                Host::Builtin => self.live.claude.is_some(),
                // A failed action ("Couldn't add an agent") is shown as a chip; only a failed poll means Orca is away.
                Host::Orca => self.live.error.as_deref().is_none_or(sticky),
            },
            error: self.live.error.clone(),
            rooms: self.rooms(),
            hidden_rooms: self.hidden_rooms(),
            agents,
            requests,
            cos_name: self.cos_name(),
            ask_cos_name: self.p.ask_cos_name,
            notifications: !self.p.notifications_off,
            dream_house: !self.p.dream_house_off,
            usage: self.live.usage.clone(),
            mcp: self.live.mcp_servers.clone(),
            briefing: self.p.briefing.clone(),
            briefing_busy: self.p.briefing_pending,
            earlier_screens: crate::screens::earlier(&self.data_dir, &self.p.names.values().map(String::as_str).collect::<Vec<_>>()),
            saved,
            setup: Setup {
                host: match self.live.host {
                    Host::Cmux => "cmux",
                    Host::Builtin => "builtin",
                    Host::Orca => "orca",
                },
                preference: if self.p.host.is_empty() { "auto".into() } else { self.p.host.clone() },
                orca: self.live.orca_up,
                cmux: self.live.cmux_up,
                hooks: self.live.hooks_installed,
                cmux_access: self.live.cmux_access.clone(),
                cmux_password: !self.p.cmux_password.is_empty(),
                claude: self.live.claude.is_some(),
                claude_path: self.p.claude_path.clone(),
                elsewhere: self.hidden_builtin().into_iter().map(|(_, name)| name).collect(),
            },
        }
    }

    /// Agents running in the office's own terminals while it shows another app, by id and name.
    pub fn hidden_builtin(&self) -> Vec<(String, String)> {
        if self.live.host == Host::Builtin {
            return vec![];
        }
        crate::pty::list()
            .into_iter()
            .filter(|t| !t.utility && t.exit.is_none())
            .map(|t| {
                let name = if self.p.cos_handle.as_deref() == Some(t.id.as_str()) {
                    self.cos_name()
                } else {
                    self.p.names.get(&t.id).cloned().unwrap_or_else(|| "An agent".into())
                };
                (t.id, name)
            })
            .collect()
    }
}

fn signature(state: &str, brief: Option<&Brief>) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    state.hash(&mut h);
    if let Some(b) = brief {
        b.headline.hash(&mut h);
        b.points.hash(&mut h);
        b.body.hash(&mut h);
    }
    h.finish()
}

/// Errors about something you did stay up; connection errors clear once things recover.
pub fn sticky(e: &str) -> bool {
    ["Couldn't add", "Couldn't restart", "Couldn't bring"].iter().any(|p| e.starts_with(p))
}

/// Titles that say nothing about which session it is.
fn generic_title(t: &str) -> bool {
    t.is_empty() || t.eq_ignore_ascii_case("claude") || t.eq_ignore_ascii_case("claude code")
}

fn is_agent_terminal(t: &Value) -> bool {
    t["agentIdentity"] == "claude" && t["orphaned"] != true
}

/// Orca prefixes titles with a status glyph; the office shows status its own way.
fn clean_title(title: &str) -> String {
    let mut chars = title.chars();
    match chars.next() {
        Some(c) if !c.is_alphanumeric() && title[c.len_utf8()..].starts_with(' ') => {
            chars.as_str().trim().to_string()
        }
        _ => title.trim().to_string(),
    }
}

/// What an agent is doing right now, in plain words ("Editing sync.ts", "Running git").
fn activity(s: &PaneStatus) -> Option<String> {
    let tool = s.tool_name.as_deref()?;
    let input = s.tool_input.as_deref().unwrap_or("").trim();
    let file = || input.rsplit('/').next().unwrap_or(input).to_string();
    Some(match tool {
        "Read" => format!("Reading {}", file()),
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => format!("Editing {}", file()),
        "Grep" | "Glob" | "LS" => "Searching the code".into(),
        "WebFetch" | "WebSearch" => "Researching online".into(),
        "Agent" | "Task" => "Working with a helper agent".into(),
        "TodoWrite" => "Planning".into(),
        "Skill" => format!("Using the {} skill", clip(input, 30)),
        "Bash" => {
            let cmd = input
                .split("&&")
                .map(str::trim)
                .find(|c| !c.starts_with("cd ") && !c.is_empty())
                .and_then(|c| c.split_whitespace().find(|w| !w.contains('=')))
                .map(|w| w.rsplit('/').next().unwrap_or(w).to_string())
                .filter(|w| w.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.'));
            match cmd.as_deref() {
                Some("for" | "while" | "until") => "Running a loop".into(),
                Some("if" | "case" | "then" | "do" | "{" | "(") | None => "Running a command".into(),
                Some(c) => format!("Running {c}"),
            }
        }
        t if t.starts_with("mcp__") => {
            let server = t[5..].split("__").next().unwrap_or("").trim_start_matches("claude_ai_").replace(['_', '-'], " ");
            let server = server.split(' ').next().unwrap_or("a tool");
            let mut c = server.chars();
            format!("Using {}", c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default())
        }
        t => format!("Using {t}"),
    })
}

/// A short label for what an agent was asked to do.
fn task_label(task: Option<&str>, title: &str, name: Option<&String>) -> String {
    // Sessions we start are named after the agent, so their title says nothing about the work.
    let title_is_name = name.is_some_and(|n| n == title) || title.is_empty() || title == "Claude Code";
    match task {
        Some(t) if title_is_name => clip(t.lines().next().unwrap_or(t).trim(), 60),
        _ if !title_is_name => clip(title, 60),
        _ => String::new(),
    }
}

/// Claude Code sets the terminal title itself: a spinner while it works, ✳ when it's idle.
fn title_says(raw: &str) -> Option<bool> {
    let c = raw.chars().next()?;
    if c == '✳' {
        return Some(false);
    }
    let spinner = matches!(c, '◐' | '◓' | '◑' | '◒' | '✢' | '✶' | '✻' | '✽' | '·') || ('\u{2800}'..='\u{28FF}').contains(&c);
    spinner.then_some(true)
}

fn derive(status: Option<&PaneStatus>, raw_title: &str, quiet_ms: i64) -> (String, Option<Brief>, Option<String>) {
    let title = title_says(raw_title);
    let spinning = title == Some(true);
    let Some(s) = status else {
        return (if spinning { "working" } else { "idle" }.into(), None, None);
    };
    // Orca misses the stop event when a session is interrupted, leaving it "working" for good.
    // If Claude's own title says idle and the terminal has been quiet, believe the title.
    let stale = s.state == "working" && title == Some(false) && quiet_ms > 20_000;
    match s.state.as_str() {
        "working" if !stale => ("working".into(), None, activity(s)),
        "waiting" | "blocked" => {
            let tool = s.tool_name.as_deref().map(transcript::pretty_tool).unwrap_or_else(|| "a tool".into());
            let b = Brief {
                status: "needs_input".into(),
                headline: format!("Waiting for your OK to use {tool}"),
                points: s.tool_input.iter().map(|i| clip(&i.replace('\n', " "), 160)).collect(),
                ..Default::default()
            };
            ("waiting".into(), Some(b), activity(s))
        }
        _ if spinning => ("working".into(), None, activity(s)),
        _ => match &s.last_message {
            Some(m) => {
                let b = brief::from_message(m);
                let st = if matches!(b.status.as_str(), "needs_input" | "blocked") { "needs_you" } else { "done" };
                (st.into(), Some(b), None)
            }
            None => (if spinning { "working" } else { "idle" }.into(), None, None),
        },
    }
}

/// One line about what a folder is, from its CLAUDE.md / README, for the chief of staff.
fn describe_folder(path: &Path) -> String {
    for f in ["CLAUDE.md", "README.md", "AGENTS.md", "readme.md"] {
        let Ok(s) = std::fs::read_to_string(path.join(f)) else { continue };
        let mut para = String::new();
        for line in s.lines().map(str::trim) {
            let skip = line.starts_with(['#', '<', '!', '[', '|', '>', '-', '`', '*']) || line.starts_with("---");
            if line.is_empty() || skip {
                if !para.is_empty() && line.is_empty() {
                    break;
                }
                continue;
            }
            para.push_str(line);
            para.push(' ');
            if para.len() > 240 {
                break;
            }
        }
        if !para.is_empty() {
            return clip(para.trim(), 240);
        }
    }
    String::new()
}

pub fn file_names(files: &[String]) -> String {
    files.iter().map(|f| f.rsplit('/').next().unwrap_or(f)).collect::<Vec<_>>().join(", ")
}

/// A message with your attached files listed after it, the way agents receive them.
pub fn with_files(text: &str, files: &[String]) -> String {
    if files.is_empty() {
        return text.trim().to_string();
    }
    let lines: Vec<String> = files.iter().map(|f| format!("[Attached file: {f}]")).collect();
    format!("{}\n\n{}", text.trim(), lines.join("\n")).trim().to_string()
}

/// The branch a git HEAD file points at.
fn branch(head: &Path) -> Option<String> {
    let h = std::fs::read_to_string(head).ok()?;
    h.trim().strip_prefix("ref: refs/heads/").map(str::to_string)
}

/// The main checkout of a linked worktree, from the `gitdir:` line in its `.git` file.
fn main_checkout(dir: &Path) -> Option<PathBuf> {
    let link = std::fs::read_to_string(dir.join(".git")).ok()?;
    let gitdir = PathBuf::from(link.trim().strip_prefix("gitdir:")?.trim());
    let dotgit = gitdir.ancestors().find(|a| a.file_name().is_some_and(|n| n == ".git"))?;
    dotgit.parent().map(Path::to_path_buf)
}

/// A repo's git worktrees, as areas, its main checkout first. None when it has only the one.
fn worktree_areas(path: &str) -> Vec<Area> {
    let git = Path::new(path).join(".git");
    let Ok(dir) = std::fs::read_dir(git.join("worktrees")) else { return vec![] };
    let mut areas: Vec<Area> = dir
        .flatten()
        .filter_map(|e| {
            let gitdir = std::fs::read_to_string(e.path().join("gitdir")).ok()?;
            let wt = Path::new(gitdir.trim()).parent()?.to_path_buf();
            wt.is_dir().then(|| Area {
                id: format!("wt:{}", wt.display()),
                name: branch(&e.path().join("HEAD")).unwrap_or_else(|| e.file_name().to_string_lossy().into_owned()),
                path: wt.display().to_string(),
            })
        })
        .collect();
    if areas.is_empty() {
        return vec![];
    }
    areas.sort_by(|a, b| a.name.cmp(&b.name));
    let main = Area { id: format!("wt:{path}"), name: branch(&git.join("HEAD")).unwrap_or_else(|| "main".into()), path: path.to_string() };
    areas.insert(0, main);
    areas
}

pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Arguments for a shell command line, each quoted.
pub fn sh_words(args: &[String]) -> String {
    args.iter().map(|a| sh_quote(a)).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_for_a_name_on_first_start() {
        let dir = std::env::temp_dir().join(format!("ao-office-{}", uuid::Uuid::new_v4()));
        let o = Office::load(dir.clone());
        assert!(o.p.ask_cos_name);
        o.save();
        assert!(Office::load(dir.clone()).p.ask_cos_name, "asked again until a name is picked");
        std::fs::write(dir.join("office.json"), r#"{"cosName":""}"#).unwrap();
        assert!(!Office::load(dir.clone()).p.ask_cos_name, "an office saved before this question isn't asked");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_failed_action_does_not_say_orca_is_away() {
        let dir = std::env::temp_dir().join(format!("ao-office-{}", uuid::Uuid::new_v4()));
        let mut o = Office::load(dir.clone());
        o.live.host = Host::Orca;
        o.live.error = Some("Couldn't add an agent: Orca took too long to answer terminal.create".into());
        assert!(o.snapshot().connected);
        o.live.error = Some("Couldn't reach Orca".into());
        assert!(!o.snapshot().connected);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn agents_keep_who_they_are_when_their_terminal_changes() {
        let dir = std::env::temp_dir().join(format!("ao-office-{}", uuid::Uuid::new_v4()));
        let mut o = Office::load(dir.clone());
        let term = |h: &str, title: &str| serde_json::json!({ "handle": h, "title": title, "agentIdentity": "claude", "connected": true });
        o.live.terminals = vec![term("t1", "✳ Shaper - Tier 2")];
        o.reconcile();
        let name = o.p.names["t1"].clone();
        o.p.desks.insert("t1".into(), 3);
        // Orca restarts: the same session comes back in a new terminal.
        o.live.terminals = vec![term("t2", "✳ Shaper - Tier 2")];
        o.reconcile();
        assert_eq!(o.p.names["t2"], name);
        assert_eq!(o.p.desks.get("t2"), Some(&3));
        // The chief of staff's session and an office-named session are recognised by title.
        o.live.terminals = vec![term("t2", "✳ Shaper - Tier 2"), term("t3", "✳ Raggy"), term("t4", "✳ Mae")];
        o.reconcile();
        assert_eq!(o.p.cos_handle.as_deref(), Some("t3"));
        assert_eq!(o.p.names["t4"], "Mae");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn cleans_status_glyphs() {
        assert_eq!(clean_title("✳ ENG-396 Sync"), "ENG-396 Sync");
        assert_eq!(clean_title("◐ Outbound"), "Outbound");
        assert_eq!(clean_title("Plain title"), "Plain title");
    }

    #[test]
    fn files_follow_the_message() {
        assert_eq!(with_files(" Fix it ", &[]), "Fix it");
        assert_eq!(with_files("Fix it", &["/a/b.md".into()]), "Fix it\n\n[Attached file: /a/b.md]");
    }

    #[test]
    fn quotes_for_shell() {
        assert_eq!(sh_quote("it's"), r"'it'\''s'");
    }

    #[test]
    fn stale_working_trusts_the_title() {
        let s = PaneStatus { state: "working".into(), last_message: Some("All done.".into()), ..Default::default() };
        assert_eq!(derive(Some(&s), "✳ Fix the sync", 60_000).0, "done");
        assert_eq!(derive(Some(&s), "◐ Fix the sync", 60_000).0, "working");
        assert_eq!(derive(Some(&s), "✳ Fix the sync", 2_000).0, "working");
    }

    #[test]
    fn activity_reads_like_a_sentence() {
        let p = |t: &str, i: &str| PaneStatus { tool_name: Some(t.into()), tool_input: Some(i.into()), ..Default::default() };
        assert_eq!(activity(&p("Bash", "cd ~/x && git status")).unwrap(), "Running git");
        assert_eq!(activity(&p("Bash", "python3 - <<'EOF'\np=1")).unwrap(), "Running python3");
        assert_eq!(activity(&p("Edit", "/a/b/sync.ts")).unwrap(), "Editing sync.ts");
        assert_eq!(activity(&p("mcp__claude_ai_Notion__notion-update-page", "")).unwrap(), "Using Notion");
    }

    #[test]
    fn waiting_becomes_a_permission_card() {
        let s = PaneStatus { state: "waiting".into(), tool_name: Some("Bash".into()), tool_input: Some("make clean".into()), ..Default::default() };
        let (state, brief, _) = derive(Some(&s), "", 0);
        assert_eq!(state, "waiting");
        assert_eq!(brief.unwrap().headline, "Waiting for your OK to use Bash");
    }
}
