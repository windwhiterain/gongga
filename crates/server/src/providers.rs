//! The machine's LLM roster: the community `providers.toml`, under the user's own.
//!
//! See `docs/notes/server-providers.md`.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};

mod layers;

#[cfg(test)]
mod tests;

/// Everything `providers.toml` says about one provider.
#[derive(Debug, Clone, PartialEq)]
pub struct Provider {
    pub id: String,
    pub name: String,
    pub endpoints: Vec<Endpoint>,
    pub models: Vec<Model>,
    /// A script that produces this provider's models, when the list is dynamic.
    ///
    /// # Invariant
    ///
    /// `None` means the static `[[provider.model]]` rows are the whole list. A
    /// named script is run when the roster is read and its models join the static
    /// ones; it prints one `FileModel` array as JSON. A failed script is logged
    /// and never retires the static rows. See `docs/notes/server-providers.md`.
    pub models_script: Option<PathBuf>,
    /// How long this provider holds a cached prefix, in seconds, when the roster
    /// states it.
    ///
    /// # Invariant
    ///
    /// `None` is "not stated" and means the plan assumes a prefix held forever: a
    /// lifetime nobody stated is not one to invent. See
    /// `docs/notes/server-prefix-cache.md`.
    pub cache_ttl_secs: Option<u64>,
    /// Tiers this provider accepts on the wire, by the endpoint's spelling.
    pub cache_ttl_tiers: HashMap<String, u64>,
    /// Whether this provider documents a field that keeps requests sharing a prefix on
    /// one node (`prompt_cache_key`).
    ///
    /// # Invariant
    ///
    /// `None` is "this provider says nothing about it", and then nothing is sent: a
    /// field nobody documents buys nothing, and an endpoint that rejects an unknown one
    /// fails the request. It is the roster's fact, not the home's.
    pub cache_affinity: Option<bool>,
    /// The headers that carry the session affinity key, by exact wire name
    /// (`X-Session-ID`, `x-opencode-session`, ...).
    ///
    /// # Invariant
    ///
    /// These are one kind of thing -- a vendor extension naming the conversation
    /// -- so they are a list of names, not one switch per vendor. A header nobody
    /// documents is not one to send, because an endpoint that rejects an unknown
    /// header fails the request; the value is always the stored session affinity
    /// key, never the directory. See `docs/notes/server-llm.md`.
    pub session_id_headers: Vec<String>,
    /// The face this provider is worth being spoken in, by its endpoint's label.
    ///
    /// # Invariant
    ///
    /// A preference, not a capability: the endpoints list says what the provider
    /// offers, and this says which one this machine sends to. Absent keeps the
    /// built-in order. See `docs/notes/server-anthropic.md`.
    pub api: Option<String>,
    // No `key` here: a roster is a git checkout, and a key in one is a key in
    // git. Keys come from `~/.agents/keys.toml`.
    /// The variable that should hold the key instead, if one is named.
    key_env: Option<String>,
    /// How to read what is left, in the roster's own order of preference.
    quota: Vec<QuotaQuery>,
}

/// One `[[provider.quota_query]]`: how this machine reads what is left at a provider.
///
/// # Invariant
///
/// Only a query that names a `script` can be read: the roster's other fields
/// (`url`, `jsonpath`, ...) describe the endpoint for a human, and this server
/// does not speak them. See `docs/notes/server-providers.md`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuotaQuery {
    pub id: String,
    /// What the reading's numbers mean: `percent-left`, `cny-left`, `usd-left`, ...
    pub unit: String,
    /// The script, resolved against the layer that wrote it when the file was read.
    pub script: Option<PathBuf>,
    /// The variable that script reads the key from.
    pub script_env: Option<String>,
}

/// A provider's quota queries, and the key they are to be read with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuotaAccess {
    pub provider: String,
    pub queries: Vec<QuotaQuery>,
    /// The same credential a request would use, which is what the script expects.
    pub key: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Endpoint {
    /// The provider's own protocol label: `openai-completions`,
    /// `openai-responses`, `anthropic-messages`, ...
    pub api: String,
    pub base_url: String,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Model {
    pub id: String,
    /// The shared `[[model]]` id this row sells, when a `[[serving]]` named one.
    ///
    /// # Invariant
    ///
    /// Every route selling the model carries this one id; `id` is the route's own
    /// wire name and may differ. See `docs/notes/model-aliases.md`.
    #[serde(default)]
    pub model_id: Option<String>,
    pub name: String,
    /// Full-tape input+output ceiling when published.
    pub context: Option<u64>,
    /// Visible input+output ceiling for a memory-mask endpoint; `--context_limit` uses it.
    pub unmasked_context: Option<u64>,
    /// Request paths this model accepts; empty means unstated, assume OpenAI.
    pub endpoints: Vec<String>,
    /// The longest answer this model gives, when the roster states it.
    ///
    /// # Invariant
    ///
    /// Required by the anthropic-messages face, which asks for it in every request:
    /// `None` there is a refusal that names this field rather than a guessed length.
    /// The community roster spells it `max_output`; both names are the same number.
    #[serde(alias = "max_output")]
    pub max_output_tokens: Option<u32>,
    /// Levels this model accepts, as the roster spells them; empty passes through.
    pub reasoning_levels: Vec<String>,
    /// The level the roster says to use when nobody asked for one.
    pub reasoning_default: Option<String>,
    /// How a level spelled by a caller maps onto one this model accepts.
    pub reasoning_mapping: HashMap<String, String>,
    /// Non-text modalities: `image`, `video`, `audio`.
    ///
    /// `None` is unstated; `Some([])` is text only.
    #[serde(default)]
    pub modalities: Option<Vec<String>>,
    /// Tools the provider runs on its own side, in the provider's own spelling.
    pub builtin_tools: Vec<String>,
    /// The roster's model price. A bare row may inherit one; a resolved session entry must state it. See [`Price`].
    #[serde(default)]
    pub price: Option<Price>,
    /// How the roster rates this model: `flash`, `pro`, `sota`, ...
    ///
    /// # Invariant
    ///
    /// Kept as written, never mapped to a ranking of this server's: which tier a
    /// model belongs to is the roster author's judgement, and a server that
    /// re-derived it would disagree with the file it read.
    #[serde(default)]
    pub tier: Option<String>,
    /// What a session on this model starts with when it states nothing.
    ///
    /// # Invariant
    ///
    /// An unstated field stays `None`, so the home's `[agent]` decides exactly as
    /// a roster without this table did. A default is read where the value is
    /// used, so a model change re-derives it and an explicit `set_session` wins.
    #[serde(default)]
    pub defaults: ModelDefaults,
}

/// What a model's roster row says a session on it starts with.
///
/// # Invariant
///
/// Every field is `None` unless the roster states it: nothing here invents a
/// value. The names are SPEC's `SessionConfig` names, because a second spelling
/// is a second thing to keep in agreement, and `live_compact_mode` deserializes
/// through [`crate::live_compact::CompactMode`] so a misspelling fails this read
/// rather than quietly meaning `cut`.
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize)]
pub struct ModelDefaults {
    #[serde(default)]
    pub thinking: Option<String>,
    #[serde(default)]
    pub ctx_limit: Option<u8>,
    #[serde(default)]
    pub cache_tier: Option<String>,
    #[serde(default)]
    pub live_compact_enabled: Option<bool>,
    #[serde(default)]
    pub live_compact_interval_tokens: Option<u64>,
    #[serde(default)]
    pub live_compact_mode: Option<crate::live_compact::CompactMode>,
    #[serde(default)]
    pub prefix_cache_plan: Option<bool>,
}

