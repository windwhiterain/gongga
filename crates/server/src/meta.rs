//! The `@` references a message may carry. See `docs/notes/server-meta.md`.

use std::path::Path;

use protocol::Reference;

use crate::llm::LlmClient;
use crate::multimodal::{self, MediaRef};

/// One reference: where it sits in the text, what it is, what it names.
#[derive(Debug, Clone, PartialEq)]
pub struct Mention {
    /// Byte offset of the opening `@`.
    pub start: usize,
    /// Byte offset just past the closing `)`.
    pub end: usize,
    pub kind: Reference,
    /// The value as the reference means it, the machine prefix taken off.
    pub value: String,
    /// The machine this reference names, when it names one; `none` is the session's own.
    pub remote: Option<String>,
    /// Video sampling fps stated by `@multimodal`; `None` on other kinds or when omitted.
    pub fps: Option<f64>,
}

/// The prefix that names a machine inside a reference's own group.
///
/// # Invariant
///
/// One group and one value: `@file(remote://p/notes.md)` is a peer's file, and
/// `@file(notes.md)` is the session's. The group is what a caller has to close, so a
/// second group would be a second thing to complete and a second thing to forget. See
/// `docs/notes/server-meta.md`.
pub use protocol::meta_prefix;

/// Every reference in `text`, oldest first.
///
/// # Invariant
///
/// One reader for both ends: the spelling is `protocol`'s, so the value a window draws
/// is the value this resolves. A value that opens `remote://<name>/` names the machine
/// to read it on. See `docs/notes/server-meta.md`.
pub fn mentions(text: &str) -> Vec<Mention> {
    protocol::reference::written_all(text)
        .into_iter()
        .map(|found| {
            let (remote, value) = protocol::split_machine(found.value);
            Mention {
                start: found.start,
                end: found.end,
                kind: found.kind,
                value: value.to_string(),
                remote: remote.map(str::to_string),
                fps: found.fps,
            }
        })
        .collect()
}

/// One reference's text: the spelling that names it, and what it stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Root {
    /// `@file(notes.txt)`, the canonical spelling a mention is matched against.
    pub spelling: String,
    pub content: String,
}

/// The file a directory keeps its standing rules in.
///
/// # Invariant
///
/// One name in the directory the session stands in: a prompt is the rules of where it
/// stands, and no ancestor's copy is inherited.
pub const RULES: &str = "AGENTS.md";

/// The spelling the directory's rules are carried in the plan under.
pub fn rules_spelling() -> String {
    format!("@{}({})", Reference::File.name(), RULES)
}

/// The rules of `home`, as the file says them now, or nothing when it keeps none.
///
/// # Invariant
///
/// Not a memory module: what this returns opens the plan on every request, verbatim,
/// so no plan can reorder it, patch it, or let it expire, and the model reads the rules
/// that are on disk rather than the ones a provider was holding.
pub async fn rules(machines: &Machines<'_>, home: &Path) -> Option<String> {
    content(machines, home, &rules_spelling(), None, RULES, 0).await
}

/// Every reference the rules name, every reference `texts` name, and their own.
///
/// # Invariant
///
/// Everything is read in `home`, not the shell's directory: a sent request is never
/// rewritten, so its map must not follow a `cd`. The rules file is no entry, only what
/// it names; breadth-first by first-seen order, and unreadable entries are left out.
/// Each planned file is capped at `max_chars`.
/// See `docs/notes/server-meta.md`.
pub async fn roots(
    machines: &Machines<'_>,
    home: &Path,
    texts: &[&str],
    max_chars: usize,
) -> Vec<Root> {
    // Named by a message or met by the walk, the rules file is never an entry.
    let mut seen: Vec<String> = vec![rules_spelling()];
    let mut queue: Vec<(String, Option<String>, String)> = Vec::new();
    if let Some(rules) = rules(machines, home).await {
        for mention in mentions(&rules) {
            enqueue(&mut queue, &mut seen, &mention);
        }
    }
    for text in texts {
        for mention in mentions(text) {
            enqueue(&mut queue, &mut seen, &mention);
        }
    }
    let mut out: Vec<Root> = Vec::new();
    let mut index = 0;
    while index < queue.len() {
        let (named, remote, value) = queue[index].clone();
        index += 1;
        let Some(body) =
            content(machines, home, &named, remote.as_deref(), &value, max_chars).await
        else {
            continue;
        };
        for mention in mentions(&body) {
            enqueue(&mut queue, &mut seen, &mention);
        }
        out.push(Root {
            spelling: named,
            content: body,
        });
    }
    out
}

