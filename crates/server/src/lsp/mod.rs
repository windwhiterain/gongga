//! A project's language servers: one channel per language, asked by `lsp`.
//!
//! See `docs/notes/server-lsp.md`.

mod client;
mod rows;
mod wire;

pub(crate) use rows::migrate;

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::{Arc, OnceLock};

use serde::Deserialize;
use serde_json::Value;
use tokio::sync::{Mutex, watch};
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;

use crate::agents::Roots;
use crate::live;
use crate::space::Space;
use crate::store::Store;
use crate::tools::channel::Channels;

use client::Server;
use rows::ServerRow;

/// A language and the servers that may serve one that speaks it, in the order to try.
#[derive(Debug, Clone, Default, Deserialize)]
struct Registry {
    #[serde(default)]
    languages: BTreeMap<String, Language>,
}

#[derive(Debug, Clone, Deserialize)]
struct Language {
    manifests: Vec<String>,
    ls: Vec<Ls>,
}

#[derive(Debug, Clone, Deserialize)]
struct Ls {
    name: String,
    command: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    #[serde(default)]
    language_id: Option<String>,
}

static REGISTRY: OnceLock<live::Live<Registry>> = OnceLock::new();

/// The community's file, followed as the roster and the config are followed.
fn registry() -> Registry {
    let path = Roots::of().language_servers();
    REGISTRY
        .get_or_init(|| {
            let initial = load_registry(&path).unwrap_or_else(|error| {
                tracing::warn!(path = %path.display(), error = %error, "the language server file did not parse");
                Registry::default()
            });
            live::Live::of(vec![path.clone()], initial)
        })
        .current(|| load_registry(&path))
}

fn load_registry(path: &std::path::Path) -> anyhow::Result<Registry> {
    if !path.exists() {
        return Ok(Registry::default());
    }
    let text = std::fs::read_to_string(path)
        .map_err(|error| anyhow::anyhow!("cannot read {}: {error}", path.display()))?;
    toml::from_str(&text).map_err(|error| anyhow::anyhow!("{}: {error}", path.display()))
}

/// What one project and language addresses: its machine, its root, and its language.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Key {
    machine: Option<String>,
    root: String,
    language: String,
}

/// A project found by its manifests, and the word its own file states for a language.
#[derive(Clone)]
struct Located {
    key: Key,
    space: Space,
    language: Language,
    chosen: Option<String>,
}

impl Located {
    fn allows(&self, server: &str) -> bool {
        match &self.chosen {
            Some(chosen) => chosen == server,
            None => self.language.ls.iter().any(|ls| ls.name == server),
        }
    }

    fn candidates(&self) -> Vec<&Ls> {
        match &self.chosen {
            Some(chosen) => self
                .language
                .ls
                .iter()
                .filter(|ls| ls.name == *chosen)
                .collect(),
            None => self.language.ls.iter().collect(),
        }
    }

    fn language_id(&self, server: &str) -> String {
        self.language
            .ls
            .iter()
            .find(|ls| ls.name == server)
            .and_then(|ls| ls.language_id.clone())
            .unwrap_or_else(|| self.key.language.clone())
    }
}

/// The highest manifest of a language on the path to its checkout's root.
async fn manifests_on(space: &Space, start: &Path) -> BTreeMap<String, String> {
    let registry = registry();
    let mut found = BTreeMap::new();
    let mut directory = start.to_path_buf();
    loop {
        for (language, description) in &registry.languages {
            let mut present = false;
            for manifest in &description.manifests {
                if space
                    .stat(&space.spell(&directory, manifest))
                    .await
                    .is_some_and(|file| file.exists && file.is_file)
                {
                    present = true;
                    break;
                }
            }
            if present {
                found.insert(language.clone(), directory.to_string_lossy().into_owned());
            }
        }
        if space
            .stat(&space.spell(&directory, ".git"))
            .await
            .is_some_and(|file| file.exists)
        {
            break;
        }
        let Some(parent) = directory.parent() else {
            break;
        };
        if parent == directory {
            break;
        }
        directory = parent.to_path_buf();
    }
    found
}

/// The project's own word, read in its root and nowhere above it.
async fn project_word(space: &Space, root: &str) -> anyhow::Result<BTreeMap<String, String>> {
    let path = space.spell(Path::new(root), ".agents/lsp.toml");
    let Some(bytes) = space.read_bytes(&path).await else {
        return Ok(BTreeMap::new());
    };
    let text = String::from_utf8(bytes).map_err(|_| anyhow::anyhow!("{path} is not UTF-8"))?;
    toml::from_str(&text).map_err(|error| anyhow::anyhow!("{path}: {error}").into())
}

