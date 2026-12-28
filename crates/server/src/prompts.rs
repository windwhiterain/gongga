//! The prompt templates: every word this server hands a model as prose.
//!
//! See `docs/notes/server-prompts.md`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// What introduces a patch for an entry of the plan that has changed since.
///
/// # Invariant
/// In [`REQUIRED`]: a patch without its introducing prose would be an unexplained
/// second copy of the entry.
pub const REVISION: &str = "reference_revision";

/// The start card: what the session is, where it stands, and when. Stamped once.
pub const TAIL: &str = "dynamic_tail";

/// What a call may carry that no tool's schema can state: a path's spelling, said once.
///
/// # Invariant
/// In [`REQUIRED`]. The shared arguments (`description`, `max_output`) are stated on
/// each tool's schema by `tools::laws`, so this template names neither; it carries only
/// what belongs to no property.
pub const PARAMETERS: &str = "general_parameters";

/// What opens the request, before the plan. See `docs/reference/prefix-cache.md`.
pub const PLAN_OPENING: &str = "index_opening";

/// The other-role message between the opening and the plan, so they do not merge.
pub const PLAN_SEPARATOR: &str = "index_separator";

/// The same card when the session's workspace is on a peer.
///
/// # Invariant
///
/// A second template, not a conditional inside the first: a session on this machine
/// keeps the bytes it has already sent, and a prompt with two shapes is two templates
/// named by the code. See `docs/notes/server-prompts.md`.
pub const TAIL_REMOTE: &str = "dynamic_tail_remote";

/// The same card when the peer's directory is not known: stating it is optional.
/// See `docs/notes/server-prompts.md`.
pub const TAIL_REMOTE_UNSTATED: &str = "dynamic_tail_remote_unstated";

/// The system instructions: prose as written, nothing filled in, and the one template a
/// home may leave empty.
///
/// # Invariant
///
/// No per-session or per-turn fact belongs here: these bytes open every request, so a
/// value ends the prefix a provider holds at the byte it changes. Empty is a statement --
/// every procedure a model needs is a skill's -- so `missing` stays quiet about this one
/// name, and stops a start only for a template nobody answers. See
/// `docs/notes/server-prompts.md`.
pub const SYSTEM: &str = "instructions";

/// What a monitor session is handed when a turn failed. See `docs/notes/server-prompts.md`.
pub const MONITOR_PROVIDERS: &str = "monitor_error";

/// What a cleaner session is handed when a disk is under this machine's floor.
pub const MONITOR_DISK: &str = "monitor_disk";

/// What a session is told when its mode becomes read: a jail, with the harness's
/// own refusal as a second belt.
pub const EXPLORE_NOTICE: &str = "explore_notice";

/// The same when the mode becomes a writing one: it may write, nothing is reported.
pub const WORK_NOTICE: &str = "work_notice";

/// What a session is told when chat mode refuses every tool. Placeholders: none.
pub const CHAT_NOTICE: &str = "chat_notice";

/// Report a workspace change from a program's call while the session reads. Placeholders: `{{tool}}` and `{{changed}}`.
pub const EXPLORE_CHANGED: &str = "explore_changed";

/// Why a write-shaped call was refused while the session reads. `{{tool}}`.
pub const EXPLORE_REFUSAL: &str = "explore_refusal";

/// Why any call was refused while the session chats. `{{tool}}`.
pub const CHAT_REFUSAL: &str = "chat_refusal";

/// Why a call was refused for the command it was about to run. `{{command}}`.
pub const HOME_DELETE_REFUSAL: &str = "home_delete_refusal";

/// Why a `taskkill` by image name was refused. `{{command}}`.
pub const IMAGE_KILL_REFUSAL: &str = "image_kill_refusal";

/// How a finished job is announced. Placeholders: `{{job}}`, `{{tool}}`, `{{spent}}`.
pub const JOB_REPORT_FINISHED: &str = "job_report_finished";

/// The same announcement for a job that ended with an error.
pub const JOB_REPORT_FAILED: &str = "job_report_failed";

/// A job the stopped server never reported. `{{job}}`, `{{tool}}`, `{{waited}}`.
pub const JOB_LOST: &str = "job_lost";

/// A job that ended before the stop, with nobody having collected it.
pub const JOB_LEFT_OWED: &str = "job_left_owed";

/// How a detached bash's end is announced. `{{name}}`, `{{pid}}`, `{{how}}`, `{{log}}`.
pub const DETACHED_ENDED: &str = "detached_ended";

