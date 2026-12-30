//! `gongga-server`: the harness backend, as a library.
//!
//! See `docs/notes/server-lib.md`.

mod agent;
mod agents;
mod aliases;
mod anthropic;
mod archive;
pub(crate) use ::relay::base64;
mod blobs;
mod body;
mod bus;
mod chat;
mod checkpoint_cmd;
mod clock;
mod commands;
mod config;
mod content_commands;
mod diff;
mod disk;
pub mod evolve;
mod explore;
mod extensions;
mod fork;
mod goal;
mod inbox;
mod instance;
mod json_schema;
mod live_compact;
mod llm;
mod memory;
mod meta;
mod migrate;
mod monitor;
mod multimodal;
mod net;
mod net_http;
mod prefix_cache;
mod probe;
mod process;
mod prompts;
mod providers;
mod quota;
pub use ::relay::relay;
mod declared_subscriptions;
pub mod remote;
pub mod remotes;
mod retired_python;
mod schedule;
mod script;
mod session;
mod session_config;
mod shell_command;
mod ship;
mod signal;
mod skill_commands;
mod space;
mod state;
mod store;
mod subscriptions;
pub mod supervise;
mod tool_cmd;
mod tools;
mod transcript;
mod transport;
mod uv;
mod wire;
mod worktree;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use std::io::IsTerminal;
use tokio_util::sync::CancellationToken;

use tracing_subscriber::EnvFilter;

use crate::agent::Agent;
use crate::bus::EventBus;
use crate::commands::Dispatch;
use crate::config::Config;
use crate::llm::LlmClient;
use crate::session::SessionManager;
use crate::tools::ToolRegistry;
use crate::tools::detached::DetachedRegistry;

/// What starting a server may be told, and nothing it has to be.
pub struct Args {
    /// Path to config.toml. Defaults to `$GONGGA_HOME/config.toml`.
    pub config: Option<PathBuf>,
    /// UDP address to listen on. Overrides `[server] bind`.
    pub bind: Option<String>,
    /// Model name. Overrides `[provider] model`.
    pub model: Option<String>,
    /// Path to bash. Overrides `GONGGA_BASH` and the detected shell.
    pub bash: Option<PathBuf>,
    /// Home for the database, config, logs, jobs and lock; beats `[server] home`.
    pub home: Option<PathBuf>,
    /// Log filter, e.g. `gongga_server=debug`.
    pub log: String,
    /// How each log line is written: text for a reader, json for a tool.
    pub log_format: LogFormat,
    /// The process that started this server, when its death should stop it.
    pub parent: Option<u32>,
    /// The window's wire protocol; a mismatch cannot read this server.
    pub parent_protocol: Option<u32>,
    /// Stop whatever holds `--bind` and listen anyway. Without it a taken port
    /// is an error: see `net::bind_address`.
    pub force: bool,
    /// Read the config the way a start would and exit, claiming nothing.
    ///
    /// # Invariant
    ///
    /// The check answers one question -- can this binary read this home's
    /// config -- and stops before the home lock, the database, the port or the
    /// ship install, so running it against a live home touches nothing.
    pub check_config: bool,
    /// Validate a disposable home through migration and database open, then exit.
    ///
    /// # Invariant
    ///
    /// A dry run may write migrations and content updates to its home, so callers
    /// must supply a disposable copy. It never locks, binds, installs or resumes.
    pub dry_run: bool,
    /// The handoff phase baton a waiter passes to its successor server.
    ///
    /// # Invariant
    ///
    /// Consumed from `GONGGA_EVOLVE_PHASE` before children are spawned; the
    /// successor records `settled` and notices the session once it is serving.
    pub evolve_phase: Option<PathBuf>,
}

/// The same as an empty command line: every value comes from the home's config.
impl Default for Args {
    fn default() -> Self {
        Self {
            config: None,
            bind: None,
            model: None,
            bash: None,
            home: None,
            log: "info".to_string(),
            log_format: LogFormat::Text,
            parent: None,
            parent_protocol: None,
            force: false,
            check_config: false,
            dry_run: false,
            evolve_phase: None,
        }
    }
}