/// `mention` at the end of the walk's queue, unless it is already there.
fn enqueue(
    queue: &mut Vec<(String, Option<String>, String)>,
    seen: &mut Vec<String>,
    mention: &Mention,
) {
    let named = spelling(mention);
    if seen.contains(&named) {
        return;
    }
    seen.push(named.clone());
    queue.push((named, mention.remote.clone(), mention.value.clone()));
}

/// The spelling a reference is carried in the plan under: its prefix, its value, and its machine.
///
/// # Invariant
///
/// One canonical spelling for one reference: machine prefix, value, and `fps` when
/// stated on `@multimodal` (a value holding `,` is quoted). `expand` and the plan
/// share it, so the same reference is one entry and re-expands to itself.
/// See `docs/notes/server-meta.md`.
pub fn spelling(mention: &Mention) -> String {
    let value = spelled(mention.remote.as_deref(), &mention.value);
    let value = if value.contains(',') {
        format!("\"{value}\"")
    } else {
        value
    };
    match (mention.kind, mention.fps) {
        (Reference::Multimodal, Some(fps)) => {
            format!("@{}({value}, fps = {fps})", mention.kind.name())
        }
        _ => format!("@{}({value})", mention.kind.name()),
    }
}

/// Whether a reference's value can name a file at all.
///
/// # Invariant
///
/// Prose about the spelling is not a path: a group whose value holds `<` or `>`, or one
/// with no letter or digit in it (`@multimodal(...)`), is a skill's example in a
/// document, and saying it could not be read would answer a question nobody asked.
pub fn names_a_path(value: &str) -> bool {
    !value.contains('<') && !value.contains('>') && value.chars().any(char::is_alphanumeric)
}

/// A value as a group writes it: the machine prefix when one is named.
///
/// # Invariant
///
/// The inverse of `split_remote`, so a spelling that came from a mention parses back to
/// the same mention. See `docs/notes/server-meta.md`.
pub fn spelled(remote: Option<&str>, value: &str) -> String {
    match remote.map(str::trim).filter(|name| !name.is_empty()) {
        Some(name) => format!("{}{name}/{value}", meta_prefix()),
        None => value.to_string(),
    }
}

/// The machine a reference stands on: a skill is the server's own, a file the peer's.
///
/// # Invariant
///
/// The machine is the one the reference named, not the one the message was written on:
/// `@file(remote://p/x)` on a local session says `on remote p`, and a skill is always
/// this server's own because it runs here. See `docs/notes/server-meta.md`.
pub fn machine_note(spelling: &str, space: &crate::space::Space, remote: Option<&str>) -> String {
    let server =
        matches!(Reference::of_prefix(spelling), Some(Reference::Skill)) || space.is_local();
    if server {
        "on the server".to_string()
    } else {
        format!("on remote {}", remote.unwrap_or("the peer"))
    }
}

/// What one spelling stands for, or nothing when this build cannot read it.
///
/// # Invariant
///
/// A picture is not text and an unknown skill has no body: neither is invented, and
/// both leave the mention literal in the prompt. The machine is the one the reference
/// named, and its own spelling of the path.
async fn content(
    machines: &Machines<'_>,
    home: &Path,
    spelling: &str,
    remote: Option<&str>,
    value: &str,
    max_chars: usize,
) -> Option<String> {
    let kind = Reference::of_prefix(spelling)?;
    let space = machines.in_space(remote);
    match kind {
        Reference::Multimodal => None,
        Reference::File => read_text(&space, &space.spell(home, value), max_chars).await,
        Reference::Session => None,
        Reference::Skill => {
            let imports =
                crate::tools::skill::imported(machines.sessions, machines.name, machines.session)
                    .await;
            skill_body(&space, machines.session, home, value, max_chars, &imports).await
        }
    }
}