/// The `how` of [`DETACHED_ENDED`] when the exit status is known. `{{code}}`.
pub const DETACHED_EXIT: &str = "detached_exit";

/// The same when it ended with no status anyone can read.
pub const DETACHED_NO_EXIT: &str = "detached_no_exit";

/// The same for one adopted across a restart: the pid is all that survived.
pub const DETACHED_ADOPTED: &str = "detached_adopted";

/// How a vanished detached bash is reported. Placeholders: `{{name}}`, `{{pid}}`,
/// `{{why}}`, `{{command}}`, `{{log}}`.
pub const DETACHED_GONE: &str = "detached_gone";

/// The command a gone bash was running, or empty. `{{command}}`.
pub const DETACHED_RUNNING: &str = "detached_running";

/// What a session is told about notices the stopped server took with it. `{{notices}}`.
pub const LOST_NOTICES: &str = "lost_notices";

/// What asks a session to fold its context: the live compaction interval.
pub const LIVE_COMPACT_NOTICE: &str = "live_compact_notice";

/// What asks a mask-mode session to commit a memory block.
pub const MEMORY_MASK_NOTICE: &str = "memory_mask_notice";

/// What a goal turn opens with; `{{prompt}}` is the goal as it was stated.
///
/// # Invariant
///
/// In [`REQUIRED`]: a goal turn with no words is a chain that spends a request saying
/// nothing, so a home without this template refuses to start rather than loop in silence.
/// That is what makes its arrival a protocol step of its own -- see `ship/ship.toml`.
pub const GOAL_NOTICE: &str = "goal_notice";

/// What a dream timer fire asks a session to decide: dream, hand off, continue, or mute.
///
/// # Invariant
/// In [`REQUIRED`]: a fire without the decision prompt would leave the model to
/// ignore the notice and re-arm the chain.
pub const KEEPALIVE_NOTICE: &str = "keepalive_notice";

/// What an archive is told when its request gets big: the measurement, no request.
///
/// # Invariant
///
/// An archive holds the transcript its continuation reads back, so there is nothing
/// it could fold away and no hand-off that would make it smaller: the notice names
/// the size and asks for nothing. See `docs/notes/server-dream.md` for the sibling
/// case -- a clone told what it may not do.
pub const CONTEXT_MEASURE: &str = "context_measure";

/// The text a turn boundary is written with when the provider refused the transcript.
pub const THINKING_MARK: &str = "thinking_mark";

/// What fills the boundary a request would otherwise end on, being the model's own words.
///
/// # Invariant
/// In [`REQUIRED`]: a request that ends on the model's own words needs a user row to
/// answer, or the next turn has no boundary to continue from.
pub const RESUME_MARK: &str = "resume_mark";

/// What introduces the arguments a skill's publisher generated, beside its prose.
///
/// # Invariant
/// In [`REQUIRED`]: the generated document is appended as written, never re-rendered,
/// so a skill's prose and its callable signature cannot disagree.
pub const SKILL_ARGUMENTS: &str = "skill_arguments";

/// Every template the code asks for by name.
///
/// # Invariant
///
/// Neither this binary nor any Rust file holds the prose: it lives in the home's
/// config and in the pinned ship content behind it. So a home whose config says
/// nothing about prompts, and whose pinned content cannot be read, would send an
/// empty system prompt and look healthy. Startup asks for this list instead.
pub const REQUIRED: &[&str] = &[
    "context_notice",
    CONTEXT_MEASURE,
    "interrupted_call",
    "size_hint",
    "modality_refusal",
    "reference_index",
    "dynamic_tail",
    "dynamic_tail_remote",
    "dynamic_tail_remote_unstated",
    "output_cap",
    "output_omitted",
    PLAN_OPENING,
    PLAN_SEPARATOR,
    MONITOR_PROVIDERS,
    MONITOR_DISK,
    EXPLORE_NOTICE,
    WORK_NOTICE,
    CHAT_NOTICE,
    EXPLORE_CHANGED,
    EXPLORE_REFUSAL,
    CHAT_REFUSAL,
    HOME_DELETE_REFUSAL,
    IMAGE_KILL_REFUSAL,
    JOB_REPORT_FINISHED,
    JOB_REPORT_FAILED,
    JOB_LOST,
    JOB_LEFT_OWED,
    DETACHED_ENDED,
    DETACHED_EXIT,
    DETACHED_NO_EXIT,
    DETACHED_ADOPTED,
    DETACHED_GONE,
    DETACHED_RUNNING,
    LOST_NOTICES,
    LIVE_COMPACT_NOTICE,
    MEMORY_MASK_NOTICE,
    GOAL_NOTICE,
    THINKING_MARK,
    REVISION,
    PARAMETERS,
    KEEPALIVE_NOTICE,
    RESUME_MARK,
    SKILL_ARGUMENTS,
];