/// One language's project: its manifests choose the root, and its file may name a server.
async fn locate(space: &Space, start: &Path, language: Option<&str>) -> anyhow::Result<Located> {
    let found = manifests_on(space, start).await;
    let (language, root) = match language {
        Some(language) => (
            language.to_string(),
            found.get(language).cloned().ok_or_else(|| {
                anyhow::anyhow!(
                    "no manifest of {language} is above {}: it speaks {}",
                    start.display(),
                    spoken(&found)
                )
            })?,
        ),
        None if found.len() == 1 => found
            .iter()
            .next()
            .map(|(language, root)| (language.clone(), root.clone()))
            .expect("one language"),
        None if found.is_empty() => {
            return Err(anyhow::anyhow!(
                "no language manifest is above {}: the community file names {}",
                start.display(),
                registry()
                    .languages
                    .values()
                    .map(|language| language.manifests.join(", "))
                    .collect::<Vec<_>>()
                    .join("; ")
            ));
        }
        None => {
            return Err(anyhow::anyhow!(
                "{} speaks several languages ({}): say which one",
                start.display(),
                spoken(&found)
            ));
        }
    };
    let description = registry()
        .languages
        .get(&language)
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("the community file no longer names {language}"))?;
    let word = project_word(space, &root).await?;
    if let Some(chosen) = word.get(&language)
        && !description.ls.iter().any(|ls| ls.name == *chosen)
    {
        return Err(anyhow::anyhow!(
            "{} names {chosen} for {language}, but that language's servers are {}",
            space.spell(Path::new(&root), ".agents/lsp.toml"),
            description
                .ls
                .iter()
                .map(|ls| ls.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let root = normalize_root(space, &root);
    let chosen = word.get(&language).cloned();
    Ok(Located {
        key: Key {
            machine: space.name().map(str::to_string),
            root: root.clone(),
            language,
        },
        space: space.clone(),
        language: description,
        chosen,
    })
}

fn spoken(found: &BTreeMap<String, String>) -> String {
    found.keys().cloned().collect::<Vec<_>>().join(", ")
}

/// One path, with the machine that holds it stated exactly once.
fn spelled(space: &Space, path: &str) -> String {
    match space.name() {
        Some(name) => format!("remote://{name}/{path}"),
        None => path.to_string(),
    }
}

fn normalize_root(space: &Space, root: &str) -> String {
    if !space.is_local() {
        return root.to_string();
    }
    match std::fs::canonicalize(root) {
        Ok(path) => {
            let lossy = path.to_string_lossy();
            lossy.strip_prefix("\\\\?\\").unwrap_or(&lossy).to_string()
        }
        Err(_) => root.to_string(),
    }
}

/// The starts in flight: one caller leads one, and the others wait for its outcome.
struct Start {
    cancel: CancellationToken,
    done: watch::Sender<Option<Result<i64, String>>>,
}

/// One home's language servers: channels the harness holds, not any session.
pub(crate) struct Lsp {
    store: Store,
    channels: Arc<Channels>,
    live: Mutex<HashMap<Key, Arc<Server>>>,
    starting: Mutex<HashMap<Key, Arc<Start>>>,
}

impl Lsp {
    pub fn new(store: Store, channels: Arc<Channels>) -> Arc<Self> {
        Arc::new(Self {
            store,
            channels,
            live: Mutex::new(HashMap::new()),
            starting: Mutex::new(HashMap::new()),
        })
    }

    /// A project's server: adopted when its row lives, otherwise one shared lazy start.
    async fn server(self: &Arc<Self>, located: &Located) -> Result<Arc<Server>, String> {
        let running = self.live.lock().await.get(&located.key).cloned();
        if let Some(server) = running {
            if located.allows(&server.row.server) {
                return Ok(server);
            }
            self.stop_key(&located.key).await?;
        }
        if let Some(server) = self
            .store
            .language_server(
                located.key.machine.as_deref(),
                &located.key.root,
                &located.key.language,
            )
            .map_err(|error| error.to_string())?
        {
            if !located.allows(&server.server) {
                self.stop_key(&located.key).await?;
            } else {
                match self.adopt(&located, server).await {
                    Ok(server) => return Ok(server),
                    Err(error) if error.starts_with("gone:") => {}
                    Err(error) => return Err(error),
                }
            }
        }
        self.start(located).await
    }

    async fn adopt(
        self: &Arc<Self>,
        located: &Located,
        row: ServerRow,
    ) -> Result<Arc<Server>, String> {
        let channel = self
            .store
            .channel_by_id(row.channel)
            .map_err(|error| error.to_string())?
            .ok_or_else(|| "gone: its channel row is gone".to_string())?;
        let place = self
            .channels
            .place_waiting(&channel)
            .await
            .map_err(|error| format!("gone: {error}"))?;
        match place.status().await {
            Some(status) if status.exit.is_none() => {}
            Some(status) => {
                let _ = self.store.claim_channel_end(channel.id);
                return Err(format!(
                    "gone: its program ended with exit {}",
                    status.exit.unwrap_or(0)
                ));
            }
            None => return Err("its relay cannot be read".to_string()),
        }
        if row.relay_protocol != crate::relay::PROTOCOL {
            let _ = place.append("in", "kill\n").await;
            let _ = self.store.claim_channel_end(channel.id);
            return Err(format!(
                "gone: its relay speaks protocol {}, not {}",
                row.relay_protocol,
                crate::relay::PROTOCOL
            ));
        }
        if row.capabilities.is_none() {
            return Err("its handshake did not finish".to_string());
        }
        let language_id = located.language_id(&row.server);
        let server = Server::of(
            row,
            channel,
            place,
            self.store.clone(),
            located.space.clone(),
            language_id,
        );
        self.live
            .lock()
            .await
            .insert(located.key.clone(), Arc::clone(&server));
        Ok(server)
    }

    async fn start(self: &Arc<Self>, located: &Located) -> Result<Arc<Server>, String> {
        let existing = self.starting.lock().await.get(&located.key).cloned();
        let start = match existing {
            Some(start) => start,
            None => {
                let (done, _) = watch::channel(None);
                let start = Arc::new(Start {
                    cancel: CancellationToken::new(),
                    done,
                });
                self.starting
                    .lock()
                    .await
                    .insert(located.key.clone(), Arc::clone(&start));
                let this = Arc::clone(self);
                let located = located.clone();
                let task = Arc::clone(&start);
                tokio::spawn(async move {
                    this.run_start(&located, &task).await;
                });
                start
            }
        };
        let mut done = start.done.subscribe();
        let answer = loop {
            if let Some(answer) = done.borrow_and_update().clone() {
                break answer;
            }
            if done.changed().await.is_err() {
                break Err("the start ended without an answer".to_string());
            }
        }?;
        let id = answer;
        let row = self
            .store
            .every_language_server()
            .map_err(|error| error.to_string())?
            .into_iter()
            .find(|row| row.id == id)
            .ok_or_else(|| "the server's row is gone".to_string())?;
        self.adopt(located, row).await
    }

    async fn run_start(self: &Arc<Self>, located: &Located, start: &Start) {
        let mut failures = Vec::new();
        let candidates = located
            .candidates()
            .into_iter()
            .cloned()
            .collect::<Vec<_>>();
        for ls in candidates {
            if start.cancel.is_cancelled() {
                failures.push(format!("{}: the start was stopped", ls.name));
                break;
            }
            match self.start_one(located, &ls, &start.cancel).await {
                Ok(id) => {
                    let _ = start.done.send(Some(Ok(id)));
                    self.starting.lock().await.remove(&located.key);
                    return;
                }
                Err(error) => failures.push(format!("{}: {error}", ls.name)),
            }
        }
        let _ = start.done.send(Some(Err(failures.join("; "))));
        self.starting.lock().await.remove(&located.key);
    }

    async fn start_one(
        self: &Arc<Self>,
        located: &Located,
        ls: &Ls,
        cancel: &CancellationToken,
    ) -> Result<i64, String> {
        let Some((program, args)) = ls.command.split_first() else {
            return Err("its command is empty".to_string());
        };
        let env = ls
            .env
            .iter()
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect::<Vec<_>>();
        let mut channel = self
            .channels
            .hold(
                program,
                args,
                located.key.machine.as_deref(),
                Path::new(&located.key.root),
                &env,
                &ls.name,
            )
            .await?;
        let result = async {
            // A peer's start is behind its row: wait for its own answer, not a timer.
            loop {
                if cancel.is_cancelled() {
                    return Err("the start was stopped".to_string());
                }
                let current = self
                    .store
                    .channel_by_id(channel.id)
                    .map_err(|error| error.to_string())?
                    .ok_or_else(|| "its channel row is gone".to_string())?;
                if let Some(error) = &current.start_error {
                    return Err(error.clone());
                }
                if !current.dir.is_empty() {
                    channel = current;
                    break;
                }
                sleep(client::LOOK).await;
            }
            let id = self
                .store
                .put_language_server(
                    channel.id,
                    located.key.machine.as_deref(),
                    &located.key.root,
                    &located.key.language,
                    &ls.name,
                )
                .map_err(|error| error.to_string())?;
            let place = self
                .channels
                .place_waiting(&channel)
                .await
                .map_err(|error| error.to_string())?;
            let handshake = Server::initialize(
                channel.clone(),
                place,
                self.store.clone(),
                located.key.root.clone(),
            );
            let capabilities = tokio::select! {
                _ = cancel.cancelled() => Err("the start was stopped".to_string()),
                answer = handshake => answer,
            }?;
            self.store
                .set_lsp_capabilities(id, &capabilities)
                .map_err(|error| error.to_string())?;
            Ok::<_, String>(id)
        }
        .await;
        match result {
            Ok(id) => Ok(id),
            Err(error) => {
                if let Ok(place) = self.channels.place(&channel).await {
                    let _ = place.append("in", "kill\n").await;
                }
                let _ = self.store.claim_channel_end(channel.id);
                Err(error)
            }
        }
    }

    /// One request: the project says which language, the language says which servers.
    pub(crate) async fn request(
        self: &Arc<Self>,
        space: &Space,
        start: &Path,
        language: Option<&str>,
        method: &str,
        params: Value,
    ) -> Result<Value, String> {
        let located = locate(space, start, language)
            .await
            .map_err(|error| error.to_string())?;
        self.request_at(&located, method, params).await
    }

    async fn request_at(
        self: &Arc<Self>,
        located: &Located,
        method: &str,
        params: Value,
    ) -> Result<Value, String> {
        let server = self.server(located).await?;
        let mut params = params;
        let mut documents = Vec::new();
        for uri in wire::document_uris(&params) {
            let path = client::path_of_uri(&uri)?;
            let canonical = client::document_uri(std::path::Path::new(&path))?;
            wire::replace_uri(&mut params, &uri, &canonical);
            documents.push((canonical, path));
        }
        if method == "textDocument/diagnostic" && documents.len() == 1 {
            return server.diagnostics(&documents[0].0, &documents[0].1).await;
        }
        server.ask(method, params, &documents).await
    }

    /// The project's languages and the servers running for them; starts nothing.
    pub async fn list(&self, space: &Space, start: &Path) -> Result<Value, String> {
        let found = manifests_on(space, start).await;
        let running = self
            .store
            .every_language_server()
            .map_err(|error| error.to_string())?;
        let mut rows = Vec::new();
        for (language, root) in found {
            let root = normalize_root(space, &root);
            let row = running.iter().find(|row| {
                row.machine.as_deref() == space.name()
                    && row.root == root
                    && row.language == language
            });
            let channel = match row {
                Some(row) => self
                    .store
                    .channel_by_id(row.channel)
                    .map_err(|error| error.to_string())?,
                None => None,
            };
            rows.push(serde_json::json!({
                "project": spelled(space, &root),
                "language": language,
                "server": row.map(|row| row.server.clone()),
                "pid": channel.as_ref().map(|channel| channel.pid),
                "since": channel.as_ref().map(|channel| channel.started_at),
                "kept": channel.as_ref().map(|channel| channel.detached).unwrap_or(false),
            }));
        }
        Ok(Value::Array(rows))
    }

    /// Stops one language's server, or the project's. The next request starts it again.
    pub(crate) async fn stop(
        self: &Arc<Self>,
        space: &Space,
        start: &Path,
        language: Option<&str>,
    ) -> Result<Value, String> {
        let located = locate(space, start, language)
            .await
            .map_err(|error| error.to_string())?;
        self.stop_key(&located.key).await?;
        Ok(
            serde_json::json!({"project": located.key.root, "language": located.key.language, "stopped": true}),
        )
    }

    async fn stop_key(&self, key: &Key) -> Result<(), String> {
        if let Some(start) = self.starting.lock().await.remove(key) {
            start.cancel.cancel();
        }
        let running = self.live.lock().await.remove(key);
        let row = match &running {
            Some(server) => self
                .store
                .language_server_of_channel(server.channel.id)
                .map_err(|error| error.to_string())?,
            None => self
                .store
                .language_server(key.machine.as_deref(), &key.root, &key.language)
                .map_err(|error| error.to_string())?,
        };
        let Some(row) = row else {
            return Ok(());
        };
        let channel = match &running {
            Some(server) => server.channel.clone(),
            None => self
                .store
                .channel_by_id(row.channel)
                .map_err(|error| error.to_string())?
                .ok_or_else(|| "its channel row is gone".to_string())?,
        };
        let place = match &running {
            Some(server) => (*server.place).clone(),
            None => self
                .channels
                .place_waiting(&channel)
                .await
                .map_err(|error| error.to_string())?,
        };
        if row.capabilities.is_some() {
            Server::for_stop(row, channel.clone(), place.clone(), self.store.clone())
                .stop()
                .await?;
        } else {
            place.append("in", "kill\n").await?;
        }
        // The program's end is the row's end: give the relay one look, then claim it.
        for _ in 0..40 {
            if place
                .status()
                .await
                .and_then(|status| status.exit)
                .is_some()
            {
                break;
            }
            sleep(client::LOOK).await;
        }
        let _ = self.store.claim_channel_end(channel.id);
        Ok(())
    }
}
