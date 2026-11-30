//! Shared app updater: one check/install across windows; no I/O on the UI thread.
use crate::{
    runtime::{Database, locked},
    theme::*,
};
use gpui::{App, Context, Entity, EventEmitter, Global, Role, div, prelude::*, px};
use monocode_core::app_update::{self, Config, Installation, Installed, Update};
use std::{
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};

const FEED_POLL_INTERVAL: Duration = Duration::from_secs(4 * 60 * 60);
const LOCAL_GIT_POLL_INTERVAL: Duration = Duration::from_secs(30 * 60);

#[derive(Clone)]
pub(crate) struct Shared(pub Entity<Updater>, Arc<Mutex<InstallGate>>);
impl Global for Shared {}
#[derive(Default)]
struct InstallGate {
    installing: bool,
    quitting: bool,
}

/// A normal quit can cancel a download, but must not interrupt a file swap or
/// a privileged package install. Keep this gate outside the entity borrow so
/// successful installation can call the regular quit path from its callback.
pub(crate) fn defer_quit(cx: &App) -> bool {
    let Some(shared) = cx.try_global::<Shared>() else {
        return false;
    };
    let mut gate = shared.1.lock().unwrap_or_else(|e| e.into_inner());
    gate.quitting = true;
    gate.installing
}
pub(crate) enum Event {
    Changed,
    Error(String),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Disabled,
    Idle,
    Checking,
    Current,
    Available,
    Downloading,
    Installing,
}
enum Progress {
    Download(u64, Option<u64>),
    Stage(&'static str),
    Installing,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct LocalGitConfig {
    repo_root: PathBuf,
    remote: String,
    branch: String,
    built_sha: String,
    built_short_sha: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct LocalGitUpdate {
    target_sha: String,
    target_short_sha: String,
    commits_ahead: usize,
    summary: String,
    from_remote: bool,
}

impl LocalGitUpdate {
    fn row_label(&self) -> String {
        match (self.commits_ahead, self.from_remote) {
            (1, true) => format!("1 new commit ({})", self.target_short_sha),
            (n, true) if n > 1 => format!("{n} new commits ({})", self.target_short_sha),
            (1, false) => format!("1 local commit ({})", self.target_short_sha),
            (n, false) if n > 1 => format!("{n} local commits ({})", self.target_short_sha),
            _ => format!("Update to {}", self.target_short_sha),
        }
    }

    fn status_line(&self, config: &LocalGitConfig) -> String {
        let head = match (self.commits_ahead, self.from_remote) {
            (1, true) => format!("1 new commit on {}/{}", config.remote, config.branch),
            (n, true) if n > 1 => {
                format!("{n} new commits on {}/{}", config.remote, config.branch)
            }
            (1, false) => "1 local commit ready to install".into(),
            (n, false) if n > 1 => format!("{n} local commits ready to install"),
            (_, true) => format!(
                "New commit {} on {}/{}",
                self.target_short_sha, config.remote, config.branch
            ),
            (_, false) => format!("Local commit {} ready to install", self.target_short_sha),
        };
        if self.summary.is_empty() {
            head
        } else {
            format!("{head} · {}", self.summary)
        }
    }
}

#[derive(Clone)]
enum Backend {
    Feed(Config),
    LocalGit(LocalGitConfig),
    Disabled,
}

#[derive(Clone)]
enum Pending {
    Feed(Update),
    LocalGit(LocalGitUpdate),
}

pub(crate) fn version() -> &'static str {
    option_env!("MONOCODE_NATIVE_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"))
}
pub(crate) fn git_short_sha() -> Option<&'static str> {
    option_env!("MONOCODE_NATIVE_GIT_SHORT_SHA").filter(|v| !v.is_empty())
}
pub(crate) fn display_version() -> String {
    match git_short_sha() {
        Some(sha) => format!("{} ({sha})", version()),
        None => version().to_owned(),
    }
}
pub(crate) fn shared(store: Database, cx: &mut App) -> Entity<Updater> {
    if let Some(shared) = cx.try_global::<Shared>() {
        return shared.0.clone();
    }
    let entity = cx.new(|cx| Updater::new(store, cx));
    let gate = entity.read(cx).gate.clone();
    cx.set_global(Shared(entity.clone(), gate));
    entity
}

