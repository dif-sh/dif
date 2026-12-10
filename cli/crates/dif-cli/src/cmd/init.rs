//! `dif init` — scaffold the convention in the current directory.
//!
//! Idempotent: a re-run whose dif-owned files already match what it would
//! write succeeds without `--force`; a re-run that would change one refuses
//! to clobber unless `--force`. Everything dif owns lives under a single
//! `dif/` namespace at the project root:
//!
//! ```text
//! dif/
//!   config.yaml
//!   audiences/locale.ts
//!   audiences/device_type.ts
//!   surfaces/<default-surface>.md
//!   experiments/active/
//!   experiments/concluded/
//!   generated/           (gitignored)
//!   .gitignore
//! ```
//!
//! Agent-onboarding files (CLAUDE.md, AGENTS.md, .cursorrules, .claude/skills/)
//! stay at the repo root — those are editor/agent conventions, not dif content.

use super::{validate_publishable_key, CmdError};
use crate::cloud::DEFAULT_CLOUD_URL;
use clap::{Args as ClapArgs, ValueEnum};
use console::style;
use dif_core::config::{EventsMode, Features, ProjectType};
use dif_core::config_edit::render_events_block;
use dif_core::paths;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

mod choices;
mod install;
mod ui;

use choices::{detect_framework, Framework};
use install::{command_for, detect_in, missing_packages, PackageManager};

/// `dif init` flags.
#[derive(ClapArgs, Debug)]
pub struct Args {
    /// Name of the default surface to create. Defaults to `home`.
    #[arg(long)]
    pub surface: Option<String>,

    /// Where events go: `cloud` (dif analytics) or `custom` (your handlers in
    /// `dif/events/`). Omit to be asked on a TTY, else defaults to cloud.
    #[arg(long, value_enum)]
    pub events: Option<EventsModeArg>,

    /// Publishable key (dif_pk_…) for dif/config.yaml. Implies cloud events.
    /// Omit on a TTY to sign in and pick or create a project instead.
    #[arg(long)]
    pub key: Option<String>,

    /// Your app framework. Picks the adapter package in the install step.
    /// Omit to be asked on a TTY, or to detect it from package.json.
    #[arg(long, value_enum)]
    pub framework: Option<Framework>,

    /// Overwrite existing files. Off by default — refuses to clobber.
    #[arg(long)]
    pub force: bool,

    /// Which agent-onboarding integrations to scaffold. Comma-separated:
    /// `claude` (CLAUDE.md + .claude/skills/dif-*), `general` (AGENTS.md),
    /// `cursor` (.cursor/rules/dif.mdc), `copilot`
    /// (.github/copilot-instructions.md), or `none`. Omit to scaffold all four —
    /// dif's product thesis is "primary developer is now an AI agent", so the
    /// guidance ships unless you opt out. `none` cannot be combined with other
    /// targets.
    #[arg(
        long,
        value_enum,
        value_delimiter = ',',
        conflicts_with = "no_agent_files"
    )]
    pub agents: Option<Vec<AgentTarget>>,

    /// Deprecated alias for `--agents none`. Hidden; kept for back-compat.
    #[arg(long, hide = true, conflicts_with = "agents")]
    pub no_agent_files: bool,

    /// Refresh agent files only: skills and managed blocks.
    /// Never changes dif/ content. Needs an existing workspace.
    #[arg(
        long,
        conflicts_with_all = [
            "surface", "events", "key", "framework", "force", "project_type", "features",
            "install"
        ]
    )]
    pub agents_only: bool,

    /// Kinds of project, comma-separated: `marketing`, `app`, `ecommerce`.
    /// Omit to be asked on a TTY, else left out of the config.
    #[arg(long, value_delimiter = ',')]
    pub project_type: Option<Vec<String>>,

    /// Enabled features, comma-separated: `analytics`, `flags`,
    /// `experiments`. Omit to be asked on a TTY, else all three.
    #[arg(long, value_delimiter = ',')]
    pub features: Option<Vec<String>>,

    /// Cloud URL of the login that linked the project. Not a flag.
    #[arg(skip)]
    pub cloud_url: Option<String>,

    /// Dashboard of the project that `dif init` linked. Not a flag.
    #[arg(skip)]
    pub dashboard_url: Option<String>,

    /// Ask nothing and use the defaults. Implied by --json or a non-TTY.
    #[arg(long)]
    pub yes: bool,

    /// Install the SDK packages without a question.
    /// Without it, --yes and --json do not install.
    #[arg(long)]
    pub install: bool,
}

/// `--agents` targets. Each maps to a set of scaffolded files;
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum AgentTarget {
    /// CLAUDE.md,`.claude/skills/dif-*` skill directories.
    Claude,
    /// AGENTS.md
    General,
    /// .cursor/rules/dif.mdc. A dif block in a legacy .cursorrules is refreshed
    /// if one exists, but a new .cursorrules is never created.
    Cursor,
    /// .github/copilot-instructions.md
    Copilot,
    /// AGENTS.md and the `.agents/skills/dif-*` skill directories.
    Codex,
    /// Write no agent files. Not combinable with other targets.
    None,
}

/// `--events` choices, mapped onto [`dif_core::config::EventsMode`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum EventsModeArg {
    /// Built-in delivery to dif analytics.
    Cloud,
    /// User-authored handlers in `dif/events/{exposure,track}.ts`.
    Custom,
}

impl From<EventsModeArg> for EventsMode {
    fn from(a: EventsModeArg) -> Self {
        match a {
            EventsModeArg::Cloud => EventsMode::Cloud,
            EventsModeArg::Custom => EventsMode::Custom,
        }
    }
}

/// Entrypoint.
pub fn run(mut args: Args, json: bool) -> Result<ExitCode, CmdError> {
    let cwd = std::env::current_dir()?;
    // No events prompt and no dif/ writes here.
    if args.agents_only {
        return run_agents_only(&cwd, args, json);
    }
    // Validate + normalise a pasted key up front so a bad paste fails before we
    // scaffold anything.
    if let Some(raw) = &args.key {
        args.key = Some(validate_publishable_key(raw)?);
    }
    // Fail on a bad value before the prompts.
    if let Err(msg) = resolve_project_type(args.project_type.clone())
        .and_then(|_| resolve_features(args.features.clone()))
    {
        report_usage_error(&msg, json);
        return Ok(ExitCode::from(2));
    }
    let mode = resolve_events_mode(args.events, args.key.is_some())?;
    if args.yes || !ui::is_interactive(json) {
        return run_in(&cwd, args, mode, json);
    }
    // Refuse before the questions, not after them.
    if !args.force && is_home_dir(&cwd) {
        report_home_dir_refusal(json);
        return Ok(ExitCode::from(2));
    }
    if !args.force {
        reuse_existing_events(&cwd, &mut args);
    }
    let Some(mode) = ui::ask(&cwd, &mut args)? else {
        return Ok(ExitCode::from(1));
    };
    // Link a project only if the files can be written.
    if ui::wants_cloud_step(&cwd, &args, mode) && !would_collide(&cwd, &args, mode) {
        match ui::connect_cloud(&cwd, &mut args) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => return Ok(ExitCode::from(1)),
            Err(e) => return Err(e.into()),
        }
    }
    run_in(&cwd, args, mode, json)
}

/// Copy events settings from an existing config into unset flags.
/// A re-run then matches the files on disk and skips those questions.
fn reuse_existing_events(cwd: &Path, args: &mut Args) {
    let Ok(text) = std::fs::read_to_string(cwd.join(paths::CONFIG_FILE)) else {
        return;
    };
    let Ok(config) = serde_yaml::from_str::<dif_core::config::Config>(&text) else {
        return;
    };
    let events = config.events();
    if args.events.is_none() {
        args.events = Some(match events.mode {
            EventsMode::Cloud => EventsModeArg::Cloud,
            EventsMode::Custom => EventsModeArg::Custom,
        });
    }
    if args.events == Some(EventsModeArg::Cloud) {
        if args.key.is_none() {
            args.key = events.key;
        }
        if args.cloud_url.is_none() {
            args.cloud_url = events.url.filter(|u| u != DEFAULT_CLOUD_URL);
        }
    }
    if args.features.is_none() {
        args.features = Some(choices::feature_flag_values(config.features()));
    }
    // An empty list keeps the key out and skips the question.
    if args.project_type.is_none() {
        args.project_type = Some(config.project_type.unwrap_or_default());
    }
}

/// The project name for `cwd`. See [`choices::project_name`].
pub(crate) fn project_name_in(cwd: &Path) -> String {
    let read = |name: &str| std::fs::read_to_string(cwd.join(name)).ok();
    choices::project_name(
        read(paths::CONFIG_FILE).as_deref(),
        read("package.json").as_deref(),
        cwd.file_name().and_then(|s| s.to_str()),
    )
}

/// The framework from `package.json` in `cwd`, or the plain SDK.
fn detect_framework_in(cwd: &Path) -> Framework {
    std::fs::read_to_string(cwd.join("package.json"))
        .map(|text| detect_framework(&text))
        .unwrap_or(Framework::Sdk)
}

/// Decide the events mode. An explicit `--events` flag wins. A `--key` implies
/// cloud (a key is meaningless for custom mode — that combination is a hard
/// error). Otherwise default to cloud; on a TTY without `--yes`, the
/// product prompt in [`ui::ask`] replaces this default.
fn resolve_events_mode(flag: Option<EventsModeArg>, has_key: bool) -> Result<EventsMode, CmdError> {
    let mode = flag.map_or(EventsMode::Cloud, Into::into);
    if has_key && mode == EventsMode::Custom {
        return Err(CmdError::Other(
            "--key only applies to cloud events; drop --key or pass --events cloud",
        ));
    }
    Ok(mode)
}

/// Resolve `--project-type` into a sorted list without duplicates.
/// Order is fixed so a re-run writes the same config.
fn resolve_project_type(values: Option<Vec<String>>) -> Result<Vec<ProjectType>, String> {
    let mut out = Vec::new();
    for value in values.unwrap_or_default() {
        let Some(kind) = ProjectType::ALL.into_iter().find(|t| t.as_str() == value) else {
            return Err(format!(
                "unknown --project-type value `{value}`; expected marketing, app, ecommerce"
            ));
        };
        out.push(kind);
    }
    out.sort();
    out.dedup();
    Ok(out)
}

/// Resolve `--features`, the list of enabled features.
fn resolve_features(values: Option<Vec<String>>) -> Result<Features, String> {
    let Some(values) = values else {
        return Ok(Features::default());
    };
    let mut features = Features {
        analytics: false,
        flags: false,
        experiments: false,
    };
    for value in values {
        match value.as_str() {
            "analytics" => features.analytics = true,
            "flags" => features.flags = true,
            "experiments" => features.experiments = true,
            _ => {
                return Err(format!(
                    "unknown --features value `{value}`; expected analytics, flags, experiments"
                ))
            }
        }
    }
    Ok(features)
}

/// Which agent-onboarding integrations to write, resolved from the flags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AgentSelection {
    claude: bool,
    general: bool,
    cursor: bool,
    copilot: bool,
    codex: bool,
}

impl AgentSelection {
    const ALL: Self = Self {
        claude: true,
        general: true,
        cursor: true,
        copilot: true,
        codex: true,
    };
    const NONE: Self = Self {
        claude: false,
        general: false,
        cursor: false,
        copilot: false,
        codex: false,
    };

    /// Codex, Cursor and Copilot all read skills from `.agents/skills/`.
    fn agents_skills(self) -> bool {
        self.codex || self.cursor || self.copilot
    }
}

/// Resolve the agent selection from the flags. Returns `Err(msg)` only for the
/// one invalid input clap cannot express on its own: `none` combined with
/// another target inside the same `--agents` value list.
///
/// - `--no-agent-files` → none (back-compat alias; clap guarantees it isn't
///   passed alongside `--agents`).
/// - `--agents` omitted → all three (preserves the prior default).
/// - otherwise, exactly the listed targets.
fn resolve_agents(
    agents: Option<Vec<AgentTarget>>,
    no_agent_files: bool,
) -> Result<AgentSelection, &'static str> {
    if no_agent_files {
        return Ok(AgentSelection::NONE);
    }
    let Some(values) = agents else {
        return Ok(AgentSelection::ALL);
    };
    if values.is_empty() {
        return Err("--agents requires at least one value");
    }
    let has_none = values.contains(&AgentTarget::None);
    let has_other = values.iter().any(|t| *t != AgentTarget::None);
    if has_none && has_other {
        return Err("`--agents none` cannot be combined with other targets");
    }
    if has_none {
        return Ok(AgentSelection::NONE);
    }
    Ok(AgentSelection {
        claude: values.contains(&AgentTarget::Claude),
        general: values.contains(&AgentTarget::General),
        cursor: values.contains(&AgentTarget::Cursor),
        copilot: values.contains(&AgentTarget::Copilot),
        codex: values.contains(&AgentTarget::Codex),
    })
}