/// The shape of one log line.
///
/// # Invariant
///
/// `json` exists because a benchmark wants a step, a latency, a retry or a
/// turn's outcome, and the text log carries them only as prose with colour
/// escapes. See `docs/notes/server-lib.md`.
#[derive(Debug, Clone, Copy, Default, clap::ValueEnum)]
pub enum LogFormat {
    #[default]
    Text,
    Json,
}

/// The config as this invocation asked for it: the file, then the flags over it.
///
/// # Invariant
///
/// Read once, from the file the content itself keeps: a home has no config of its own
/// any more, so there is no second read to wait for.
fn config_from(args: &Args) -> anyhow::Result<Config> {
    Config::load_with_home(args.config.as_deref(), args.home.as_deref())
}

fn migrate_home(home: &Path, db: &Path) -> anyhow::Result<migrate::Report> {
    match migrate::bring_forward(home, db) {
        Ok(report) => Ok(report),
        Err(error) => {
            tracing::warn!(%error, "migration failed; refreshing content before retry");
            ship::update(home, None)?;
            migrate::bring_forward(home, db)
        }
    }
}

pub fn main(args: Args) -> anyhow::Result<()> {
    adopt_home(&args);
    // The handoff baton is this process's alone: children must not inherit it.
    if args.evolve_phase.is_some() {
        // SAFETY: no thread exists yet.
        unsafe {
            std::env::remove_var("GONGGA_EVOLVE_PHASE");
        }
    }
    // Built here, not by `#[tokio::main]`, so the drop runs after `run` closed
    // every shell. See `docs/notes/server-lib.md`.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let result = runtime.block_on(run(args));
    tracing::info!("main: dropping runtime");
    // Joined, not abandoned: the two start-of-run jobs are not on this runtime.
    drop(runtime);
    tracing::info!("main: runtime dropped");
    result
}

/// Makes the home this start resolved the one everything it starts inherits.
///
/// # Invariant
///
/// `--home` beats an inherited `GONGGA_HOME` here, and must beat it for the children
/// too: a relay, a peer's runner and a skill each resolve their own home from
/// `GONGGA_HOME`, so a stale value there puts their files in somebody else's home.
/// Run before the runtime exists, which is the only moment no thread can read it.
fn adopt_home(args: &Args) {
    let Some(named) = args.home.as_ref() else {
        return;
    };
    let home = crate::config::expand(named.clone());
    // SAFETY: this process has one thread until the runtime is built below.
    unsafe {
        std::env::set_var("GONGGA_HOME", &home);
    }
}

/// Where a start's seconds go, one line each.
///
/// # Invariant
///
/// Debug only: a start is read for its steps when a start is questioned, and
/// a step that waits on the world outside the home is a window that cannot open.
struct Clock(std::time::Instant);

impl Clock {
    fn new() -> Self {
        Self(std::time::Instant::now())
    }

    /// Says what the step that just ended cost, and starts the next one.
    fn step(&mut self, step: &str) {
        tracing::debug!(step, ms = self.0.elapsed().as_millis() as u64, "start step");
        self.0 = std::time::Instant::now();
    }
}