fn detect_local_git_config() -> Option<LocalGitConfig> {
    if cfg!(test) {
        return None;
    }
    let repo_root = option_env!("MONOCODE_NATIVE_REPO_ROOT")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)?;
    let built_sha = option_env!("MONOCODE_NATIVE_GIT_SHA")
        .filter(|v| !v.is_empty())?
        .to_owned();
    if !repo_root.join(".git").exists() {
        return None;
    }
    let built_short_sha = git_short_sha()
        .map(str::to_owned)
        .unwrap_or_else(|| built_sha.chars().take(8).collect());
    let remote = option_env!("MONOCODE_NATIVE_GIT_REMOTE")
        .filter(|v| !v.is_empty())
        .unwrap_or("origin")
        .to_owned();
    let branch = option_env!("MONOCODE_NATIVE_GIT_BRANCH")
        .filter(|v| !v.is_empty())
        .unwrap_or("main")
        .to_owned();
    Some(LocalGitConfig {
        repo_root,
        remote,
        branch,
        built_sha,
        built_short_sha,
    })
}

fn augmented_path() -> String {
    let current = std::env::var("PATH").unwrap_or_default();
    let home = std::env::var("HOME").unwrap_or_default();
    let mut parts: Vec<String> = current
        .split(':')
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    for extra in [
        if home.is_empty() {
            String::new()
        } else {
            format!("{home}/.cargo/bin")
        },
        "/opt/homebrew/bin".to_owned(),
        "/usr/local/bin".to_owned(),
    ] {
        if !extra.is_empty() && !parts.iter().any(|p| p == &extra) {
            parts.push(extra);
        }
    }
    parts.join(":")
}

fn git_command(repo_root: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(repo_root)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("PATH", augmented_path());
    cmd
}