impl Model {
    /// Takes what a discovered row states and this one does not.
    ///
    /// # Invariant
    ///
    /// Only gaps are filled: a field the roster wrote is never replaced. The file
    /// is the curated fact, and a relay's catalogue is one route's claim about it,
    /// so a route may add the price and the title it alone knows but cannot
    /// restate a context the roster states. See `docs/notes/server-providers.md`.
    fn fill_gaps_from(&mut self, found: &Model) -> bool {
        let mut filled = false;
        if self.name == self.id && found.name != found.id {
            self.name = found.name.clone();
            filled = true;
        }
        if self.context.is_none() && found.context.is_some() {
            self.context = found.context;
            filled = true;
        }
        if self.unmasked_context.is_none() && found.unmasked_context.is_some() {
            self.unmasked_context = found.unmasked_context;
            filled = true;
        }
        if self.endpoints.is_empty() && !found.endpoints.is_empty() {
            self.endpoints = found.endpoints.clone();
            filled = true;
        }
        if self.max_output_tokens.is_none() && found.max_output_tokens.is_some() {
            self.max_output_tokens = found.max_output_tokens;
            filled = true;
        }
        if self.reasoning_levels.is_empty() && !found.reasoning_levels.is_empty() {
            self.reasoning_levels = found.reasoning_levels.clone();
            filled = true;
        }
        if self.reasoning_default.is_none() && found.reasoning_default.is_some() {
            self.reasoning_default = found.reasoning_default.clone();
            filled = true;
        }
        if self.reasoning_mapping.is_empty() && !found.reasoning_mapping.is_empty() {
            self.reasoning_mapping = found.reasoning_mapping.clone();
            filled = true;
        }
        if self.modalities.is_none() && found.modalities.is_some() {
            self.modalities = found.modalities.clone();
            filled = true;
        }
        if self.builtin_tools.is_empty() && !found.builtin_tools.is_empty() {
            self.builtin_tools = found.builtin_tools.clone();
            filled = true;
        }
        if self.price.is_none() && found.price.is_some() {
            self.price = found.price;
            filled = true;
        }
        if self.tier.is_none() && found.tier.is_some() {
            self.tier = found.tier.clone();
            filled = true;
        }
        filled
    }
}

/// A model's prices, in whatever currency and unit the roster records them.
///
/// # Invariant
///
/// A price is three non-negative numbers in the roster's money unit. A relay may charge nothing: zero is a "free" statement, and only a missing price is refused. Keep those zeros for cache planning, which compares at [`Price::FREE`]. Plans compare sums within one model, so no currency is converted or assumed.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq)]
pub struct Price {
    pub input: f64,
    /// The roster spells the cached rate `cache_read`; `cached` is the same thing.
    #[serde(alias = "cached")]
    pub cache_read: f64,
    pub output: f64,
}

impl Price {
    /// The rate a free pair of rates is compared at, so a chain can still be judged.
    ///
    /// # Invariant
    ///
    /// These rates are a ratio, never a bill: `1 : 0.1 : 1`, a tenfold cache discount within the roster's relay-family ratios. A free model's zero rates make `0 < 0` false, so without this it could never carry a planned prefix. No caller is charged and no roster row is rewritten; the ratio exists only in `prefix_cache::Rates`.
    pub const FREE: Price = Price {
        input: 1.0,
        cache_read: 0.1,
        output: 1.0,
    };

    /// Whether the three numbers are a price at all: stated, non-negative, finite.
    ///
    /// # Invariant
    ///
    /// Zero is a price -- a relay that charges nothing is a relay that stated 0 -- so
    /// this accepts it. What zero cannot do is answer a comparison; that is the plan's
    /// business, not this test's.
    pub fn stated(&self) -> bool {
        [self.input, self.cache_read, self.output]
            .iter()
            .all(|rate| rate.is_finite() && *rate >= 0.0)
    }
}

impl Model {
    /// Whether this model can be driven through the Responses API, which is the
    /// only shape this server speaks.
    ///
    /// # Invariant
    ///
    /// An empty list is unstated, and unstated admits everything: the roster
    /// having no opinion is not the roster saying no.
    pub(crate) fn speaks_responses(&self) -> bool {
        self.endpoints.is_empty()
            || self
                .endpoints
                .iter()
                .any(|e| e.starts_with("openai-") || e.starts_with("anthropic-"))
    }
}

/// One model as a caller picks it: which provider serves it, and where to ask.
///
/// See `docs/notes/server-providers.md`.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// The provider's id, e.g. `deepseek-official`.
    pub provider: String,
    /// The provider's display name.
    pub provider_name: String,
    /// The model a caller names: `provider/model_name`.
    pub model: String,
    /// The name the provider's API takes in its `model` field.
    pub model_name: String,
    /// The model's own id, without provider or wire name: the space an alias is
    /// kept in. See `docs/notes/model-aliases.md`.
    pub model_id: String,
    /// The model's display name.
    pub model_title: String,
    pub base_url: String,
    /// Variable the provider says its key lives in, when it says.
    pub api_key_env: Option<String>,
    /// The key as written in the file; `None` is normal when a var is named.
    pub key: Option<String>,
    pub context: Option<u64>,
    pub unmasked_context: Option<u64>,
    /// The roster's reasoning levels, in its own spelling, for validating a level.
    pub reasoning_levels: Vec<String>,
    pub reasoning_default: Option<String>,
    pub reasoning_mapping: HashMap<String, String>,
    /// Non-text modalities this model takes in and gives back; `None` is unstated.
    pub modalities: Option<Vec<String>>,
    /// Tools the provider runs on its own side, in the provider's own spelling.
    pub builtin_tools: Vec<String>,
    /// The model's price in the roster's unit. Always stated: refuse an unpriced entry rather than guess. See [`Price`].
    pub price: Price,
    /// How long a cached prefix lives in the tier a request without a cache mode
    /// lands in; `None` if it states none.
    pub cache_ttl_secs: Option<u64>,
    /// Tiers this provider accepts on the wire; empty means none selectable.
    pub cache_ttl_tiers: HashMap<String, u64>,
    /// The roster's tier for this model, as written.
    pub tier: Option<String>,
    /// Whether the provider documents `prompt_cache_key`; `None` sends nothing.
    pub cache_affinity: Option<bool>,
    /// Which face this entry is spoken in, by the endpoint's own label.
    pub api: String,
    /// The longest answer this model gives, when the roster states it.
    pub max_output_tokens: Option<u32>,
    /// Header names that carry the session affinity key; empty sends nothing.
    pub session_id_headers: Vec<String>,
    /// What the roster says a session on this model starts with.
    pub defaults: ModelDefaults,
}

