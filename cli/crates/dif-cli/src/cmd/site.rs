//! `dif site setup`, `dif site check` and `dif site claim`:
//! site analytics via the cloud.

use super::auth::login_now;
use super::connect::{org_required, server_no_org};
use super::init::project_name_in;
use super::project::{check_slug, project_session};
use super::prompt::{is_interactive, pick_with_hints};
use super::CmdError;
use crate::cloud::unclaimed::{self, is_claim_token, Claim, Entry, Store};
use crate::cloud::{print_json, rejected, ApiError, Client, Clock, CloudEnv, Failure, RealClock};
use chrono::{DateTime, Utc};
use clap::{Args as ClapArgs, Subcommand, ValueEnum};
use console::style;
use dif_core::workspace::WorkspaceError;
use dif_core::Workspace;
use serde_json::{json, Value};
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

/// The route's cap on origins.
const MAX_ORIGINS: usize = 32;
const POLL: Duration = Duration::from_secs(10);
const UNCLAIMED_SITE: &str = "/v1/cli/unclaimed/site";
/// The server's rule for the name of an unclaimed project.
const MAX_NAME_LEN: usize = 64;

#[derive(ClapArgs, Debug)]
pub struct Args {
    #[command(subcommand)]
    pub command: SiteCommand,
}

#[derive(Subcommand, Debug)]
pub enum SiteCommand {
    /// Turn on site analytics for an env and allow origins.
    Setup(SetupArgs),
    /// Check that site events arrive.
    Check(CheckArgs),
    /// Move this folder's unclaimed project into your org.
    Claim(ClaimArgs),
}

#[derive(ValueEnum, Clone, Copy, Debug)]
pub enum Env {
    Live,
    Test,
}

impl Env {
    fn as_str(self) -> &'static str {
        match self {
            Env::Live => "live",
            Env::Test => "test",
        }
    }
}

#[derive(ClapArgs, Debug)]
pub struct SetupArgs {
    #[arg(long, value_enum)]
    pub env: Env,
    /// Allowed origin, `scheme://host[:port]`. Repeat for more.
    #[arg(long = "origin", required = true)]
    pub origins: Vec<String>,
    /// Events per minute allowed for the key.
    #[arg(long)]
    pub rate_limit: Option<u32>,
    /// Replace the stored origins. Default: add to them.
    #[arg(long)]
    pub replace: bool,
    /// Project slug. Default: from the git remote.
    /// Required outside a dif workspace.
    #[arg(long)]
    pub project: Option<String>,
    /// With no login, start a project that has no account yet.
    /// Claim it later with `dif site claim`.
    #[arg(long)]
    pub unclaimed: bool,
}

#[derive(ClapArgs, Debug)]
pub struct CheckArgs {
    #[arg(long, value_enum)]
    pub env: Env,
    /// Seconds to wait for events. 0: check once.
    #[arg(long, default_value_t = 0)]
    pub wait: u64,
    /// Project slug. Default: from the git remote.
    /// Required outside a dif workspace.
    #[arg(long)]
    pub project: Option<String>,
}

#[derive(ClapArgs, Debug)]
pub struct ClaimArgs {
    /// Org to claim into. Optional when you belong to one org.
    #[arg(long)]
    pub org: Option<String>,
    /// New name for the project. Default: the name it has.
    #[arg(long)]
    pub name: Option<String>,
}

/// An answer to the start question.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Start {
    Unclaimed,
    Login,
}

/// The terminal side of the start question.
trait Starter {
    /// `None` when the person cancels.
    fn ask(&self) -> Option<Start>;
    fn login(&self, env: &CloudEnv) -> Result<(), Failure>;
}

struct Terminal;

impl Starter for Terminal {
    fn ask(&self) -> Option<Start> {
        let rows = [
            (
                "Continue with no account, claim later",
                "Takes events for 7 days or 10,000 events. Claim it to keep it.",
            ),
            ("Sign in or create an account now", "Opens your browser."),
        ];
        let answers = [Start::Unclaimed, Start::Login];
        let question = "No dif account on this machine. How do you want to start?";
        pick_with_hints(question, &rows).map(|i| answers[i])
    }

    fn login(&self, env: &CloudEnv) -> Result<(), Failure> {
        let cred = login_now(env).map_err(|e| Failure::new("io_error", 1, e.to_string()))??;
        let who = cred.user.as_ref().and_then(|u| u["email"].as_str());
        eprintln!(
            "{} logged in as {}",
            style("✓").green().bold(),
            who.unwrap_or("unknown user")
        );
        Ok(())
    }
}

/// What a `dif site` verb reads besides its flags.
struct Ctx<'a> {
    /// `None` when the command cannot ask a question.
    starter: Option<&'a dyn Starter>,
    env: &'a CloudEnv,
    store: &'a Store,
    /// The dif workspace root, when there is one.
    workspace: Option<&'a Path>,
    /// The folder that an unclaimed project belongs to.
    folder: &'a Path,
    clock: &'a dyn Clock,
}

pub fn run(args: Args, json: bool) -> Result<ExitCode, CmdError> {
    let cwd = std::env::current_dir()?;
    // Site analytics needs no experiments, so a workspace is optional.
    let root = match Workspace::load(&cwd) {
        Ok(ws) => Some(ws.root),
        Err(WorkspaceError::NotFound(_)) => None,
        Err(e) => return Err(e.into()),
    };
    let env = CloudEnv::from_process();
    let store = Store::from_process(&env);
    let folder = unclaimed::folder_root(&cwd);
    let ctx = Ctx {
        starter: is_interactive(json).then_some(&Terminal),
        env: &env,
        store: &store,
        workspace: root.as_deref(),
        folder: &folder,
        clock: &RealClock,
    };
    let value = match execute(&args.command, &ctx) {
        Ok(v) => v,
        Err(f) => return Ok(f.report(json)),
    };
    if !print_json(json, &value) {
        print_human(&args.command, &value);
    }
    Ok(ExitCode::from(0))
}

/// The two verbs that work on an unclaimed project.
#[derive(Clone, Copy)]
enum Verb<'a> {
    Setup(&'a SetupArgs),
    Check(&'a CheckArgs),
}

fn execute(cmd: &SiteCommand, ctx: &Ctx) -> Result<Value, Failure> {
    match cmd {
        SiteCommand::Setup(a) => {
            // Refuse bad origins before any request.
            normalize_all(&a.origins)?;
            if a.unclaimed && a.project.is_some() {
                return Err(Failure::new(
                    "usage",
                    2,
                    "--project and --unclaimed can't be combined",
                ));
            }
            setup_or_check(Verb::Setup(a), a.project.as_deref(), ctx)
        }
        SiteCommand::Check(a) => setup_or_check(Verb::Check(a), a.project.as_deref(), ctx),
        SiteCommand::Claim(a) => claim_project(a, ctx),
    }
}

/// Pick the unclaimed path or the logged-in path.
/// Then run the verb.
fn setup_or_check(verb: Verb, project: Option<&str>, ctx: &Ctx) -> Result<Value, Failure> {
    let logged_in = ctx.env.session().is_some();
    let wants_unclaimed = matches!(verb, Verb::Setup(a) if a.unclaimed);
    if project.is_none() {
        if let Some(claim) = ctx.store.find(ctx.folder) {
            match on_unclaimed(verb, &claim, logged_in, ctx) {
                // The project is now in an org. The login applies.
                Err(f) if f.code == "already_claimed" && logged_in => {}
                other => return other,
            }
        } else if !logged_in {
            return match verb {
                Verb::Setup(a) if a.unclaimed => create_unclaimed(a, ctx),
                Verb::Setup(a) => start_with_no_login(a, ctx),
                Verb::Check(_) => Err(not_logged_in()),
            };
        }
    }
    if wants_unclaimed {
        eprintln!("note: --unclaimed does nothing with a login; using the login");
    }
    with_login(verb, project, ctx)
}

fn not_logged_in() -> Failure {
    Failure::new(
        "not_logged_in",
        2,
        "run dif auth login, or start with no account: dif site setup --unclaimed",
    )
}

/// The most projects that the sign-in answer lists.
const MAX_LISTED: usize = 10;

/// Name the next step after a login in this run.
fn after_login(mut f: Failure, ctx: &Ctx) -> Failure {
    if f.code == "needs_selection" {
        let slugs: Vec<&str> = f.extra["projects"]
            .as_array()
            .map(|p| p.iter().filter_map(|p| p["slug"].as_str()).collect())
            .unwrap_or_default();
        let mut lines: Vec<String> = slugs
            .iter()
            .take(MAX_LISTED)
            .map(|s| format!("  --project {s}"))
            .collect();
        if slugs.len() > MAX_LISTED {
            lines.push(format!("  and {} more", slugs.len() - MAX_LISTED));
        }
        if slugs.is_empty() {
            // dif connect needs a workspace.
            let make = match ctx.workspace {
                Some(_) => "dif connect --create",
                None => "dif init, then dif connect --create",
            };
            lines.push(format!("This account has no project. Make one: {make}"));
            lines.push("Then run dif site setup again.".into());
        }
        for line in lines {
            f.message.push('\n');
            f.message.push_str(&line);
        }
    }
    if ctx.env.session().is_some() {
        f.message.push_str(
            "\nYou are signed in and the login is saved. The next run does not ask again.",
        );
    }
    f
}

/// The refusal of the no-account answer, with one next step.
fn refused_no_account(mut f: Failure) -> Failure {
    let why = match f.code {
        "unclaimed_unavailable" => "projects with no account are not available right now",
        "rate_limited" => "too many new projects from this address; retry later",
        _ => return f,
    };
    // The person chose no account, so no login starts here.
    f.message = format!("{why}\nSign in to go on: dif auth login");
    f
}

/// Ask how to start, then take that path.
/// With no terminal, name the two commands.
fn start_with_no_login(a: &SetupArgs, ctx: &Ctx) -> Result<Value, Failure> {
    // An unclaimed project takes no rate limit.
    let can_be_unclaimed = a.rate_limit.is_none();
    let starter = ctx.starter.filter(|_| can_be_unclaimed);
    match starter.and_then(|s| Some((s, s.ask()?))) {
        Some((_, Start::Unclaimed)) => create_unclaimed(a, ctx).map_err(refused_no_account),
        Some((s, Start::Login)) => {
            s.login(ctx.env)?;
            with_login(Verb::Setup(a), None, ctx).map_err(|f| after_login(f, ctx))
        }
        None => {
            let mut f = not_logged_in();
            if !can_be_unclaimed {
                f.message = "run dif auth login; --rate-limit needs an account".into();
            }
            Err(f.with("choices", start_choices(a, can_be_unclaimed)))
        }
    }
}

/// The commands that answer the start question.
fn start_choices(a: &SetupArgs, can_be_unclaimed: bool) -> Value {
    let mut choices = Vec::new();
    if can_be_unclaimed {
        let mut command = format!("dif site setup --env {}", a.env.as_str());
        for origin in normalize_all(&a.origins).unwrap_or_default() {
            command.push_str(" --origin ");
            command.push_str(&shell_word(&origin));
        }
        if a.replace {
            command.push_str(" --replace");
        }
        command.push_str(" --unclaimed");
        choices.push(json!({
            "id": "unclaimed",
            "command": command,
            "why": "Continue with no account. Claim the project later.",
        }));
    }
    choices.push(json!({
        "id": "login",
        "command": "dif auth login",
        "why": "Sign in or create an account now, then run the same command again.",
    }));
    Value::Array(choices)
}

/// `raw` as one word of a POSIX shell command.
fn shell_word(raw: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, ':' | '/' | '.' | '-' | '_');
    if !raw.is_empty() && raw.chars().all(plain) {
        return raw.to_string();
    }
    format!("'{}'", raw.replace('\'', r"'\''"))
}