fn git_stdout(repo_root: &Path, args: &[&str]) -> Result<String, String> {
    let output = git_command(repo_root)
        .args(args)
        .output()
        .map_err(|e| format!("Failed to run git: {e}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    } else {
        let err = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        Err(if err.is_empty() {
            format!("git {} failed", args.join(" "))
        } else {
            err
        })
    }
}

fn rev_list_count(repo_root: &Path, from: &str, to: &str) -> Option<usize> {
    let range = format!("{from}..{to}");
    git_stdout(repo_root, &["rev-list", "--count", &range])
        .ok()?
        .parse()
        .ok()
}

fn check_local_git(config: &LocalGitConfig) -> Result<Option<LocalGitUpdate>, String> {
    let fetch_error = git_stdout(
        &config.repo_root,
        &["fetch", "--quiet", &config.remote, &config.branch],
    )
    .err();

    let remote_ref = format!("{}/{}", config.remote, config.branch);
    if let Ok(remote_sha) = git_stdout(&config.repo_root, &["rev-parse", "--verify", &remote_ref])
        && remote_sha != config.built_sha
    {
        let remote_ahead = rev_list_count(&config.repo_root, &config.built_sha, &remote_ref);
        let built_ahead = rev_list_count(&config.repo_root, &remote_ref, &config.built_sha);
        // Only offer origin/<branch> if it has commits not in the running build
        // (or if built_sha is no longer reachable in the repo). Never downgrade
        // a build that is strictly ahead of origin/<branch>.
        let should_offer = match (remote_ahead, built_ahead) {
            (Some(ahead), _) if ahead > 0 => true,
            (Some(0), Some(ahead)) if ahead > 0 => false,
            (None, _) => true,
            _ => false,
        };
        if should_offer {
            let summary = git_stdout(
                &config.repo_root,
                &["log", "-1", "--format=%s", &remote_ref],
            )
            .unwrap_or_default();
            return Ok(Some(LocalGitUpdate {
                target_short_sha: remote_sha.chars().take(8).collect(),
                target_sha: remote_sha,
                commits_ahead: remote_ahead.unwrap_or(0),
                summary,
                from_remote: true,
            }));
        }
    }

    if let Ok(head_sha) = git_stdout(&config.repo_root, &["rev-parse", "--verify", "HEAD"])
        && head_sha != config.built_sha
    {
        let head_ahead = rev_list_count(&config.repo_root, &config.built_sha, "HEAD");
        if head_ahead.is_some_and(|n| n > 0) {
            let summary = git_stdout(&config.repo_root, &["log", "-1", "--format=%s", "HEAD"])
                .unwrap_or_default();
            return Ok(Some(LocalGitUpdate {
                target_short_sha: head_sha.chars().take(8).collect(),
                target_sha: head_sha,
                commits_ahead: head_ahead.unwrap_or(0),
                summary,
                from_remote: false,
            }));
        }
    }

    if let Some(error) = fetch_error {
        return Err(error);
    }
    Ok(None)
}

#[cfg(target_os = "macos")]
fn install_local_git(
    config: &LocalGitConfig,
    update: &LocalGitUpdate,
    installation: &Installation,
    gate: &Arc<Mutex<InstallGate>>,
    tx: &async_channel::Sender<Progress>,
) -> Result<Installed, String> {
    let script = config.repo_root.join("scripts/install-native-macos.sh");
    if !script.is_file() {
        return Err(format!(
            "Installer script not found at {}",
            script.display()
        ));
    }
    let pull_flag = if update.from_remote {
        "--pull"
    } else {
        "--no-pull"
    };
    let mut child = Command::new("bash")
        .arg(&script)
        .arg(pull_flag)
        .arg("--no-relaunch")
        .arg("--remote")
        .arg(&config.remote)
        .arg("--branch")
        .arg(&config.branch)
        .arg("--dest")
        .arg(&installation.path)
        .current_dir(&config.repo_root)
        .env("PATH", augmented_path())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed to launch local installer: {e}"))?;

    let stderr_handle = child.stderr.take().map(|stderr| {
        std::thread::spawn(move || {
            let mut lines = Vec::new();
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                let trimmed = line.trim();
                if !trimmed.is_empty() {
                    lines.push(trimmed.to_owned());
                    if lines.len() > 20 {
                        lines.remove(0);
                    }
                }
            }
            lines
        })
    });

    if let Some(stdout) = child.stdout.take() {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            match line.trim() {
                "MONOCODE_INSTALL_STAGE=pulling" => {
                    let _ = tx.try_send(Progress::Stage("Pulling…"));
                }
                "MONOCODE_INSTALL_STAGE=building" => {
                    let _ = tx.try_send(Progress::Stage("Building…"));
                }
                "MONOCODE_INSTALL_STAGE=bundling" => {
                    let _ = tx.try_send(Progress::Stage("Bundling…"));
                }
                "MONOCODE_INSTALL_STAGE=installing" => {
                    {
                        let mut guard = gate.lock().unwrap_or_else(|e| e.into_inner());
                        if guard.quitting {
                            let _ = child.kill();
                            let _ = child.wait();
                            return Err("The app is closing; the update was not installed".into());
                        }
                        guard.installing = true;
                    }
                    let _ = tx.send_blocking(Progress::Installing);
                }
                _ => {}
            }
        }
    }

    let status = child
        .wait()
        .map_err(|e| format!("Failed waiting for local installer: {e}"))?;
    let stderr_lines = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    if !status.success() {
        let detail = stderr_lines
            .iter()
            .rev()
            .take(2)
            .cloned()
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join(" ");
        return Err(if detail.is_empty() {
            format!("Local install failed with status {status}")
        } else {
            detail
        });
    }

    Ok(Installed::Relaunch(
        installation.path.join("Contents/MacOS/monocode-gpui"),
    ))
}

#[cfg(not(target_os = "macos"))]
fn install_local_git(
    _config: &LocalGitConfig,
    _update: &LocalGitUpdate,
    _installation: &Installation,
    _gate: &Arc<Mutex<InstallGate>>,
    _tx: &async_channel::Sender<Progress>,
) -> Result<Installed, String> {
    Err("Run `npm run native:build` in your checkout to install local fork updates.".into())
}