/// Wraps a harness-injected prompt so the model can tell it from the operator's words.
pub fn harness_wrap(text: String) -> String {
    format!("<harness>{text}</harness>")
}

/// Removes a harness wrapper before canonical storage.
///
/// # Invariant
///
/// The marker belongs to provider projection, not canonical display text. A wrapper
/// already present is removed exactly once; any other text is unchanged.
pub fn harness_unwrap(text: String) -> String {
    let open = "<harness>";
    let close = "</harness>";
    if text.len() >= open.len() + close.len() && text.starts_with(open) && text.ends_with(close) {
        return text[open.len()..text.len() - close.len()].to_string();
    }
    text
}

/// The one file section this module reads.
const TABLE: &str = "prompts";

/// The templates read from the home, plus what has already been complained about.
#[derive(Default)]
struct Snapshot {
    templates: BTreeMap<String, String>,
    complained: bool,
}

/// The prompt prose in force: the home's `[prompts]` over the pinned defaults.
pub struct Prompts {
    path: Option<PathBuf>,
    pinned: BTreeMap<String, String>,
    snapshot: Mutex<Snapshot>,
}

impl Prompts {
    /// A fixed set of text: what a test, or any caller holding the prose, uses.
    pub fn of(templates: &[(&str, &str)]) -> Self {
        Self::layered(
            None,
            templates
                .iter()
                .map(|(name, text)| (name.to_string(), text.to_string()))
                .collect(),
        )
    }

    fn layered(path: Option<PathBuf>, pinned: BTreeMap<String, String>) -> Self {
        Self {
            path,
            pinned,
            snapshot: Mutex::new(Snapshot::default()),
        }
    }

    /// Templates whose text differs from the pinned content: a home that never
    /// mentions prompts overrides none.
    pub fn overridden(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .templates()
            .into_iter()
            .filter(|(name, text)| self.pinned.get(name) != Some(text))
            .map(|(name, _)| name)
            .collect();
        names.sort();
        names
    }

    /// The required templates nobody supplied, in order: an empty list is the
    /// proof that this server can say anything at all.
    pub fn missing(&self) -> Vec<&'static str> {
        REQUIRED
            .iter()
            .copied()
            .filter(|name| self.text(name).map(|t| t.trim().is_empty()).unwrap_or(true))
            .collect()
    }

    /// One template's text as it stands now, or nothing when no such template exists.
    pub fn text(&self, name: &str) -> Option<String> {
        self.templates()
            .get(name)
            .cloned()
            .or_else(|| self.pinned.get(name).cloned())
    }

    /// The system instructions as written: one text, no value is filled in.
    ///
    /// # Invariant
    ///
    /// Nothing is substituted here, checked rather than trusted: a placeholder in the
    /// head would cut the prefix every session of this directory shares, so it is
    /// reported and left written. See [`SYSTEM`].
    pub fn system(&self) -> String {
        let text = self.text(SYSTEM).unwrap_or_default();
        if text.contains("{{") {
            tracing::error!(
                "the system instructions carry a placeholder: these bytes open every \
                 request, so a value here ends the prefix every session of a directory \
                 shares. Drop the sentence; the card (`dynamic_tail`) states the name"
            );
        }
        text
    }

    /// One template, with its placeholders filled.
    pub fn render(&self, name: &str, vars: &[(&str, &str)]) -> String {
        match self.text(name) {
            Some(text) => substitute(&text, vars),
            None => {
                tracing::warn!(
                    prompt = %name,
                    "no template of that name in the home config or in the pinned ship content"
                );
                String::new()
            }
        }
    }

    /// The installed home overrides; request readers never touch the filesystem.
    fn templates(&self) -> BTreeMap<String, String> {
        self.snapshot
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .templates
            .clone()
    }

    /// Re-reads the home's `[prompts]` through the explicit config refresh door.
    ///
    /// # Invariant
    ///
    /// A complete config read has already succeeded before this runs, so a failed
    /// edit leaves both the config and its prompt snapshot unchanged.
    pub fn refresh(&self) {
        let Some(path) = &self.path else {
            return;
        };
        let (templates, problems) = match std::fs::read_to_string(path) {
            Ok(text) => read_table(&text),
            Err(e) => {
                tracing::warn!(
                    file = %path.display(),
                    error = %e,
                    "cannot read the prompt templates; the pinned defaults stand"
                );
                (BTreeMap::new(), Vec::new())
            }
        };
        let mut snapshot = self.snapshot.lock().unwrap_or_else(|e| e.into_inner());
        if problems.is_empty() || !snapshot.complained {
            for problem in &problems {
                tracing::warn!(file = %path.display(), problem = %problem, "prompt template ignored");
            }
            snapshot.complained = !problems.is_empty();
        }
        for name in templates.keys() {
            let known = REQUIRED.contains(&name.as_str()) || name == SYSTEM;
            if !self.pinned.contains_key(name) && !known {
                tracing::warn!(prompt = %name, "no prompt uses this template; is the name misspelled?");
            }
        }
        snapshot.templates = templates;
        drop(snapshot);
        tracing::info!(overridden = ?self.overridden(), "prompt templates refreshed");
    }
}