impl Entry {
    /// The level to send for `requested`, or why there is none.
    ///
    /// # Invariant
    ///
    /// A returned level is always one the roster lists for this model, mapped
    /// through `reasoning_mapping`; otherwise the error names the levels that
    /// would work. See `docs/notes/server-providers.md`.
    pub fn reasoning_effort(&self, requested: &str) -> Result<String, String> {
        if self.reasoning_levels.is_empty() {
            return Ok(requested.to_string());
        }
        let mapped = self
            .reasoning_mapping
            .get(requested)
            .cloned()
            .unwrap_or_else(|| requested.to_string());
        if self.reasoning_levels.contains(&mapped) {
            return Ok(mapped);
        }
        Err(format!(
            "`{requested}` is not a level this model takes; it accepts {}",
            self.reasoning_levels.join(", ")
        ))
    }

    /// The level this model runs at when the command naming it says none.
    ///
    /// # Invariant
    ///
    /// `stored` while this model publishes it, else the level the roster records as
    /// this model's own default, else the highest it publishes -- and always a level
    /// this model publishes, so a stored level is always one a request can carry.
    /// See `docs/notes/server-providers.md`.
    pub fn level_in_force(&self, stored: Option<&str>) -> Option<String> {
        let published = |level: &str| self.reasoning_levels.iter().any(|known| known == level);
        if let Some(level) = stored.filter(|level| published(level)) {
            return Some(level.to_string());
        }
        self.stated_default().or_else(|| self.highest_published())
    }

    /// The roster's default for this model, spelled the way this model publishes it.
    ///
    /// # Invariant
    ///
    /// The default travels through [`Self::reasoning_mapping`] like any other level,
    /// so a roster that states it in a caller's spelling (`medium`) and publishes
    /// another (`high`) still answers with one the request can carry.
    fn stated_default(&self) -> Option<String> {
        let default = self.reasoning_default.as_deref()?;
        let mapped = self
            .reasoning_mapping
            .get(default)
            .map_or(default, String::as_str);
        self.reasoning_levels
            .iter()
            .find(|known| known.as_str() == mapped)
            .cloned()
    }

    /// The hardest level this model publishes, when [`LEVELS`] can rank any of them.
    fn highest_published(&self) -> Option<String> {
        self.reasoning_levels
            .iter()
            .filter_map(|level| Some((rank(level)?, level)))
            .max_by_key(|(rank, _)| *rank)
            .map(|(_, level)| level.clone())
    }
}

/// How hard an agent is being asked to think, weakest first.
///
/// # Invariant
///
/// The one order this server knows, so `highest in supported` and the completion
/// list cannot disagree. A roster entry is free to publish a spelling of its own
/// (`on`, `off`): [`rank`] then answers `None` rather than inventing a position,
/// and nothing is capped on that model's behalf.
pub const LEVELS: &[&str] = &["none", "minimal", "low", "medium", "high", "xhigh", "max"];

/// Where `level` sits in [`LEVELS`], or `None` for a spelling that is not a rung.
pub fn rank(level: &str) -> Option<usize> {
    LEVELS.iter().position(|known| *known == level)
}

/// An [`Entry`] plus the key that resolved for it.
#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    pub entry: Entry,
    pub api_key: String,
    /// Where `api_key` came from when it came from the environment, so a
    /// failure can name the variable instead of its value.
    pub api_key_env: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Catalog {
    /// The files this list was assembled from, lowest precedence first.
    paths: Vec<PathBuf>,
    /// The keys this machine keeps out of the roster, by provider id.
    keys: std::collections::HashMap<String, String>,
    providers: Vec<Provider>,
    /// Why a file could not be read, kept so startup can report it once and go on.
    problem: Option<String>,
    /// Which read produced this list; see [`roster`].
    generation: u64,
}

impl Catalog {
    /// Reads the one roster file this machine has.
    ///
    /// # Invariant
    ///
    /// One file, not a stack of overlays: there is nothing here to merge. See
    /// `docs/notes/server-providers.md`.
    ///
    /// A missing file is not a problem worth a line; an unreadable one is, and it
    /// is the only thing that keeps `--model` from answering.
    pub fn load_file(path: &Path) -> Self {
        let mut catalog = Self {
            paths: vec![path.to_path_buf()],
            keys: std::collections::HashMap::new(),
            providers: Vec::new(),
            problem: None,
            generation: 0,
        };
        match std::fs::read_to_string(path) {
            Ok(text) => match toml::from_str::<toml::Value>(&text) {
                Ok(mut value) => match layers::expand(&mut value) {
                    Ok(()) => {
                        resolve_scripts(&mut value, path.parent());
                        match parse_value(value) {
                            Ok(providers) => catalog.providers = providers,
                            Err(e) => catalog.problem = Some(format!("{}: {e}", path.display())),
                        }
                    }
                    Err(e) => catalog.problem = Some(format!("{}: {e}", path.display())),
                },
                Err(e) => catalog.problem = Some(format!("{}: {e}", path.display())),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => catalog.problem = Some(format!("{}: {e}", path.display())),
        }
        catalog
    }

    /// An empty roster: no providers to name, and no complaint to make.
    pub fn empty() -> Self {
        Self {
            paths: Vec::new(),
            keys: std::collections::HashMap::new(),
            providers: Vec::new(),
            problem: None,
            generation: 0,
        }
    }

    /// This list, with `problem` replaced by why the file no longer parses.
    ///
    /// # Invariant
    ///
    /// The generation is kept. Serving this list is serving the same providers a
    /// client was already built against, so a failed read must not retire
    /// anything: the cost of a broken edit is a stale roster, not a dead session.
    fn blaming(&self, problem: String) -> Self {
        let mut copy = self.clone();
        copy.problem = Some(problem);
        copy
    }

    /// Whether two reads state the same roster facts: the providers and the keys.
    ///
    /// # Invariant
    ///
    /// The problem line is not a fact a client routes by: a broken edit keeps the
    /// last good roster serving, and its blame does not retire a working client.
    fn same_facts(&self, other: &Self) -> bool {
        self.keys == other.keys && self.providers == other.providers
    }

    /// The files this list came from, which is what a reader has to edit.
    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    /// Which read produced this list. A cached client on an older number talks
    /// to a list that no longer exists.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    pub fn providers(&self) -> &[Provider] {
        &self.providers
    }

    /// Every model a request could actually be sent on, as `provider/model_name`,
    /// in file order.
    ///
    /// # Invariant
    ///
    /// A provider whose credential resolves takes part; one that names a key this
    /// machine does not have is left out, because offering it would offer a model
    /// on which every request fails. "Resolves" means the keystore first, then
    /// the variable. See `docs/notes/server-providers.md`.
    pub fn models(&self) -> Vec<String> {
        self.models_with_kept(&lookup_env, &|id| self.keys.get(id).cloned())
    }

    /// Both halves of the credential, so a caller decides which sources it means.
    fn models_with_kept(
        &self,
        lookup: &dyn Fn(&str) -> Option<String>,
        kept: &dyn Fn(&str) -> Option<String>,
    ) -> Vec<String> {
        let mut out = Vec::new();
        for provider in &self.providers {
            let in_keystore = kept(&provider.id);
            if credential(provider, lookup, in_keystore.as_ref()).is_none() {
                continue;
            }
            for model in &provider.models {
                out.push(format!("{}/{}", provider.id, model.id));
            }
        }
        out
    }