async fn read_text(space: &crate::space::Space, path: &str, max_chars: usize) -> Option<String> {
    let mut bytes = if max_chars == 0 {
        space.read_bytes(path).await?
    } else {
        let limit = max_chars.saturating_mul(4);
        space
            .read_bytes_up_to(path, limit.saturating_add(1))
            .await?
    };
    let truncated = max_chars != 0 && bytes.len() > max_chars.saturating_mul(4);
    if truncated {
        bytes.truncate(max_chars.saturating_mul(4));
    }
    let text = match std::str::from_utf8(&bytes) {
        Ok(text) => text.to_string(),
        Err(error) if truncated && error.error_len().is_none() => {
            String::from_utf8(bytes[..error.valid_up_to()].to_vec()).ok()?
        }
        Err(_) => return None,
    };
    Some(limit_text(text, max_chars))
}

/// The read tool's default answer size, in characters, for one planned file.
fn limit_text(text: String, max_chars: usize) -> String {
    if max_chars == 0 || text.chars().count() <= max_chars {
        return text;
    }
    let mut limited: String = text.chars().take(max_chars).collect();
    limited.push_str(&format!(
        "\n[truncated to {max_chars} characters; use read for the rest]"
    ));
    limited
}

/// A skill's `SKILL.md` as written, with what its publisher generated beside it.
///
/// # Invariant
///
/// One body, both halves, neither re-rendered: the prose is the file's and the arguments
/// are the generated bytes, trusted rather than read out of the package again. `SKILL.md`
/// states no second copy. `machine` is where it is looked up; `reader` is the session the
/// row is spelled for.
async fn skill_body(
    machine: &crate::space::Space,
    reader: &crate::space::Space,
    home: &Path,
    name: &str,
    max_chars: usize,
    imports: &[crate::tools::skill::Found],
) -> Option<String> {
    let found = crate::tools::skill::find(machine, reader, home, name, imports).await?;
    // Invariant: a bare path is this machine's; a named one is read where it says.
    let here = crate::space::Space::local();
    let (path, space) = match crate::space::machine_of(&found.path) {
        Some((None, plain)) => (plain.to_string(), &here),
        Some((Some(_), plain)) => (plain.to_string(), machine),
        None => (found.path.clone(), machine),
    };
    let mut body = read_text(space, &path, max_chars).await?;
    let beside = format!("{}/schema.json", found.dir.trim_end_matches('/'));
    if let Some(arguments) = read_text(space, &beside, max_chars).await {
        body.push_str("\n\n");
        body.push_str(&crate::prompts::substitute(
            &crate::prompts::shared().render(crate::prompts::SKILL_ARGUMENTS, &[]),
            &[("arguments", arguments.trim())],
        ));
    }
    Some(limit_text(body, max_chars))
}

/// Which machine a reference is read on, resolved once per mention.
///
/// # Invariant
///
/// The session's own machine unless the reference names another, and one answer per
/// reference: a message may name a file here and a picture on a peer, and each is read
/// where it says. A name is resolved through the session manager's explicitly refreshed
/// remotes snapshot, so references and paths use the same machine table. See
/// `docs/notes/server-meta.md`.
#[derive(Clone, Copy)]
pub struct Machines<'a> {
    /// The space of the machine the text was written on, and what an unnamed reference
    /// is read in.
    pub session: &'a crate::space::Space,
    /// The server's one remotes snapshot, shared with paths and channels.
    sessions: &'a crate::session::SessionManager,
    /// The session these references belong to; its imports are a skill name's first layer.
    pub name: &'a str,
}

impl<'a> Machines<'a> {
    /// The machines one session can read a reference on.
    pub fn of(
        session: &'a crate::space::Space,
        sessions: &'a crate::session::SessionManager,
        name: &'a str,
    ) -> Machines<'a> {
        Machines {
            session,
            sessions,
            name,
        }
    }

    /// The space one reference is read in.
    ///
    /// # Invariant
    ///
    /// A stated machine this server cannot name falls back to the session's own, so a
    /// typo in a message reads as it would have without one rather than as a hole.
    pub fn in_space(&self, remote: Option<&str>) -> crate::space::Space {
        match remote.map(str::trim).filter(|name| !name.is_empty()) {
            None | Some("none") => self.session.clone(),
            Some(name) => self
                .sessions
                .space_for(Some(name))
                .unwrap_or_else(|_| self.session.clone()),
        }
    }
}