pub async fn run(args: Args) -> anyhow::Result<()> {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(&args.log));
    match args.log_format {
        LogFormat::Json => tracing_subscriber::fmt()
            .json()
            .with_env_filter(filter)
            .init(),
        // Colour only for a terminal: written to a file, the escapes landed
        // inside the tokens.
        LogFormat::Text => tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_ansi(std::io::stdout().is_terminal())
            .init(),
    }

    // Flags win; SAFETY: no thread yet, so nothing observes these writes.
    unsafe {
        if let Some(bind) = &args.bind {
            std::env::set_var("GONGGA_BIND", bind);
        }
        if let Some(model) = &args.model {
            std::env::set_var("GONGGA_MODEL", model);
        }
        if let Some(bash) = &args.bash {
            std::env::set_var("GONGGA_BASH", bash);
        }
    }

    // Before anything is spawned: what the supervisor said about this process
    // must not travel into what it starts.
    supervise::remember();
    let mut clock = Clock::new();
    // The content comes first, and the home is expanded before it is read.
    let home = args.home.clone().unwrap_or_else(crate::config::home_dir);
    let home = crate::config::expand(home);
    let content = if args.check_config {
        ship::inspect(&home)?
    } else {
        match ship::validate(&home) {
            Ok(paths) => paths,
            Err(why) => {
                tracing::info!(error = %why, "ship validate failed; awaiting ship update");
                let updated = ship::update(&home, None);
                clock.step("ship update");
                updated?;
                ship::validate(&home)?
            }
        }
    };
    clock.step("ship validate");
    // Local uv is found or fetched before the config is read.
    if !args.check_config
        && !args.dry_run
        && let Err(why) = crate::uv::warm(&home).await
    {
        tracing::warn!(error = %why, "could not find or fetch uv for this machine");
    }
    clock.step("uv");
    let cfg = config_from(&args)?;
    clock.step("config");
    // An unreadable roster refuses the start; see `docs/notes/server-lib.md`.
    if let Some(problem) = providers::roster().problem() {
        anyhow::bail!("the provider roster does not parse: {problem}");
    }
    if args.check_config {
        // A handover's question: answered before the home is claimed, so asking
        // a live home costs it nothing.
        println!("config ok: {}", cfg.config_path.display());
        return Ok(());
    }
    if args.dry_run {
        let migrated = migrate_home(&home, &cfg.db_path)?;
        let config = crate::config::Current::load(Some(&cfg.config_path), args.home.as_deref())?;
        let cfg = config.anchor();
        let missing = prompts::install(&cfg.config_path);
        if !missing.is_empty() {
            let content_id = match content.commit.is_empty() {
                true => "the validated working tree".to_string(),
                false => format!("commit {}", content.commit),
            };
            anyhow::bail!(
                "{} says nothing about {missing:?}, and the validated ship content ({content_id}) \
                 cannot answer either; the server would send an empty prompt",
                cfg.config_path.display()
            );
        }
        let _store = store::Store::open(&cfg.db_path)?;
        drop(LlmClient::new(&cfg.model)?);
        println!(
            "dry run ok: {} (version {}, {} migration step(s))",
            cfg.home.display(),
            migrate::VERSION,
            migrated.steps.len()
        );
        return Ok(());
    }
    // Claim the home before opening the database: one server per home.
    let _instance = home_lock::HomeLock::acquire(&cfg.home, "server.lock", "gongga server")?;
    instance::record_dir(&cfg.home);
    clock.step("home lock");
    // The lock makes the home ours; install the pair while the store,
    // catalog and transcript repair are prepared.
    let pair = {
        let home = cfg.home.clone();
        tokio::task::spawn_blocking(move || shell_command::install_pair(&home))
    };
    let migrated = migrate_home(&cfg.home, &cfg.db_path)?;
    if !migrated.steps.is_empty() {
        tracing::info!(
            from = migrated.from,
            to = migrate::VERSION,
            steps = ?migrated.steps,
            "home migrated"
        );
    }
    clock.step("migrate");
    // Filesystem edits reach requests only through the explicit refresh door.
    let config = crate::config::Current::load(Some(&cfg.config_path), args.home.as_deref())?;
    let cfg = config.anchor();
    // Before any request is built: templates from this config, over the validated content.
    let missing = prompts::install(&cfg.config_path);
    if !missing.is_empty() {
        let content_id = if content.commit.is_empty() {
            "the validated working tree".to_string()
        } else {
            format!("commit {}", content.commit)
        };
        anyhow::bail!(
            "{} says nothing about {missing:?}, and the validated ship content ({content_id}) \\\n             cannot answer either; the server would send an empty prompt",
            cfg.config_path.display(),
        );
    }
    let overridden = prompts::shared().overridden();
    tracing::info!(
        file = %cfg.config_path.display(),
        overridden = ?overridden,
        "prompt templates: the shipped defaults, plus what this home overrode"
    );
    clock.step("prompts");

    let store = store::Store::open(&cfg.db_path)?;
    clock.step("store");
    // Read after every tool call, before a full disk takes the room to report it.
    disk::install(cfg.home.clone());
    if cfg.disk_low == 0 {
        tracing::info!("no disk threshold: this home never reads the room left");
    } else {
        tracing::info!(
            threshold = cfg.disk_low,
            "the room left is read after every tool call, and reported below this"
        );
    }
    // A home with no usable model refuses here, not on a first turn; sessions
    // build their own client.
    drop(LlmClient::new(&cfg.model)?);
    // Shells need shims before they start. The pair is already installing;
    // channels resolve their relay on first use.
    let command = shell_command::command(&cfg.home);
    clock.step("shell command");
    if command.is_none() {
        tracing::warn!(home = %cfg.home.display(), "no bin/ in this home: a shell cannot find gongga-cli");
    }
    let http_listener = tokio::net::TcpListener::bind(cfg.http_bind).await?;
    let http_addr = http_listener.local_addr()?;
    instance::record_http(&cfg.home, http_addr);
    clock.step("HTTP bind");

    let mut base_env = vec![
        ("GONGGA_SERVER".to_string(), cfg.bind.to_string()),
        ("GONGGA_HTTP".to_string(), http_addr.to_string()),
        ("GONGGA_HOME".to_string(), cfg.home.display().to_string()),
    ];
    // Named and absolute, so a script does not resolve it through a `PATH` a
    // shell may have rewritten.
    if let Some(command) = &command {
        base_env.push((
            "GONGGA_CLI".to_string(),
            command.to_string_lossy().into_owned(),
        ));
    }
    // A script's interpreter reads a native `PATH`; a shell reads a POSIX one.
    // Both begin with the same directory.
    let mut script_env = base_env.clone();
    script_env.push((
        "PATH".to_string(),
        shell_command::native_path(&cfg.home)
            .to_string_lossy()
            .into_owned(),
    ));
    let mut shell_env = base_env;
    shell_env.push(("PATH".to_string(), shell_command::path(&cfg.home)));
    let detached = DetachedRegistry::new(
        store.clone(),
        crate::config::detect_git_bash(),
        cfg.home.join("detached"),
        shell_env.clone(),
    );
    let remotes = crate::remotes::Catalog::load(cfg.endpoint.answer_timeout);
    let sessions = SessionManager::new(
        store.clone(),
        config.clone(),
        detached.clone(),
        shell_env,
        script_env.clone(),
        remotes.clone(),
    );
    let bus = EventBus::new(4096);

    // The Python surface a session imports, read in the checkout.
    let skill_lib = Some(ship::python(&cfg.home));

    // A provider's own picture is kept beside the home, not in the transcript.
    blobs::install(&cfg.home.join("blobs"));
    // Capped output has to go somewhere the model can read it back.
    let output_dir = cfg.home.join("outputs");
    if let Err(e) = std::fs::create_dir_all(&output_dir) {
        tracing::warn!(error = %e, "cannot create {output_dir:?}; capped output will be dropped");
    }

    // The commands the content declares, and one table of what each function takes.
    let arguments: crate::tools::Declared = Default::default();
    let declared = content_commands::ContentCommands::new(cfg.home.clone(), arguments.clone());

    // Scripts register commands; the directory is data, so nothing here knows one.
    let scripts = script::Scripts::new(
        cfg.scripts.dir.clone(),
        cfg.scripts.interpreter(),
        cfg.scripts.args.clone(),
        script_env,
    );
    if let Err(e) = std::fs::create_dir_all(&cfg.scripts.dir) {
        tracing::warn!(dir = %cfg.scripts.dir.display(), error = %e, "cannot create the scripts directory");
    }
    tracing::info!(scripts = %scripts.describe(), "script commands");
    for problem in scripts.problems().await {
        tracing::warn!(problem = %problem, "a script could not be read");
    }
    clock.step("scripts");

    // The channels `exec` speaks to: a table of programs, not processes.
    let channels = Arc::new(crate::tools::channel::Channels::for_home(
        config.clone(),
        store.clone(),
        remotes,
        {
            let store = store.clone();
            let capped_at = cfg.tools.max_output_chars;
            let spill_dir = output_dir.clone();
            Arc::new(move |end: crate::tools::channel::ChannelEnd| {
                let store = store.clone();
                let spill_dir = spill_dir.clone();
                Box::pin(async move {
                    // A deleted session owes nothing, and its rows would be stranded.
                    if matches!(store.get_session(&end.session), Ok(None)) {
                        return;
                    }
                    // The notice is the call's own answer, late: the same `Result` a
                    // `exec` returns, built by the same one builder.
                    let outcome = crate::tools::channel::Outcome {
                        id: end.id.clone(),
                        output: end.output.clone(),
                        time: end.time,
                        // A notice is owed to no call's wait: that call is over, so the row
                        // states zero rather than repeating `time`.
                        waited: std::time::Duration::ZERO,
                        matched: end.matched,
                        exit: end.exit,
                    };
                    let peer = matches!(store.get_session(&end.session), Ok(Some(row)) if row.remote.is_some());
                    let place = crate::tools::spill::Place {
                        dir: &spill_dir,
                        peer,
                    };
                    let result = outcome.result(capped_at, &place);
                    // The provider text stays byte-for-byte the ordinary Result envelope.
                    let message = result.to_string();
                    // UI metadata preserves the original tool-result rendering path.
                    static CHANNEL_NOTICE: std::sync::atomic::AtomicU64 =
                        std::sync::atomic::AtomicU64::new(0);
                    let notice = CHANNEL_NOTICE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let render_id =
                        format!("channel:{}:{}-{notice}", end.id, crate::store::now_millis());
                    let render = crate::tools::projected_result(&result).map(|text| {
                        crate::store::ToolResultRender {
                            call_id: render_id,
                            tool: "exec".to_string(),
                            stream: protocol::ToolStream::Stdout,
                            text,
                            head: crate::agent::result_head(
                                end.exit.map_or(true, |code| code == 0),
                                end.time.as_millis().try_into().unwrap_or(0),
                            ),
                        }
                    });
                    // Invariant: late channel results use the ordinary message branch.
                    if let Err(e) =
                        crate::commands::deliver_injected(&end.session, message, end.waited, render)
                            .await
                    {
                        tracing::warn!(
                            session = %end.session, channel = %end.id,
                            error = %e, "could not notice a finished channel"
                        );
                    }
                })
            })
        },
    ));

    // The directories no row names, swept behind the start: minutes of unlinking.
    {
        let channels = channels.clone();
        tokio::task::spawn_blocking(move || {
            let removed = channels.sweep();
            if removed > 0 {
                tracing::info!(removed, "channel directories no row names were removed");
            }
        });
    }

    let tools = ToolRegistry::configured(&cfg, skill_lib.clone(), arguments.clone());
    let build_tools = {
        let lib = skill_lib.clone();
        Box::new(move |cfg: &config::Config| {
            ToolRegistry::configured(cfg, lib.clone(), arguments.clone())
        })
    };
    // The one stop signal: the dispatch ends it, and a quota read listens to it too.
    let shutdown = CancellationToken::new();
    let agent = Arc::new(Agent {
        store: store.clone(),
        sessions: sessions.clone(),
        providers: providers::Handle,
        clients: std::sync::Mutex::new(std::collections::HashMap::new()),
        channels: channels.clone(),
        tools: std::sync::RwLock::new(tools),
        build_tools,
        bus: bus.clone(),
        published: Arc::new(std::sync::Mutex::new(Vec::new())),
        config: config.clone(),
        home: cfg.home.clone(),
        output_dir: output_dir.clone(),
        raw_sse: Arc::new(AtomicBool::new(crate::llm::raw_sse_enabled())),
        shutdown: shutdown.clone(),
    });
    clock.step("tools");

    // Read from the database, so a restart resumes what was asked for; the
    // actions it runs take the agent's tools.
    let subscriptions = crate::subscriptions::Subscriptions::load(store.clone(), bus.clone());
    clock.step("subscriptions");

    // The jobs a previous run left; their waits start once the layer below exists.
    let schedules = crate::schedule::Schedules::new(agent.clone());

    let dispatch = Arc::new(Dispatch {
        agent,
        sessions: sessions.clone(),
        store: store.clone(),
        bus: bus.clone(),
        subscriptions: subscriptions.clone(),
        schedules: schedules.clone(),
        scripts: scripts.clone(),
        declared,
        providers: providers::Handle,
        shutting_down: Arc::new(AtomicBool::new(false)),
        shutdown,
        watching: Arc::new(crate::net::Watching::default()),
    });
    providers::on_scripted_models({
        let wake = dispatch.clone();
        let handle = tokio::runtime::Handle::current();
        move || {
            let wake = wake.clone();
            handle.spawn(async move { commands::republish_providers(&wake).await });
        }
    });
    clock.step("dispatch");

    // The command layer a tool reaches. Weak: the dispatch owns the agent.
    struct Layer(std::sync::Weak<Dispatch>);
    impl crate::commands::CmdLayer for Layer {
        fn run<'a>(
            &'a self,
            session: &'a str,
            cmd: protocol::Cmd,
            call_id: Option<&'a str>,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = crate::commands::Outcome> + Send + 'a>,
        > {
            Box::pin(async move {
                let Some(dispatch) = self.0.upgrade() else {
                    return crate::commands::Outcome::err("the server is stopping");
                };
                // The caller rides in the origin, never in the arguments.
                let origin = crate::commands::Origin::Tool {
                    session: session.to_string(),
                    call_id: call_id.map(str::to_string),
                };
                crate::commands::dispatch(&dispatch, &cmd, &origin).await
            })
        }

        fn deliver_injected<'a>(
            &'a self,
            session: &'a str,
            message: String,
            continue_turn: bool,
            render: Option<crate::store::ToolResultRender>,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send + 'a>>
        {
            Box::pin(async move {
                let Some(dispatch) = self.0.upgrade() else {
                    return Err("the server is stopping".to_string());
                };
                crate::commands::deliver_injected_with_render(
                    &dispatch,
                    session,
                    message,
                    continue_turn,
                    render,
                )
                .await
            })
        }
    }
    if !crate::commands::install_layer(std::sync::Arc::new(Layer(Arc::downgrade(&dispatch)))) {
        tracing::warn!("a command layer was already installed; a tool runs the first one");
    }

    // Read before any turn, so a forwarding row renders from its function, greeted or not.
    dispatch.catalog().await;
    clock.step("declared");

    // Before any turn: only a step the previous process left incomplete is repaired.
    let repaired = commands::repair_incomplete_steps(&dispatch);
    if repaired > 0 {
        tracing::info!(repaired, "incomplete step repaired before serving");
    }
    clock.step("repair");
    // What a greeting hands every client: the picture a change is diffed against.
    commands::prime_sessions(&dispatch);
    clock.step("prime");
    // SPEC's Dreaming: orphans go before anything resumes; owed dreams are left to it.
    let swept = commands::sweep_orphan_dreams(&dispatch).await;
    if swept > 0 {
        tracing::info!(swept, "orphan dreams discarded before serving");
    }
    clock.step("orphan dreams");
    // Join the overlapped install before channel adoption or a resumed
    // turn can resolve its relay.
    let installed = pair
        .await
        .map_err(|error| anyhow::anyhow!("installing the server/relay pair failed: {error}"))?;
    clock.step("pair install");
    if installed.is_none() {
        tracing::warn!(home = %cfg.home.display(), "the server/relay pair could not be installed in this home");
    }
    // SPEC: this start adopts the channels the last one kept; a remote adoption asks a
    // peer over ssh.
    {
        let channels = Arc::clone(&channels);
        tokio::spawn(async move {
            let adopted_channels = channels.adopt().await;
            if adopted_channels > 0 {
                tracing::info!(
                    adopted_channels,
                    "channels the last run kept, reported gone"
                );
            }
            // And the relays it left running: `cancel(keep_alive)` marked them, so this
            // start takes them over.
            let kept = channels.adopt_kept().await;
            if kept > 0 {
                tracing::info!(kept, "channels the last run kept were taken over");
            }
        });
    }
    // Whatever was in flight when the server last stopped is owed work.
    let resumed = commands::resume_pending(&dispatch).await;
    clock.step("resume");
    if resumed > 0 {
        tracing::info!(resumed, "resuming turns left pending by the last run");
    }
    // SPEC's Goal: a running goal a stop left idle is owed its next turn.
    let goals_resumed = commands::resume_goals(&dispatch).await;
    if goals_resumed > 0 {
        tracing::info!(goals_resumed, "continuing goals a stop left running");
    }
    // No heartbeat is armed at boot: a turn's end arms one.

    // Re-arm declared watches at boot, so a watch matches the config even if the
    // skill's template changed.
    if let Ok(rows) = dispatch.store.list_sessions() {
        for row in rows {
            declared_subscriptions::reconcile(&dispatch, &row.name).await;
        }
    }

    // Failures the last run left behind, before a client can ask.
    monitor::sweep(&dispatch, &cfg.home).await;
    clock.step("sweep");
    // Whatever the last run detached is still out there; adopt its pids now.
    let adoption_started = std::time::Instant::now();
    let adopted = detached.adopt().await;
    clock.step("detached");
    // Adoption finishes before the port binds, so the duration is always logged.
    tracing::info!(
        adopted,
        elapsed_ms = adoption_started.elapsed().as_millis() as u64,
        "detached jobs adopted from the previous run"
    );

    // SPEC's `set_schedule`: an overdue job fires at once, so this waits for the layer.
    let armed_schedules = schedules.arm_all();
    if armed_schedules > 0 {
        tracing::info!(armed_schedules, "schedules re-armed from the previous run");
    }

    let detached_watch = detached.watch(dispatch.shutdown.clone());
    // A channel's end is news while this server is up; the token ends the watching.
    let _channels_watch = channels.watch(dispatch.shutdown.clone());

    // Alive until the drain ends. See `docs/notes/server-subscriptions.md`.
    let watching = subscriptions.clone();
    let stop_watching = CancellationToken::new();
    let matcher = tokio::spawn({
        let stop_watching = stop_watching.clone();
        async move { watching.watch(stop_watching).await }
    });

    // Undelivered messages get a turn, and unseen failures get handed over.
    let wake = dispatch.clone();
    let watch_home = cfg.home.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(2));
        loop {
            tick.tick().await;
            let started = commands::nudge_inboxes(&wake);
            if started > 0 {
                tracing::info!(started, "woke sessions holding an undelivered message");
            }
            monitor::sweep(&wake, &watch_home).await;
        }
    });

    // SPEC's session archive: inactive sessions move out of the live database.
    let archiving = dispatch.clone();
    tokio::spawn(async move {
        loop {
            let swept = archive::sweep(&archiving).await;
            if swept.archived > 0 {
                tracing::info!(archived = swept.archived, "inactive sessions archived");
            }
            tokio::time::sleep(swept.pause).await;
        }
    });

    tracing::info!(tools = ?dispatch.agent.tools().names().join(", "), "tool registry ready");
    // Which roster was read, and whether it was readable at all: "no --model
    // worked" is nearly always this line.
    tracing::info!(
        rosters = ?providers::roster().paths(),
        providers = providers::roster().providers().len(),
        problem = providers::roster().problem(),
        "provider roster imported"
    );
    tracing::info!(
        key = %cfg.home.join("server.key").display(),
        "clients must present the key from this file (or pass --key)"
    );
    tracing::info!(
        home = %cfg.home.display(),
        // Who restarts this process when it dies. See `server-supervise.md`.
        supervisor = crate::supervise::supervisor(),
        db = %cfg.db_path.display(),
        provider = ?cfg.model.provider,
        model = %cfg.model.model_name,
        base_url = %cfg.model.base_url,
        context = ?cfg.model.context,
        bash = ?crate::config::detect_git_bash(),
        proxy = ?std::env::var("HTTPS_PROXY")
            .or_else(|_| std::env::var("https_proxy"))
            .or_else(|_| std::env::var("HTTP_PROXY"))
            .or_else(|_| std::env::var("http_proxy"))
            .ok(),
        "gongga server starting"
    );

    // Before the shutdown path: a server that never listened must not wait on
    // tasks it never started.
    let socket = std::sync::Arc::new(net::bind_address(cfg.bind, args.force).await?);
    if let Some(phase) = args.evolve_phase.clone() {
        let settled = dispatch.clone();
        tokio::spawn(async move {
            crate::evolve::notice_settled(&settled, &phase).await;
        });
    }

    // Behind the port: the community clone, the fetch's answer, provider scripts.
    // None of them is on a budget.
    agents::start(dispatch.clone(), tokio::runtime::Handle::current());
    {
        let home = cfg.home.clone();
        let ship_url = cfg.ship_url.clone();
        let wake = dispatch.clone();
        let handle = tokio::runtime::Handle::current();
        // A fetch waits on a network; the harness then refreshes what it wrote.
        std::thread::spawn(move || match ship::update(&home, ship_url.as_deref()) {
            Ok(_) => {
                tracing::debug!("content: this home holds what the repository has");
                handle.spawn(async move {
                    if let Err(e) = commands::refresh_config(&wake).await {
                        tracing::warn!(error = %e, "cannot refresh the settled config");
                    }
                });
            }
            Err(e) => tracing::warn!(error = %e, "cannot update the shipped content"),
        });
    }

    // A signal, or a dead window: a stop request, on the path `cancel` takes.
    let signalled = dispatch.clone();
    signal::watch(args.parent, args.parent_protocol, move || async move {
        commands::stop(&signalled).await
    });

    let http = {
        let cfg = cfg.clone();
        let dispatch = dispatch.clone();
        let bus = bus.clone();
        tokio::spawn(async move {
            let result = net_http::serve_http(cfg, http_listener, dispatch.clone(), bus).await;
            if result.is_err() {
                dispatch.shutdown.cancel();
            }
            result
        })
    };
    let stop = dispatch.clone();
    let served = async move {
        let joined = tokio::try_join!(
            async move {
                http.await
                    .map_err(|e| anyhow::anyhow!("HTTP server task failed: {e}"))?
            },
            net::serve(cfg, socket, dispatch, bus),
        );
        if joined.is_err() {
            stop.shutdown.cancel();
        }
        joined.map(|_| ())
    }
    .await;
    // Nothing new may fire once the socket stopped; turns were interrupted already.
    stop_watching.cancel();
    let _ = matcher.await;
    // Nothing notices a job's end after this: a stopping server did not see it finish.
    let _ = detached_watch.await;
    // Every exit from `serve` lands here, so nothing it started outlives the
    // stop decision. See `docs/notes/server-main.md`.
    sessions.closing();
    let stopped = scripts.stop_all().await;
    if stopped > 0 {
        tracing::info!(stopped, "stopped scripts still running at the stop");
    }
    served
}