    /// Resolves a model into a destination plus the key to use for it.
    pub fn resolve(&self, model: &str) -> Result<Choice, String> {
        self.resolve_with(model, &lookup_env)
    }

    /// Resolves the destination only. The caller brings its own key.
    pub fn entry(&self, model: &str) -> Result<Entry, String> {
        self.entry_with(model)
    }

    /// A model however it was written: with its provider, or as a bare name.
    pub fn place(&self, model: &str) -> Option<Entry> {
        self.entry(model).ok().or_else(|| self.entry_by_name(model))
    }

    /// The model a spelling names, without a provider or a route's wire name.
    ///
    /// # Invariant
    ///
    /// This is the space an alias lives in: every route selling one `[[model]]`
    /// resolves to that row's id, whatever wire name the route sends. A spelling
    /// the roster cannot place is taken as a bare model name -- what follows the
    /// provider, if any -- because no roster entry says otherwise.
    pub fn model_id(&self, spelling: &str) -> String {
        self.place(spelling)
            .map(|entry| entry.model_id)
            .unwrap_or_else(|| bare_model(spelling).to_string())
    }

    /// A bare model name, looked for in every provider in file order.
    pub fn resolve_by_name(&self, model_name: &str) -> Option<Choice> {
        self.entry_by_name(model_name)
            .and_then(|e| self.resolve_with(&e.model, &lookup_env).ok())
    }

    /// The same search as [`Self::resolve_by_name`], without requiring a key.
    pub fn entry_by_name(&self, model_name: &str) -> Option<Entry> {
        self.providers
            .iter()
            .find(|p| p.models.iter().any(|m| m.id == model_name))
            .and_then(|p| self.entry_with(&format!("{}/{}", p.id, model_name)).ok())
    }

    /// The first model of `provider`, for a provider configured without a model.
    pub fn first_entry_of(&self, provider_id: &str) -> Option<Entry> {
        let provider = self.providers.iter().find(|p| p.id == provider_id)?;
        let model = provider.models.first()?;
        self.entry_with(&format!("{}/{}", provider.id, model.id))
            .ok()
    }

    /// The entry a server with nothing configured should use: the first one that
    /// speaks Responses.
    ///
    /// # Invariant
    ///
    /// File order is the preference order: the scan only skips what cannot work,
    /// never re-ranks what is left. See `docs/notes/server-providers.md`.
    pub fn default_entry(&self) -> Option<Entry> {
        for p in &self.providers {
            for m in &p.models {
                if !m.speaks_responses() {
                    continue;
                }
                if let Ok(entry) = self.entry_with(&format!("{}/{}", p.id, m.id)) {
                    return Some(entry);
                }
            }
        }
        None
    }

    /// A provider's allowance queries, and the key a request there would use.
    pub fn quota_of(&self, provider_id: &str) -> Option<QuotaAccess> {
        let provider = self.providers.iter().find(|p| p.id == provider_id)?;
        let kept = self.keys.get(&provider.id);
        let key = credential(provider, &lookup_env, kept).map(|(key, _)| key);
        Some(QuotaAccess {
            provider: provider.id.clone(),
            queries: provider.quota.clone(),
            key,
        })
    }

    fn resolve_with(
        &self,
        model: &str,
        lookup: &dyn Fn(&str) -> Option<String>,
    ) -> Result<Choice, String> {
        let entry = self.entry_with(model)?;
        let provider = self
            .providers
            .iter()
            .find(|p| p.id == entry.provider)
            .ok_or_else(|| format!("no provider {:?}", entry.provider))?;
        let (api_key, api_key_env) = credential(provider, lookup, self.keys.get(&provider.id))
            .ok_or_else(|| match &provider.key_env {
                Some(env) => format!(
                    "no key for provider {}: set {env} (the roster has no literal key either)",
                    provider.id
                ),
                None => format!(
                    "no key for provider {}: the roster names no key and no key_env",
                    provider.id
                ),
            })?;
        Ok(Choice {
            entry,
            api_key,
            api_key_env,
        })
    }

    /// Splits at the first `/`: a model name may itself contain one.
    fn entry_with(&self, model: &str) -> Result<Entry, String> {
        let (provider_id, model_name) = model
            .split_once('/')
            .ok_or_else(|| format!("expected <provider>/<model name>, got {model:?}"))?;
        let provider = self
            .providers
            .iter()
            .find(|p| p.id == provider_id)
            .ok_or_else(|| {
                let mut known: Vec<&str> = self.providers.iter().map(|p| p.id.as_str()).collect();
                known.sort_unstable();
                if known.is_empty() {
                    format!("no provider {provider_id:?}: the roster has no providers")
                } else {
                    format!("no provider {provider_id:?}; known: {}", known.join(", "))
                }
            })?;
        let found = provider
            .models
            .iter()
            .find(|m| m.id == model_name)
            .ok_or_else(|| {
                let mut known: Vec<&str> = provider.models.iter().map(|m| m.id.as_str()).collect();
                known.sort_unstable();
                format!(
                    "provider {} has no model {model_name:?}; known: {}",
                    provider.id,
                    known.join(", ")
                )
            })?;
        let endpoint = endpoint_of(provider)
            .ok_or_else(|| format!("provider {} has no usable endpoint", provider.id))?;
        let price = found.price.filter(Price::stated).ok_or_else(|| {
            format!(
                "provider {} model {model_name:?} states no price: a price is three non-negative numbers (zero is free)",
                provider.id
            )
        })?;
        Ok(Entry {
            provider: provider.id.clone(),
            provider_name: provider.name.clone(),
            model: format!("{}/{}", provider.id, found.id),
            model_name: found.id.clone(),
            model_id: found.model_id.clone().unwrap_or_else(|| found.id.clone()),
            model_title: found.name.clone(),
            base_url: endpoint.base_url.trim_end_matches('/').to_string(),
            api_key_env: provider.key_env.clone(),
            // The keystore's answer, not a roster field: what the server falls
            // back to for its own model.
            key: self.keys.get(&provider.id).cloned(),
            context: found.context,
            unmasked_context: found.unmasked_context,
            reasoning_levels: found.reasoning_levels.clone(),
            reasoning_default: found.reasoning_default.clone(),
            reasoning_mapping: found.reasoning_mapping.clone(),
            modalities: found.modalities.clone(),
            builtin_tools: found.builtin_tools.clone(),
            price,
            cache_ttl_secs: provider.cache_ttl_secs,
            cache_ttl_tiers: provider.cache_ttl_tiers.clone(),
            cache_affinity: provider.cache_affinity,
            session_id_headers: provider.session_id_headers.clone(),
            api: endpoint.api.clone(),
            max_output_tokens: found.max_output_tokens,
            tier: found.tier.clone(),
            defaults: found.defaults.clone(),
        })
    }
}

fn lookup_env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// The model's own name: what follows the provider in `provider/model_name`.
pub fn bare_model(model: &str) -> &str {
    model.split_once('/').map(|(_, name)| name).unwrap_or(model)
}