/// Run the verb on the logged-in path.
fn with_login(verb: Verb, project: Option<&str>, ctx: &Ctx) -> Result<Value, Failure> {
    let (client, session, slug) = project_session(ctx.workspace, project, ctx.env)?;
    let result = match verb {
        Verb::Setup(a) => setup(&client, &slug, a),
        Verb::Check(a) => check(
            &client,
            &slug,
            a.env,
            Duration::from_secs(a.wait),
            ctx.clock,
        ),
    };
    let mut value = result.map_err(|e| rejected(ctx.env, &session, e))?;
    if let (Verb::Check(_), Some(o)) = (verb, value.as_object_mut()) {
        o.insert(
            "dashboard_url".into(),
            json!(format!("{}/{slug}", client.base())),
        );
    }
    Ok(value)
}

fn no_rate_limit(a: &SetupArgs) -> Result<(), Failure> {
    if a.rate_limit.is_none() {
        return Ok(());
    }
    Err(Failure::new(
        "usage",
        2,
        "--rate-limit needs a claimed project; claim the project first",
    ))
}

/// Run the verb with the claim token. Drop a dead token.
fn on_unclaimed(verb: Verb, claim: &Claim, logged_in: bool, ctx: &Ctx) -> Result<Value, Failure> {
    let client = Client::new(&ctx.store.cloud_url, Some(claim.token.clone()));
    if let Verb::Setup(a) = verb {
        if a.rate_limit.is_some() && logged_in {
            // After a claim on the web, the login can set the limit.
            let path = format!("{UNCLAIMED_SITE}/install-check?env={}", a.env.as_str());
            if let Err(e) = client.get(&path) {
                if matches!(e.code(), Some("already_claimed" | "claim_token_invalid")) {
                    return Err(claim_failure(e.into_failure(), claim, ctx.store));
                }
            }
        }
        no_rate_limit(a)?;
    }
    let result = match verb {
        Verb::Setup(a) => {
            setup_body(a).and_then(|body| client.post(&format!("{UNCLAIMED_SITE}/setup"), &body))
        }
        Verb::Check(a) => poll_check(
            &client,
            &format!("{UNCLAIMED_SITE}/install-check"),
            a.env,
            Duration::from_secs(a.wait),
            ctx.clock,
        ),
    };
    let mut value = result.map_err(|e| claim_failure(e.into_failure(), claim, ctx.store))?;
    let Some(o) = value.as_object_mut() else {
        return Err(ApiError::BadBody.into_failure());
    };
    o.insert("ok".into(), json!(true));
    o.insert("project".into(), json!(claim.project));
    o.insert("unclaimed".into(), json!(true));
    o.insert("claim_url".into(), json!(claim.claim_url));
    match verb {
        Verb::Setup(_) => o.insert("created".into(), json!(false)),
        // A consumer that knows only dashboard_url gets the right page.
        Verb::Check(_) => o.insert("dashboard_url".into(), json!(claim.claim_url)),
    };
    Ok(value)
}

/// A dead token makes its entry useless.
fn claim_failure(f: Failure, claim: &Claim, store: &Store) -> Failure {
    if matches!(f.code, "already_claimed" | "claim_token_invalid") {
        // The error code matters more than a failed delete.
        let _ = store.remove(&claim.token);
    }
    f
}

/// The name hint, when the server's rule accepts it.
fn name_hint(folder: &Path) -> Option<String> {
    let name = project_name_in(folder);
    let name = name.trim();
    let ok = !name.is_empty()
        && name.len() <= MAX_NAME_LEN
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'.' | b'_' | b'-'));
    ok.then(|| name.to_string())
}

/// Make an unclaimed project. Save its token before any output.
fn create_unclaimed(a: &SetupArgs, ctx: &Ctx) -> Result<Value, Failure> {
    no_rate_limit(a)?;
    // The body carries no hostname and no git remote.
    let mut body = json!({
        "env": a.env.as_str(),
        "allowed_origins": normalize_all(&a.origins)?,
        "client_name": "dif",
        "client_version": env!("CARGO_PKG_VERSION"),
    });
    if let Some(name) = name_hint(ctx.folder) {
        body["name"] = json!(name);
    }
    let client = Client::new(&ctx.store.cloud_url, None);
    let resp = client.post("/v1/cli/unclaimed", &body).map_err(|e| {
        let mut f = e.into_failure();
        if f.code == "rate_limited" {
            f.message = "too many new projects from this address; \
                         retry later, or run dif auth login"
                .into();
        }
        f
    })?;
    let text = |v: &Value| v.as_str().map(String::from);
    let (Some(project), Some(token), Some(claim_url), Some(site)) = (
        text(&resp["project"]),
        text(&resp["claim_token"]).filter(|t| is_claim_token(t)),
        text(&resp["claim_url"]),
        resp["site"].as_object(),
    ) else {
        return Err(ApiError::BadBody.into_failure());
    };
    let claim = &resp["claim"];
    let saved = ctx.store.save(Entry {
        cloud_url: ctx.store.cloud_url.clone(),
        root: ctx.folder.display().to_string(),
        project: project.clone(),
        claim_token: token,
        claim_url: claim_url.clone(),
        ingest_until: text(&claim["ingest_until"]).unwrap_or_default(),
        delete_after: text(&claim["delete_after"]).unwrap_or_default(),
    });
    if let Err(e) = saved {
        // The project exists. Only the link reaches it now.
        eprintln!("warning: could not save the claim token ({e}); keep the claim link");
    }
    let mut out = site.clone();
    out.insert("ok".into(), json!(true));
    out.insert("project".into(), json!(project));
    out.insert("unclaimed".into(), json!(true));
    out.insert("created".into(), json!(true));
    out.insert("claim".into(), claim.clone());
    out.insert("claim_url".into(), json!(claim_url));
    Ok(Value::Object(out))
}

fn claim_project(a: &ClaimArgs, ctx: &Ctx) -> Result<Value, Failure> {
    if let Some(o) = &a.org {
        check_slug("org", o)?;
    }
    let claim = ctx.store.find(ctx.folder).ok_or_else(|| {
        Failure::new(
            "no_unclaimed_project",
            2,
            "no unclaimed project for this folder; dif site setup --unclaimed starts one",
        )
    })?;
    let session = ctx
        .env
        .session()
        .ok_or_else(|| Failure::new("not_logged_in", 2, "run dif auth login"))?;
    let client = Client::new(&session.cloud_url, Some(session.token.clone()));
    let mut body = json!({ "claim_token": claim.token });
    if let Some(org) = &a.org {
        body["org"] = json!(org);
    }
    if let Some(name) = &a.name {
        body["name"] = json!(name);
    }
    let resp = client
        .post("/v1/cli/unclaimed/claim", &body)
        .map_err(|e| match e.code() {
            Some("no_org") => server_no_org(
                &e,
                &session.cloud_url,
                ", or open the claim link and make an org there; then run dif site claim",
            ),
            Some("org_required") => org_required(&e, "pass --org <slug>"),
            Some("org_not_found") => Failure::new(
                "org_not_found",
                2,
                format!(
                    "no org {} for this login",
                    a.org.as_deref().unwrap_or_default()
                ),
            ),
            _ => claim_failure(rejected(ctx.env, &session, e), &claim, ctx.store),
        })?;
    // The claim used the token up.
    let _ = ctx.store.remove(&claim.token);
    let slug = resp["slug"]
        .as_str()
        .ok_or_else(|| ApiError::BadBody.into_failure())?;
    let mut out = json!({
        "ok": true,
        "project": { "slug": slug, "name": resp["name"], "org": resp["org"]["slug"] },
        "dashboard_url": resp["dashboard_url"]
            .as_str()
            .map(String::from)
            .unwrap_or_else(|| format!("{}/{slug}", client.base())),
        "repo": resp["repo"],
    });
    if ctx.workspace.is_some() {
        out["next"] = json!(format!("dif connect --project {slug}"));
    }
    Ok(out)
}