/// The process's templates, installed at startup from the home's config.
static SHARED: OnceLock<Prompts> = OnceLock::new();

/// The required templates a candidate config supplies, before anything is installed.
pub fn missing_in(config: &Path) -> Vec<&'static str> {
    let Ok(text) = std::fs::read_to_string(config) else {
        return REQUIRED.to_vec();
    };
    let (templates, _) = read_table(&text);
    REQUIRED
        .iter()
        .copied()
        .filter(|name| {
            templates
                .get(*name)
                .map(|text| text.trim().is_empty())
                .unwrap_or(true)
        })
        .collect()
}

/// Points the process at one home's config; startup checks what came back.
pub fn install(config: &Path) -> Vec<&'static str> {
    // The content's config is this home's own file: one file, both halves.
    let pinned = std::fs::read_to_string(config)
        .map(|text| read_table(&text).0)
        .unwrap_or_default();
    let _ = SHARED.set(Prompts::layered(Some(config.to_path_buf()), pinned));
    let prompts = shared();
    // Reads the home now, so the first request is not the first read.
    prompts.refresh();
    prompts.missing()
}

/// The templates every request is built from; empty until `install` runs.
pub fn shared() -> &'static Prompts {
    SHARED.get_or_init(|| Prompts::of(&[]))
}

/// Fills `{{name}}` in one template.
///
/// # Invariant
///
/// A placeholder the caller does not supply is left in the text exactly as
/// written: dropping it would delete a sentence the model still has to read,
/// and the reader of the request is the one who can tell a typo from a value.
pub fn substitute(text: &str, vars: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("{{") {
        out.push_str(&rest[..at]);
        let tail = &rest[at + 2..];
        let Some(end) = tail.find("}}") else {
            out.push_str(&rest[at..]);
            return out;
        };
        let name = &tail[..end];
        match vars.iter().find(|(key, _)| *key == name) {
            Some((_, value)) => out.push_str(value),
            None => out.push_str(&rest[at..at + end + 4]),
        }
        rest = &tail[end + 2..];
    }
    out.push_str(rest);
    out
}

/// The `[prompts]` of a TOML text, with whatever was wrong with the rest of it.
///
/// # Safety
///
/// A file that does not parse yields nothing: the pinned defaults are the answer
/// to a broken config, not a server that cannot start.
fn read_table(text: &str) -> (BTreeMap<String, String>, Vec<String>) {
    let mut out = BTreeMap::new();
    let mut problems = Vec::new();
    let parsed = match text.parse::<toml::Table>() {
        Ok(table) => table,
        Err(e) => {
            problems.push(format!("cannot parse as TOML: {e}"));
            return (out, problems);
        }
    };
    let Some(value) = parsed.get(TABLE) else {
        return (out, problems);
    };
    let Some(entries) = value.as_table() else {
        problems.push(format!("[{TABLE}] is not a table"));
        return (out, problems);
    };
    for (name, value) in entries {
        match value.as_str() {
            Some(body) => {
                out.insert(name.clone(), body.to_string());
            }
            None => problems.push(format!("`{name}` is not a string, so it is ignored")),
        }
    }
    (out, problems)
}