pub(crate) struct Updater {
    backend: Backend,
    installation: Option<Installation>,
    store: Database,
    phase: Phase,
    pending: Option<Pending>,
    progress: Option<u64>,
    stage_label: Option<&'static str>,
    message: Option<String>,
    poll: Option<gpui::Task<()>>,
    gate: Arc<Mutex<InstallGate>>,
}
impl EventEmitter<Event> for Updater {}
impl Updater {
    fn new(store: Database, cx: &mut Context<Self>) -> Self {
        let endpoint = option_env!("MONOCODE_NATIVE_UPDATER_ENDPOINT").filter(|v| !v.is_empty());
        let (backend, message) = if let Some(endpoint) = endpoint {
            let setup = (|| {
                let key = option_env!("MONOCODE_NATIVE_UPDATER_PUBKEY")
                    .filter(|v| !v.is_empty())
                    .ok_or("This build has no update verification key")?;
                Config::new(endpoint, key, version())
            })();
            match setup {
                Ok(config) => (Backend::Feed(config), None),
                Err(error) => (Backend::Disabled, Some(error)),
            }
        } else if let Some(local) = detect_local_git_config() {
            (Backend::LocalGit(local), None)
        } else {
            (
                Backend::Disabled,
                Some("Automatic updates aren’t configured for this build".into()),
            )
        };
        let poll_interval = match &backend {
            Backend::Feed(_) => Some(FEED_POLL_INTERVAL),
            Backend::LocalGit(_) => Some(LOCAL_GIT_POLL_INTERVAL),
            Backend::Disabled => None,
        };
        let mut this = Self {
            phase: if poll_interval.is_some() {
                Phase::Idle
            } else {
                Phase::Disabled
            },
            backend,
            installation: None,
            store,
            pending: None,
            progress: None,
            stage_label: None,
            message,
            poll: None,
            gate: Arc::new(Mutex::new(InstallGate::default())),
        };
        if let Some(interval) = poll_interval {
            this.check(false, cx);
            this.poll = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(interval).await;
                    if this.update(cx, |this, cx| this.check(false, cx)).is_err() {
                        break;
                    }
                }
            }));
        }
        this
    }
    fn busy(&self) -> bool {
        matches!(
            self.phase,
            Phase::Checking | Phase::Downloading | Phase::Installing
        )
    }
    pub(crate) fn actionable(&self) -> bool {
        matches!(
            self.phase,
            Phase::Available | Phase::Downloading | Phase::Installing
        )
    }
    fn changed(&self, cx: &mut Context<Self>) {
        cx.emit(Event::Changed);
        cx.notify();
    }
    pub(crate) fn check(&mut self, manual: bool, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let backend = self.backend.clone();
        if matches!(backend, Backend::Disabled) {
            self.changed(cx);
            return;
        }
        self.phase = Phase::Checking;
        self.message = None;
        self.changed(cx);
        let installation = self.installation.clone();
        let work = cx.background_executor().spawn(async move {
            match backend {
                Backend::Feed(config) => {
                    let installation = match installation {
                        Some(installation) => installation,
                        None => Installation::detect()?,
                    };
                    let update = app_update::check(&config, &installation)?;
                    Ok::<_, String>((Some(installation), update.map(Pending::Feed)))
                }
                Backend::LocalGit(config) => {
                    let installation = installation.or_else(|| Installation::detect().ok());
                    let update = check_local_git(&config)?;
                    Ok::<_, String>((installation, update.map(Pending::LocalGit)))
                }
                Backend::Disabled => Ok((installation, None)),
            }
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok((installation, update)) => {
                        if installation.is_some() {
                            this.installation = installation;
                        }
                        this.phase = if update.is_some() {
                            Phase::Available
                        } else {
                            Phase::Current
                        };
                        this.pending = update;
                    }
                    Err(error) => {
                        this.phase = if this.pending.is_some() {
                            Phase::Available
                        } else {
                            Phase::Idle
                        };
                        this.message = Some(error.clone());
                        if manual {
                            cx.emit(Event::Error(format!("Couldn’t check for updates: {error}")));
                        }
                    }
                }
                this.changed(cx);
            });
        })
        .detach();
    }
    fn install(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let Some(pending) = self.pending.clone() else {
            return;
        };
        let installation = match self.installation.clone() {
            Some(installation) => installation,
            None => match Installation::detect() {
                Ok(installation) => {
                    self.installation = Some(installation.clone());
                    installation
                }
                Err(error) => {
                    self.message = Some(error.clone());
                    cx.emit(Event::Error(format!(
                        "Couldn’t install the update: {error}"
                    )));
                    self.changed(cx);
                    return;
                }
            },
        };
        self.phase = Phase::Downloading;
        self.progress = matches!(pending, Pending::Feed(_)).then_some(0);
        self.stage_label = match pending {
            Pending::Feed(_) => None,
            Pending::LocalGit(ref u) => Some(if u.from_remote {
                "Pulling…"
            } else {
                "Building…"
            }),
        };
        self.message = None;
        self.changed(cx); // Close the double-click window before starting I/O.
        let backend = self.backend.clone();
        let store = self.store.clone();
        let gate = self.gate.clone();
        let (tx, rx) = async_channel::bounded(8);
        let work = cx.background_executor().spawn(async move {
            let result = match (backend, pending) {
                (Backend::Feed(_), Pending::Feed(update)) => {
                    let result = (|| {
                        let mut last_bytes = 0;
                        let mut last_percent = None;
                        let download = update.download(|n, total| {
                            let percent = total
                                .filter(|n| *n > 0)
                                .map(|total| n.saturating_mul(100) / total);
                            if (percent.is_some() && percent != last_percent)
                                || (percent.is_none() && n - last_bytes >= 1024 * 1024)
                            {
                                let _ = tx.try_send(Progress::Download(n, total));
                                last_percent = percent;
                                last_bytes = n;
                            }
                        })?;
                        {
                            let mut gate = gate.lock().unwrap_or_else(|e| e.into_inner());
                            if gate.quitting {
                                return Err(
                                    "The app is closing; the update was not installed".into()
                                );
                            }
                            gate.installing = true;
                        }
                        let _ = tx.send_blocking(Progress::Installing);
                        locked(&store)?.save_setting(
                            "monocode.installedUpdate",
                            &serde_json::json!({"version": update.version.to_string()}).to_string(),
                        )?;
                        locked(&store)?.save_setting(
                            "monocode.nativeReleaseNotes",
                            &serde_json::json!({
                                "version": update.version.to_string(),
                                "body": update.notes
                            })
                            .to_string(),
                        )?;
                        update.install(download, &installation)
                    })();
                    if result.is_err() {
                        let _ = locked(&store)
                            .and_then(|store| store.save_setting("monocode.installedUpdate", ""));
                    }
                    result
                }
                (Backend::LocalGit(config), Pending::LocalGit(update)) => {
                    install_local_git(&config, &update, &installation, &gate, &tx)
                }
                _ => Err("Update backend does not match pending update".into()),
            };
            gate.lock().unwrap_or_else(|e| e.into_inner()).installing = false;
            result
        });
        cx.spawn(async move |this, cx| {
            while let Ok(progress) = rx.recv().await {
                if this
                    .update(cx, |this, cx| {
                        match progress {
                            Progress::Download(n, total) => {
                                this.progress = total
                                    .filter(|n| *n > 0)
                                    .map(|total| (n.saturating_mul(100) / total).min(100))
                            }
                            Progress::Stage(label) => {
                                this.stage_label = Some(label);
                            }
                            Progress::Installing => {
                                this.phase = Phase::Installing;
                                this.stage_label = None;
                            }
                        }
                        this.changed(cx);
                    })
                    .is_err()
                {
                    return;
                }
            }
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.stage_label = None;
                match result {
                    Ok(Installed::Relaunch(path)) => {
                        if let Err(error) = app_update::schedule_relaunch(&path) {
                            this.phase = Phase::Available;
                            this.message = Some(error.clone());
                            cx.emit(Event::Error(format!(
                                "The update was installed. Reopen Monocode Native to finish: {error}"
                            )));
                            this.changed(cx);
                        } else {
                            crate::quit(cx);
                        }
                    }
                    Ok(Installed::InstallerStarted) => crate::quit(cx),
                    Err(error) => {
                        this.phase = Phase::Available;
                        this.message = Some(error.clone());
                        cx.emit(Event::Error(format!(
                            "Couldn’t install the update: {error}"
                        )));
                        this.changed(cx);
                        if this.gate.lock().unwrap_or_else(|e| e.into_inner()).quitting {
                            crate::quit(cx);
                        }
                    }
                }
            });
        })
        .detach();
    }
}
/// What the updater offers right now, for Settings' About button.
pub(crate) enum Action {
    Check,
    Install(String),
    Busy(String),
}
pub(crate) fn action(entity: &Entity<Updater>, cx: &App) -> Action {
    let state = entity.read(cx);
    match state.phase {
        Phase::Available => Action::Install(state.install_button_label()),
        Phase::Checking => Action::Busy("Checking…".into()),
        Phase::Downloading | Phase::Installing => Action::Busy(state.progress_label()),
        Phase::Disabled | Phase::Idle | Phase::Current => Action::Check,
    }
}
/// A line for Settings' About description: the last check's outcome, if any.
pub(crate) fn status(entity: &Entity<Updater>, cx: &App) -> Option<String> {
    let state = entity.read(cx);
    match state.phase {
        Phase::Current => match &state.backend {
            Backend::LocalGit(cfg) => Some(format!(
                "Up to date with {}/{} ({}).",
                cfg.remote, cfg.branch, cfg.built_short_sha
            )),
            _ => Some("You’re on the latest version.".into()),
        },
        Phase::Available => {
            if let Some(message) = &state.message {
                return Some(message.clone());
            }
            match (&state.backend, &state.pending) {
                (Backend::LocalGit(cfg), Some(Pending::LocalGit(update))) => {
                    Some(update.status_line(cfg))
                }
                _ => None,
            }
        }
        Phase::Downloading | Phase::Installing => match &state.backend {
            Backend::LocalGit(cfg) => Some(format!(
                "{} from {}…",
                state.progress_label().trim_end_matches('…'),
                cfg.repo_root.display()
            )),
            _ => state.message.clone(),
        },
        Phase::Checking => None,
        _ => state.message.clone(),
    }
}
pub(crate) fn install(entity: &Entity<Updater>, cx: &mut App) {
    entity.update(cx, |updater, cx| updater.install(cx));
}
impl Updater {
    fn install_button_label(&self) -> String {
        match &self.pending {
            Some(Pending::Feed(u)) => format!("Update to {}", u.version),
            Some(Pending::LocalGit(u)) => format!("Install update ({})", u.target_short_sha),
            None => "Update".into(),
        }
    }
    fn row_available_label(&self) -> String {
        match &self.pending {
            Some(Pending::Feed(u)) => format!("Update to v{}", u.version),
            Some(Pending::LocalGit(u)) => u.row_label(),
            None => "Update available".into(),
        }
    }
    fn row_current_badge(&self) -> String {
        match &self.backend {
            Backend::LocalGit(cfg) => cfg.built_short_sha.clone(),
            _ => format!("v{}", version()),
        }
    }
    fn progress_label(&self) -> String {
        match self.phase {
            Phase::Installing => "Installing…".into(),
            _ => {
                if let Some(stage) = self.stage_label {
                    return stage.into();
                }
                self.progress
                    .map(|p| format!("Downloading {p}%"))
                    .unwrap_or_else(|| "Downloading…".into())
            }
        }
    }
}
/// The sidebar's update card, shown while an update is available or installing.
pub(crate) fn row(entity: Entity<Updater>, cx: &App) -> gpui::AnyElement {
    let action = entity.clone();
    let state = entity.read(cx);
    let available = state.phase == Phase::Available;
    // Matches the desktop footer: one line, accent-tinted until it starts.
    let label = if available {
        state.row_available_label()
    } else {
        state.progress_label()
    };
    let current_badge = state.row_current_badge();
    let glyph = if state.busy() {
        crate::pulse::looping(
            "native-update-spin",
            Duration::from_secs(1),
            crate::pulse::Rate::Smooth,
            |turn| {
                icon("loader", 16.)
                    .text_color(content(0.7))
                    .with_transformation(gpui::Transformation::rotate(gpui::percentage(turn)))
            },
        )
        .into_any_element()
    } else {
        icon("arrow-down-circle", 16.)
            .text_color(accent_color())
            .into_any_element()
    };
    let mut button = div()
        .id("install-native-update")
        .role(Role::Button)
        .rounded(px(8.))
        .px_2()
        .py_2()
        .flex()
        .items_center()
        .gap_2()
        .bg(if available {
            accent_color().opacity(0.15)
        } else {
            content(0.05)
        })
        .text_color(content(if available { 1. } else { 0.75 }))
        .child(
            div()
                .size(px(18.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .child(glyph),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child(label),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(11.))
                        .text_color(content(0.4))
                        .child(current_badge),
                ),
        );
    if available {
        button = button
            .aria_label("Install the available Monocode Native update")
            .cursor_pointer()
            .hover(|s| s.bg(accent_color().opacity(0.2)))
            .on_click(move |_, _, cx| action.update(cx, |updater, cx| updater.install(cx)));
    }
    div()
        .id("native-app-update")
        .role(Role::Status)
        .w_full()
        .min_w_0()
        .child(button)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use std::sync::{Arc, Mutex};

    fn run_git(dir: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    #[gpui::test]
    fn quit_waits_for_installation_to_finish(cx: &mut TestAppContext) {
        let store = Arc::new(Mutex::new(
            monocode_core::store::Store::open(std::path::Path::new(":memory:")).unwrap(),
        ));
        let updater = cx.update(|cx| shared(store, cx));
        let gate = updater.read_with(cx, |updater, _| updater.gate.clone());
        gate.lock().unwrap().installing = true;
        assert!(cx.update(|cx| defer_quit(cx)));
        assert!(gate.lock().unwrap().quitting);
        gate.lock().unwrap().installing = false;
        assert!(!cx.update(|cx| defer_quit(cx)));
    }
    #[gpui::test]
    fn windows_share_one_updater_and_busy_operations_cannot_start_again(cx: &mut TestAppContext) {
        let store = Arc::new(Mutex::new(
            monocode_core::store::Store::open(std::path::Path::new(":memory:")).unwrap(),
        ));
        let first = cx.update(|cx| shared(store.clone(), cx));
        let second = cx.update(|cx| shared(store, cx));
        assert_eq!(first.entity_id(), second.entity_id());
        first.update(cx, |view, cx| {
            assert!(!view.actionable());
            for phase in [Phase::Downloading, Phase::Installing] {
                view.phase = phase;
                view.progress = Some(42);
                view.install(cx);
                view.check(true, cx);
                assert_eq!(view.phase, phase);
                assert_eq!(view.progress, Some(42));
                assert!(view.actionable());
            }
            view.phase = Phase::Current;
            assert!(!view.actionable());
        });
    }

    #[test]
    fn local_git_check_detects_remote_and_local_commits() {
        let root = std::env::temp_dir().join(format!(
            "monocode-updater-git-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let bare = root.join("origin.git");
        let work = root.join("work");
        let other = root.join("other");
        std::fs::create_dir_all(&bare).unwrap();
        run_git(&bare, &["init", "--bare", "-b", "main"]);
        run_git(
            &root,
            &["clone", bare.to_str().unwrap(), work.to_str().unwrap()],
        );
        std::fs::write(work.join("README.md"), "v1\n").unwrap();
        run_git(&work, &["add", "README.md"]);
        run_git(&work, &["commit", "-m", "Initial commit"]);
        run_git(&work, &["push", "-u", "origin", "main"]);
        let base_sha = run_git(&work, &["rev-parse", "HEAD"]);
        let config = LocalGitConfig {
            repo_root: work.clone(),
            remote: "origin".into(),
            branch: "main".into(),
            built_sha: base_sha.clone(),
            built_short_sha: base_sha.chars().take(8).collect(),
        };

        // Up to date initially.
        assert_eq!(check_local_git(&config).unwrap(), None);

        // Local commit ahead of built_sha is detected without remote push.
        std::fs::write(work.join("README.md"), "v2 local\n").unwrap();
        run_git(&work, &["add", "README.md"]);
        run_git(&work, &["commit", "-m", "Local improvement"]);
        let local_update = check_local_git(&config).unwrap().unwrap();
        assert!(!local_update.from_remote);
        assert_eq!(local_update.commits_ahead, 1);
        assert_eq!(local_update.summary, "Local improvement");

        // Building from the unpushed local commit must not ask to downgrade to origin/main.
        let ahead_config = LocalGitConfig {
            built_sha: local_update.target_sha.clone(),
            built_short_sha: local_update.target_short_sha.clone(),
            ..config.clone()
        };
        assert_eq!(check_local_git(&ahead_config).unwrap(), None);

        // New commits pushed to origin/main are fetched and reported.
        run_git(
            &root,
            &["clone", bare.to_str().unwrap(), other.to_str().unwrap()],
        );
        std::fs::write(other.join("README.md"), "v2 remote\n").unwrap();
        run_git(&other, &["add", "README.md"]);
        run_git(&other, &["commit", "-m", "Merged PR #9"]);
        std::fs::write(other.join("README.md"), "v3 remote\n").unwrap();
        run_git(&other, &["add", "README.md"]);
        run_git(&other, &["commit", "-m", "Merged PR #10"]);
        run_git(&other, &["push", "origin", "main"]);

        let remote_update = check_local_git(&config).unwrap().unwrap();
        assert!(remote_update.from_remote);
        assert_eq!(remote_update.commits_ahead, 2);
        assert_eq!(remote_update.summary, "Merged PR #10");
        assert_eq!(
            remote_update.row_label(),
            format!("2 new commits ({})", remote_update.target_short_sha)
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}