/// The endpoint to talk to: the one this provider names, else `openai-responses`
/// beating the other flavours.
///
/// # Invariant
///
/// A named endpoint wins because the choice is a provider's fact -- which face has a
/// cache worth the request shape is not this server's to re-rank. A name the provider
/// does not offer falls through to the built-in order rather than failing: the roster
/// is read, not obeyed.
fn endpoint_of(provider: &Provider) -> Option<&Endpoint> {
    provider
        .api
        .as_deref()
        .and_then(|api| {
            provider
                .endpoints
                .iter()
                .find(|e| e.api == api && !e.base_url.is_empty())
        })
        .or_else(|| openai_endpoint(provider))
        .or_else(|| provider.endpoints.iter().find(|e| !e.base_url.is_empty()))
}

/// The endpoint for an OpenAI-shaped request; `openai-responses` beats the other
/// flavours.
fn openai_endpoint(provider: &Provider) -> Option<&Endpoint> {
    provider
        .endpoints
        .iter()
        .find(|e| e.api == "openai-responses")
        .or_else(|| {
            provider
                .endpoints
                .iter()
                .find(|e| e.api.starts_with("openai") && !e.base_url.is_empty())
        })
}

/// The key, and what to call it in a message: a provider's key, from the one
/// place a key may live.
///
/// # Invariant
///
/// Two sources, and the keystore wins: `~/.agents/keys.toml`, which git does
/// not track, and the variable `key_env` names.
///
/// A variable is copied into a process once, so a stale one would shadow
/// every edit to the file.
///
/// A `key` in the roster is **ignored**: the roster is a git checkout.
///
/// See `docs/notes/server-providers.md`.
fn credential(
    provider: &Provider,
    lookup: &dyn Fn(&str) -> Option<String>,
    kept: Option<&String>,
) -> Option<(String, Option<String>)> {
    if let Some(value) = kept.filter(|v| !v.is_empty()) {
        return Some((value.clone(), provider.key_env.clone()));
    }
    // `key_env = ""` says the route needs no key: an empty key is its answer, not a miss.
    if provider.key_env.as_deref() == Some("") {
        return Some((String::new(), Some(String::new())));
    }
    if let Some(name) = &provider.key_env {
        if let Some(value) = lookup(name).filter(|v| !v.is_empty()) {
            return Some((value, Some(name.clone())));
        }
    }
    None
}

/// How many tokens `n%` of a context window is.
///
/// # Invariant
///
/// A non-zero percentage never rounds down to zero: zero reads as compression
/// being off. See `docs/notes/server-providers.md`.
pub fn tokens_for_percent(context: u64, percent: u8) -> u64 {
    if percent == 0 {
        return 0;
    }
    // Rounding down to zero would read as "compression is off", which is the
    // opposite of what a real percentage asked for.
    (context.saturating_mul(percent as u64) / 100).max(1)
}

// -- parsing ---------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct FileRoster {
    #[serde(default)]
    provider: Vec<FileProvider>,
}

#[derive(Debug, Deserialize)]
struct FileProvider {
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    key_env: Option<String>,
    #[serde(default)]
    endpoint: Vec<FileEndpoint>,
    #[serde(default)]
    model: Vec<FileModel>,
    /// A script that prints the model list as JSON, when the list is dynamic.
    #[serde(default)]
    models_script: Option<PathBuf>,
    #[serde(default)]
    quota_query: Vec<FileQuota>,
    /// How long a cached prefix survives at this provider, in seconds.
    #[serde(default)]
    cache_ttl_secs: Option<u64>,
    /// Tiers that can be asked for on the wire, by the endpoint's spelling.
    #[serde(default)]
    cache_ttl_tiers: HashMap<String, u64>,
    /// Whether this provider documents `prompt_cache_key`.
    #[serde(default)]
    cache_affinity: Option<bool>,
    /// Header names that carry the session affinity key.
    #[serde(default)]
    session_id_headers: Vec<String>,
    /// The endpoint label this provider is worth being spoken in.
    #[serde(default)]
    api: Option<String>,
}

#[derive(Debug, Deserialize)]
struct FileQuota {
    #[serde(default)]
    id: String,
    #[serde(default)]
    unit: String,
    #[serde(default)]
    script: Option<PathBuf>,
    #[serde(default)]
    script_env: Option<String>,
}

#[derive(Debug, Deserialize)]
struct FileEndpoint {
    #[serde(default)]
    api: String,
    #[serde(default)]
    base_url: String,
}

#[derive(Debug, Deserialize)]
struct FileModel {
    id: String,
    /// The shared `[[model]]` id `layers::expand` records beside a `wire_id`.
    #[serde(default)]
    model_id: Option<String>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    context: Option<u64>,
    #[serde(default)]
    unmasked_context: Option<u64>,
    #[serde(default, alias = "max_output")]
    max_output_tokens: Option<u32>,
    #[serde(default)]
    endpoints: Vec<String>,
    /// Levels this model accepts, as the roster spells them; empty means unstated.
    #[serde(default)]
    reasoning_levels: Vec<String>,
    #[serde(default)]
    reasoning_default: Option<String>,
    /// How a level this machine's callers spell maps onto what the model takes
    /// (`medium` -> `high`, `minimal` -> `low`, ...).
    #[serde(default)]
    reasoning_mapping: HashMap<String, String>,
    /// Non-text input/output kinds the roster says this model handles; `None` is no opinion.
    #[serde(default)]
    modalities: Option<Vec<String>>,
    /// Provider-side tools, spelled that provider's way, sent verbatim; absent none.
    #[serde(default)]
    builtin_tools: Vec<String>,
    /// The price table the roster records for this model, in its own currency.
    #[serde(default)]
    price: Option<Price>,
    /// The roster's own rating of this model, `flash` / `pro` / `sota` / `test`.
    #[serde(default)]
    tier: Option<String>,
    /// What a session on this model starts with when it states nothing.
    #[serde(default)]
    defaults: ModelDefaults,
}

/// The providers a merged roster describes, first claim on an id winning.
fn parse_value(value: toml::Value) -> Result<Vec<Provider>, toml::de::Error> {
    let file: FileRoster = value.try_into()?;
    // Duplicate ids make `--model` ambiguous; keep the first, drop the rest.
    let mut seen: HashMap<String, ()> = HashMap::new();
    let providers = file
        .provider
        .into_iter()
        .filter(|p| seen.insert(p.id.clone(), ()).is_none())
        .map(|p| {
            let name = if p.name.is_empty() {
                p.id.clone()
            } else {
                p.name
            };
            Provider {
                endpoints: p
                    .endpoint
                    .into_iter()
                    .map(|e| Endpoint {
                        api: e.api,
                        base_url: e.base_url,
                    })
                    .collect(),
                models: p.model.into_iter().map(model_from_file).collect(),
                models_script: p.models_script,
                quota: p
                    .quota_query
                    .into_iter()
                    .map(|q| QuotaQuery {
                        id: q.id,
                        unit: q.unit,
                        script: q.script,
                        script_env: q.script_env,
                    })
                    .collect(),
                id: p.id,
                name,
                cache_ttl_secs: p.cache_ttl_secs,
                cache_ttl_tiers: p.cache_ttl_tiers,
                cache_affinity: p.cache_affinity,
                session_id_headers: p.session_id_headers,
                api: p.api,
                key_env: p.key_env,
            }
        })
        .collect();
    Ok(providers)
}