/// A message with its references resolved, and the attachments they named.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Expanded {
    pub text: String,
    pub attachments: Vec<MediaRef>,
    /// Whether the harness wrote this message rather than a person.
    ///
    /// # Invariant
    ///
    /// Authorship is stated by the door that built the message and survives inbox
    /// queuing, so projection never guesses who wrote a row from its words.
    pub harness: bool,
}

impl Expanded {
    /// The same words, said by the harness.
    pub fn by_harness(self) -> Self {
        self.saying(true)
    }

    /// Restates authorship after reference expansion.
    ///
    /// # Invariant
    ///
    /// Expansion resolves references and knows nothing about authorship, so the
    /// answer travels with the message rather than being re-derived from its text.
    pub fn saying(mut self, harness: bool) -> Self {
        self.harness = harness;
        self
    }

    /// The json a pending message keeps: its text, authorship, and what it pointed at.
    pub fn to_json(&self) -> serde_json::Value {
        let mut row = serde_json::json!({"message": self.text});
        if self.harness {
            row["by"] = serde_json::json!(crate::store::BY_HARNESS);
        }
        if !self.attachments.is_empty() {
            row["attachments"] = serde_json::json!(
                self.attachments
                    .iter()
                    .map(MediaRef::to_json)
                    .collect::<Vec<_>>()
            );
        }
        row
    }

    /// Reads back what [`Expanded::to_json`] wrote.
    pub fn from_json(value: &serde_json::Value) -> Option<Self> {
        Some(Self {
            text: value.get("message")?.as_str()?.to_string(),
            attachments: value
                .get("attachments")
                .and_then(|attachments| attachments.as_array())
                .map(|attachments| attachments.iter().filter_map(MediaRef::from_json).collect())
                .unwrap_or_default(),
            harness: value.get("by").and_then(serde_json::Value::as_str)
                == Some(crate::store::BY_HARNESS),
        })
    }
}

/// Inlines a summary's text references so the artifact stands alone; the
/// unreadable and any picture stay literal.
pub async fn embed(machines: &Machines<'_>, home: &Path, text: &str) -> String {
    let mut out = String::new();
    let mut cursor = 0;
    for mention in mentions(text) {
        if mention.start < cursor {
            continue;
        }
        let Some(body) = content(
            machines,
            home,
            &spelling(&mention),
            mention.remote.as_deref(),
            &mention.value,
            0,
        )
        .await
        else {
            continue;
        };
        let from = if mention.start > cursor && text[cursor..mention.start].ends_with(' ') {
            mention.start - 1
        } else {
            mention.start
        };
        out.push_str(&text[cursor..from]);
        out.push_str(&body);
        cursor = mention.end;
    }
    out.push_str(&text[cursor..]);
    out.trim().to_string()
}