/// Test-friendly inner that takes an explicit cwd so the `current_dir()` side
/// effect can be sidestepped. Mirrors the pattern in [`super::scaffold_audiences`].
fn run_in(cwd: &Path, args: Args, mode: EventsMode, json: bool) -> Result<ExitCode, CmdError> {
    // Refuse to scaffold directly into $HOME: it would write CLAUDE.md,
    // AGENTS.md, and real user-level `.claude/skills/…` at the top of the
    // user's home directory — almost always an accidental `cd`, not intent.
    if !args.force && is_home_dir(cwd) {
        report_home_dir_refusal(json);
        return Ok(ExitCode::from(2));
    }

    let sel = match resolve_agents(args.agents.clone(), args.no_agent_files) {
        Ok(sel) => sel,
        Err(msg) => {
            report_usage_error(msg, json);
            return Ok(ExitCode::from(2));
        }
    };
    let picks = resolve_project_type(args.project_type.clone())
        .and_then(|kinds| Ok((kinds, resolve_features(args.features.clone())?)));
    let (project_type, features) = match picks {
        Ok(picks) => picks,
        Err(msg) => {
            report_usage_error(&msg, json);
            return Ok(ExitCode::from(2));
        }
    };

    let surface = args.surface.as_deref().unwrap_or("home").to_string();
    let framework = args.framework.unwrap_or_else(|| detect_framework_in(cwd));

    let mut dirs = vec![
        cwd.join(paths::EXPERIMENTS_ACTIVE),
        cwd.join(paths::EXPERIMENTS_CONCLUDED),
        cwd.join(paths::SURFACES_DIR),
        cwd.join(paths::AUDIENCES_DIR),
        cwd.join(paths::GENERATED_DIR),
        cwd.join(paths::METRICS_DIR),
        cwd.join(paths::OBSERVATIONS_DIR),
    ];
    if mode == EventsMode::Custom {
        dirs.push(cwd.join(paths::EVENTS_DIR));
    }
    let plain_files = plain_files(cwd, &args, mode, sel, &project_type, features);

    // Shared agent files (CLAUDE.md, AGENTS.md, .github/copilot-instructions.md,
    // and a legacy .cursorrules) are co-owned with the user, so we never clobber
    // them: dif's guidance lives inside a delimited managed block that we append
    // once and refresh in place. They never trip the collision guard — appending
    // a block can't destroy anything. Each is gated on its own target.
    let merge_files: Vec<ManagedFile> = agent_merge_files(cwd, sel);

    // A file that already holds exactly what we'd write isn't a collision: a
    // re-run in an initialized workspace has nothing to clobber, so it succeeds
    // (exit 0) rather than refusing (exit 2) and reading as a failure to scripts
    // and agents. Only a write that would change a file needs `--force`.
    let already_initialized = plain_files
        .iter()
        .all(|(p, content)| file_matches(p, content));
    let progress = ui::is_interactive(json).then(ui::start_writing);
    let collisions = collisions(&plain_files, args.force);
    if !collisions.is_empty() {
        match progress {
            Some(p) => {
                let rel: Vec<String> = collisions.iter().map(|c| relative(cwd, c)).collect();
                ui::report_collisions(p, &rel)?;
            }
            None => report_collisions(&collisions, json),
        }
        return Ok(ExitCode::from(2));
    }

    let written = (|| -> Result<(), CmdError> {
        for dir in &dirs {
            std::fs::create_dir_all(dir)?;
        }
        // Skip files that already hold exactly this content, so a re-run really is
        // "nothing overwritten" — no mtime bumps to trip watchers or build tools.
        for (path, content) in plain_files.iter().filter(|(p, c)| !file_matches(p, c)) {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(path, content).map_err(|e| {
                CmdError::OtherOwned(format!("failed to write {}: {e}", path.display()))
            })?;
        }
        // Managed-block merge — preserve any user content already in the file, even
        // under `--force`. Force re-scaffolds the structural files, but must never
        // destroy a hand-edited CLAUDE.md; it refreshes only dif's delimited block.
        for mf in &merge_files {
            write_managed(mf)?;
        }
        Ok(())
    })();
    if let (Err(_), Some(p)) = (&written, &progress) {
        p.fail();
    }
    written?;

    let summary = Summary {
        surface: &surface,
        sel,
        mode,
        has_key: args.key.is_some(),
        dashboard_url: args.dashboard_url.as_deref(),
        already_initialized,
        project_type: &project_type,
        features,
    };
    let pending = pending_install(cwd, framework);
    let interactive = progress.is_some();
    if let Some(p) = progress {
        ui::report_written(p, &summary)?;
    }
    let mut installed: Vec<&str> = Vec::new();
    if let Some((pm, packages)) = &pending {
        let wanted = if interactive && !args.install {
            ui::confirm_install(*pm, packages)?
        } else {
            args.install
        };
        if wanted {
            if run_install(cwd, *pm, packages, json) {
                installed.clone_from(packages);
            } else if interactive {
                ui::warn_install_failed(&pm.add_line(packages))?;
            } else {
                eprintln!("warning: install failed. Run: {}", pm.add_line(packages));
            }
        }
    }
    let install_line = pending
        .as_ref()
        .filter(|_| installed.is_empty())
        .map(|(pm, packages)| pm.add_line(packages));
    let next = next_steps(&surface, install_line.as_deref());
    if interactive {
        ui::report_next(&summary, &next)?;
    } else {
        report_success(&summary, json, &next, &installed);
    }
    Ok(ExitCode::from(0))
}

/// The manager and the packages that package.json lacks.
/// No package.json means no JS app, so no install.
fn pending_install(
    cwd: &Path,
    framework: Framework,
) -> Option<(PackageManager, Vec<&'static str>)> {
    let package_json = std::fs::read_to_string(cwd.join("package.json")).ok()?;
    let packages = missing_packages(&package_json, framework.packages());
    if packages.is_empty() {
        return None;
    }
    let user_agent = std::env::var("npm_config_user_agent").ok();
    Some((detect_in(cwd, user_agent.as_deref()), packages))
}

/// Run the package manager in `cwd`. True when it succeeds.
/// Under --json, stdout must contain only the JSON result.
fn run_install(cwd: &Path, pm: PackageManager, packages: &[&str], json: bool) -> bool {
    let args = command_for(pm.add_args(packages), cfg!(windows));
    let mut cmd = std::process::Command::new(&args[0]);
    cmd.args(&args[1..]).current_dir(cwd);
    if json {
        cmd.stdout(std::io::stderr());
    }
    cmd.status().is_ok_and(|status| status.success())
}

/// Plain dif-owned files: the structural scaffold plus the dif-namespaced
/// skill files. Written verbatim and guarded by the collision check.
fn plain_files(
    cwd: &Path,
    args: &Args,
    mode: EventsMode,
    sel: AgentSelection,
    project_type: &[ProjectType],
    features: Features,
) -> Vec<(PathBuf, String)> {
    let surface = args.surface.as_deref().unwrap_or("home");
    let project = project_name_in(cwd);
    let mut plain_files: Vec<(PathBuf, String)> = vec![
        (
            cwd.join(paths::CONFIG_FILE),
            default_config_yaml(
                &project,
                surface,
                mode,
                args.key.as_deref(),
                args.cloud_url.as_deref().unwrap_or(DEFAULT_CLOUD_URL),
                project_type,
                features,
            ),
        ),
        (cwd.join(paths::GITIGNORE_FILE), "generated/\n".to_string()),
        (
            cwd.join(paths::SURFACES_DIR).join(format!("{surface}.md")),
            default_surface_md(surface),
        ),
        (
            cwd.join(paths::AUDIENCES_DIR).join("locale.ts"),
            DEFAULT_LOCALE_TS.to_string(),
        ),
        (
            cwd.join(paths::AUDIENCES_DIR).join("device_type.ts"),
            DEFAULT_DEVICE_TYPE_TS.to_string(),
        ),
    ];
    // Custom events mode scaffolds the two handler files the user owns, mirroring
    // the audience resolvers above.
    if mode == EventsMode::Custom {
        plain_files.push((
            cwd.join(paths::EVENTS_DIR).join("exposure.ts"),
            DEFAULT_EXPOSURE_TS.to_string(),
        ));
        plain_files.push((
            cwd.join(paths::EVENTS_DIR).join("track.ts"),
            DEFAULT_TRACK_TS.to_string(),
        ));
    }
    // The `.claude/skills/dif-*` files are Claude-only and written verbatim, so
    // they're gated on the `claude` target alone.
    if sel.claude {
        plain_files.extend(agent_skill_files(cwd, CLAUDE_SKILLS_DIR));
    }
    if sel.agents_skills() {
        plain_files.extend(agent_skill_files(cwd, AGENTS_SKILLS_DIR));
    }
    // Cursor's project rule is dif-namespaced (`.cursor/rules/dif.mdc`), so like
    // the skills it's written verbatim and collision-guarded.
    if sel.cursor {
        plain_files.push((cwd.join(CURSOR_MDC_PATH), cursor_mdc()));
    }
    plain_files
}

/// Files that exist with other content. `--force` ignores them.
fn collisions(files: &[(PathBuf, String)], force: bool) -> Vec<&Path> {
    if force {
        return Vec::new();
    }
    files
        .iter()
        .filter(|(p, content)| p.exists() && !file_matches(p, content))
        .map(|(p, _)| p.as_path())
        .collect()
}

/// True when `run_in` will refuse because files clash.
/// Bad flag values give false, so `run_in` reports them.
fn would_collide(cwd: &Path, args: &Args, mode: EventsMode) -> bool {
    let Ok(sel) = resolve_agents(args.agents.clone(), args.no_agent_files) else {
        return false;
    };
    let Ok(project_type) = resolve_project_type(args.project_type.clone()) else {
        return false;
    };
    let Ok(features) = resolve_features(args.features.clone()) else {
        return false;
    };
    let files = plain_files(cwd, args, mode, sel, &project_type, features);
    !collisions(&files, args.force).is_empty()
}

/// What `dif init` did, for the success report.
struct Summary<'a> {
    surface: &'a str,
    sel: AgentSelection,
    mode: EventsMode,
    has_key: bool,
    dashboard_url: Option<&'a str>,
    already_initialized: bool,
    project_type: &'a [ProjectType],
    features: Features,
}

/// True when `cwd` is the user's home directory ($HOME, or %USERPROFILE% on
/// Windows). Compared as plain paths — both sides are already absolute in the
/// real CLI path (`std::env::current_dir()` and the platform home var), so no
/// canonicalization is needed, and none is attempted since it would require
/// the directory to exist.
fn is_home_dir(cwd: &Path) -> bool {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    match home {
        Some(home) => Path::new(&home) == cwd,
        None => false,
    }
}

/// Report a refusal to scaffold directly into $HOME. Mirrors
/// [`report_collisions`]: JSON envelope or a red stderr line.
fn report_home_dir_refusal(json: bool) {
    if json {
        let payload = serde_json::json!({
            "ok": false,
            "error": "home_dir",
        });
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return;
    }
    eprintln!(
        "{} refusing to run `dif init` in your home directory",
        style("✗").red().bold()
    );
    eprintln!("  run this from a project directory instead, or pass --force to override.");
}

fn report_collisions(paths: &[&Path], json: bool) {
    if json {
        let payload = serde_json::json!({
            "ok": false,
            "error": "collision",
            "files": paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
        });
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return;
    }
    eprintln!(
        "{} refusing to clobber existing files:",
        style("✗").red().bold()
    );
    for path in paths {
        eprintln!("    {}", path.display());
    }
    eprintln!();
    eprintln!(
        "to refresh only skills and agent files, run {}.",
        style("dif init --agents-only").bold()
    );
    eprintln!("re-run with {} to overwrite.", style("--force").bold());
}

/// Report an invalid `--agents` value list (the one case clap can't catch).
/// Mirrors [`report_collisions`]: JSON envelope or a red stderr line.
fn report_usage_error(msg: &str, json: bool) {
    if json {
        let payload = serde_json::json!({
            "ok": false,
            "error": "usage",
            "message": msg,
        });
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return;
    }
    eprintln!("{} {msg}", style("✗").red().bold());
}

/// Refresh agent files only. Never touch dif/ content.
/// Skills and dif.mdc are dif-owned, so no --force.
fn run_agents_only(cwd: &Path, args: Args, json: bool) -> Result<ExitCode, CmdError> {
    if is_home_dir(cwd) {
        report_home_dir_refusal(json);
        return Ok(ExitCode::from(2));
    }
    let sel = match resolve_agents(args.agents.clone(), args.no_agent_files) {
        Ok(sel) if sel != AgentSelection::NONE => sel,
        Ok(_) => {
            report_usage_error("--agents-only needs at least one agent target", json);
            return Ok(ExitCode::from(2));
        }
        Err(msg) => {
            report_usage_error(msg, json);
            return Ok(ExitCode::from(2));
        }
    };
    if !cwd.join(paths::CONFIG_FILE).exists() {
        report_not_initialized(json);
        return Ok(ExitCode::from(2));
    }

    let mut owned: Vec<(PathBuf, String)> = Vec::new();
    if sel.claude {
        owned.extend(agent_skill_files(cwd, CLAUDE_SKILLS_DIR));
    }
    if sel.agents_skills() {
        owned.extend(agent_skill_files(cwd, AGENTS_SKILLS_DIR));
    }
    if sel.cursor {
        owned.push((cwd.join(CURSOR_MDC_PATH), cursor_mdc()));
    }

    let mut updated: Vec<String> = Vec::new();
    for (path, content) in owned.iter().filter(|(p, c)| !file_matches(p, c)) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, content).map_err(|e| {
            CmdError::OtherOwned(format!("failed to write {}: {e}", path.display()))
        })?;
        updated.push(relative(cwd, path));
    }
    for mf in agent_merge_files(cwd, sel) {
        if write_managed(&mf)? {
            updated.push(relative(cwd, &mf.path));
        }
    }

    report_agents_refresh(&updated, json);
    Ok(ExitCode::from(0))
}