/// One static roster row, or one a script printed, as the server's [`Model`].
///
/// # Invariant
///
/// The same conversion for both sources, so a model's fields mean one thing
/// whether the TOML named it or a script discovered it. An empty name takes the
/// id, as the roster has no other title to show. A price is read exactly as the
/// file states it, zeros included: what to do with a free pair of rates is the
/// plan's question, answered there (`prefix_cache::Rates`), not a rewrite here.
fn model_from_file(m: FileModel) -> Model {
    Model {
        name: if m.name.is_empty() {
            m.id.clone()
        } else {
            m.name
        },
        id: m.id,
        model_id: m.model_id,
        context: m.context,
        unmasked_context: m.unmasked_context,
        max_output_tokens: m.max_output_tokens,
        endpoints: m.endpoints,
        reasoning_levels: m.reasoning_levels,
        reasoning_default: m.reasoning_default,
        reasoning_mapping: m.reasoning_mapping,
        modalities: m.modalities,
        builtin_tools: m.builtin_tools,
        price: m.price,
        tier: m.tier,
        defaults: m.defaults,
    }
}

/// How long a model-discovery script may run before it is stopped.
///
/// # Invariant
///
/// A hang guard, not a budget: a dead endpoint cannot keep the child, and this
/// roster read, alive for the life of the server. Mirrors `quota::READER_TIMEOUT`.
const SCRIPT_TIMEOUT: Duration = Duration::from_secs(10);

/// Runs each provider's discovery script and joins its models to the static rows.
///
/// # Invariant
///
/// A script that cannot be read -- no Python, a bad exit, a timeout, bad JSON --
/// is logged and leaves the static rows in place, never emptying the provider.
/// A scripted id the static rows already name is skipped, the static one kept.
/// The roster in force, read once and re-read when the files change.
///
/// # Invariant
///
/// The current roster snapshot; discovery scripts can add rows without a
/// filesystem read. See [`merge_scripted`].
static LIVE: OnceLock<std::sync::RwLock<Live>> = OnceLock::new();

/// Where the discovery scripts are, once per process.
///
/// # Invariant
///
/// A script GETs a relay's own catalogue, and a start that waits on a network is a
/// window that cannot open. The listing therefore begins as the rows the file
/// states and gains the scripted ones when they arrive, which the start's own
/// republisher announces: one roster, learned in two steps.
static SCRIPTS: std::sync::OnceLock<std::sync::Mutex<Option<std::thread::JoinHandle<()>>>> =
    std::sync::OnceLock::new();

/// The roster generation whose scripted rows are already in hand.
///
/// # Invariant
///
/// A reread rebuilds the roster from the file, where a scripted provider has no
/// rows at all. Only a run started for that generation puts them back, so a
/// marker that outlives the catalog it was set for empties the provider for the
/// life of the server.
static SCRIPTED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The server's one publisher for rows a discovery script added.
///
/// # Invariant
///
/// Script completion changes the roster snapshot but not its filesystem-read
/// generation. It therefore announces itself through the same publication door
/// as an explicit refresh without retiring a client that is already valid.
static SCRIPT_PUBLISH: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// Installs the server's publisher for asynchronously discovered model rows.
pub fn on_scripted_models(publish: impl Fn() + Send + Sync + 'static) {
    let _ = SCRIPT_PUBLISH.set(Box::new(publish));
}

/// Starts the discovery scripts the roster names, once per generation.
fn spawn_scripts(catalog: &Arc<Catalog>) {
    let work: Vec<(String, PathBuf, Option<(String, String)>)> = catalog
        .providers()
        .iter()
        .filter_map(|p| {
            let script = p.models_script.clone()?;
            let env = credential(p, &lookup_env, catalog.keys.get(&p.id))
                .and_then(|(key, name)| name.map(|name| (name, key)));
            Some((p.id.clone(), script, env))
        })
        .collect();
    if work.is_empty() {
        return;
    }
    if SCRIPTED.load(std::sync::atomic::Ordering::SeqCst) >= catalog.generation() {
        return;
    }
    let slot = SCRIPTS.get_or_init(|| std::sync::Mutex::new(None));
    let Ok(mut slot) = slot.lock() else {
        return;
    };
    // An older run merges into the catalog in force, so leave it to finish.
    *slot = Some(std::thread::spawn(move || {
        for (provider, script, credential) in work {
            match run_models_script(&script, credential.as_ref()) {
                Ok(scripted) => merge_scripted(&provider, scripted),
                Err(problem) => tracing::warn!(
                    provider = %provider,
                    script = %script.display(),
                    "model script failed: {problem}"
                ),
            }
        }
    }));
}

/// Joins what a script found to the roster in force, and says so once.
///
/// # Invariant
///
/// The one publication door for scripted model rows.
///
/// # Invariant
///
/// A static row naming the same id keeps every field it states and is handed the
/// rest: that is how a relay sells a model whose facts the roster already
/// carries, without a second copy of them.
fn merge_scripted(provider: &str, scripted: Vec<Model>) {
    let Some(live) = LIVE.get() else {
        return;
    };
    let Ok(mut guard) = live.write() else {
        return;
    };
    let mut catalog = (*guard.catalog).clone();
    let Some(entry) = catalog.providers.iter_mut().find(|p| p.id == provider) else {
        return;
    };
    let mut merged = false;
    for found in scripted {
        match entry.models.iter_mut().find(|known| known.id == found.id) {
            Some(known) => merged |= known.fill_gaps_from(&found),
            None => {
                entry.models.push(found);
                merged = true;
            }
        }
    }
    if !merged {
        return;
    }
    let generation = catalog.generation;
    guard.catalog = Arc::new(catalog);
    // These rows are in the roster in force: a reread has to start a new run.
    SCRIPTED.store(generation, std::sync::atomic::Ordering::SeqCst);
    drop(guard);
    if let Some(publish) = SCRIPT_PUBLISH.get() {
        publish();
    }
    tracing::info!(provider = %provider, "the models a script names are in the roster");
}

/// The roster with the scripts joined, for a question that cannot wait for them.
///
/// # Invariant
///
/// Only a model the static rows cannot place is worth this: a home whose default
/// comes from a rotation would otherwise start on the built-in default and send
/// every turn to a provider nobody named.
pub fn settle_scripts() -> Arc<Catalog> {
    if let Some(slot) = SCRIPTS.get()
        && let Ok(mut slot) = slot.lock()
        && let Some(handle) = slot.take()
    {
        let _ = handle.join();
    }
    roster()
}

/// Runs one discovery script and parses the `FileModel` array it prints.
///
/// # Invariant
///
/// The script gets the credential a request to this provider would use, in the
/// variable `key_env` names, so the keystore beats the process's inherited copy of
/// it and a rotated key reaches discovery. A provider with no credential gets none,
/// and the script answers for itself. See `docs/notes/server-providers.md`.
fn run_models_script(
    script: &Path,
    credential: Option<&(String, String)>,
) -> Result<Vec<Model>, String> {
    let program =
        crate::config::detect_uv().ok_or_else(|| "no uv to run the model script".to_string())?;
    let output = run_bounded(&program, script, credential)?;
    if !output.status.success() {
        let said = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if said.is_empty() {
            format!("the model script exited {}", output.status)
        } else {
            said
        });
    }
    let files: Vec<FileModel> =
        serde_json::from_str(String::from_utf8_lossy(&output.stdout).trim())
            .map_err(|e| format!("the model script did not print a model array: {e}"))?;
    Ok(files.into_iter().map(model_from_file).collect())
}