fn print_human(cmd: &SiteCommand, value: &Value) {
    let unclaimed = value["unclaimed"] == true;
    let lines = match cmd {
        SiteCommand::Setup(a) => {
            let origins = normalize_all(&a.origins).unwrap_or_default();
            println!(
                "✓ site analytics on for {}: {}",
                a.env.as_str(),
                origins.join(", ")
            );
            println!("{}", key_line(value));
            if unclaimed {
                unclaimed_setup_lines(value)
            } else {
                Vec::new()
            }
        }
        SiteCommand::Check(a) => {
            for line in value["lines"].as_array().into_iter().flatten() {
                if let Some(s) = line.as_str() {
                    println!("{s}");
                }
            }
            if unclaimed {
                unclaimed_check_lines(a.env, value)
            } else {
                let url = value["dashboard_url"].as_str().unwrap_or_default();
                claim_lines(a.env, value, url)
            }
        }
        SiteCommand::Claim(_) => claimed_lines(value),
    };
    for line in lines {
        println!("{line}");
    }
}

fn claimed_lines(v: &Value) -> Vec<String> {
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    let slug = text(&v["project"]["slug"]);
    let mut lines = vec![format!(
        "{} claimed project {} ({})",
        style("✓").green().bold(),
        super::connect::project_label(&text(&v["project"]["org"]), &slug),
        text(&v["dashboard_url"]),
    )];
    if let Some(url) = v["repo"]["github_install_url"].as_str() {
        lines.push(format!("  Install the GitHub App to sync specs: {url}"));
    }
    if let Some(next) = v["next"].as_str() {
        lines.push(format!("  next: run {}", style(next).bold()));
    }
    lines
}

/// `Dec 17` for an RFC 3339 time, in UTC.
fn day(v: &Value) -> String {
    let raw = v.as_str().unwrap_or_default();
    match DateTime::parse_from_rfc3339(raw) {
        Ok(t) => t.with_timezone(&Utc).format("%b %-d").to_string(),
        Err(_) => raw.to_string(),
    }
}

/// `10,000` for 10000.
fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn events_limit(claim: &Value) -> String {
    thousands(claim["events_limit"].as_u64().unwrap_or(10_000))
}

/// The lines for a project that takes no more events.
/// `None` while it is open.
fn stopped_lines(claim: &Value) -> Option<Vec<String>> {
    let why = match claim["state"].as_str() {
        Some("over_cap") => format!(
            "This project reached {} events and takes no more.",
            events_limit(claim)
        ),
        Some("expired") => format!(
            "This project stopped taking events on {}.",
            day(&claim["ingest_until"])
        ),
        _ => return None,
    };
    Some(vec![
        format!("{why} Claim it to turn events back on."),
        format!(
            "It is deleted on {} if nobody claims it.",
            day(&claim["delete_after"])
        ),
    ])
}

fn claim_link_line(v: &Value) -> String {
    format!(
        "See the numbers and claim it: {}",
        v["claim_url"].as_str().unwrap_or_default()
    )
}

fn unclaimed_setup_lines(v: &Value) -> Vec<String> {
    let claim = &v["claim"];
    let mut lines = stopped_lines(claim).unwrap_or_else(|| {
        vec![format!(
            "This project has no account yet. It takes events until {} or {} events, whichever comes first.",
            day(&claim["ingest_until"]),
            events_limit(claim)
        )]
    });
    lines.push(claim_link_line(v));
    lines.push(
        "Keep this link private. Anyone who has it can see the numbers and claim the project."
            .into(),
    );
    lines
}

fn unclaimed_check_lines(env: Env, v: &Value) -> Vec<String> {
    let claim = &v["claim"];
    let mut lines: Vec<String> = received_line(env, v).into_iter().collect();
    lines.extend(stopped_lines(claim).unwrap_or_else(|| {
        let stop = format!(
            "Events stop on {} unless you claim the project.",
            day(&claim["ingest_until"])
        );
        // A null count is not zero, so it gets no sentence.
        vec![match claim["events_used"].as_u64() {
            Some(used) => format!(
                "{} of {} events used. {stop}",
                thousands(used),
                events_limit(claim)
            ),
            None => stop,
        }]
    }));
    lines.push(claim_link_line(v));
    lines
}

/// A null key means the cloud did not keep the key text.
fn key_line(value: &Value) -> String {
    match value["key"].as_str() {
        Some(k) => format!("key: {k}"),
        None => "key: not available — copy it from Settings → Site".into(),
    }
}

/// `scheme://host[:port]`, no path, no trailing slash.
/// Returns the trimmed origin, lowercase scheme and host.
fn normalize_origin(raw: &str) -> Result<String, Failure> {
    let bad = |why: &str| {
        Failure::new(
            "usage",
            2,
            format!("origin {raw:?} {why}; use scheme://host[:port]"),
        )
    };
    let raw_trim = raw.trim();
    let (scheme, rest) = raw_trim
        .split_once("://")
        .ok_or_else(|| bad("has no scheme"))?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(bad("must use http or https"));
    }
    if rest.contains(['/', '?', '#']) {
        return Err(bad("must not have a path, query or fragment"));
    }
    if rest.contains('@') || rest.chars().any(char::is_whitespace) {
        return Err(bad("is not a plain host"));
    }
    let (host, port) = if let Some(inner) = rest.strip_prefix('[') {
        // Bracketed IPv6 host, then an optional port.
        let (addr, tail) = inner
            .split_once(']')
            .ok_or_else(|| bad("has an open bracket"))?;
        if addr.is_empty()
            || !addr
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.')
        {
            return Err(bad("has a bad IPv6 host"));
        }
        let port = match tail {
            "" => None,
            t => Some(t.strip_prefix(':').ok_or_else(|| bad("has a bad port"))?),
        };
        (&rest[..addr.len() + 2], port)
    } else {
        match rest.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (rest, None),
        }
    };
    if host.is_empty() {
        return Err(bad("has no host"));
    }
    if let Some(p) = port {
        if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
            return Err(bad("has a bad port"));
        }
    }
    Ok(match port {
        Some(p) => format!("{scheme}://{}:{p}", host.to_ascii_lowercase()),
        None => format!("{scheme}://{}", host.to_ascii_lowercase()),
    })
}

fn normalize_all(raw: &[String]) -> Result<Vec<String>, Failure> {
    if raw.len() > MAX_ORIGINS {
        return Err(Failure::new(
            "usage",
            2,
            format!("at most {MAX_ORIGINS} --origin values"),
        ));
    }
    raw.iter().map(|o| normalize_origin(o)).collect()
}

fn with_project(mut v: Value, slug: &str) -> Value {
    if let Some(o) = v.as_object_mut() {
        o.insert("ok".into(), json!(true));
        o.insert("project".into(), json!(slug));
    }
    v
}

fn setup_body(a: &SetupArgs) -> Result<Value, ApiError> {
    // Callers refuse bad origins first; keep the guard here too.
    let origins = normalize_all(&a.origins).map_err(|_| ApiError::BadBody)?;
    let mut body = json!({
        "env": a.env.as_str(),
        "allowed_origins": origins,
        "replace": a.replace,
    });
    if let Some(n) = a.rate_limit {
        body["rate_limit_per_min"] = json!(n);
    }
    Ok(body)
}

fn setup(client: &Client, slug: &str, a: &SetupArgs) -> Result<Value, ApiError> {
    let path = format!("/v1/cli/projects/{slug}/site/setup");
    let resp = client.post(&path, &setup_body(a)?)?;
    Ok(with_project(resp, slug))
}

fn seen_events(v: &Value) -> bool {
    v["status"] == "seen" && v["accepted_last_hour"].as_u64().is_some_and(|n| n > 0)
}

/// Test-key events do not show on the dashboard.
fn received_line(env: Env, v: &Value) -> Option<String> {
    if matches!(env, Env::Test) || !seen_events(v) {
        return None;
    }
    let count = |n: u64, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    let numbers = match v["pageviews_last_hour"].as_u64().filter(|n| *n > 0) {
        Some(n) => count(n, "page view", "page views"),
        None => count(
            v["accepted_last_hour"].as_u64().unwrap_or(0),
            "event",
            "events",
        ),
    };
    Some(format!(
        "dif analytics received {numbers} in the last hour."
    ))
}

fn claim_lines(env: Env, v: &Value, dashboard_url: &str) -> Vec<String> {
    let Some(received) = received_line(env, v) else {
        return Vec::new();
    };
    vec![
        received,
        format!("See them at {dashboard_url}"),
        "If you have not claimed the project yet, sign in there to claim it.".into(),
    ]
}

fn check(
    client: &Client,
    slug: &str,
    env: Env,
    wait: Duration,
    clock: &dyn Clock,
) -> Result<Value, ApiError> {
    let path = format!("/v1/cli/projects/{slug}/site/install-check");
    Ok(with_project(
        poll_check(client, &path, env, wait, clock)?,
        slug,
    ))
}