/// Forward slashes keep JSON the same on Windows.
fn relative(cwd: &Path, path: &Path) -> String {
    path.strip_prefix(cwd)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn report_not_initialized(json: bool) {
    if json {
        let payload = serde_json::json!({ "ok": false, "error": "not_initialized" });
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return;
    }
    eprintln!(
        "{} no dif/config.yaml here; run `dif init` first",
        style("✗").red().bold()
    );
}

fn report_agents_refresh(updated: &[String], json: bool) {
    if json {
        let payload = serde_json::json!({
            "ok": true,
            "mode": "agents_only",
            "updated": updated,
        });
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return;
    }
    let check = style("✓").green().bold();
    if updated.is_empty() {
        println!(
            "{check} agent files already match dif v{}",
            env!("CARGO_PKG_VERSION")
        );
    }
    for path in updated {
        println!("{check} refreshed {path}");
    }
}

/// The relative paths `dif init` writes for a given surface, events mode, and
/// agent selection — the source of truth for the JSON `created[]` array.
/// Factored out of [`report_success`] so it can be tested on directly (the
/// JSON is otherwise only observable via stdout, which is racy in test environments).
fn created_paths(surface: &str, sel: AgentSelection, mode: EventsMode) -> Vec<String> {
    let mut created: Vec<String> = vec![
        paths::EXPERIMENTS_ACTIVE.into(),
        paths::EXPERIMENTS_CONCLUDED.into(),
        paths::SURFACES_DIR.into(),
        paths::AUDIENCES_DIR.into(),
        paths::GENERATED_DIR.into(),
        paths::METRICS_DIR.into(),
        paths::OBSERVATIONS_DIR.into(),
        paths::CONFIG_FILE.into(),
        paths::GITIGNORE_FILE.into(),
        format!("{}/{surface}.md", paths::SURFACES_DIR),
        format!("{}/locale.ts", paths::AUDIENCES_DIR),
        format!("{}/device_type.ts", paths::AUDIENCES_DIR),
    ];
    if mode == EventsMode::Custom {
        created.push(format!("{}/exposure.ts", paths::EVENTS_DIR));
        created.push(format!("{}/track.ts", paths::EVENTS_DIR));
    }
    if sel.claude {
        created.extend(CLAUDE_FILE_PATHS.iter().map(|s| (*s).to_string()));
    }
    if sel.agents_skills() {
        created.extend(
            CLAUDE_FILE_PATHS
                .iter()
                .filter_map(|p| p.strip_prefix(".claude/skills/"))
                .map(|p| format!("{AGENTS_SKILLS_DIR}/{p}")),
        );
    }
    if sel.general || sel.codex {
        created.extend(GENERAL_FILE_PATHS.iter().map(|s| (*s).to_string()));
    }
    if sel.cursor {
        created.extend(CURSOR_FILE_PATHS.iter().map(|s| (*s).to_string()));
    }
    if sel.copilot {
        created.extend(COPILOT_FILE_PATHS.iter().map(|s| (*s).to_string()));
    }
    created
}

/// The "next steps" block appended to a successful `dif init`, shared between
/// the pretty text output and the `next` JSON array so they can't drift.
fn next_steps(surface: &str, install: Option<&str>) -> Vec<String> {
    install
        .map(String::from)
        .into_iter()
        .chain([
            format!("dif new <id> --surface {surface} — then edit the file and set status: active"),
            "dif build".to_string(),
        ])
        .collect()
}

fn report_success(s: &Summary, json: bool, next: &[String], installed: &[&str]) {
    let Summary {
        surface,
        sel,
        mode,
        already_initialized,
        project_type,
        features,
        ..
    } = *s;
    if json {
        let payload = serde_json::json!({
            "ok": true,
            "already_initialized": already_initialized,
            "created": created_paths(surface, sel, mode),
            "next": next,
            "installed": installed,
            "project_type": project_type,
            "features": features,
        });
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return;
    }
    let check = style("✓").green().bold();
    if already_initialized {
        println!(
            "{check} already initialized: dif-owned files match dif v{}, nothing overwritten",
            env!("CARGO_PKG_VERSION")
        );
    } else {
        println!("{check} created dif/experiments/{{active,concluded}}");
        println!("{check} created dif/surfaces/");
        println!("{check} created dif/audiences/");
        println!("{check} wrote dif/config.yaml");
        println!("{check} wrote dif/.gitignore");
        println!("{check} wrote dif/surfaces/{surface}.md");
        println!("{check} wrote dif/audiences/locale.ts");
        println!("{check} wrote dif/audiences/device_type.ts");
        if mode == EventsMode::Custom {
            println!("{check} created dif/events/");
            println!("{check} wrote dif/events/exposure.ts");
            println!("{check} wrote dif/events/track.ts");
        }
        if sel.claude {
            println!("{check} {CLAUDE_SKILLS_LINE}");
        }
        if sel.cursor {
            println!("{check} wrote {CURSOR_MDC_PATH}");
        }
    }
    if sel.claude {
        println!("{check} merged dif guidance into CLAUDE.md");
    }
    if sel.agents_skills() {
        println!("{check} wrote {AGENTS_SKILLS_DIR}/ (the same dif skills)");
    }
    if sel.general || sel.codex {
        println!("{check} merged dif guidance into AGENTS.md");
    }
    if sel.copilot {
        println!("{check} merged dif guidance into {COPILOT_INSTRUCTIONS_PATH}");
    }
    println!();
    println!("next steps:");
    for (i, step) in next.iter().enumerate() {
        println!("  {}. {step}", i + 1);
    }
}

/// Render the default `config.yaml` as a string with helpful inline comments.
///
/// We do not serialize from the `Config` struct because serde_yaml strips
/// comments, and the comments are the difference between a config file that
/// teaches a first-time user and one that confuses them.
fn default_config_yaml(
    project: &str,
    surface: &str,
    mode: EventsMode,
    key: Option<&str>,
    cloud_url: &str,
    project_type: &[ProjectType],
    features: Features,
) -> String {
    // The events block (comment + mapping) is rendered by dif-core so `dif init`
    // and `dif connect` stay byte-for-byte in agreement.
    let events_block = match mode {
        EventsMode::Cloud => render_events_block(EventsMode::Cloud, Some(cloud_url), key),
        EventsMode::Custom => render_events_block(EventsMode::Custom, None, None),
    };
    let project_type_block = if project_type.is_empty() {
        String::new()
    } else {
        let kinds: Vec<&str> = project_type.iter().map(|t| t.as_str()).collect();
        format!(
            "\n# Kinds of project: marketing, app, ecommerce.\nproject_type: [{}]\n",
            kinds.join(", ")
        )
    };
    // All-on stays implicit, so older configs re-run without a collision.
    let features_block = if features == Features::default() {
        String::new()
    } else {
        let Features {
            analytics,
            flags,
            experiments,
        } = features;
        format!(
            "\n# dif features in use. A missing key means true.\nfeatures:\n  analytics: {analytics}\n  flags: {flags}\n  experiments: {experiments}\n"
        )
    };
    format!(
        "# dif.sh project config. Checked in. Edit by hand or re-run `dif init`.

project: {project}
default_surface: {surface}
{project_type_block}{features_block}
# Audience attribute schema. The audience predicate language is closed over
# this set — anything not declared here is a validation error. Each entry
# must have a matching resolver at `dif/audiences/<name>.ts`. Run
# `dif scaffold-audiences` to pull in starters.
audience_attributes:
  - name: locale
    type: string
  - name: device_type
    type: enum
    values: [mobile, tablet, desktop]

# How users are bucketed.
bucketing:
  id: user_id
  fallback: anon_cookie

{events_block}

build:
  out: dif/generated
"
    )
}

/// Default audience resolver for the user's browser locale. Treated as
/// user-owned the moment it's scaffolded — `dif init --force` will overwrite,
/// but normal updates leave it alone.
pub(crate) const DEFAULT_LOCALE_TS: &str =
    "// dif/audiences/locale.ts — resolve the browser's UI locale (e.g. \"en-US\").
//
// Returns null on the server (no `navigator`); audience predicates referencing
// `locale` therefore fail closed during SSR, which is the correct behavior.
//
// Edit this file freely — once scaffolded, dif treats it as yours. Update the
// matching `audience_attributes` entry in dif/config.yaml if you change the
// return type.
export default function resolve(): string | null {
  if (typeof navigator === \"undefined\") return null;
  return navigator.language ?? null;
}
";

/// Default audience resolver for the user's device class. Breakpoints (640 /
/// 1024 px) match the most common CSS defaults; tune for your design system.
pub(crate) const DEFAULT_DEVICE_TYPE_TS: &str =
    "// dif/audiences/device_type.ts — bucket users by viewport class.
//
// Returns null on the server (no `window`). Tweak the breakpoints to match
// your design system; the return type union must stay in sync with
// `audience_attributes.values` in dif/config.yaml.
export default function resolve(): \"mobile\" | \"tablet\" | \"desktop\" | null {
  if (typeof window === \"undefined\") return null;
  if (window.matchMedia(\"(max-width: 640px)\").matches) return \"mobile\";
  if (window.matchMedia(\"(max-width: 1024px)\").matches) return \"tablet\";
  return \"desktop\";
}
";

/// Custom-mode exposure handler. Scaffolded only when `dif init` chooses custom
/// events. User-owned the moment it lands — mirrors the audience resolvers.
pub(crate) const DEFAULT_EXPOSURE_TS: &str =
    "// dif/events/exposure.ts — deliver one exposure event.
//
// dif calls this once per (experiment, user) per page load, at render time. Do
// whatever you like: forward to Amplitude, Mixpanel, Segment, a webhook, your
// own backend. Keep it non-throwing — analytics must never crash a render.
//
// Edit freely — once scaffolded, dif treats this file as yours.
import type { ExposureEvent } from \"@dif.sh/sdk\";

export default function exposure(event: ExposureEvent): void {
  // Example (Amplitude):
  //   amplitude.track(\"dif.exposure\", {
  //     experiment: event.experiment,
  //     variant: event.variant,
  //   });
  if (typeof console !== \"undefined\") console.debug(\"[dif] exposure\", event);
}
";

/// Custom-mode track handler. Scaffolded alongside `exposure.ts` in custom mode.
pub(crate) const DEFAULT_TRACK_TS: &str = "// dif/events/track.ts — deliver one metric event.
//
// dif calls this every time your app calls dif.track(...). Forward the metric
// to your analytics tool of choice. Keep it non-throwing.
//
// Edit freely — once scaffolded, dif treats this file as yours.
import type { MetricEvent } from \"@dif.sh/sdk\";

export default function track(event: MetricEvent): void {
  // Example (Mixpanel):
  //   mixpanel.track(event.metric, { value: event.value, ...event.props });
  if (typeof console !== \"undefined\") console.debug(\"[dif] track\", event);
}
";

/// Render the stub surface markdown for a freshly-created surface.
fn default_surface_md(surface: &str) -> String {
    format!(
        "# Surface: {surface}

(Describe this surface in a sentence or two. Where is it in the app?
Who sees it? Anything an agent should know before drafting an
experiment for it?)

## Known landmines

(Vendor DOM you can't touch, regulated regions, race conditions —
anything that's bitten a previous test on this surface. One bullet per.)

## Learnings

(One line per concluded test, appended automatically by `dif conclude`.)
"
    )
}

// -- agent onboarding files --------------------------------------------------
//
// CLAUDE.md, AGENTS.md, .cursorrules at the project root plus the Claude Code
// skills under `.claude/skills/`. The content lives under `assets/` so it can
// be edited as ordinary markdown; `include_str!` bakes it into the binary at
// compile time so `dif init` writes the same bytes regardless of where it
// runs.
//
// `cursorrules.txt` in `assets/` is intentionally not a dotfile — `cargo
// package`'s defaults exclude some dotfiles, and we'd rather not depend on
// that detail. The leading dot is added at write time.

pub(crate) const CLAUDE_MD: &str = include_str!("../../assets/CLAUDE.md");
pub(crate) const AGENTS_MD: &str = include_str!("../../assets/AGENTS.md");
pub(crate) const CURSORRULES: &str = include_str!("../../assets/cursorrules.txt");
pub(crate) const SKILL_AUTHOR: &str =
    include_str!("../../assets/claude/skills/dif-author-experiment/SKILL.md");
pub(crate) const SKILL_AUTHOR_FRONTMATTER: &str =
    include_str!("../../assets/claude/skills/dif-author-experiment/references/frontmatter.md");
pub(crate) const SKILL_AUTHOR_ERRORS: &str = include_str!(
    "../../assets/claude/skills/dif-author-experiment/references/validation-errors.md"
);
pub(crate) const SKILL_AUTHOR_AUDIENCES: &str =
    include_str!("../../assets/claude/skills/dif-author-experiment/references/audiences.md");
pub(crate) const SKILL_CONCLUDE: &str =
    include_str!("../../assets/claude/skills/dif-conclude-experiment/SKILL.md");
pub(crate) const SKILL_CONCLUDE_CLOUD_API: &str =
    include_str!("../../assets/claude/skills/dif-conclude-experiment/references/cloud-api.md");
pub(crate) const SKILL_CONNECT_CLOUD: &str =
    include_str!("../../assets/claude/skills/dif-connect-cloud/SKILL.md");
pub(crate) const SKILL_GENERATE_SURFACES: &str =
    include_str!("../../assets/claude/skills/dif-generate-surfaces/SKILL.md");
pub(crate) const SKILL_RECORD_OBSERVATION: &str =
    include_str!("../../assets/claude/skills/dif-record-observation/SKILL.md");
pub(crate) const SKILL_SETUP_ANALYTICS: &str =
    include_str!("../../assets/claude/skills/dif-setup-analytics/SKILL.md");
pub(crate) const SKILL_SETUP_ANALYTICS_INSTALL: &str =
    include_str!("../../assets/claude/skills/dif-setup-analytics/references/install-paths.md");
pub(crate) const SKILL_SETUP_ANALYTICS_NAMING: &str =
    include_str!("../../assets/claude/skills/dif-setup-analytics/references/event-naming.md");
pub(crate) const SKILL_SETUP_ANALYTICS_TROUBLESHOOTING: &str =
    include_str!("../../assets/claude/skills/dif-setup-analytics/references/troubleshooting.md");
pub(crate) const SKILL_TRIAGE: &str =
    include_str!("../../assets/claude/skills/dif-triage-experiments/SKILL.md");
pub(crate) const SKILL_TRIAGE_CLOUD_API: &str =
    include_str!("../../assets/claude/skills/dif-triage-experiments/references/cloud-api.md");

/// Paths (relative to the workspace root) written for the `claude` target:
/// the CLAUDE.md orientation file plus the `.claude/skills/dif-*` directories.
/// Used by `report_success` for the JSON `created[]` array and by tests.
pub(crate) const CLAUDE_FILE_PATHS: &[&str] = &[
    "CLAUDE.md",
    ".claude/skills/dif-author-experiment/SKILL.md",
    ".claude/skills/dif-author-experiment/references/frontmatter.md",
    ".claude/skills/dif-author-experiment/references/validation-errors.md",
    ".claude/skills/dif-author-experiment/references/audiences.md",
    ".claude/skills/dif-conclude-experiment/SKILL.md",
    ".claude/skills/dif-conclude-experiment/references/cloud-api.md",
    ".claude/skills/dif-connect-cloud/SKILL.md",
    ".claude/skills/dif-generate-surfaces/SKILL.md",
    ".claude/skills/dif-record-observation/SKILL.md",
    ".claude/skills/dif-setup-analytics/SKILL.md",
    ".claude/skills/dif-setup-analytics/references/install-paths.md",
    ".claude/skills/dif-setup-analytics/references/event-naming.md",
    ".claude/skills/dif-setup-analytics/references/troubleshooting.md",
    ".claude/skills/dif-triage-experiments/SKILL.md",
    ".claude/skills/dif-triage-experiments/references/cloud-api.md",
];

/// Success line text for the Claude Code skills.
const CLAUDE_SKILLS_LINE: &str = concat!(
    "wrote .claude/skills/ (dif-author-experiment, dif-conclude-experiment, ",
    "dif-connect-cloud, dif-generate-surfaces, dif-record-observation, ",
    "dif-setup-analytics, ",
    "dif-triage-experiments)"
);

const CLAUDE_SKILLS_DIR: &str = ".claude/skills";
const AGENTS_SKILLS_DIR: &str = ".agents/skills";

/// Path written for the `general` target: the model-agnostic AGENTS.md.
pub(crate) const GENERAL_FILE_PATHS: &[&str] = &["AGENTS.md"];

/// Path written for the `cursor` target: Cursor's project rule.
pub(crate) const CURSOR_FILE_PATHS: &[&str] = &[CURSOR_MDC_PATH];

/// Path written for the `copilot` target: GitHub Copilot's repo instructions.
pub(crate) const COPILOT_FILE_PATHS: &[&str] = &[COPILOT_INSTRUCTIONS_PATH];

/// Cursor project rule. dif-namespaced, so it's written verbatim.
pub(crate) const CURSOR_MDC_PATH: &str = ".cursor/rules/dif.mdc";

/// GitHub Copilot repository instructions. Co-owned, so dif writes a managed block.
pub(crate) const COPILOT_INSTRUCTIONS_PATH: &str = ".github/copilot-instructions.md";

/// Cursor's legacy single-file rules. Never created; a dif block already in one
/// (written by dif ≤ 0.6.1) is refreshed so it doesn't go stale.
const LEGACY_CURSORRULES_PATH: &str = ".cursorrules";

/// What Cursor's agent reads to decide whether to load the rule on its own.
const CURSOR_RULE_DESCRIPTION: &str = "dif analytics, feature flags and A/B experiments in this repo are dif.sh files under dif/. Use when adding analytics or tracking events, reading experiment results, adding, ramping, gating, or removing a feature flag or experiment, or when editing anything under dif/.";

/// The Cursor project rule: MDC frontmatter over the same guidance as the
/// legacy `.cursorrules` block. `description` with `alwaysApply: false` makes it
/// agent-requested (pulled in when a task is about flags or experiments), and
/// `globs` auto-attaches it whenever a file under `dif/` is in context.
pub(crate) fn cursor_mdc() -> String {
    let v = env!("CARGO_PKG_VERSION");
    format!(
        "---\ndescription: {CURSOR_RULE_DESCRIPTION}\nglobs: dif/**\nalwaysApply: false\n---\n\n<!-- generated by dif v{v}; regenerate with `dif init --agents-only` -->\n\n{CURSORRULES}"
    )
}

/// True when `path` exists and already holds exactly `content`.
fn file_matches(path: &Path, content: &str) -> bool {
    std::fs::read(path).is_ok_and(|existing| existing == content.as_bytes())
}

/// Markers that delimit dif's managed block inside a co-owned file. Everything
/// between them is dif's to rewrite on each `init`; everything outside is the
/// user's and is never touched.
const MD_BLOCK_START: &str = "<!-- dif:start -->";
const MD_BLOCK_END: &str = "<!-- dif:end -->";
const HASH_BLOCK_START: &str = "# dif:start";
const HASH_BLOCK_END: &str = "# dif:end";

/// A file whose dif content is written as a managed block and merged into
/// whatever the user already has, rather than overwriting the whole file.
struct ManagedFile {
    path: PathBuf,
    block: String,
    start: &'static str,
    end: &'static str,
}

/// Insert or refresh dif's managed block without disturbing the user's own
/// content. Three cases:
///   - file empty/absent → the block becomes the whole file.
///   - markers present    → replace just the delimited region (idempotent refresh).
///   - markers absent      → append the block, preserving everything above it.
fn merge_managed_block(existing: &str, block: &str, start: &str, end: &str) -> String {
    let region = format!("{start}\n{block}{end}\n");
    if existing.trim().is_empty() {
        return region;
    }
    // Anchor on the LAST start marker rather than the first. A stray,
    // unterminated start marker earlier in the file (e.g. left behind by an
    // interrupted previous run — see the append-fallback below) must never be
    // paired with an end marker that actually belongs to a later, well-formed
    // block: doing so would treat everything between them as dif's to
    // rewrite, silently deleting real user content that happened to sit in
    // between. Keying off the last start marker's own matching end sidesteps
    // that mismatch entirely.
    if let Some(s) = existing.rfind(start) {
        if let Some(rel) = existing[s..].find(end) {
            let e = s + rel + end.len();
            let mut out = String::with_capacity(existing.len() + region.len());
            out.push_str(&existing[..s]);
            out.push_str(region.trim_end_matches('\n'));
            out.push_str(&existing[e..]);
            return out;
        }
    }
    // No managed block yet (or only a stray/unterminated start marker) —
    // append a fresh one, preserving everything already in the file. The
    // stray marker (if any) is left in place; it's inert prose from here on.
    let mut out = existing.to_string();
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out.push('\n');
    out.push_str(&region);
    out
}

/// Merge dif's block into one co-owned file.
/// Returns true when the file changed.
fn write_managed(mf: &ManagedFile) -> Result<bool, CmdError> {
    if let Some(parent) = mf.path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let existing = std::fs::read_to_string(&mf.path).unwrap_or_default();
    let merged = merge_managed_block(&existing, &mf.block, mf.start, mf.end);
    if merged == existing && mf.path.exists() {
        return Ok(false);
    }
    std::fs::write(&mf.path, merged)
        .map_err(|e| CmdError::OtherOwned(format!("failed to write {}: {e}", mf.path.display())))?;
    Ok(true)
}

/// The co-owned agent files (CLAUDE.md, AGENTS.md, .github/copilot-instructions.md,
/// and a legacy .cursorrules that already has a dif block), each carrying dif's
/// guidance inside a managed block stamped with the crate version so a user can
/// detect drift between their scaffolded files and the binary. Only the files
/// whose target is selected are returned.
fn agent_merge_files(cwd: &Path, sel: AgentSelection) -> Vec<ManagedFile> {
    let v = env!("CARGO_PKG_VERSION");
    let md_stamp =
        format!("<!-- generated by dif v{v}; refresh with `dif init --agents-only` -->\n\n");
    let hash_stamp = format!("# generated by dif v{v}; refresh with `dif init --agents-only`\n\n");
    let mut files = Vec::new();
    if sel.claude {
        files.push(ManagedFile {
            path: cwd.join("CLAUDE.md"),
            block: format!("{md_stamp}{CLAUDE_MD}"),
            start: MD_BLOCK_START,
            end: MD_BLOCK_END,
        });
    }
    if sel.general || sel.codex {
        files.push(ManagedFile {
            path: cwd.join("AGENTS.md"),
            block: format!("{md_stamp}{AGENTS_MD}"),
            start: MD_BLOCK_START,
            end: MD_BLOCK_END,
        });
    }
    if sel.cursor {
        // Cursor reads `.cursor/rules/dif.mdc`, written as a plain file. Only
        // refresh a legacy `.cursorrules` block an older dif already put there,
        // so it can't go stale; never start a new one.
        let legacy = cwd.join(LEGACY_CURSORRULES_PATH);
        let has_dif_block = std::fs::read_to_string(&legacy)
            .is_ok_and(|existing| existing.contains(HASH_BLOCK_START));
        if has_dif_block {
            files.push(ManagedFile {
                path: legacy,
                block: format!("{hash_stamp}{CURSORRULES}"),
                start: HASH_BLOCK_START,
                end: HASH_BLOCK_END,
            });
        }
    }
    if sel.copilot {
        files.push(ManagedFile {
            path: cwd.join(COPILOT_INSTRUCTIONS_PATH),
            block: format!("{md_stamp}{AGENTS_MD}"),
            start: MD_BLOCK_START,
            end: MD_BLOCK_END,
        });
    }
    files
}

/// The dif-namespaced skill files under `<cwd>/<skills_dir>/dif-*/`. They are
/// written verbatim (and collision-guarded) rather than merged.
fn agent_skill_files(cwd: &Path, skills_dir: &str) -> Vec<(PathBuf, String)> {
    let skill = |name: &str| cwd.join(skills_dir).join(name);
    let author = skill("dif-author-experiment");
    let conclude = skill("dif-conclude-experiment");
    let connect = skill("dif-connect-cloud");
    let generate = skill("dif-generate-surfaces");
    let record = skill("dif-record-observation");
    let setup = skill("dif-setup-analytics");
    let triage = skill("dif-triage-experiments");

    vec![
        (author.join("SKILL.md"), SKILL_AUTHOR.to_string()),
        (
            author.join("references").join("frontmatter.md"),
            SKILL_AUTHOR_FRONTMATTER.to_string(),
        ),
        (
            author.join("references").join("validation-errors.md"),
            SKILL_AUTHOR_ERRORS.to_string(),
        ),
        (
            author.join("references").join("audiences.md"),
            SKILL_AUTHOR_AUDIENCES.to_string(),
        ),
        (conclude.join("SKILL.md"), SKILL_CONCLUDE.to_string()),
        (
            conclude.join("references").join("cloud-api.md"),
            SKILL_CONCLUDE_CLOUD_API.to_string(),
        ),
        (connect.join("SKILL.md"), SKILL_CONNECT_CLOUD.to_string()),
        (
            generate.join("SKILL.md"),
            SKILL_GENERATE_SURFACES.to_string(),
        ),
        (
            record.join("SKILL.md"),
            SKILL_RECORD_OBSERVATION.to_string(),
        ),
        (setup.join("SKILL.md"), SKILL_SETUP_ANALYTICS.to_string()),
        (
            setup.join("references").join("install-paths.md"),
            SKILL_SETUP_ANALYTICS_INSTALL.to_string(),
        ),
        (
            setup.join("references").join("event-naming.md"),
            SKILL_SETUP_ANALYTICS_NAMING.to_string(),
        ),
        (
            setup.join("references").join("troubleshooting.md"),
            SKILL_SETUP_ANALYTICS_TROUBLESHOOTING.to_string(),
        ),
        (triage.join("SKILL.md"), SKILL_TRIAGE.to_string()),
        (
            triage.join("references").join("cloud-api.md"),
            SKILL_TRIAGE_CLOUD_API.to_string(),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use dif_core::config::{Config, Features, ProjectType};
    use dif_core::parse::parse_surface_str;

    #[test]
    fn emitted_config_parses_as_config() {
        let yaml = default_config_yaml(
            "acme-shop",
            "home",
            EventsMode::Cloud,
            None,
            DEFAULT_CLOUD_URL,
            &[],
            Features::default(),
        );
        let config: Config = serde_yaml::from_str(&yaml).expect("config parses");
        assert_eq!(config.project, "acme-shop");
        assert_eq!(config.default_surface, "home");
        assert_eq!(config.bucketing.id, "user_id");
        assert_eq!(config.bucketing.fallback, "anon_cookie");
        assert_eq!(config.events().mode, EventsMode::Cloud);
        assert_eq!(config.events().url.as_deref(), Some("https://cloud.dif.sh"));
        // No key unless `--key` was passed.
        assert!(config.events().key.is_none());
        // No legacy exposure block in a freshly-scaffolded config.
        assert!(config.exposure.is_none());
        let names: Vec<&str> = config
            .audience_attributes
            .iter()
            .map(|a| a.name.as_str())
            .collect();
        assert_eq!(names, vec!["locale", "device_type"]);
    }

    #[test]
    fn emitted_config_with_key_records_it() {
        let yaml = default_config_yaml(
            "acme-shop",
            "home",
            EventsMode::Cloud,
            Some("dif_pk_live_xyz"),
            DEFAULT_CLOUD_URL,
            &[],
            Features::default(),
        );
        let config: Config = serde_yaml::from_str(&yaml).expect("config parses");
        assert_eq!(config.events().mode, EventsMode::Cloud);
        assert_eq!(config.events().key.as_deref(), Some("dif_pk_live_xyz"));
        assert!(yaml.contains("  key: dif_pk_live_xyz"));
    }

    #[test]
    fn emitted_custom_config_parses_as_custom() {
        let yaml = default_config_yaml(
            "acme-shop",
            "home",
            EventsMode::Custom,
            None,
            DEFAULT_CLOUD_URL,
            &[],
            Features::default(),
        );
        let config: Config = serde_yaml::from_str(&yaml).expect("config parses");
        assert_eq!(config.events().mode, EventsMode::Custom);
        assert!(config.events().url.is_none());
    }

    #[test]
    fn scaffolded_audience_files_contain_resolver_default_export() {
        assert!(DEFAULT_LOCALE_TS.contains("export default function resolve"));
        assert!(DEFAULT_LOCALE_TS.contains("navigator.language"));
        assert!(DEFAULT_DEVICE_TYPE_TS.contains("export default function resolve"));
        assert!(DEFAULT_DEVICE_TYPE_TS.contains("matchMedia"));
    }

    #[test]
    fn scaffolded_event_files_contain_handler_default_export() {
        assert!(DEFAULT_EXPOSURE_TS.contains("export default function exposure"));
        assert!(DEFAULT_EXPOSURE_TS.contains("ExposureEvent"));
        assert!(DEFAULT_TRACK_TS.contains("export default function track"));
        assert!(DEFAULT_TRACK_TS.contains("MetricEvent"));
    }

    #[test]
    fn emitted_surface_stub_parses_as_surface() {
        let md = default_surface_md("checkout");
        let surface = parse_surface_str(&md, "checkout").expect("surface parses");
        assert_eq!(surface.id, "checkout");
        // The stub has zero real learnings (the parenthetical hint is not a
        // bullet, so the parser ignores it).
        assert!(surface.learnings.is_empty());
    }

    #[test]
    fn scaffolds_agent_files_by_default() {
        let tmp = tempfile::TempDir::new().unwrap();
        let _ = run_in(
            tmp.path(),
            Args {
                surface: None,
                events: None,
                agents: None,
                key: None,
                force: false,
                no_agent_files: false,
                agents_only: false,
                ..default_args()
            },
            EventsMode::Cloud,
            true,
        )
        .expect("init");
        for rel in CLAUDE_FILE_PATHS
            .iter()
            .chain(GENERAL_FILE_PATHS)
            .chain(CURSOR_FILE_PATHS)
            .chain(COPILOT_FILE_PATHS)
        {
            let p = tmp.path().join(rel);
            assert!(p.exists(), "missing scaffolded file: {rel}");
            let content = std::fs::read_to_string(&p).unwrap();
            assert!(!content.is_empty(), "empty scaffolded file: {rel}");
        }
        // Top-level files carry the version stamp so users can detect skew.
        let v = env!("CARGO_PKG_VERSION");
        for rel in [
            "CLAUDE.md",
            "AGENTS.md",
            CURSOR_MDC_PATH,
            COPILOT_INSTRUCTIONS_PATH,
        ] {
            let content = std::fs::read_to_string(tmp.path().join(rel)).unwrap();
            assert!(
                content.contains(&format!("generated by dif v{v}")),
                "{rel} missing version stamp"
            );
        }
        // Cursor gets the project rule; the legacy single file is never created.
        assert!(
            !tmp.path().join(LEGACY_CURSORRULES_PATH).exists(),
            "a new .cursorrules should never be created"
        );
    }

    #[test]
    fn no_agent_files_flag_suppresses_them() {
        let tmp = tempfile::TempDir::new().unwrap();
        let _ = run_in(
            tmp.path(),
            Args {
                surface: None,
                events: None,
                agents: None,
                key: None,
                force: false,
                no_agent_files: true,
                agents_only: false,
                ..default_args()
            },
            EventsMode::Cloud,
            true,
        )
        .expect("init");
        for rel in CLAUDE_FILE_PATHS
            .iter()
            .chain(GENERAL_FILE_PATHS)
            .chain(CURSOR_FILE_PATHS)
        {
            let p = tmp.path().join(rel);
            assert!(!p.exists(), "unexpected scaffolded file: {rel}");
        }
        // The non-agent scaffold still wrote.
        assert!(tmp.path().join("dif/config.yaml").exists());
        assert!(tmp.path().join("dif/surfaces/home.md").exists());
        assert!(tmp.path().join("dif/audiences/locale.ts").exists());
    }

    #[test]
    fn cloud_mode_scaffolds_no_event_files() {
        let tmp = tempfile::TempDir::new().unwrap();
        let _ = run_in(
            tmp.path(),
            Args {
                surface: None,
                events: None,
                agents: None,
                key: None,
                force: false,
                no_agent_files: true,
                agents_only: false,
                ..default_args()
            },
            EventsMode::Cloud,
            true,
        )
        .expect("init");
        assert!(!tmp.path().join("dif/events").exists());
        let config = std::fs::read_to_string(tmp.path().join("dif/config.yaml")).unwrap();
        assert!(config.contains("mode: cloud"));
        assert!(config.contains("url: https://cloud.dif.sh"));
    }

    #[test]
    fn key_flag_writes_key_into_config() {
        let tmp = tempfile::TempDir::new().unwrap();
        let _ = run_in(
            tmp.path(),
            Args {
                surface: None,
                events: None,
                key: Some("dif_pk_live_xyz".into()),
                agents: None,
                force: false,
                no_agent_files: true,
                agents_only: false,
                ..default_args()
            },
            EventsMode::Cloud,
            true,
        )
        .expect("init --key");
        let config = std::fs::read_to_string(tmp.path().join("dif/config.yaml")).unwrap();
        assert!(config.contains("mode: cloud"));
        assert!(config.contains("key: dif_pk_live_xyz"));
        let parsed: Config = serde_yaml::from_str(&config).unwrap();
        assert_eq!(parsed.events().key.as_deref(), Some("dif_pk_live_xyz"));
    }

    #[test]
    fn resolve_events_mode_key_implies_cloud() {
        // json=true keeps this non-interactive (no TTY prompt).
        assert_eq!(resolve_events_mode(None, true).unwrap(), EventsMode::Cloud);
    }

    #[test]
    fn resolve_events_mode_key_with_custom_is_error() {
        assert!(resolve_events_mode(Some(EventsModeArg::Custom), true).is_err());
    }

    #[test]
    fn resolve_events_mode_explicit_flags_without_key() {
        assert_eq!(
            resolve_events_mode(Some(EventsModeArg::Custom), false).unwrap(),
            EventsMode::Custom
        );
        assert_eq!(resolve_events_mode(None, false).unwrap(), EventsMode::Cloud);
    }

    #[test]
    fn custom_mode_scaffolds_event_files() {
        let tmp = tempfile::TempDir::new().unwrap();
        let _ = run_in(
            tmp.path(),
            Args {
                surface: None,
                events: None,
                agents: None,
                key: None,
                force: false,
                no_agent_files: true,
                agents_only: false,
                ..default_args()
            },
            EventsMode::Custom,
            true,
        )
        .expect("init");
        let exposure = tmp.path().join("dif/events/exposure.ts");
        let track = tmp.path().join("dif/events/track.ts");
        assert!(exposure.exists(), "exposure.ts not scaffolded");
        assert!(track.exists(), "track.ts not scaffolded");
        assert!(std::fs::read_to_string(&exposure)
            .unwrap()
            .contains("export default function exposure"));
        assert!(std::fs::read_to_string(&track)
            .unwrap()
            .contains("export default function track"));
        // The audience scaffold still lands.
        assert!(tmp.path().join("dif/audiences/locale.ts").exists());
        let config = std::fs::read_to_string(tmp.path().join("dif/config.yaml")).unwrap();
        assert!(config.contains("mode: custom"));
    }

    #[test]
    fn merge_preserves_existing_user_content() {
        let tmp = tempfile::TempDir::new().unwrap();
        let claude = tmp.path().join("CLAUDE.md");
        std::fs::write(
            &claude,
            "# My project\n\nHand-written notes the user pasted.\n",
        )
        .unwrap();

        // A bare pre-existing CLAUDE.md must NOT block init (the bug we're fixing).
        let _ = run_in(
            tmp.path(),
            Args {
                surface: None,
                events: None,
                agents: None,
                key: None,
                force: false,
                no_agent_files: false,
                agents_only: false,
                ..default_args()
            },
            EventsMode::Cloud,
            true,
        )
        .expect("init should succeed despite a pre-existing CLAUDE.md");

        let merged = std::fs::read_to_string(&claude).unwrap();
        assert!(
            merged.contains("Hand-written notes the user pasted."),
            "user content was clobbered"
        );
        assert!(merged.contains(MD_BLOCK_START) && merged.contains(MD_BLOCK_END));
        assert!(merged.contains("generated by dif v"));
        // The structural scaffold still landed (no collision on a bare CLAUDE.md).
        assert!(tmp.path().join("dif/config.yaml").exists());
    }

    #[test]
    fn merge_is_idempotent() {
        let tmp = tempfile::TempDir::new().unwrap();
        let claude = tmp.path().join("CLAUDE.md");
        std::fs::write(&claude, "User notes.\n").unwrap();

        // --force on the re-run bypasses the structural collision so the merge path runs twice.
        let args = || Args {
            surface: None,
            events: None,
            agents: None,
            key: None,
            force: true,
            no_agent_files: false,
            agents_only: false,
            ..default_args()
        };
        let _ = run_in(tmp.path(), args(), EventsMode::Cloud, true).expect("first");
        let _ = run_in(tmp.path(), args(), EventsMode::Cloud, true).expect("second");

        let merged = std::fs::read_to_string(&claude).unwrap();
        assert_eq!(
            merged.matches(MD_BLOCK_START).count(),
            1,
            "managed block duplicated on re-run"
        );
        assert_eq!(merged.matches(MD_BLOCK_END).count(), 1);
        assert!(
            merged.contains("User notes."),
            "user content lost on refresh"
        );
    }

    #[test]
    fn stray_start_marker_without_end_does_not_swallow_content_on_second_run() {
        // Regression test: a start marker with no matching end (e.g. left
        // behind by an interrupted previous run, or hand-edited) used to be
        // mis-paired on the SECOND run with an end marker that actually
        // belonged to a different, later block — swallowing everything in
        // between, including real user content.
        let start = MD_BLOCK_START;
        let end = MD_BLOCK_END;
        let block = "DIF BLOCK CONTENT\n";

        let existing =
            format!("Top notes.\n{start}\nBottom notes the user wrote after the stray marker.\n");

        // First run: no end anywhere in the file — falls back to appending a
        // fresh, complete block. This leaves TWO start markers and ONE end
        // marker in the file (the stray one, plus the freshly appended one).
        let after_first = merge_managed_block(&existing, block, start, end);
        assert!(after_first.contains("Bottom notes the user wrote after the stray marker."));
        assert_eq!(after_first.matches(start).count(), 2);
        assert_eq!(after_first.matches(end).count(), 1);

        // Second run: must NOT treat the stray start as paired with the
        // far-away end belonging to the freshly appended block.
        let after_second = merge_managed_block(&after_first, block, start, end);
        assert!(
            after_second.contains("Bottom notes the user wrote after the stray marker."),
            "user content between the stray start and the later end was swallowed:\n{after_second}"
        );
        assert!(after_second.contains("Top notes."));
    }

    #[test]
    fn force_refreshes_block_without_destroying_user_content() {
        let tmp = tempfile::TempDir::new().unwrap();
        let claude = tmp.path().join("CLAUDE.md");
        // A stale managed block sandwiched between user content on both sides.
        std::fs::write(
            &claude,
            format!(
                "Top notes.\n\n{MD_BLOCK_START}\nOLD DIF CONTENT\n{MD_BLOCK_END}\n\nBottom notes.\n"
            ),
        )
        .unwrap();

        let _ = run_in(
            tmp.path(),
            Args {
                surface: None,
                events: None,
                agents: None,
                key: None,
                force: true,
                no_agent_files: false,
                agents_only: false,
                ..default_args()
            },
            EventsMode::Cloud,
            true,
        )
        .expect("init --force");

        let merged = std::fs::read_to_string(&claude).unwrap();
        assert!(
            merged.contains("Top notes."),
            "content above the block lost"
        );
        assert!(
            merged.contains("Bottom notes."),
            "content below the block lost"
        );
        assert!(
            !merged.contains("OLD DIF CONTENT"),
            "stale managed block was not refreshed"
        );
        assert!(merged.contains("generated by dif v"));
        assert_eq!(merged.matches(MD_BLOCK_START).count(), 1);
    }

    #[test]
    fn structural_collision_still_refuses_without_force() {
        let tmp = tempfile::TempDir::new().unwrap();
        // A pre-existing structural file must still cause a refusal.
        std::fs::create_dir_all(tmp.path().join("dif")).unwrap();
        std::fs::write(tmp.path().join("dif/config.yaml"), "project: x\n").unwrap();

        let _ = run_in(
            tmp.path(),
            Args {
                surface: None,
                events: None,
                agents: None,
                key: None,
                force: false,
                no_agent_files: false,
                agents_only: false,
                ..default_args()
            },
            EventsMode::Cloud,
            true,
        )
        .expect("init returns Ok with a non-zero exit code");

        // It bailed before writing anything new.
        assert!(
            !tmp.path().join("dif/audiences/locale.ts").exists(),
            "init should have refused on the structural collision"
        );
        assert!(!tmp.path().join("CLAUDE.md").exists());
    }

    // -- $HOME guard -----------------------------------------------------------

    #[test]
    fn refuses_to_init_home_directory() {
        let tmp = tempfile::TempDir::new().unwrap();
        let prev_home = std::env::var_os("HOME");
        std::env::set_var("HOME", tmp.path());

        let result = run_in(
            tmp.path(),
            Args {
                surface: None,
                events: None,
                agents: None,
                key: None,
                force: false,
                no_agent_files: false,
                agents_only: false,
                ..default_args()
            },
            EventsMode::Cloud,
            true,
        );

        match prev_home {
            Some(v) => std::env::set_var("HOME", v),
            None => std::env::remove_var("HOME"),
        }

        let code = result.expect("run_in should return Ok with a refusal exit code");
        assert_eq!(code, ExitCode::from(2));
        assert!(
            !tmp.path().join("dif/config.yaml").exists(),
            "init should have refused before writing anything"
        );
    }

    #[test]
    fn force_overrides_home_directory_refusal() {
        let tmp = tempfile::TempDir::new().unwrap();
        let prev_home = std::env::var_os("HOME");
        std::env::set_var("HOME", tmp.path());

        let result = run_in(
            tmp.path(),
            Args {
                surface: None,
                events: None,
                agents: None,
                key: None,
                force: true,
                no_agent_files: true,
                agents_only: false,
                ..default_args()
            },
            EventsMode::Cloud,
            true,
        );

        match prev_home {
            Some(v) => std::env::set_var("HOME", v),
            None => std::env::remove_var("HOME"),
        }

        let _ = result.expect("init --force should succeed even in $HOME");
        assert!(tmp.path().join("dif/config.yaml").exists());
    }

    // -- `--agents` selection -------------------------------------------------

    #[test]
    fn resolve_agents_defaults_to_all() {
        assert_eq!(resolve_agents(None, false).unwrap(), AgentSelection::ALL);
    }

    #[test]
    fn resolve_agents_no_agent_files_alias_is_none() {
        assert_eq!(resolve_agents(None, true).unwrap(), AgentSelection::NONE);
    }

    #[test]
    fn resolve_agents_explicit_none_is_none() {
        assert_eq!(
            resolve_agents(Some(vec![AgentTarget::None]), false).unwrap(),
            AgentSelection::NONE
        );
    }

    #[test]
    fn resolve_agents_selects_named_subset() {
        assert_eq!(
            resolve_agents(Some(vec![AgentTarget::Claude]), false).unwrap(),
            AgentSelection {
                claude: true,
                general: false,
                cursor: false,
                copilot: false,
                codex: false,
            }
        );
        assert_eq!(
            resolve_agents(Some(vec![AgentTarget::General, AgentTarget::Cursor]), false).unwrap(),
            AgentSelection {
                claude: false,
                general: true,
                cursor: true,
                copilot: false,
                codex: false,
            }
        );
        assert_eq!(
            resolve_agents(Some(vec![AgentTarget::Copilot]), false).unwrap(),
            AgentSelection {
                claude: false,
                general: false,
                cursor: false,
                copilot: true,
                codex: false,
            }
        );
    }

    #[test]
    fn resolve_agents_none_with_other_is_error() {
        assert!(resolve_agents(Some(vec![AgentTarget::None, AgentTarget::Claude]), false).is_err());
    }

    #[test]
    fn resolve_agents_empty_list_is_error() {
        assert!(resolve_agents(Some(vec![]), false).is_err());
    }

    #[test]
    fn agents_claude_only_writes_claude_files() {
        let tmp = tempfile::TempDir::new().unwrap();
        let _ = run_in(
            tmp.path(),
            Args {
                surface: None,
                events: None,
                key: None,
                agents: Some(vec![AgentTarget::Claude]),
                force: false,
                no_agent_files: false,
                agents_only: false,
                ..default_args()
            },
            EventsMode::Cloud,
            true,
        )
        .expect("init");
        assert!(tmp.path().join("CLAUDE.md").exists());
        assert!(tmp
            .path()
            .join(".claude/skills/dif-author-experiment/SKILL.md")
            .exists());
        assert!(!tmp.path().join("AGENTS.md").exists());
        assert!(!tmp.path().join(".cursorrules").exists());
    }

    #[test]
    fn agents_general_cursor_writes_those_only() {
        let tmp = tempfile::TempDir::new().unwrap();
        let _ = run_in(
            tmp.path(),
            Args {
                surface: None,
                events: None,
                key: None,
                agents: Some(vec![AgentTarget::General, AgentTarget::Cursor]),
                force: false,
                no_agent_files: false,
                agents_only: false,
                ..default_args()
            },
            EventsMode::Cloud,
            true,
        )
        .expect("init");
        assert!(tmp.path().join("AGENTS.md").exists());
        assert!(tmp.path().join(CURSOR_MDC_PATH).exists());
        assert!(!tmp.path().join(LEGACY_CURSORRULES_PATH).exists());
        assert!(!tmp.path().join(COPILOT_INSTRUCTIONS_PATH).exists());
        assert!(!tmp.path().join("CLAUDE.md").exists());
        assert!(!tmp
            .path()
            .join(".claude/skills/dif-author-experiment/SKILL.md")
            .exists());
    }

    #[test]
    fn agents_none_suppresses_all_agent_files() {
        let tmp = tempfile::TempDir::new().unwrap();
        let _ = run_in(
            tmp.path(),
            Args {
                surface: None,
                events: None,
                key: None,
                agents: Some(vec![AgentTarget::None]),
                force: false,
                no_agent_files: false,
                agents_only: false,
                ..default_args()
            },
            EventsMode::Cloud,
            true,
        )
        .expect("init");
        for rel in CLAUDE_FILE_PATHS
            .iter()
            .chain(GENERAL_FILE_PATHS)
            .chain(CURSOR_FILE_PATHS)
        {
            assert!(!tmp.path().join(rel).exists(), "unexpected: {rel}");
        }
        // The structural scaffold still lands.
        assert!(tmp.path().join("dif/config.yaml").exists());
        assert!(tmp.path().join("dif/audiences/locale.ts").exists());
    }

    #[test]
    fn agents_none_with_other_target_bails_without_writing() {
        let tmp = tempfile::TempDir::new().unwrap();
        let _ = run_in(
            tmp.path(),
            Args {
                surface: None,
                events: None,
                key: None,
                agents: Some(vec![AgentTarget::None, AgentTarget::Claude]),
                force: false,
                no_agent_files: false,
                agents_only: false,
                ..default_args()
            },
            EventsMode::Cloud,
            true,
        )
        .expect("returns Ok with a non-zero exit code");
        // Bailed on the usage error before writing anything.
        assert!(!tmp.path().join("dif/config.yaml").exists());
        assert!(!tmp.path().join("CLAUDE.md").exists());
    }

    #[test]
    fn resolve_agents_dedupes_repeated_values() {
        // Duplicates collapse to a single instance — the resolver is set-like.
        assert_eq!(
            resolve_agents(
                Some(vec![
                    AgentTarget::Claude,
                    AgentTarget::Claude,
                    AgentTarget::Claude
                ]),
                false
            )
            .unwrap(),
            AgentSelection {
                claude: true,
                general: false,
                cursor: false,
                copilot: false,
                codex: false,
            }
        );
    }

    #[test]
    fn codex_cursor_and_copilot_get_agents_skills() {
        for sel in [
            AgentSelection {
                codex: true,
                ..AgentSelection::NONE
            },
            AgentSelection {
                cursor: true,
                ..AgentSelection::NONE
            },
            AgentSelection {
                copilot: true,
                ..AgentSelection::NONE
            },
        ] {
            let paths = created_paths("home", sel, EventsMode::Cloud);
            assert!(paths.contains(&".agents/skills/dif-setup-analytics/SKILL.md".to_string()));
            assert!(!paths.iter().any(|p| p.starts_with(".claude/")));
        }
        let general = created_paths(
            "home",
            AgentSelection {
                general: true,
                ..AgentSelection::NONE
            },
            EventsMode::Cloud,
        );
        assert!(!general.iter().any(|p| p.starts_with(".agents/")));
    }

    #[test]
    fn created_paths_reflect_selection() {
        // Default (all agents, cloud events): every structural file, all three
        // agent groups, and no event files.
        let all = created_paths("home", AgentSelection::ALL, EventsMode::Cloud);
        assert!(all.contains(&"dif/config.yaml".to_string()));
        assert!(all.contains(&"CLAUDE.md".to_string()));
        assert!(all.contains(&"AGENTS.md".to_string()));
        assert!(all.contains(&CURSOR_MDC_PATH.to_string()));
        assert!(all.contains(&COPILOT_INSTRUCTIONS_PATH.to_string()));
        assert!(!all.contains(&LEGACY_CURSORRULES_PATH.to_string()));
        assert!(all
            .iter()
            .any(|p| p.starts_with(".claude/skills/dif-author-experiment")));
        assert!(!all.iter().any(|p| p.contains("events/")));

        // Claude-only: no AGENTS.md / Cursor rule / Copilot file; skills present.
        let claude = created_paths(
            "home",
            AgentSelection {
                claude: true,
                general: false,
                cursor: false,
                copilot: false,
                codex: false,
            },
            EventsMode::Cloud,
        );
        assert!(claude.contains(&"CLAUDE.md".to_string()));
        assert!(!claude.contains(&"AGENTS.md".to_string()));
        assert!(!claude.contains(&CURSOR_MDC_PATH.to_string()));
        assert!(!claude.contains(&COPILOT_INSTRUCTIONS_PATH.to_string()));

        // general + cursor with custom events: those two agent files, the event
        // handlers, and no Claude files.
        let gc = created_paths(
            "home",
            AgentSelection {
                claude: false,
                general: true,
                cursor: true,
                copilot: false,
                codex: false,
            },
            EventsMode::Custom,
        );
        assert!(gc.contains(&"AGENTS.md".to_string()));
        assert!(gc.contains(&CURSOR_MDC_PATH.to_string()));
        assert!(!gc.contains(&"CLAUDE.md".to_string()));
        assert!(!gc
            .iter()
            .any(|p| p.starts_with(".claude/skills/dif-author-experiment")));
        assert!(gc.contains(&"dif/events/exposure.ts".to_string()));
        assert!(gc.contains(&"dif/events/track.ts".to_string()));

        // `none`: structural files only, no agent files at all.
        let none = created_paths("home", AgentSelection::NONE, EventsMode::Cloud);
        assert!(none.contains(&"dif/config.yaml".to_string()));
        assert!(!none.contains(&"CLAUDE.md".to_string()));
        assert!(!none.contains(&"AGENTS.md".to_string()));
        assert!(!none.contains(&".cursorrules".to_string()));
    }

    /// Exercises the clap layer that `run_in` tests bypass: the `--agents`
    /// value-delimiter splitting, the `none` value, and the reciprocal
    /// `conflicts_with` against `--no-agent-files`. `Args` derives `clap::Args`,
    /// so we flatten it into a throwaway `Parser` to get `try_parse_from`.
    #[test]
    fn agents_flag_parsing_and_conflict() {
        use clap::Parser;

        #[derive(Parser)]
        struct TestCli {
            #[command(flatten)]
            args: Args,
        }

        // Comma-separated list splits into individual targets.
        let cli = TestCli::try_parse_from(["dif", "--agents", "claude,cursor"]).unwrap();
        assert_eq!(
            cli.args.agents,
            Some(vec![AgentTarget::Claude, AgentTarget::Cursor])
        );

        // Repeated flags accumulate.
        let cli =
            TestCli::try_parse_from(["dif", "--agents", "claude", "--agents", "general"]).unwrap();
        assert_eq!(
            cli.args.agents,
            Some(vec![AgentTarget::Claude, AgentTarget::General])
        );

        // `copilot` is a valid enum value.
        let cli = TestCli::try_parse_from(["dif", "--agents", "copilot,cursor"]).unwrap();
        assert_eq!(
            cli.args.agents,
            Some(vec![AgentTarget::Copilot, AgentTarget::Cursor])
        );

        // `none` is a valid enum value.
        let cli = TestCli::try_parse_from(["dif", "--agents", "none"]).unwrap();
        assert_eq!(cli.args.agents, Some(vec![AgentTarget::None]));

        // Omitted → None (downstream `resolve_agents` maps this to "all").
        let cli = TestCli::try_parse_from(["dif"]).unwrap();
        assert_eq!(cli.args.agents, None);

        // `--agents` and `--no-agent-files` are mutually exclusive at parse time.
        assert!(
            TestCli::try_parse_from(["dif", "--agents", "claude", "--no-agent-files"]).is_err(),
            "clap should reject --agents alongside --no-agent-files"
        );

        // An unknown target is rejected by the ValueEnum.
        assert!(
            TestCli::try_parse_from(["dif", "--agents", "bogus"]).is_err(),
            "clap should reject an unknown --agents value"
        );

        // Matching is case-sensitive by design (consistent with `--events`):
        // a capitalized variant is rejected, not silently accepted.
        assert!(
            TestCli::try_parse_from(["dif", "--agents", "Claude"]).is_err(),
            "clap should reject `Claude` — --agents is case-sensitive"
        );
    }

    #[test]
    fn skill_md_files_have_required_frontmatter() {
        for (name, content) in [
            ("dif-author-experiment", SKILL_AUTHOR),
            ("dif-conclude-experiment", SKILL_CONCLUDE),
            ("dif-connect-cloud", SKILL_CONNECT_CLOUD),
            ("dif-generate-surfaces", SKILL_GENERATE_SURFACES),
            ("dif-record-observation", SKILL_RECORD_OBSERVATION),
            ("dif-setup-analytics", SKILL_SETUP_ANALYTICS),
            ("dif-triage-experiments", SKILL_TRIAGE),
        ] {
            let frontmatter = extract_frontmatter(content)
                .unwrap_or_else(|| panic!("SKILL.md for {name} has no YAML frontmatter"));
            let parsed: serde_yaml::Value =
                serde_yaml::from_str(frontmatter).expect("frontmatter parses as YAML");
            let map = parsed.as_mapping().expect("frontmatter is a YAML mapping");
            assert_eq!(
                map.get(serde_yaml::Value::String("name".into()))
                    .and_then(|v| v.as_str()),
                Some(name),
                "{name} SKILL.md `name:` field must match directory name"
            );
            let desc = map
                .get(serde_yaml::Value::String("description".into()))
                .and_then(|v| v.as_str())
                .unwrap_or_else(|| panic!("{name} SKILL.md missing `description:` field"));
            // Trigger surface: the description is what Claude Code matches on
            // to decide whether to load the skill. Too-short descriptions
            // under-trigger.
            assert!(
                desc.len() > 80,
                "{name} description suspiciously short ({} chars); skills need an explicit trigger surface",
                desc.len()
            );
            assert!(
                desc.contains("dif"),
                "{name} description doesn't mention `dif`; trigger word missing"
            );
        }
    }

    #[test]
    fn extract_frontmatter_tolerates_crlf() {
        // Simulates what `include_str!` sees on Windows when `.gitattributes`
        // is missing and `core.autocrlf` rewrites checkouts to CRLF.
        let lf = "---\nname: x\ndescription: y\n---\n\n# body\n";
        let crlf = "---\r\nname: x\r\ndescription: y\r\n---\r\n\r\n# body\r\n";
        let mixed = "---\nname: x\r\ndescription: y\n---\r\n\n# body\n";

        let fm_lf = extract_frontmatter(lf).expect("LF");
        let fm_crlf = extract_frontmatter(crlf).expect("CRLF");
        let fm_mixed = extract_frontmatter(mixed).expect("mixed");

        for fm in [fm_lf, fm_crlf, fm_mixed] {
            assert!(
                fm.contains("name: x"),
                "frontmatter lost name field: {fm:?}"
            );
            assert!(fm.contains("description: y"));
            assert!(
                !fm.contains("# body"),
                "frontmatter leaked into body: {fm:?}"
            );
        }
    }

    /// Drift guard: every error code emitted by `dif-core::validate` must be
    /// documented in `references/validation-errors.md`. If you add a new code
    /// in validate.rs, also document it and append it to the list below. This
    /// test is the structural enforcement against doc rot.
    #[test]
    fn validation_errors_doc_lists_every_real_code() {
        let codes = [
            "E001", "E003", "E004", "E005", "E006", "E007", "E008", "E009", "E010", "E011", "E012",
            "E013", "E014", "E015", "E016", "E017", "E018", "E019", "E020", "E021", "W001", "W002",
            "W003", "W004", "W005", "W006", "W007", "W008", "W009",
        ];
        for code in codes {
            assert!(
                SKILL_AUTHOR_ERRORS.contains(code),
                "validation-errors.md is missing documentation for `{code}` — \
                 add a section for it, or remove `{code}` from `dif-core::validate` if obsolete."
            );
        }
    }

    #[test]
    fn cloud_api_reference_is_identical_in_both_skills() {
        assert!(
            !SKILL_CONCLUDE_CLOUD_API.trim().is_empty(),
            "cloud-api.md is empty"
        );
        assert_eq!(
            SKILL_CONCLUDE_CLOUD_API, SKILL_TRIAGE_CLOUD_API,
            "the two cloud-api.md copies differ; make them byte-identical"
        );
    }

    #[test]
    fn claude_target_writes_triage_skill_and_cloud_references() {
        let tmp = tempfile::TempDir::new().unwrap();
        let _ = run_in(tmp.path(), default_args(), EventsMode::Cloud, true).expect("init");
        for rel in [
            ".claude/skills/dif-conclude-experiment/references/cloud-api.md",
            ".claude/skills/dif-triage-experiments/SKILL.md",
            ".claude/skills/dif-triage-experiments/references/cloud-api.md",
        ] {
            assert!(
                tmp.path().join(rel).exists(),
                "missing scaffolded skill file: {rel}"
            );
            assert!(
                CLAUDE_FILE_PATHS.contains(&rel),
                "{rel} is missing from CLAUDE_FILE_PATHS"
            );
        }
    }

    #[test]
    fn success_line_names_every_written_skill() {
        let root = Path::new("repo");
        let skills = root.join(".claude").join("skills");
        for (path, _) in agent_skill_files(root, CLAUDE_SKILLS_DIR) {
            let rel = path
                .strip_prefix(&skills)
                .expect("skill file under .claude/skills");
            let dir = rel
                .iter()
                .next()
                .and_then(|d| d.to_str())
                .expect("skill dir name");
            assert!(
                CLAUDE_SKILLS_LINE.contains(dir),
                "success line does not name {dir}"
            );
        }
    }

    // -- re-runs + Cursor / Copilot targets ----------------------------------

    #[test]
    fn next_steps_lead_with_the_install_line() {
        let next = next_steps("home", Some("pnpm add @dif.sh/sdk"));
        assert_eq!(next[0], "pnpm add @dif.sh/sdk");
        assert!(next[1].starts_with("dif new <id> --surface home"));
        assert_eq!(next[2], "dif build");
        assert_eq!(next_steps("home", None).len(), 2);
    }

    fn default_args() -> Args {
        Args {
            surface: None,
            events: None,
            agents: None,
            key: None,
            force: false,
            no_agent_files: false,
            agents_only: false,
            framework: None,
            cloud_url: None,
            dashboard_url: None,
            project_type: None,
            features: None,
            yes: false,
            install: false,
        }
    }

    #[test]
    fn rerun_in_initialized_workspace_exits_zero() {
        let tmp = tempfile::TempDir::new().unwrap();
        let first = run_in(tmp.path(), default_args(), EventsMode::Cloud, true).expect("first");
        assert_eq!(first, ExitCode::from(0));

        // The user adds their own notes around dif's block between runs.
        let claude = tmp.path().join("CLAUDE.md");
        let existing = std::fs::read_to_string(&claude).unwrap();
        std::fs::write(&claude, format!("My notes.\n\n{existing}")).unwrap();

        let second = run_in(tmp.path(), default_args(), EventsMode::Cloud, true).expect("second");
        assert_eq!(
            second,
            ExitCode::from(0),
            "re-running init over unchanged dif-owned files must succeed"
        );
        let merged = std::fs::read_to_string(&claude).unwrap();
        assert!(merged.contains("My notes."));
        assert_eq!(merged.matches(MD_BLOCK_START).count(), 1);
    }

    #[test]
    fn rerun_over_a_config_without_features_block_exits_zero() {
        let tmp = tempfile::TempDir::new().unwrap();
        let _ = run_in(tmp.path(), default_args(), EventsMode::Cloud, true).expect("first");
        let config = tmp.path().join(paths::CONFIG_FILE);
        assert!(!std::fs::read_to_string(&config)
            .unwrap()
            .contains("features:"));

        let args = Args {
            features: Some(vec![
                "analytics".into(),
                "flags".into(),
                "experiments".into(),
            ]),
            ..default_args()
        };
        let second = run_in(tmp.path(), args, EventsMode::Cloud, true).expect("second");
        assert_eq!(second, ExitCode::from(0));
    }

    #[test]
    fn rerun_in_initialized_workspace_leaves_files_untouched() {
        let tmp = tempfile::TempDir::new().unwrap();
        let _ = run_in(tmp.path(), default_args(), EventsMode::Cloud, true).expect("first");

        // Backdate files dif would otherwise rewrite, so any write shows up as
        // an mtime change regardless of filesystem timestamp resolution.
        let watched = [
            tmp.path().join(paths::CONFIG_FILE),
            tmp.path().join(CURSOR_MDC_PATH),
            tmp.path().join("CLAUDE.md"),
        ];
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        for p in &watched {
            let f = std::fs::File::options().write(true).open(p).unwrap();
            f.set_modified(old).unwrap();
        }

        let code = run_in(tmp.path(), default_args(), EventsMode::Cloud, true).expect("second");
        assert_eq!(code, ExitCode::from(0));
        for p in &watched {
            let mtime = std::fs::metadata(p).unwrap().modified().unwrap();
            assert_eq!(
                mtime,
                old,
                "{} was rewritten on a no-op re-run",
                p.display()
            );
        }
    }

    #[test]
    fn rerun_with_edited_owned_file_still_refuses() {
        let tmp = tempfile::TempDir::new().unwrap();
        let _ = run_in(tmp.path(), default_args(), EventsMode::Cloud, true).expect("first");

        let surface = tmp.path().join("dif/surfaces/home.md");
        std::fs::write(&surface, "# Surface: home\n\nHand-written description.\n").unwrap();

        let code = run_in(tmp.path(), default_args(), EventsMode::Cloud, true).expect("second");
        assert_eq!(code, ExitCode::from(2));
        assert!(
            std::fs::read_to_string(&surface)
                .unwrap()
                .contains("Hand-written description."),
            "an edited dif-owned file was clobbered without --force"
        );
    }

    #[test]
    fn legacy_cursorrules_block_is_refreshed_not_recreated() {
        let tmp = tempfile::TempDir::new().unwrap();
        let legacy = tmp.path().join(LEGACY_CURSORRULES_PATH);
        std::fs::write(
            &legacy,
            format!("team rules\n\n{HASH_BLOCK_START}\nOLD DIF RULES\n{HASH_BLOCK_END}\n"),
        )
        .unwrap();

        let _ = run_in(
            tmp.path(),
            Args {
                agents: Some(vec![AgentTarget::Cursor]),
                ..default_args()
            },
            EventsMode::Cloud,
            true,
        )
        .expect("init");

        let merged = std::fs::read_to_string(&legacy).unwrap();
        assert!(merged.contains("team rules"), "user rules were lost");
        assert!(
            !merged.contains("OLD DIF RULES"),
            "stale block not refreshed"
        );
        assert!(merged.contains("generated by dif v"));
        assert!(tmp.path().join(CURSOR_MDC_PATH).exists());
    }

    #[test]
    fn cursor_mdc_has_rule_frontmatter() {
        let mdc = cursor_mdc();
        let frontmatter = extract_frontmatter(&mdc).expect("dif.mdc has frontmatter");
        let parsed: serde_yaml::Value =
            serde_yaml::from_str(frontmatter).expect("frontmatter parses as YAML");
        let map = parsed.as_mapping().expect("frontmatter is a mapping");
        let field = |k: &str| map.get(serde_yaml::Value::String(k.into()));
        assert!(field("description")
            .and_then(|v| v.as_str())
            .is_some_and(|d| d.contains("feature flag")));
        assert_eq!(field("globs").and_then(|v| v.as_str()), Some("dif/**"));
        assert_eq!(field("alwaysApply").and_then(|v| v.as_bool()), Some(false));
        assert!(
            mdc.contains(CURSORRULES),
            "rule body drifted from .cursorrules"
        );
    }

    /// `rules/dif.mdc` at the repo root is what cursor.directory ingests. It is
    /// the generated rule minus the version stamp line; regenerate it with
    /// `node scripts/sync-skills.mjs`.
    #[test]
    fn repo_cursor_rule_matches_template() {
        let v = env!("CARGO_PKG_VERSION");
        let stamp =
            format!("<!-- generated by dif v{v}; regenerate with `dif init --agents-only` -->\n\n");
        let generated = cursor_mdc();
        assert!(generated.contains(&stamp), "stamp line changed shape");
        let expected = generated.replacen(&stamp, "", 1);
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../rules/dif.mdc");
        let on_disk = std::fs::read_to_string(path)
            .expect("rules/dif.mdc exists at the repo root")
            .replace("\r\n", "\n");
        assert_eq!(
            on_disk, expected,
            "rules/dif.mdc drifted from the dif init Cursor rule; run: node scripts/sync-skills.mjs"
        );
    }

    /// The rule names every verb `dif --help` lists.
    #[test]
    fn cursor_rule_lists_all_verbs() {
        assert!(CURSORRULES.contains("# The verbs"));
        for verb in [
            "dif init",
            "dif connect",
            "dif new",
            "dif validate",
            "dif build",
            "dif qa",
            "dif conclude",
            "dif scaffold-audiences",
        ] {
            assert!(
                CURSORRULES.lines().any(|l| l.starts_with(verb)),
                "rule is missing a line for `{verb}`"
            );
        }
    }

    #[test]
    fn copilot_instructions_merge_preserves_existing_content() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join(COPILOT_INSTRUCTIONS_PATH);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "Use pnpm, not npm.\n").unwrap();

        let _ = run_in(
            tmp.path(),
            Args {
                agents: Some(vec![AgentTarget::Copilot]),
                ..default_args()
            },
            EventsMode::Cloud,
            true,
        )
        .expect("init");

        let merged = std::fs::read_to_string(&path).unwrap();
        assert!(
            merged.contains("Use pnpm, not npm."),
            "user instructions lost"
        );
        assert!(merged.contains(MD_BLOCK_START) && merged.contains("dif/experiments/"));
        assert!(!tmp.path().join("CLAUDE.md").exists());
    }

    /// Extract the YAML frontmatter slice from a SKILL.md source string.
    ///
    /// Tolerant of both `\n` and `\r\n` line endings: `.gitattributes` pins
    /// LF for in-tree assets, but defending here too keeps the test green if
    /// someone builds from a working tree that's been touched by a Windows
    /// editor or a stale `core.autocrlf=true` checkout.
    fn extract_frontmatter(source: &str) -> Option<&str> {
        let s = source.trim_start();
        let after_open = s
            .strip_prefix("---\n")
            .or_else(|| s.strip_prefix("---\r\n"))?;
        // Closing fence: any combination of LF / CRLF on either side.
        ["\n---\n", "\n---\r\n", "\r\n---\n", "\r\n---\r\n"]
            .iter()
            .filter_map(|marker| after_open.find(marker))
            .min()
            .map(|end| &after_open[..end])
    }

    // -- --agents-only refresh ---------------------------------------------

    fn agents_only_args() -> Args {
        Args {
            agents_only: true,
            ..default_args()
        }
    }

    #[test]
    fn rerun_reuses_existing_events_settings() {
        let tmp = tempfile::TempDir::new().unwrap();
        let keyed = Args {
            key: Some("dif_pk_live_xyz".into()),
            ..default_args()
        };
        assert_eq!(
            run_in(tmp.path(), keyed, EventsMode::Cloud, true).expect("init"),
            ExitCode::from(0)
        );

        let mut args = default_args();
        reuse_existing_events(tmp.path(), &mut args);
        assert!(matches!(args.events, Some(EventsModeArg::Cloud)));
        assert_eq!(args.key.as_deref(), Some("dif_pk_live_xyz"));
    }

    #[test]
    fn emitted_config_records_a_non_default_cloud_url() {
        let yaml = default_config_yaml(
            "acme-shop",
            "home",
            EventsMode::Cloud,
            Some("dif_pk_live_xyz"),
            "http://localhost:8787",
            &[],
            Features::default(),
        );
        let config: Config = serde_yaml::from_str(&yaml).expect("config parses");
        assert_eq!(
            config.events().url.as_deref(),
            Some("http://localhost:8787")
        );
    }

    #[test]
    fn rerun_reuses_a_non_default_cloud_url() {
        let tmp = tempfile::TempDir::new().unwrap();
        let staging = Args {
            key: Some("dif_pk_live_xyz".into()),
            cloud_url: Some("http://localhost:8787".into()),
            ..default_args()
        };
        assert_eq!(
            run_in(tmp.path(), staging, EventsMode::Cloud, true).expect("init"),
            ExitCode::from(0)
        );
        let mut args = default_args();
        reuse_existing_events(tmp.path(), &mut args);
        assert_eq!(args.cloud_url.as_deref(), Some("http://localhost:8787"));
    }

    #[test]
    fn rerun_with_default_cloud_url_leaves_it_unset() {
        let tmp = tempfile::TempDir::new().unwrap();
        assert_eq!(
            run_in(tmp.path(), default_args(), EventsMode::Cloud, true).expect("init"),
            ExitCode::from(0)
        );
        let mut args = default_args();
        reuse_existing_events(tmp.path(), &mut args);
        assert!(args.cloud_url.is_none());
    }

    #[test]
    fn rerun_reuses_existing_project_type() {
        let tmp = tempfile::TempDir::new().unwrap();
        let shop = Args {
            project_type: Some(vec!["ecommerce".into(), "marketing".into()]),
            ..default_args()
        };
        assert_eq!(
            run_in(tmp.path(), shop, EventsMode::Cloud, true).expect("init"),
            ExitCode::from(0)
        );
        let mut args = default_args();
        reuse_existing_events(tmp.path(), &mut args);
        assert_eq!(
            args.project_type,
            Some(vec!["marketing".to_string(), "ecommerce".to_string()])
        );
    }

    #[test]
    fn rerun_without_project_type_skips_the_question() {
        let tmp = tempfile::TempDir::new().unwrap();
        assert_eq!(
            run_in(tmp.path(), default_args(), EventsMode::Cloud, true).expect("init"),
            ExitCode::from(0)
        );
        let mut args = default_args();
        reuse_existing_events(tmp.path(), &mut args);
        assert_eq!(args.project_type, Some(vec![]));
    }

    #[test]
    fn explicit_project_type_beats_the_existing_one() {
        let tmp = tempfile::TempDir::new().unwrap();
        assert_eq!(
            run_in(tmp.path(), default_args(), EventsMode::Cloud, true).expect("init"),
            ExitCode::from(0)
        );
        let mut args = Args {
            project_type: Some(vec!["app".into()]),
            ..default_args()
        };
        reuse_existing_events(tmp.path(), &mut args);
        assert_eq!(args.project_type, Some(vec!["app".to_string()]));
    }

    #[test]
    fn rerun_after_adding_package_json_keeps_the_old_name() {
        let tmp = tempfile::TempDir::new().unwrap();
        assert_eq!(
            run_in(tmp.path(), default_args(), EventsMode::Cloud, true).expect("init"),
            ExitCode::from(0)
        );
        let before = std::fs::read_to_string(tmp.path().join("dif/config.yaml")).unwrap();
        std::fs::write(tmp.path().join("package.json"), r#"{"name": "acme-site"}"#).unwrap();

        let code = run_in(tmp.path(), default_args(), EventsMode::Cloud, true).expect("rerun");
        assert_eq!(code, ExitCode::from(0));
        let after = std::fs::read_to_string(tmp.path().join("dif/config.yaml")).unwrap();
        assert_eq!(before, after);
    }

    #[test]
    fn fresh_init_names_the_project_from_package_json() {
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::write(tmp.path().join("package.json"), r#"{"name": "acme-site"}"#).unwrap();
        assert_eq!(
            run_in(tmp.path(), default_args(), EventsMode::Cloud, true).expect("init"),
            ExitCode::from(0)
        );
        let config = std::fs::read_to_string(tmp.path().join("dif/config.yaml")).unwrap();
        assert!(config.contains("\nproject: acme-site\n"));
    }

    #[test]
    fn rerun_reuses_custom_mode() {
        let tmp = tempfile::TempDir::new().unwrap();
        assert_eq!(
            run_in(tmp.path(), default_args(), EventsMode::Custom, true).expect("init"),
            ExitCode::from(0)
        );
        let mut args = default_args();
        reuse_existing_events(tmp.path(), &mut args);
        assert!(matches!(args.events, Some(EventsModeArg::Custom)));
        assert!(args.key.is_none());
    }

    #[test]
    fn rerun_reuses_existing_features() {
        let tmp = tempfile::TempDir::new().unwrap();
        let no_analytics = Args {
            features: Some(vec!["flags".into(), "experiments".into()]),
            ..default_args()
        };
        assert_eq!(
            run_in(tmp.path(), no_analytics, EventsMode::Cloud, true).expect("init"),
            ExitCode::from(0)
        );
        let mut args = default_args();
        reuse_existing_events(tmp.path(), &mut args);
        assert_eq!(
            args.features,
            Some(vec!["flags".to_string(), "experiments".to_string()])
        );
    }

    #[test]
    fn rerun_with_all_features_skips_the_features_prompt() {
        let tmp = tempfile::TempDir::new().unwrap();
        assert_eq!(
            run_in(tmp.path(), default_args(), EventsMode::Cloud, true).expect("init"),
            ExitCode::from(0)
        );
        let mut args = default_args();
        reuse_existing_events(tmp.path(), &mut args);
        assert_eq!(
            args.features,
            Some(vec![
                "analytics".to_string(),
                "flags".to_string(),
                "experiments".to_string()
            ])
        );
    }

    #[test]
    fn explicit_flags_beat_existing_events_settings() {
        let tmp = tempfile::TempDir::new().unwrap();
        assert_eq!(
            run_in(tmp.path(), default_args(), EventsMode::Custom, true).expect("init"),
            ExitCode::from(0)
        );
        let mut args = Args {
            events: Some(EventsModeArg::Cloud),
            ..default_args()
        };
        reuse_existing_events(tmp.path(), &mut args);
        assert!(matches!(args.events, Some(EventsModeArg::Cloud)));
    }

    #[test]
    fn fresh_directory_leaves_args_alone() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut args = default_args();
        reuse_existing_events(tmp.path(), &mut args);
        assert!(args.events.is_none() && args.key.is_none());
    }

    #[test]
    fn clashing_file_without_config_blocks_the_cloud_step() {
        let tmp = tempfile::TempDir::new().unwrap();
        let surfaces = tmp.path().join(paths::SURFACES_DIR);
        std::fs::create_dir_all(&surfaces).unwrap();
        std::fs::write(surfaces.join("home.md"), "edited by hand").unwrap();
        assert!(would_collide(
            tmp.path(),
            &default_args(),
            EventsMode::Cloud
        ));
    }

    #[test]
    fn empty_folder_allows_the_cloud_step() {
        let tmp = tempfile::TempDir::new().unwrap();
        assert!(!would_collide(
            tmp.path(),
            &default_args(),
            EventsMode::Cloud
        ));
    }

    #[test]
    fn force_ignores_clashing_files() {
        let tmp = tempfile::TempDir::new().unwrap();
        let surfaces = tmp.path().join(paths::SURFACES_DIR);
        std::fs::create_dir_all(&surfaces).unwrap();
        std::fs::write(surfaces.join("home.md"), "edited by hand").unwrap();
        let args = Args {
            force: true,
            ..default_args()
        };
        assert!(!would_collide(tmp.path(), &args, EventsMode::Cloud));
    }

    fn init_workspace() -> tempfile::TempDir {
        let tmp = tempfile::TempDir::new().unwrap();
        let _ = run_in(tmp.path(), default_args(), EventsMode::Cloud, true).expect("init");
        tmp
    }

    #[test]
    fn agents_only_refreshes_skills_and_keeps_workspace() {
        let tmp = init_workspace();
        let skill = tmp
            .path()
            .join(".claude/skills/dif-conclude-experiment/SKILL.md");
        std::fs::write(&skill, "old skill").unwrap();
        let config = tmp.path().join(paths::CONFIG_FILE);
        std::fs::write(&config, "project: mine\n").unwrap();
        let surface = tmp.path().join(paths::SURFACES_DIR).join("home.md");
        std::fs::write(&surface, "## Learnings\n\n- 2026-10-01 - x: kept\n").unwrap();

        let code = run_agents_only(tmp.path(), agents_only_args(), true).expect("refresh");

        assert_eq!(code, ExitCode::from(0));
        assert_eq!(std::fs::read_to_string(&skill).unwrap(), SKILL_CONCLUDE);
        assert_eq!(std::fs::read_to_string(&config).unwrap(), "project: mine\n");
        assert!(std::fs::read_to_string(&surface)
            .unwrap()
            .contains("x: kept"));
    }

    #[test]
    fn agents_only_keeps_user_text_around_the_block() {
        let tmp = init_workspace();
        let claude = tmp.path().join("CLAUDE.md");
        let existing = std::fs::read_to_string(&claude).unwrap();
        std::fs::write(&claude, format!("My notes.\n\n{existing}")).unwrap();

        let _ = run_agents_only(tmp.path(), agents_only_args(), true).expect("refresh");

        let after = std::fs::read_to_string(&claude).unwrap();
        assert!(after.starts_with("My notes."));
        assert_eq!(after.matches(MD_BLOCK_START).count(), 1);
    }

    #[test]
    fn agents_only_needs_an_initialized_workspace() {
        let tmp = tempfile::TempDir::new().unwrap();
        let code = run_agents_only(tmp.path(), agents_only_args(), true).expect("run");
        assert_eq!(code, ExitCode::from(2));
        assert!(!tmp.path().join("CLAUDE.md").exists());
        assert!(!tmp.path().join(".claude").exists());
    }

    #[test]
    fn agents_only_honours_the_agent_selection() {
        let tmp = init_workspace();
        let skill = tmp
            .path()
            .join(".claude/skills/dif-conclude-experiment/SKILL.md");
        std::fs::write(&skill, "old skill").unwrap();
        std::fs::remove_file(tmp.path().join("AGENTS.md")).unwrap();
        let args = Args {
            agents: Some(vec![AgentTarget::General]),
            ..agents_only_args()
        };

        let _ = run_agents_only(tmp.path(), args, true).expect("refresh");

        assert!(tmp.path().join("AGENTS.md").exists());
        assert_eq!(std::fs::read_to_string(&skill).unwrap(), "old skill");
    }

    #[test]
    fn agents_only_rejects_agents_none() {
        let tmp = init_workspace();
        let args = Args {
            agents: Some(vec![AgentTarget::None]),
            ..agents_only_args()
        };
        let code = run_agents_only(tmp.path(), args, true).expect("run");
        assert_eq!(code, ExitCode::from(2));
    }

    // -- --project-type / --features / --yes --------------------------------

    #[test]
    fn resolve_project_type_orders_and_dedupes() {
        let values = vec!["ecommerce".into(), "app".into(), "app".into()];
        assert_eq!(
            resolve_project_type(Some(values)).unwrap(),
            vec![ProjectType::App, ProjectType::Ecommerce]
        );
        assert!(resolve_project_type(None).unwrap().is_empty());
    }

    #[test]
    fn resolve_project_type_rejects_unknown_value() {
        let err = resolve_project_type(Some(vec!["app".into(), "blog".into()])).unwrap_err();
        assert!(err.contains("blog"), "{err}");
        assert!(resolve_project_type(Some(vec![String::new()])).is_err());
    }

    #[test]
    fn resolve_features_lists_enabled_features() {
        assert_eq!(resolve_features(None).unwrap(), Features::default());
        assert_eq!(
            resolve_features(Some(vec!["flags".into()])).unwrap(),
            Features {
                analytics: false,
                flags: true,
                experiments: false,
            }
        );
        let err = resolve_features(Some(vec!["billing".into()])).unwrap_err();
        assert!(err.contains("billing"), "{err}");
        assert!(resolve_features(Some(vec![String::new()])).is_err());
    }

    #[test]
    fn emitted_config_records_project_type_and_features() {
        let features = Features {
            analytics: true,
            flags: false,
            experiments: true,
        };
        let yaml = default_config_yaml(
            "acme-shop",
            "home",
            EventsMode::Cloud,
            None,
            DEFAULT_CLOUD_URL,
            &[ProjectType::App, ProjectType::Ecommerce],
            features,
        );
        let config: Config = serde_yaml::from_str(&yaml).expect("config parses");
        assert_eq!(
            config.project_type,
            Some(vec!["app".into(), "ecommerce".into()])
        );
        assert_eq!(config.features, Some(features));
    }

    #[test]
    fn emitted_config_leaves_out_project_type_when_none() {
        let yaml = default_config_yaml(
            "acme-shop",
            "home",
            EventsMode::Cloud,
            None,
            DEFAULT_CLOUD_URL,
            &[],
            Features::default(),
        );
        let config: Config = serde_yaml::from_str(&yaml).expect("config parses");
        assert!(config.project_type.is_none());
        assert!(!yaml.contains("project_type:"));
        assert_eq!(config.features, None);
    }

    #[test]
    fn unknown_feature_is_a_usage_error_that_writes_nothing() {
        let tmp = tempfile::TempDir::new().unwrap();
        let args = Args {
            features: Some(vec!["billing".into()]),
            ..default_args()
        };
        let code = run_in(tmp.path(), args, EventsMode::Cloud, true).expect("run");
        assert_eq!(code, ExitCode::from(2));
        assert!(!tmp.path().join(paths::CONFIG_FILE).exists());
    }

    #[test]
    fn agents_only_conflicts_with_workspace_flags() {
        use clap::Parser;
        #[derive(Parser)]
        struct Cli {
            #[command(flatten)]
            args: Args,
        }
        for flag in [
            "--force",
            "--surface=x",
            "--events=cloud",
            "--key=dif_pk_x",
            "--project-type=app",
            "--features=flags",
        ] {
            let err = Cli::try_parse_from(["dif-init", "--agents-only", flag])
                .err()
                .unwrap_or_else(|| panic!("{flag} should conflict"));
            assert_eq!(
                err.kind(),
                clap::error::ErrorKind::ArgumentConflict,
                "{flag}"
            );
        }
    }
}