/// Runs a script with piped streams, stopping a child that overruns the timeout.
///
/// # Invariant
///
/// The streams are pumped on their own threads so a full pipe cannot deadlock
/// the child while this thread waits. The watchdog kills a child that overruns;
/// a child that finishes in time sets the flag and the watchdog stands down.
fn run_bounded(
    program: &Path,
    script: &Path,
    credential: Option<&(String, String)>,
) -> Result<std::process::Output, String> {
    let mut command = std::process::Command::new(program);
    command
        .args(crate::config::uv_python_args())
        .arg(script)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    if let Some((name, key)) = credential {
        // The key goes in the environment, which is where the script reads it: argv
        // is readable by every process on the machine.
        command.env(name, key);
    }
    let mut child = command
        .spawn()
        .map_err(|e| format!("cannot run the model script: {e}"))?;
    let stdout: Option<Box<dyn Read + Send>> = child
        .stdout
        .take()
        .map(|p| Box::new(p) as Box<dyn Read + Send>);
    let stderr: Option<Box<dyn Read + Send>> = child
        .stderr
        .take()
        .map(|p| Box::new(p) as Box<dyn Read + Send>);
    let child = Arc::new(Mutex::new(child));

    let out: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
    let err: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
    let pumps = [(stdout, Arc::clone(&out)), (stderr, Arc::clone(&err))]
        .into_iter()
        .filter_map(|(pipe, sink)| {
            pipe.map(|p| std::thread::spawn(move || collect_stream(p, sink)))
        })
        .collect::<Vec<_>>();

    let done = Arc::new(AtomicBool::new(false));
    let watch_child = Arc::clone(&child);
    let watch_done = Arc::clone(&done);
    let watcher = std::thread::spawn(move || {
        const SLICE: Duration = Duration::from_millis(50);
        let ticks = SCRIPT_TIMEOUT.as_millis() / SLICE.as_millis();
        for _ in 0..ticks.max(1) {
            if watch_done.load(Ordering::SeqCst) {
                return;
            }
            std::thread::sleep(SLICE);
        }
        if !watch_done.load(Ordering::SeqCst)
            && let Ok(mut child) = watch_child.lock()
        {
            let _ = child.kill();
        }
    });

    let mut status = None;
    while status.is_none() {
        match child
            .lock()
            .map_err(|e| e.to_string())?
            .try_wait()
            .map_err(|e| e.to_string())?
        {
            Some(code) => status = Some(code),
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    }
    done.store(true, Ordering::SeqCst);
    let _ = watcher.join();
    for pump in pumps {
        let _ = pump.join();
    }
    let take = |sink: Arc<Mutex<Vec<u8>>>| {
        sink.lock()
            .map(|mut v| std::mem::take(&mut *v))
            .unwrap_or_default()
    };
    Ok(std::process::Output {
        status: status.unwrap(),
        stdout: take(out),
        stderr: take(err),
    })
}

/// Pumps one child stream into a shared buffer until the child closes it.
fn collect_stream(mut pipe: impl Read, sink: Arc<Mutex<Vec<u8>>>) {
    let mut buffer = [0u8; 4096];
    loop {
        match pipe.read(&mut buffer) {
            Ok(0) => return,
            Ok(n) => {
                if let Ok(mut sink) = sink.lock() {
                    sink.extend_from_slice(&buffer[..n]);
                }
            }
            Err(_) => return,
        }
    }
}

/// Turns every `quota_query.script` of one layer into the path it names, from
/// that layer's own directory.
///
/// # Invariant
///
/// Done before the layers merge, because after it the file a path was written in
/// is no longer known -- and a private layer's `providers/x.py` is not the
/// community layer's. See `docs/notes/server-providers.md`.
fn resolve_scripts(value: &mut toml::Value, dir: Option<&Path>) {
    let Some(dir) = dir else {
        return;
    };
    let Some(providers) = value.get_mut("provider").and_then(|p| p.as_array_mut()) else {
        return;
    };
    for provider in providers {
        let Some(table) = provider.as_table_mut() else {
            continue;
        };
        // The provider's own model-discovery script, resolved the same way.
        if let Some(script) = table
            .get("models_script")
            .and_then(|s| s.as_str())
            .filter(|s| !Path::new(s).is_absolute())
        {
            table.insert(
                "models_script".to_string(),
                toml::Value::String(dir.join(script).to_string_lossy().to_string()),
            );
        }
        let Some(queries) = table.get_mut("quota_query").and_then(|q| q.as_array_mut()) else {
            continue;
        };
        for query in queries {
            let Some(query) = query.as_table_mut() else {
                continue;
            };
            let script = query
                .get("script")
                .and_then(|s| s.as_str())
                .map(str::to_string);
            if let Some(script) = script.filter(|s| !Path::new(s).is_absolute()) {
                query.insert(
                    "script".to_string(),
                    toml::Value::String(dir.join(script).to_string_lossy().to_string()),
                );
            }
        }
    }
}

/// Serializes the first read with explicit refreshes so startup advances the
/// generation exactly once.
static READ: Mutex<()> = Mutex::new(());

/// The roster in force, and the last read that parsed.
struct Live {
    catalog: Arc<Catalog>,
    /// The last read that parsed: a broken edit leaves running sessions on the
    /// roster they already use.
    last_good: Option<Arc<Catalog>>,
}

/// The roster handle: reads are snapshots, never live filesystem views.
///
/// # Invariant
///
/// The first question reads the roster; later questions use that snapshot until
/// `update_providers` explicitly refreshes it. See SPEC `## Filesystem Refresh`.
#[derive(Debug, Clone, Copy, Default)]
pub struct Handle;

impl Handle {
    pub fn resolve(&self, model: &str) -> Result<Choice, String> {
        roster().resolve(model)
    }

    pub fn resolve_by_name(&self, model_name: &str) -> Option<Choice> {
        roster().resolve_by_name(model_name)
    }

    pub fn place(&self, model: &str) -> Option<Entry> {
        roster().place(model)
    }

    pub fn model_id(&self, spelling: &str) -> String {
        roster().model_id(spelling)
    }

    pub fn generation(&self) -> u64 {
        roster().generation()
    }
}

/// Counts the reads, so a client built from a retired list is recognised as one.
static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A machine's keys, kept out of the roster because a roster is a git checkout.
///
/// # Invariant
///
/// `[keys]` maps a provider id to its key: `<id> = "sk-..."`. It is read at
/// startup and by `update_providers`, so rotating a key is an explicit refresh.
///
/// It is never committed: `~/.agents/` is not a repository, and the file is
/// created `0600` where the platform honours that.
fn keys_path() -> PathBuf {
    crate::agents::Roots::of().private.join("keys.toml")
}

fn read_keys() -> std::collections::HashMap<String, String> {
    let Ok(text) = std::fs::read_to_string(keys_path()) else {
        return std::collections::HashMap::new();
    };
    let Ok(value) = toml::from_str::<toml::Value>(&text) else {
        tracing::warn!(file = %keys_path().display(), "the keystore is not TOML; ignoring it");
        return std::collections::HashMap::new();
    };
    value
        .get("keys")
        .and_then(|keys| keys.as_table())
        .map(|table| {
            table
                .iter()
                .filter_map(|(id, key)| key.as_str().map(|key| (id.clone(), key.to_string())))
                .collect()
        })
        .unwrap_or_default()
}

/// Where the roster is: an override, then the community copy under this machine's.
fn roster_paths() -> Vec<PathBuf> {
    match std::env::var("GONGGA_PROVIDERS_CATALOG") {
        Ok(over) if !over.is_empty() => vec![PathBuf::from(over)],
        _ => vec![crate::agents::Roots::of().roster()],
    }
}

/// One explicit read of the roster and keystore.
fn read_fresh(paths: &[PathBuf]) -> Catalog {
    let mut catalog = Catalog::load_file(&paths[0]);
    catalog.keys = read_keys();
    catalog
}

/// Every model a request could run on here.
///
/// # Invariant
///
/// One list, whether it reaches a client in the greeting or in [`Event::Models`]
/// after an edit: a completion is the same facts however late it learns them.
/// What each model *takes* is not here: it belongs to the argument that carries
/// it, so one roster edit republishes one catalog ([`level_accepts`] and
/// [`tier_accepts`] are where it comes from).
pub fn model_table() -> Vec<protocol::ModelInfo> {
    let roster = roster();
    roster
        .models()
        .into_iter()
        .map(|model| protocol::ModelInfo { model })
        .collect()
}

/// The reasoning levels a `--thinking` value may name, per model.
///
/// # Invariant
///
/// The same set [`Entry::reasoning_effort`] lets through: the roster's published
/// levels, the aliases its `reasoning_mapping` gives them, and
/// [`protocol::THINKING_DEFAULT`]. A model that publishes no levels takes any
/// spelling, so it is *absent* from the table rather than listed empty -- the two
/// are different answers, and `None` at the top says no model here constrains it.
pub fn level_accepts() -> Option<protocol::Accepts> {
    let mut table = std::collections::BTreeMap::new();
    for model in roster().models() {
        let Ok(entry) = roster().entry(&model) else {
            continue;
        };
        if entry.reasoning_levels.is_empty() {
            continue;
        }
        let mut levels = entry.reasoning_levels.clone();
        let mut aliases: Vec<String> = entry.reasoning_mapping.keys().cloned().collect();
        aliases.sort_unstable();
        for alias in aliases {
            if !levels.contains(&alias) {
                levels.push(alias);
            }
        }
        if !levels
            .iter()
            .any(|level| level == protocol::THINKING_DEFAULT)
        {
            levels.push(protocol::THINKING_DEFAULT.to_string());
        }
        table.insert(model, levels);
    }
    (!table.is_empty()).then_some(protocol::Accepts::PerModel(table))
}

/// The cache tiers a `--cache_tier` value may name, per model.
///
/// # Invariant
///
/// Every model is listed, and its list is exactly the tiers it declares, shortest
/// window first, with [`protocol::NONE_VALUE`] first of all: "send no tier" is
/// accepted by every model, including one that declares none -- which is the
/// model whose empty list would otherwise leave no value to type. A model that
/// declares no tiers therefore takes one value: `none`.
pub fn tier_accepts() -> Option<protocol::Accepts> {
    let models = roster().models();
    if models.is_empty() {
        return None;
    }
    let mut table = std::collections::BTreeMap::new();
    for model in models {
        let mut tiers = vec![protocol::NONE_VALUE.to_string()];
        tiers.extend(
            roster()
                .entry(&model)
                .map(|entry| {
                    let mut tiers: Vec<(String, u64)> = entry
                        .cache_ttl_tiers
                        .iter()
                        .map(|(name, secs)| (name.clone(), *secs))
                        .collect();
                    tiers.sort_by_key(|(_, secs)| *secs);
                    tiers
                        .into_iter()
                        .map(|(name, _)| name)
                        .collect::<Vec<String>>()
                })
                .unwrap_or_default(),
        );
        table.insert(model, tiers);
    }
    Some(protocol::Accepts::PerModel(table))
}

/// The machine's current roster snapshot.
///
/// # Invariant
///
/// The first call reads once. Later calls do not touch the filesystem: only
/// [`refresh`] replaces this snapshot. Which read produced it is
/// [`Catalog::generation`], and that is what retires a cached client.
pub fn roster() -> Arc<Catalog> {
    let live = LIVE.get_or_init(|| {
        std::sync::RwLock::new(Live {
            catalog: Arc::new(Catalog::empty()),
            last_good: None,
        })
    });
    let _read = READ.lock().unwrap_or_else(|e| e.into_inner());
    if let Ok(guard) = live.read()
        && guard.catalog.generation() != 0
    {
        return guard.catalog.clone();
    }
    refresh_locked(live)
}

/// Re-reads the roster and keystore through the one explicit refresh door.
///
/// # Invariant
///
/// Only this door advances the generation, and only when the read states different
/// facts. A malformed roster keeps the last good snapshot and its generation, so an
/// edit in flight cannot retire a working client. See SPEC `## Filesystem Refresh`.
pub fn refresh() -> Arc<Catalog> {
    let live = LIVE.get_or_init(|| {
        std::sync::RwLock::new(Live {
            catalog: Arc::new(Catalog::empty()),
            last_good: None,
        })
    });
    let _read = READ.lock().unwrap_or_else(|e| e.into_inner());
    refresh_locked(live)
}

fn refresh_locked(live: &std::sync::RwLock<Live>) -> Arc<Catalog> {
    let mut paths = roster_paths();
    paths.push(keys_path());
    let fresh = Arc::new(read_fresh(&paths));
    let previous = live.read().ok().and_then(|guard| guard.last_good.clone());
    let fallback = match (fresh.problem(), previous) {
        (Some(problem), Some(good)) => Some(Arc::new(good.blaming(problem.to_string()))),
        _ => None,
    };
    let (catalog, serving_cached) = match fallback {
        Some(cached) => (cached, true),
        None => (fresh, false),
    };
    // A read stating the same facts keeps the generation: clients retire only
    // when the roster changed.
    let installed = live.read().ok().map(|guard| guard.catalog.clone());
    let generation = match installed {
        Some(old) if old.generation() != 0 && old.same_facts(&catalog) => old.generation(),
        _ => GENERATION.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1,
    };
    let mut catalog = (*catalog).clone();
    catalog.generation = generation;
    let catalog = Arc::new(catalog);
    if let Ok(mut guard) = live.write() {
        guard.catalog = catalog.clone();
        // Only a read that parsed may become the fallback: a blaming copy must
        // not replace the roster it came from.
        if catalog.problem().is_none() {
            guard.last_good = Some(catalog.clone());
        }
    }
    tracing::info!(
        rosters = ?catalog.paths(),
        providers = catalog.providers().len(),
        generation = catalog.generation(),
        problem = catalog.problem(),
        serving_cached,
        "provider roster read"
    );
    spawn_scripts(&catalog);
    catalog
}