/// Resolves the references one message carries, before it is stored.
///
/// # Invariant
///
/// A `@skill(...)` mention keeps its spelling and gains the `SKILL.md` it names: a body
/// never says where it lives. That path is spelled for the reading session
/// (`remote://local/...` from a peer, bare from here). A `@file(...)` mention stays
/// verbatim -- a file enters only through `roots` -- and is never content of a message.
/// `llm` is `None`: only skills expand then.
pub async fn expand(
    store: &crate::store::Store,
    machines: &Machines<'_>,
    home: &Path,
    text: &str,
    llm: Option<&LlmClient>,
) -> Expanded {
    let mut out = Expanded::default();
    let imports =
        crate::tools::skill::imported(machines.sessions, machines.name, machines.session).await;
    let mut cursor = 0;
    for mention in mentions(text) {
        if mention.start < cursor {
            continue;
        }
        let (replacement, media) = match mention.kind {
            // A session mention is a literal pointer and a file mention is the plan's
            // path: neither is content this message carries.
            Reference::Session | Reference::File => continue,
            Reference::Skill => match crate::tools::skill::find(
                &machines.in_space(mention.remote.as_deref()),
                machines.session,
                home,
                &mention.value,
                &imports,
            )
            .await
            {
                Some(skill) => {
                    // Idempotent: a mention already carrying its ` (path)`
                    // suffix is left alone, or a re-sent row grows another.
                    if text[mention.end..].starts_with(&format!(" ({})", skill.path)) {
                        continue;
                    }
                    (
                        format!(
                            "@{}({}) ({})",
                            Reference::Skill.name(),
                            spelled(mention.remote.as_deref(), &skill.name),
                            skill.path
                        ),
                        None,
                    )
                }
                None => continue,
            },
            Reference::Multimodal => {
                // Idempotent, the same rule by the copy's id: text already
                // carrying ` (id)` is not copied to or appended again.
                let space = machines.in_space(mention.remote.as_deref());
                let named = space.spell(home, &mention.value);
                let kept_copy = store
                    .picture_of(&named)
                    .map(|(id, _)| format!(" ({id})"))
                    .filter(|suffix| text[mention.end..].starts_with(suffix));
                if kept_copy.is_some() {
                    continue;
                }
                match attachment(store, &space, home, &mention.value, mention.fps, llm).await {
                    Some(media) => {
                        // SPEC keeps the mention and appends the copy it stands for, so
                        // the row still says which attachment it was sent with.
                        let spelled = &text[mention.start..mention.end];
                        let kept = match media.copy {
                            Some(copy) => format!("{spelled} ({copy})"),
                            None => spelled.to_string(),
                        };
                        (kept, Some(media))
                    }
                    None => continue,
                }
            }
        };
        out.text.push_str(&text[cursor..mention.start]);
        out.text.push_str(&replacement);
        cursor = mention.end;
        if let Some(media) = media {
            if !out.attachments.contains(&media) {
                out.attachments.push(media);
            }
        }
    }
    out.text.push_str(&text[cursor..]);
    out.text = out.text.trim().to_string();
    out
}

/// The attachment `@multimodal(<path>[, fps = <float>])` names, copied into this home.
///
/// # Invariant
///
/// The copy is the whole record, and the upload happens later: a request resolves the
/// copy to whatever file the provider holds then, and inlines the bytes when it holds
/// none. An attachment named here is therefore never lost to a Files API that is down.
/// `fps` belongs to video alone: a non-video mention carrying it is refused whole,
/// never attached with the rate silently dropped.
async fn attachment(
    store: &crate::store::Store,
    space: &crate::space::Space,
    home: &Path,
    given: &str,
    fps: Option<f64>,
    llm: Option<&LlmClient>,
) -> Option<MediaRef> {
    let path = space.spell(home, given);
    // Said, not swallowed: a silent `?` made one bug look like "nothing happened".
    let Some(bytes) = space.read_bytes(&path).await else {
        tracing::warn!(path = %path, space = %space.describe(), "an attachment was named and nothing could be read there");
        return None;
    };
    let Some(media_type) = multimodal::media_type(&bytes) else {
        tracing::warn!(path = %path, bytes = bytes.len(), "an attachment was named and its bytes are not a supported media type");
        return None;
    };
    let mut reference = MediaRef::new(&path, media_type)?;
    if fps.is_some() && reference.modality != multimodal::Modality::Video {
        tracing::warn!(path = %path, modality = reference.modality.as_str(), "fps was named for a non-video attachment");
        return None;
    }
    reference.fps = fps;
    let Some(llm) = llm else {
        tracing::warn!(path = %path, "an attachment was named with no model client to send it to");
        return None;
    };
    if !llm.accepts(reference.modality) {
        tracing::warn!(path = %path, modality = reference.modality.as_str(), "an attachment was named for a model that cannot take its modality");
        return None;
    }
    // The copy is the whole record: no upload happens here. The provider's file
    // is resolved when the request is written.
    reference.copy = crate::multimodal::pictures::remember(
        store,
        &reference.path,
        &reference.media_type,
        &bytes,
    )
    .ok();
    Some(reference)
}