/// Open the check window at `path`.
/// Then read until events arrive.
fn poll_check(
    client: &Client,
    path: &str,
    env: Env,
    wait: Duration,
    clock: &dyn Clock,
) -> Result<Value, ApiError> {
    client.post(path, &json!({ "env": env.as_str() }))?;
    let get_path = format!("{path}?env={}", env.as_str());
    // A wait past the clock's range has no deadline.
    let deadline = clock.now().checked_add(wait);
    loop {
        let resp = client.get(&get_path)?;
        let left = deadline.map_or(Duration::MAX, |d| d.saturating_duration_since(clock.now()));
        if wait.is_zero() || seen_events(&resp) || left.is_zero() {
            return Ok(resp);
        }
        clock.sleep(POLL.min(left));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud::fake_server::FakeServer;
    use std::cell::{Cell, RefCell};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;

    struct FakeClock {
        now: Cell<Instant>,
        sleeps: RefCell<Vec<u64>>,
    }

    impl FakeClock {
        fn new() -> Self {
            FakeClock {
                now: Cell::new(Instant::now()),
                sleeps: RefCell::new(Vec::new()),
            }
        }
    }

    impl Clock for FakeClock {
        fn now(&self) -> Instant {
            self.now.get()
        }
        fn sleep(&self, d: Duration) {
            self.sleeps.borrow_mut().push(d.as_secs());
            self.now.set(self.now.get() + d);
        }
    }

    fn client(server: &FakeServer) -> Client {
        Client::new(&server.url, Some("dif_cli_x".into()))
    }

    fn setup_args(origins: Vec<String>) -> SetupArgs {
        SetupArgs {
            env: Env::Live,
            origins,
            rate_limit: None,
            replace: false,
            project: None,
            unclaimed: false,
        }
    }

    fn usage(f: Failure) -> (&'static str, u8) {
        (f.code, f.exit)
    }

    #[test]
    fn normalize_origin_accepts_scheme_host_port() {
        assert_eq!(
            normalize_origin("https://Example.com:8443").unwrap(),
            "https://example.com:8443"
        );
        assert_eq!(
            normalize_origin(" HTTP://Localhost ").unwrap(),
            "http://localhost"
        );
    }

    #[test]
    fn normalize_origin_handles_ipv6_hosts() {
        assert_eq!(normalize_origin("http://[::1]").unwrap(), "http://[::1]");
        assert_eq!(
            normalize_origin("http://[::1]:5173").unwrap(),
            "http://[::1]:5173"
        );
        for raw in ["http://[::1", "http://[::1]x", "http://[::1]:", "http://[]"] {
            assert_eq!(
                usage(normalize_origin(raw).unwrap_err()),
                ("usage", 2),
                "{raw}"
            );
        }
    }

    #[test]
    fn normalize_origin_refuses_path_and_slash() {
        for raw in [
            "https://example.com/",
            "https://example.com/app",
            "https://example.com?x=1",
            "https://example.com#top",
        ] {
            assert_eq!(
                usage(normalize_origin(raw).unwrap_err()),
                ("usage", 2),
                "{raw}"
            );
        }
    }

    #[test]
    fn normalize_origin_refuses_other_schemes() {
        assert_eq!(
            usage(normalize_origin("ftp://x").unwrap_err()),
            ("usage", 2)
        );
        assert_eq!(
            usage(normalize_origin("example.com").unwrap_err()),
            ("usage", 2)
        );
    }

    #[test]
    fn setup_posts_the_contract_body() {
        let server = FakeServer::start(|_| (200, r#"{"env":"live"}"#.into()));
        let a = setup_args(vec!["https://Example.com".into()]);
        let out = setup(&client(&server), "acme", &a).unwrap();
        let reqs = server.requests.lock().unwrap();
        assert_eq!(reqs[0].method, "POST");
        assert_eq!(reqs[0].path, "/v1/cli/projects/acme/site/setup");
        let body: Value = serde_json::from_str(&reqs[0].body).unwrap();
        assert_eq!(
            body,
            json!({"env":"live","allowed_origins":["https://example.com"],"replace":false})
        );
        assert_eq!(out["ok"], true);
        assert_eq!(out["project"], "acme");
    }

    #[test]
    fn setup_passes_key_through_unchanged() {
        let a = setup_args(vec!["https://example.com".into()]);
        for (body, want) in [
            (
                r#"{"key":"dif_pk_live_0123abcd_Xy3kQ9pLm2"}"#,
                json!("dif_pk_live_0123abcd_Xy3kQ9pLm2"),
            ),
            (r#"{"key":null}"#, Value::Null),
        ] {
            let server = FakeServer::start(move |_| (200, body.into()));
            let out = setup(&client(&server), "acme", &a).unwrap();
            assert_eq!(out["key"], want);
            assert!(out.as_object().unwrap().contains_key("key"));
        }
    }

    #[test]
    fn key_line_shows_key_or_fallback() {
        assert_eq!(
            key_line(&json!({"key":"dif_pk_live_0123abcd_Xy3kQ9pLm2"})),
            "key: dif_pk_live_0123abcd_Xy3kQ9pLm2"
        );
        for v in [json!({"key":null}), json!({})] {
            assert_eq!(
                key_line(&v),
                "key: not available — copy it from Settings → Site"
            );
        }
    }

    #[test]
    fn setup_sends_rate_limit_only_when_set() {
        let server = FakeServer::start(|_| (200, "{}".into()));
        let mut a = setup_args(vec!["https://example.com".into()]);
        a.rate_limit = Some(120);
        a.replace = true;
        setup(&client(&server), "acme", &a).unwrap();
        let body: Value = serde_json::from_str(&server.requests.lock().unwrap()[0].body).unwrap();
        assert_eq!(body["rate_limit_per_min"], 120);
        assert_eq!(body["replace"], true);
    }

    #[test]
    fn setup_refuses_more_than_32_origins() {
        let server = FakeServer::start(|_| (200, "{}".into()));
        let origins: Vec<String> = (0..33).map(|i| format!("https://a{i}.com")).collect();
        let f = normalize_all(&origins).unwrap_err();
        assert_eq!(usage(f), ("usage", 2));
        assert!(setup(&client(&server), "acme", &setup_args(origins)).is_err());
        assert!(server.paths().is_empty());
    }

    /// Answer GETs from `gets` in order, then repeat the last.
    fn check_server(gets: Vec<&'static str>) -> FakeServer {
        let n = AtomicUsize::new(0);
        FakeServer::start(move |req| {
            if req.method == "POST" {
                return (200, "{}".into());
            }
            let i = n.fetch_add(1, Ordering::SeqCst).min(gets.len() - 1);
            (200, gets[i].into())
        })
    }

    const ZERO: &str = r#"{"status":"seen","accepted_last_hour":0,"pageviews_last_hour":0}"#;
    const THREE: &str = r#"{"status":"seen","accepted_last_hour":3,"pageviews_last_hour":2}"#;

    fn get_count(server: &FakeServer) -> usize {
        server
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.method == "GET")
            .count()
    }

    #[test]
    fn check_posts_then_gets_once_without_wait() {
        let server = check_server(vec![ZERO]);
        let clock = FakeClock::new();
        let out = check(&client(&server), "acme", Env::Test, Duration::ZERO, &clock).unwrap();
        assert_eq!(
            server.paths(),
            [
                "/v1/cli/projects/acme/site/install-check",
                "/v1/cli/projects/acme/site/install-check?env=test"
            ]
        );
        assert_eq!(out["accepted_last_hour"], 0);
        assert_eq!(out["ok"], true);
        assert!(clock.sleeps.borrow().is_empty());
    }

    #[test]
    fn check_wait_stops_when_events_arrive() {
        let server = check_server(vec![ZERO, THREE]);
        let clock = FakeClock::new();
        let out = check(
            &client(&server),
            "acme",
            Env::Live,
            Duration::from_secs(60),
            &clock,
        )
        .unwrap();
        assert_eq!(server.paths().len(), 3);
        assert_eq!(out["accepted_last_hour"], 3);
    }

    #[test]
    fn check_wait_gives_up_after_the_wait() {
        let server = check_server(vec![ZERO]);
        let clock = FakeClock::new();
        let out = check(
            &client(&server),
            "acme",
            Env::Live,
            Duration::from_secs(25),
            &clock,
        )
        .unwrap();
        assert_eq!(get_count(&server), 4);
        assert_eq!(*clock.sleeps.borrow(), vec![10, 10, 5]);
        assert_eq!(out["ok"], true);
    }

    #[test]
    fn check_huge_wait_does_not_panic() {
        let server = check_server(vec![THREE]);
        let clock = FakeClock::new();
        let wait = Duration::from_secs(u64::MAX);
        let out = check(&client(&server), "acme", Env::Live, wait, &clock).unwrap();
        assert_eq!(out["accepted_last_hour"], 3);
    }

    #[test]
    fn check_wait_keeps_polling_on_unknown_key() {
        let server = check_server(vec![
            r#"{"status":"unknown_key","accepted_last_hour":null,"pageviews_last_hour":null}"#,
            r#"{"status":"seen","accepted_last_hour":2,"pageviews_last_hour":1}"#,
        ]);
        let clock = FakeClock::new();
        check(
            &client(&server),
            "acme",
            Env::Live,
            Duration::from_secs(60),
            &clock,
        )
        .unwrap();
        assert_eq!(get_count(&server), 2);
    }

    #[test]
    fn claim_lines_give_the_first_numbers_and_the_dashboard() {
        let url = "https://cloud.dif.sh/acme";
        assert_eq!(
            claim_lines(Env::Live, &serde_json::from_str(THREE).unwrap(), url),
            [
                "dif analytics received 2 page views in the last hour.",
                "See them at https://cloud.dif.sh/acme",
                "If you have not claimed the project yet, sign in there to claim it.",
            ]
        );
        let one = json!({"status":"seen","accepted_last_hour":1,"pageviews_last_hour":0});
        assert_eq!(
            claim_lines(Env::Live, &one, url)[0],
            "dif analytics received 1 event in the last hour."
        );
    }

    #[test]
    fn claim_lines_are_empty_until_events_arrive() {
        let unknown =
            json!({"status":"unknown_key","accepted_last_hour":null,"pageviews_last_hour":null});
        for v in [serde_json::from_str(ZERO).unwrap(), unknown] {
            assert!(claim_lines(Env::Live, &v, "https://cloud.dif.sh/acme").is_empty());
        }
    }

    #[test]
    fn claim_lines_are_empty_for_the_test_key() {
        let v = serde_json::from_str(THREE).unwrap();
        assert!(claim_lines(Env::Test, &v, "https://cloud.dif.sh/acme").is_empty());
    }

    #[test]
    fn check_passes_null_counts_through() {
        let server = check_server(vec![
            r#"{"status":"unavailable","accepted_last_hour":null,"pageviews_last_hour":null}"#,
        ]);
        let clock = FakeClock::new();
        let out = check(&client(&server), "acme", Env::Live, Duration::ZERO, &clock).unwrap();
        assert!(out["accepted_last_hour"].is_null());
        assert!(out["pageviews_last_hour"].is_null());
    }

    use crate::cloud::credentials::StoredCredential;
    use crate::cloud::unclaimed::tests::{entry, store_in, OTHER_TOKEN, TOKEN};

    const CLAIM_OPEN: &str = r#"{"state":"open","events_used":41,"events_limit":10000,"ingest_until":"2026-12-17T18:04:00Z","delete_after":"2027-01-09T18:04:00Z"}"#;
    const SITE: &str = r#"{"env":"live","prefix":"0123abcd","key":"dif_site_live_0123abcd_x","allowed_origins":["https://example.com"],"rate_limit_per_min":300,"enabled":true}"#;

    /// One folder with its config dir, store and cloud env.
    struct World {
        tmp: tempfile::TempDir,
        env: CloudEnv,
        store: Store,
        clock: FakeClock,
        workspace: bool,
        starter: Option<FakeStarter>,
    }

    /// A terminal that gives one answer and counts its calls.
    struct FakeStarter {
        answer: Option<Start>,
        login_error: Option<&'static str>,
        cloud_url: String,
        asked: Cell<usize>,
        logins: Cell<usize>,
    }

    impl Starter for FakeStarter {
        fn ask(&self) -> Option<Start> {
            self.asked.set(self.asked.get() + 1);
            self.answer
        }
        fn login(&self, env: &CloudEnv) -> Result<(), Failure> {
            self.logins.set(self.logins.get() + 1);
            if let Some(code) = self.login_error {
                return Err(Failure::new(code, 1, "the login stopped"));
            }
            env.save_credential(&StoredCredential {
                token: "dif_cli_new".into(),
                cloud_url: self.cloud_url.clone(),
                user: None,
                expires_at: None,
            })
            .unwrap();
            Ok(())
        }
    }

    impl World {
        fn new(server: &FakeServer) -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let env = CloudEnv {
                config_dir: Some(tmp.path().join("dif")),
                token: None,
                cloud_url: Some(server.url.clone()),
            };
            let store = store_in(tmp.path(), &server.url);
            World {
                tmp,
                env,
                store,
                clock: FakeClock::new(),
                workspace: false,
                starter: None,
            }
        }

        /// A terminal where the person gives `answer`.
        fn on_terminal(mut self, answer: Option<Start>) -> Self {
            self.starter = Some(FakeStarter {
                answer,
                login_error: None,
                cloud_url: self.store.cloud_url.clone(),
                asked: Cell::new(0),
                logins: Cell::new(0),
            });
            self
        }

        fn asked(&self) -> usize {
            self.starter.as_ref().map_or(0, |s| s.asked.get())
        }

        fn logins(&self) -> usize {
            self.starter.as_ref().map_or(0, |s| s.logins.get())
        }

        fn logged_in(mut self) -> Self {
            self.env.token = Some("dif_cli_x".into());
            self
        }

        fn with_entry(self, token: &str) -> Self {
            let e = entry(&self.store.cloud_url, self.tmp.path(), token);
            self.store.save(e).unwrap();
            self
        }

        fn run(&self, cmd: &SiteCommand) -> Result<Value, Failure> {
            let ctx = Ctx {
                starter: self.starter.as_ref().map(|s| s as &dyn Starter),
                env: &self.env,
                store: &self.store,
                workspace: self.workspace.then(|| self.tmp.path()),
                folder: self.tmp.path(),
                clock: &self.clock,
            };
            execute(cmd, &ctx)
        }

        fn has_entry(&self) -> bool {
            self.store.find(self.tmp.path()).is_some()
        }
    }

    fn setup_cmd(unclaimed: bool) -> SiteCommand {
        SiteCommand::Setup(SetupArgs {
            unclaimed,
            ..setup_args(vec!["https://Example.com".into()])
        })
    }

    fn check_cmd() -> SiteCommand {
        SiteCommand::Check(CheckArgs {
            env: Env::Live,
            wait: 0,
            project: None,
        })
    }

    fn claim_cmd(org: Option<&str>, name: Option<&str>) -> SiteCommand {
        SiteCommand::Claim(ClaimArgs {
            org: org.map(String::from),
            name: name.map(String::from),
        })
    }

    /// Answer the unclaimed routes for a live project.
    fn unclaimed_server() -> FakeServer {
        FakeServer::start(|req| match (req.method.as_str(), req.path.as_str()) {
            ("POST", "/v1/cli/unclaimed") => (
                201,
                format!(
                    r#"{{"project":"u-k3j9x2m4qa","name":"my-app","claim_token":"{TOKEN}","claim_url":"https://cloud.test/claim/{TOKEN}","claim":{CLAIM_OPEN},"site":{SITE}}}"#
                ),
            ),
            ("POST", "/v1/cli/unclaimed/site/setup") => {
                (200, format!(r#"{{"env":"live","claim":{CLAIM_OPEN}}}"#))
            }
            ("POST", "/v1/cli/unclaimed/site/install-check") => (202, "{}".into()),
            ("GET", "/v1/cli/unclaimed/site/install-check?env=live") => (
                200,
                format!(
                    r#"{{"status":"seen","accepted_last_hour":3,"pageviews_last_hour":2,"lines":[],"claim":{CLAIM_OPEN}}}"#
                ),
            ),
            _ => (200, r#"{"env":"live","status":"seen"}"#.into()),
        })
    }

    fn fail_server(status: u16, body: &'static str) -> FakeServer {
        FakeServer::start(move |req| {
            if req.path.starts_with("/v1/cli/unclaimed") {
                (status, body.into())
            } else {
                (200, r#"{"env":"live","status":"seen"}"#.into())
            }
        })
    }

    #[test]
    fn project_with_unclaimed_is_usage_without_a_request() {
        let server = unclaimed_server();
        let cmd = SiteCommand::Setup(SetupArgs {
            project: Some("acme".into()),
            unclaimed: true,
            ..setup_args(vec!["https://example.com".into()])
        });
        let f = World::new(&server).run(&cmd).unwrap_err();
        assert_eq!(usage(f), ("usage", 2));
        assert!(server.paths().is_empty());
    }

    #[test]
    fn no_login_and_no_flag_is_not_logged_in_and_names_the_flag() {
        let server = unclaimed_server();
        let world = World::new(&server);
        for cmd in [setup_cmd(false), check_cmd()] {
            let f = world.run(&cmd).unwrap_err();
            assert_eq!((f.code, f.exit), ("not_logged_in", 2));
            assert!(f.message.contains("--unclaimed"), "{}", f.message);
        }
        assert!(server.paths().is_empty());
    }

    fn body_of(server: &FakeServer, i: usize) -> Value {
        serde_json::from_str(&server.requests.lock().unwrap()[i].body).unwrap()
    }

    #[test]
    fn the_question_is_asked_only_for_setup_with_no_login_entry_or_flag() {
        let server = unclaimed_server();
        let cancel = || World::new(&server).on_terminal(None);

        let world = cancel();
        let _ = world.run(&setup_cmd(false));
        assert_eq!(world.asked(), 1);

        let with_project = SiteCommand::Setup(SetupArgs {
            project: Some("acme".into()),
            ..setup_args(vec!["https://example.com".into()])
        });
        for (world, cmd) in [
            (cancel(), setup_cmd(true)),
            (cancel(), check_cmd()),
            (cancel(), with_project),
            (cancel().logged_in(), setup_cmd(false)),
            (cancel().with_entry(TOKEN), setup_cmd(false)),
        ] {
            let _ = world.run(&cmd);
            assert_eq!(world.asked(), 0, "{cmd:?}");
        }
    }

    #[test]
    fn the_no_account_answer_sends_the_request_of_the_flag() {
        let server = unclaimed_server();
        World::new(&server).run(&setup_cmd(true)).unwrap();
        let world = World::new(&server).on_terminal(Some(Start::Unclaimed));

        let out = world.run(&setup_cmd(false)).unwrap();

        assert_eq!(server.paths(), ["/v1/cli/unclaimed", "/v1/cli/unclaimed"]);
        // The folder name differs per world, so it is left out.
        let body = |i| {
            let mut b = body_of(&server, i);
            b.as_object_mut().unwrap().remove("name");
            b
        };
        assert_eq!(body(1), body(0));
        assert_eq!(out["created"], true);
        assert!(world.has_entry());
        assert_eq!(world.logins(), 0);
    }

    #[test]
    fn the_sign_in_answer_runs_the_login_then_the_logged_in_path() {
        let server = FakeServer::start(|req| match req.path.as_str() {
            "/v1/cli/projects" => (200, r#"{"projects":[{"slug":"shop"}]}"#.into()),
            _ => (200, SITE.into()),
        });
        let mut world = World::new(&server).on_terminal(Some(Start::Login));
        world.workspace = true;

        let out = world.run(&setup_cmd(false)).unwrap();

        assert_eq!(world.logins(), 1);
        assert_eq!(
            server.paths(),
            ["/v1/cli/projects", "/v1/cli/projects/shop/site/setup"]
        );
        assert_eq!(
            server.requests.lock().unwrap()[1].auth,
            "Bearer dif_cli_new"
        );
        assert_eq!(
            body_of(&server, 1),
            json!({ "env": "live", "allowed_origins": ["https://example.com"], "replace": false })
        );
        assert_eq!(out["project"], "shop");
        assert!(out.get("unclaimed").is_none());
        assert!(!world.has_entry());
    }

    const CHOOSE: &str = "choose a project: pass --project <slug>";
    const SIGNED_IN: &str =
        "You are signed in and the login is saved. The next run does not ask again.";

    fn projects_server(slugs: &[&str]) -> FakeServer {
        let projects: Vec<Value> = slugs.iter().map(|s| json!({ "slug": s })).collect();
        let body = json!({ "projects": projects }).to_string();
        FakeServer::start(move |_| (200, body.clone()))
    }

    #[test]
    fn the_sign_in_answer_lists_the_projects_when_none_is_picked() {
        let server = projects_server(&["shop", "blog"]);
        let world = World::new(&server).on_terminal(Some(Start::Login));
        let f = world.run(&setup_cmd(false)).unwrap_err();
        assert_eq!((f.code, f.exit), ("needs_selection", 2));
        assert_eq!(
            f.message,
            format!("{CHOOSE}\n  --project shop\n  --project blog\n{SIGNED_IN}")
        );
        assert_eq!(f.extra["projects"].as_array().unwrap().len(), 2);
        assert!(world.env.session().is_some());
    }

    #[test]
    fn the_sign_in_answer_caps_a_long_project_list() {
        let slugs: Vec<String> = (0..13).map(|i| format!("p{i}")).collect();
        let slugs: Vec<&str> = slugs.iter().map(String::as_str).collect();
        let server = projects_server(&slugs);
        let world = World::new(&server).on_terminal(Some(Start::Login));
        let f = world.run(&setup_cmd(false)).unwrap_err();
        assert!(f.message.contains("\n  --project p9\n  and 3 more\n"));
        assert!(!f.message.contains("p10"), "{}", f.message);
    }

    #[test]
    fn the_sign_in_answer_names_the_create_command_when_there_is_no_project() {
        for (workspace, make) in [
            (true, "dif connect --create"),
            (false, "dif init, then dif connect --create"),
        ] {
            let server = projects_server(&[]);
            let mut world = World::new(&server).on_terminal(Some(Start::Login));
            world.workspace = workspace;
            let f = world.run(&setup_cmd(false)).unwrap_err();
            assert_eq!((f.code, f.exit), ("needs_selection", 2));
            assert_eq!(
                f.message,
                format!(
                    "{CHOOSE}\nThis account has no project. Make one: {make}\n\
                     Then run dif site setup again.\n{SIGNED_IN}"
                )
            );
            assert!(world.env.session().is_some());
        }
    }

    #[test]
    fn a_login_from_before_keeps_the_short_message() {
        let server = projects_server(&["shop", "blog"]);
        let world = World::new(&server).on_terminal(None).logged_in();
        let f = world.run(&setup_cmd(false)).unwrap_err();
        assert_eq!(f.message, CHOOSE);
    }

    #[test]
    fn a_failed_login_passes_its_error_and_makes_nothing() {
        let server = unclaimed_server();
        let mut world = World::new(&server).on_terminal(Some(Start::Login));
        world.starter.as_mut().unwrap().login_error = Some("expired_token");
        let f = world.run(&setup_cmd(false)).unwrap_err();
        assert_eq!((f.code, f.exit), ("expired_token", 1));
        assert_eq!(f.message, "the login stopped");
        assert_eq!(world.logins(), 1);
        assert!(server.paths().is_empty());
        assert!(world.env.session().is_none());
        assert!(!world.has_entry());
    }

    #[test]
    fn a_cancelled_question_is_not_logged_in_and_makes_nothing() {
        let server = unclaimed_server();
        let world = World::new(&server).on_terminal(None);
        let f = world.run(&setup_cmd(false)).unwrap_err();
        assert_eq!((f.code, f.exit), ("not_logged_in", 2));
        assert!(f.message.contains("--unclaimed"), "{}", f.message);
        assert_eq!((world.asked(), world.logins()), (1, 0));
        assert!(server.paths().is_empty());
        assert!(!world.has_entry());
    }

    #[test]
    fn a_usage_error_comes_before_the_question() {
        let server = unclaimed_server();
        let world = World::new(&server).on_terminal(Some(Start::Unclaimed));
        let bad_origin = SiteCommand::Setup(setup_args(vec!["example.com".into()]));
        assert_eq!(usage(world.run(&bad_origin).unwrap_err()), ("usage", 2));
        assert_eq!(world.asked(), 0);

        // The no-account answer cannot take a rate limit.
        let limited = SiteCommand::Setup(SetupArgs {
            rate_limit: Some(60),
            ..setup_args(vec!["https://example.com".into()])
        });
        let f = world.run(&limited).unwrap_err();
        assert_eq!((f.code, f.exit), ("not_logged_in", 2));
        let ids: Vec<&Value> = f.extra["choices"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| &c["id"])
            .collect();
        assert_eq!(ids, ["login"]);
        assert!(!f.message.contains("--unclaimed"), "{}", f.message);
        assert!(f.message.contains("dif auth login"), "{}", f.message);
        assert_eq!(world.asked(), 0);
        assert!(server.paths().is_empty());
    }

    #[test]
    fn a_refused_no_account_answer_starts_no_login() {
        for body in [
            r#"{"error":"unclaimed_unavailable"}"#,
            r#"{"error":"rate_limited","retry_after":60}"#,
        ] {
            let status = if body.contains("rate_limited") {
                429
            } else {
                503
            };
            let server = fail_server(status, body);
            let world = World::new(&server).on_terminal(Some(Start::Unclaimed));
            let f = world.run(&setup_cmd(false)).unwrap_err();
            assert_eq!(f.exit, 1, "{body}");
            assert!(
                f.message.ends_with("\nSign in to go on: dif auth login"),
                "{}",
                f.message
            );
            assert_eq!(f.message.matches("dif auth login").count(), 1, "{body}");
            assert_eq!(world.logins(), 0);
            assert_eq!(server.paths(), ["/v1/cli/unclaimed"]);
            assert!(world.env.session().is_none());
        }
    }

    #[test]
    fn the_flag_keeps_its_own_message_when_the_server_refuses() {
        let server = fail_server(503, r#"{"error":"unclaimed_unavailable"}"#);
        let world = World::new(&server).on_terminal(Some(Start::Unclaimed));
        let f = world.run(&setup_cmd(true)).unwrap_err();
        assert!(!f.message.contains("Sign in to go on"), "{}", f.message);
    }

    #[test]
    fn not_logged_in_lists_the_two_commands_with_the_flags_of_the_call() {
        let server = unclaimed_server();
        let cmd = SiteCommand::Setup(SetupArgs {
            env: Env::Test,
            replace: true,
            ..setup_args(vec![
                "http://Localhost:5173".into(),
                "http://[::1]:5173".into(),
            ])
        });
        let f = World::new(&server).run(&cmd).unwrap_err();
        assert_eq!((f.code, f.exit), ("not_logged_in", 2));
        assert_eq!(
            f.to_json()["choices"],
            json!([
                {
                    "id": "unclaimed",
                    "command": "dif site setup --env test --origin http://localhost:5173 --origin 'http://[::1]:5173' --replace --unclaimed",
                    "why": "Continue with no account. Claim the project later.",
                },
                {
                    "id": "login",
                    "command": "dif auth login",
                    "why": "Sign in or create an account now, then run the same command again.",
                },
            ])
        );
        assert!(server.paths().is_empty());
    }

    #[test]
    fn choices_are_absent_on_every_other_failure() {
        let server = fail_server(503, r#"{"error":"unclaimed_unavailable"}"#);
        let world = World::new(&server);
        let bad_origin = SiteCommand::Setup(setup_args(vec!["example.com".into()]));
        for cmd in [
            check_cmd(),
            setup_cmd(true),
            bad_origin,
            claim_cmd(None, None),
        ] {
            let f = world.run(&cmd).unwrap_err();
            assert!(!f.extra.contains_key("choices"), "{}", f.code);
        }
        let f = world
            .with_entry(TOKEN)
            .run(&claim_cmd(None, None))
            .unwrap_err();
        assert_eq!(f.code, "not_logged_in");
        assert!(!f.extra.contains_key("choices"));
    }

    #[test]
    fn shell_word_quotes_what_a_shell_would_read() {
        assert_eq!(
            shell_word("https://example.com:8443"),
            "https://example.com:8443"
        );
        assert_eq!(shell_word("http://[::1]"), "'http://[::1]'");
        assert_eq!(shell_word("http://a;b"), "'http://a;b'");
        assert_eq!(shell_word("http://a'b"), r"'http://a'\''b'");
    }

    #[test]
    fn unclaimed_with_no_login_creates_and_saves_the_entry() {
        let server = unclaimed_server();
        let world = World::new(&server);
        std::fs::write(
            world.tmp.path().join("package.json"),
            r#"{"name":"@acme/my-app"}"#,
        )
        .unwrap();

        let out = world.run(&setup_cmd(true)).unwrap();

        let reqs = server.requests.lock().unwrap();
        assert_eq!(reqs.len(), 1);
        assert_eq!(
            (reqs[0].method.as_str(), reqs[0].path.as_str()),
            ("POST", "/v1/cli/unclaimed")
        );
        assert_eq!(reqs[0].auth, "");
        // No hostname and no git remote leave the machine.
        assert_eq!(
            serde_json::from_str::<Value>(&reqs[0].body).unwrap(),
            json!({
                "env": "live",
                "allowed_origins": ["https://example.com"],
                "name": "my-app",
                "client_name": "dif",
                "client_version": env!("CARGO_PKG_VERSION"),
            })
        );
        let claim_url = format!("https://cloud.test/claim/{TOKEN}");
        assert_eq!(
            out,
            json!({
                "ok": true,
                "project": "u-k3j9x2m4qa",
                "env": "live", "prefix": "0123abcd", "key": "dif_site_live_0123abcd_x",
                "allowed_origins": ["https://example.com"], "rate_limit_per_min": 300, "enabled": true,
                "unclaimed": true,
                "created": true,
                "claim": serde_json::from_str::<Value>(CLAIM_OPEN).unwrap(),
                "claim_url": claim_url,
            })
        );
        let saved = world.store.find(world.tmp.path()).unwrap();
        assert_eq!(saved.token, TOKEN);
        assert_eq!(saved.claim_url, claim_url);
        assert_eq!(saved.project.as_deref(), Some("u-k3j9x2m4qa"));
    }

    #[test]
    fn name_hint_drops_a_name_the_server_would_refuse() {
        let tmp = tempfile::tempdir().unwrap();
        let write = |name: &str| {
            let pkg = json!({ "name": name }).to_string();
            std::fs::write(tmp.path().join("package.json"), pkg).unwrap();
        };
        write("@acme/my.app_2");
        assert_eq!(name_hint(tmp.path()).as_deref(), Some("my.app_2"));
        write("caf\u{e9}");
        assert_eq!(name_hint(tmp.path()), None);
        write(&"a".repeat(65));
        assert_eq!(name_hint(tmp.path()), None);
    }

    #[test]
    fn create_answer_without_a_claim_token_is_a_cloud_error() {
        let server = FakeServer::start(|_| {
            (
                201,
                format!(
                    r#"{{"project":"u-x","claim_url":"u","claim_token":"nope","site":{SITE}}}"#
                ),
            )
        });
        let world = World::new(&server);
        let f = world.run(&setup_cmd(true)).unwrap_err();
        assert_eq!((f.code, f.exit), ("cloud_error", 1));
        assert!(!world.has_entry());
    }

    #[test]
    fn create_errors_map_to_the_contract_codes() {
        let server = fail_server(503, r#"{"error":"unclaimed_unavailable"}"#);
        let f = World::new(&server).run(&setup_cmd(true)).unwrap_err();
        assert_eq!((f.code, f.exit), ("unclaimed_unavailable", 1));
        assert!(f.message.contains("dif auth login"), "{}", f.message);

        let server = fail_server(429, r#"{"error":"rate_limited","retry_after":60}"#);
        let f = World::new(&server).run(&setup_cmd(true)).unwrap_err();
        assert_eq!((f.code, f.exit), ("rate_limited", 1));
        assert_eq!(f.to_json()["retry_after"], 60);
        assert!(f.message.contains("dif auth login"), "{}", f.message);
    }

    #[test]
    fn a_login_with_no_entry_sends_the_same_requests_as_before() {
        let server = unclaimed_server();
        let world = World::new(&server).logged_in();
        let with_project = |unclaimed: bool| {
            SiteCommand::Setup(SetupArgs {
                project: (!unclaimed).then(|| "acme".to_string()),
                unclaimed,
                ..setup_args(vec!["https://example.com".into()])
            })
        };
        world.run(&with_project(false)).unwrap();
        assert_eq!(server.paths(), ["/v1/cli/projects/acme/site/setup"]);
        assert_eq!(server.requests.lock().unwrap()[0].auth, "Bearer dif_cli_x");

        // With a login the flag does nothing.
        let f = world.run(&with_project(true)).unwrap_err();
        assert_eq!(f.code, "needs_selection");
        assert_eq!(server.paths()[1], "/v1/cli/projects");
        assert!(!world.has_entry());
    }

    #[test]
    fn an_entry_wins_over_a_login_for_setup() {
        let server = unclaimed_server();
        let world = World::new(&server).logged_in().with_entry(TOKEN);
        let out = world.run(&setup_cmd(false)).unwrap();

        let reqs = server.requests.lock().unwrap();
        assert_eq!(reqs.len(), 1);
        assert_eq!(reqs[0].path, "/v1/cli/unclaimed/site/setup");
        assert_eq!(reqs[0].auth, format!("Bearer {TOKEN}"));
        assert_eq!(
            serde_json::from_str::<Value>(&reqs[0].body).unwrap(),
            json!({"env":"live","allowed_origins":["https://example.com"],"replace":false})
        );
        assert_eq!(out["ok"], true);
        assert_eq!(out["project"], "u-k3j9x2m4qa");
        assert_eq!(out["unclaimed"], true);
        assert_eq!(out["created"], false);
        assert_eq!(out["claim"]["events_used"], 41);
        assert_eq!(
            out["claim_url"],
            format!("{}/claim/{TOKEN}", world.store.cloud_url)
        );
    }

    #[test]
    fn check_on_an_entry_uses_the_claim_token_routes() {
        let server = unclaimed_server();
        let world = World::new(&server).with_entry(TOKEN);
        let out = world.run(&check_cmd()).unwrap();

        assert_eq!(
            server.paths(),
            [
                "/v1/cli/unclaimed/site/install-check",
                "/v1/cli/unclaimed/site/install-check?env=live"
            ]
        );
        let claim_url = format!("{}/claim/{TOKEN}", world.store.cloud_url);
        assert_eq!(out["ok"], true);
        assert_eq!(out["project"], "u-k3j9x2m4qa");
        assert_eq!(out["unclaimed"], true);
        assert_eq!(out["claim"]["state"], "open");
        assert_eq!(out["claim_url"], claim_url.as_str());
        assert_eq!(out["dashboard_url"], claim_url.as_str());
        assert_eq!(out["accepted_last_hour"], 3);
        assert!(out.get("created").is_none());
    }

    #[test]
    fn the_project_flag_skips_the_entry() {
        let server = unclaimed_server();
        let world = World::new(&server).logged_in().with_entry(TOKEN);
        let cmd = SiteCommand::Check(CheckArgs {
            env: Env::Live,
            wait: 0,
            project: Some("acme".into()),
        });
        let out = world.run(&cmd).unwrap();
        assert_eq!(
            server.paths()[0],
            "/v1/cli/projects/acme/site/install-check"
        );
        assert!(out.get("unclaimed").is_none());
        assert!(world.has_entry());
    }

    #[test]
    fn the_env_claim_token_wins_over_the_entry() {
        let server = unclaimed_server();
        let mut world = World::new(&server).with_entry(TOKEN);
        world.store.env_token = Some(OTHER_TOKEN.into());
        let out = world.run(&setup_cmd(false)).unwrap();
        assert_eq!(
            server.requests.lock().unwrap()[0].auth,
            format!("Bearer {OTHER_TOKEN}")
        );
        assert!(out["project"].is_null());
        assert_eq!(
            out["claim_url"],
            format!("{}/claim/{OTHER_TOKEN}", world.store.cloud_url)
        );
    }

    #[test]
    fn rate_limit_on_an_unclaimed_project_is_usage() {
        let server = unclaimed_server();
        let cmd = |unclaimed| {
            SiteCommand::Setup(SetupArgs {
                rate_limit: Some(100),
                unclaimed,
                ..setup_args(vec!["https://example.com".into()])
            })
        };
        let f = World::new(&server).run(&cmd(true)).unwrap_err();
        assert_eq!(usage(f), ("usage", 2));
        let world = World::new(&server).with_entry(TOKEN);
        let f = world.run(&cmd(false)).unwrap_err();
        assert!(
            f.message.contains("claim the project first"),
            "{}",
            f.message
        );
        assert_eq!(usage(f), ("usage", 2));
        assert!(server.paths().is_empty());
    }

    #[test]
    fn rate_limit_with_a_login_asks_if_the_project_was_claimed() {
        let cmd = SiteCommand::Setup(SetupArgs {
            rate_limit: Some(100),
            ..setup_args(vec!["https://example.com".into()])
        });
        let probe = "/v1/cli/unclaimed/site/install-check?env=live";

        let server = unclaimed_server();
        let world = World::new(&server).logged_in().with_entry(TOKEN);
        let f = world.run(&cmd).unwrap_err();
        assert_eq!(usage(f), ("usage", 2));
        assert!(world.has_entry());
        assert_eq!(server.paths(), [probe]);

        let server = fail_server(
            410,
            r#"{"error":"already_claimed","hint":"dif auth login"}"#,
        );
        let world = World::new(&server).logged_in().with_entry(TOKEN);
        // The login path runs next and asks for the slug.
        let f = world.run(&cmd).unwrap_err();
        assert_eq!(f.code, "needs_selection");
        assert!(!world.has_entry());
        assert_eq!(server.paths(), [probe, "/v1/cli/projects"]);

        let server = fail_server(401, r#"{"error":"claim_token_invalid"}"#);
        let world = World::new(&server).logged_in().with_entry(TOKEN);
        let f = world.run(&cmd).unwrap_err();
        assert_eq!((f.code, f.exit), ("claim_token_invalid", 2));
        assert!(!world.has_entry());
    }

    #[test]
    fn already_claimed_drops_the_entry_and_falls_back_to_the_login() {
        let server = fail_server(
            410,
            r#"{"error":"already_claimed","hint":"dif auth login"}"#,
        );

        let world = World::new(&server).with_entry(TOKEN);
        let f = world.run(&check_cmd()).unwrap_err();
        assert_eq!((f.code, f.exit), ("already_claimed", 2));
        assert!(!world.has_entry());

        let world = World::new(&server).logged_in().with_entry(TOKEN);
        // The login path runs next and asks for the slug.
        let f = world.run(&check_cmd()).unwrap_err();
        assert_eq!(f.code, "needs_selection");
        assert!(!world.has_entry());
        let paths = server.paths();
        assert_eq!(paths[paths.len() - 1], "/v1/cli/projects");
    }

    #[test]
    fn claim_token_invalid_drops_the_entry_even_with_a_login() {
        let server = fail_server(401, r#"{"error":"claim_token_invalid"}"#);
        let world = World::new(&server).logged_in().with_entry(TOKEN);
        let f = world.run(&setup_cmd(false)).unwrap_err();
        assert_eq!((f.code, f.exit), ("claim_token_invalid", 2));
        assert!(!world.has_entry());
        assert_eq!(server.paths(), ["/v1/cli/unclaimed/site/setup"]);
    }

    #[test]
    fn another_error_keeps_the_entry() {
        let server = fail_server(409, r#"{"error":"site_not_set_up"}"#);
        let world = World::new(&server).with_entry(TOKEN);
        let f = world.run(&check_cmd()).unwrap_err();
        assert_eq!(f.code, "site_not_set_up");
        assert!(world.has_entry());
    }

    fn with_claim(claim: Value) -> Value {
        json!({
            "status": "seen", "accepted_last_hour": 3, "pageviews_last_hour": 2,
            "claim": claim,
            "claim_url": "https://cloud.dif.sh/claim/dif_claim_x",
        })
    }

    fn claim_in(state: &str, used: Value) -> Value {
        json!({
            "state": state, "events_used": used, "events_limit": 10000,
            "ingest_until": "2026-12-17T18:04:00Z", "delete_after": "2027-01-09T18:04:00Z",
        })
    }

    const LINK: &str = "See the numbers and claim it: https://cloud.dif.sh/claim/dif_claim_x";

    #[test]
    fn setup_lines_for_an_open_project() {
        assert_eq!(
            unclaimed_setup_lines(&with_claim(claim_in("open", json!(0)))),
            [
                "This project has no account yet. It takes events until Dec 17 or 10,000 events, whichever comes first.",
                LINK,
                "Keep this link private. Anyone who has it can see the numbers and claim the project.",
            ]
        );
    }

    #[test]
    fn check_lines_for_an_open_project() {
        assert_eq!(
            unclaimed_check_lines(Env::Live, &with_claim(claim_in("open", json!(41)))),
            [
                "dif analytics received 2 page views in the last hour.",
                "41 of 10,000 events used. Events stop on Dec 17 unless you claim the project.",
                LINK,
            ]
        );
    }

    #[test]
    fn check_lines_leave_out_a_null_count() {
        let lines = unclaimed_check_lines(Env::Test, &with_claim(claim_in("open", Value::Null)));
        assert_eq!(
            lines,
            ["Events stop on Dec 17 unless you claim the project.", LINK]
        );
    }

    #[test]
    fn check_lines_for_the_stop_states() {
        let lines =
            unclaimed_check_lines(Env::Test, &with_claim(claim_in("over_cap", json!(10412))));
        assert_eq!(
            lines,
            [
                "This project reached 10,000 events and takes no more. Claim it to turn events back on.",
                "It is deleted on Jan 9 if nobody claims it.",
                LINK,
            ]
        );
        let lines = unclaimed_check_lines(Env::Test, &with_claim(claim_in("expired", Value::Null)));
        assert_eq!(
            lines,
            [
                "This project stopped taking events on Dec 17. Claim it to turn events back on.",
                "It is deleted on Jan 9 if nobody claims it.",
                LINK,
            ]
        );
    }

    #[test]
    fn day_reads_the_date_in_utc() {
        assert_eq!(day(&json!("2026-12-17T23:30:00-05:00")), "Dec 18");
        assert_eq!(day(&json!("not a date")), "not a date");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1234567), "1,234,567");
    }

    const CLAIMED: &str = r#"{"slug":"my-app","name":"My App","org":{"slug":"acme","name":"Acme"},"dashboard_url":"https://cloud.test/my-app","project_key":"dif_pk_live_abc","repo":{"status":"unlinked","github_install_url":"https://github.test/install"}}"#;

    #[test]
    fn claim_posts_the_token_and_drops_the_entry() {
        let server = FakeServer::start(|_| (200, CLAIMED.into()));
        let mut world = World::new(&server).logged_in().with_entry(TOKEN);
        let out = world.run(&claim_cmd(None, None)).unwrap();

        {
            let reqs = server.requests.lock().unwrap();
            assert_eq!(reqs.len(), 1);
            assert_eq!(
                (reqs[0].method.as_str(), reqs[0].path.as_str()),
                ("POST", "/v1/cli/unclaimed/claim")
            );
            assert_eq!(reqs[0].auth, "Bearer dif_cli_x");
            assert_eq!(
                serde_json::from_str::<Value>(&reqs[0].body).unwrap(),
                json!({ "claim_token": TOKEN })
            );
        }
        assert_eq!(
            out,
            json!({
                "ok": true,
                "project": { "slug": "my-app", "name": "My App", "org": "acme" },
                "dashboard_url": "https://cloud.test/my-app",
                "repo": { "status": "unlinked", "github_install_url": "https://github.test/install" },
            })
        );
        assert!(!world.has_entry());

        // In a workspace the answer says how to link it.
        world = world.with_entry(TOKEN);
        world.workspace = true;
        let out = world.run(&claim_cmd(Some("acme"), Some("Shop"))).unwrap();
        assert_eq!(out["next"], "dif connect --project my-app");
        let reqs = server.requests.lock().unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&reqs[1].body).unwrap(),
            json!({ "claim_token": TOKEN, "org": "acme", "name": "Shop" })
        );
    }

    #[test]
    fn claim_needs_an_entry_then_a_login() {
        let server = FakeServer::start(|_| (200, CLAIMED.into()));
        let f = World::new(&server)
            .logged_in()
            .run(&claim_cmd(None, None))
            .unwrap_err();
        assert_eq!((f.code, f.exit), ("no_unclaimed_project", 2));

        let world = World::new(&server).with_entry(TOKEN);
        let f = world.run(&claim_cmd(None, None)).unwrap_err();
        assert_eq!((f.code, f.exit), ("not_logged_in", 2));
        assert!(world.has_entry());

        let f = world.run(&claim_cmd(Some("a/b"), None)).unwrap_err();
        assert_eq!(usage(f), ("usage", 2));
        assert!(server.paths().is_empty());
    }

    fn claim_error(status: u16, body: &'static str) -> (Failure, bool) {
        let server = fail_server(status, body);
        let world = World::new(&server).logged_in().with_entry(TOKEN);
        let f = world.run(&claim_cmd(Some("acme"), None)).unwrap_err();
        (f, world.has_entry())
    }

    #[test]
    fn claim_drops_the_entry_only_for_a_dead_token() {
        let (f, kept) = claim_error(404, r#"{"error":"claim_token_invalid"}"#);
        assert_eq!((f.code, f.exit, kept), ("claim_token_invalid", 2, false));
        let (f, kept) = claim_error(410, r#"{"error":"already_claimed"}"#);
        assert_eq!((f.code, f.exit, kept), ("already_claimed", 2, false));

        let (f, kept) = claim_error(409, r#"{"error":"org_not_eligible"}"#);
        assert_eq!((f.code, f.exit, kept), ("org_not_eligible", 1, true));
        let (f, kept) = claim_error(404, r#"{"error":"org_not_found"}"#);
        assert_eq!((f.code, f.exit, kept), ("org_not_found", 2, true));
        assert!(f.message.contains("acme"), "{}", f.message);
        let (f, kept) = claim_error(403, r#"{"error":"forbidden"}"#);
        assert_eq!((f.code, f.exit, kept), ("forbidden", 1, true));
        let (f, kept) = claim_error(401, r#"{"error":"unauthorized"}"#);
        assert_eq!((f.code, f.exit, kept), ("token_invalid", 2, true));
    }

    #[test]
    fn claim_keeps_the_org_choices_of_the_server() {
        let (f, kept) = claim_error(
            400,
            r#"{"error":"org_required","orgs":[{"slug":"a","name":"A","role":"owner"}]}"#,
        );
        assert_eq!((f.code, f.exit, kept), ("org_required", 2, true));
        assert_eq!(f.to_json()["orgs"][0]["slug"], "a");
        assert!(f.message.contains("--org"), "{}", f.message);
        assert!(!f.message.contains("--create"), "{}", f.message);

        let (f, kept) = claim_error(
            409,
            r#"{"error":"no_org","create_url":"https://c.test/orgs/new","invitations":[{"role":"admin"}]}"#,
        );
        assert_eq!((f.code, f.exit, kept), ("no_org", 2, true));
        let v = f.to_json();
        assert_eq!(v["create_url"], "https://c.test/orgs/new");
        assert_eq!(v["invitations"][0]["role"], "admin");
        assert!(
            f.message
                .contains("or open the claim link and make an org there"),
            "{}",
            f.message
        );
    }
}
