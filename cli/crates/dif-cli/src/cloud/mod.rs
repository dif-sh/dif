//! dif.sh Cloud access for the cloud verbs: auth, connect, site, events.
//! Local verbs must not use it: they stay offline.

pub mod credentials;
#[cfg(test)]
pub mod fake_server;
pub mod unclaimed;

use console::style;
use serde_json::{json, Map, Value};
use std::process::ExitCode;
use std::time::{Duration, Instant};

pub use credentials::{CloudEnv, Session, Source};

pub const DEFAULT_CLOUD_URL: &str = "https://cloud.dif.sh";

/// A failed cloud call, before mapping to a contract code.
#[derive(Debug)]
pub enum ApiError {
    /// DNS, TLS, timeout or connection failure.
    Unreachable(String),
    /// The server answered with a non-2xx status.
    Status {
        status: u16,
        code: Option<String>,
        retry_after: Option<u64>,
        /// The server's `hint` string, if it sent one.
        hint: Option<String>,
        /// The whole JSON body, empty if it was not an object.
        body: Map<String, Value>,
    },
    /// A 2xx answer whose body is not a JSON object.
    BadBody,
}

impl ApiError {
    /// The server's `error` code, if it sent one.
    pub fn code(&self) -> Option<&str> {
        match self {
            ApiError::Status { code, .. } => code.as_deref(),
            _ => None,
        }
    }

    /// A field of the error body, if the server sent it.
    pub fn field(&self, key: &str) -> Option<&Value> {
        match self {
            ApiError::Status { body, .. } => body.get(key),
            _ => None,
        }
    }

    /// Map to the shared cloud error codes of the contract.
    pub fn into_failure(self) -> Failure {
        match self {
            ApiError::Unreachable(msg) => Failure::new(
                "cloud_unreachable",
                1,
                format!("could not reach dif analytics: {msg}"),
            ),
            ApiError::BadBody => Failure::new(
                "cloud_error",
                1,
                "dif analytics returned a response the CLI can't read",
            ),
            ApiError::Status {
                status,
                code,
                retry_after,
                hint,
                body,
            } => {
                if code.as_deref() == Some("service_unavailable") {
                    let mut f = Failure::new(
                        "service_unavailable",
                        1,
                        "dif analytics is down for a moment; try again in a few minutes",
                    );
                    if let Some(secs) = retry_after {
                        f = f.with("retry_after", json!(secs));
                    }
                    return f;
                }
                let mapped = site_route_failure(status, code.as_deref())
                    .or_else(|| unclaimed_route_failure(status, code.as_deref()));
                if let Some(f) = mapped {
                    return match hint {
                        Some(h) => f.with("hint", json!(h)),
                        None => f,
                    };
                }
                match status {
                    401 => Failure::new(
                        "token_invalid",
                        2,
                        "the token was rejected; run dif auth login",
                    ),
                    403 => Failure::new(
                        "forbidden",
                        1,
                        body.get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("the token lacks the role or scope"),
                    ),
                    429 => {
                        let mut f =
                            Failure::new("rate_limited", 1, "too many requests; retry later");
                        if let Some(secs) = retry_after {
                            f = f.with("retry_after", json!(secs));
                        }
                        f
                    }
                    _ => Failure::new(
                        "cloud_error",
                        1,
                        format!(
                            "dif analytics answered HTTP {status} ({})",
                            code.as_deref().unwrap_or("no error code")
                        ),
                    ),
                }
            }
        }
    }
}

/// Codes of the `/v1/cli/projects/:slug/...` routes only.
fn site_route_failure(status: u16, code: Option<&str>) -> Option<Failure> {
    let (name, exit, msg): (&'static str, u8, &str) = match (status, code?) {
        (403, "missing_scope") => (
            "missing_scope",
            2,
            "this login can't do that yet; run dif auth login again",
        ),
        (403, "not_project_manager") => (
            "not_project_manager",
            1,
            "only a project owner or admin can change site settings",
        ),
        (403, "site_analytics_unavailable") => (
            "site_analytics_unavailable",
            1,
            "site analytics is not available for this project yet",
        ),
        (404, "project_not_found") => (
            "project_not_found",
            2,
            "no project with that slug for this login",
        ),
        (400, "bad_request") => ("bad_request", 2, "dif analytics refused the request"),
        (409, "site_not_set_up") => (
            "site_not_set_up",
            1,
            "site analytics has no key for this env yet",
        ),
        _ => return None,
    };
    Some(Failure::new(name, exit, msg))
}

/// Codes of the `/v1/cli/unclaimed` routes only.
fn unclaimed_route_failure(status: u16, code: Option<&str>) -> Option<Failure> {
    let (name, exit, msg): (&'static str, u8, &str) = match (status, code?) {
        (401 | 404, "claim_token_invalid") => (
            "claim_token_invalid",
            2,
            "dif analytics does not know this unclaimed project: it was deleted after 30 days, \
             or the token is wrong; run dif site setup --unclaimed again (the site key changes)",
        ),
        (410, "already_claimed") => (
            "already_claimed",
            2,
            "this project was claimed; run dif auth login",
        ),
        (409, "org_not_eligible") => ("org_not_eligible", 1, "this org cannot hold site analytics"),
        (503, "unclaimed_unavailable") => (
            "unclaimed_unavailable",
            1,
            "projects with no account are not available right now; run dif auth login",
        ),
        _ => return None,
    };
    Some(Failure::new(name, exit, msg))
}

/// Time source for waits. Tests swap in a fake.
pub trait Clock {
    fn now(&self) -> Instant;
    fn sleep(&self, d: Duration);
}

pub struct RealClock;

impl Clock for RealClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
    fn sleep(&self, d: Duration) {
        std::thread::sleep(d);
    }
}

/// Blocking JSON client for one Cloud base URL.
pub struct Client {
    base: String,
    token: Option<String>,
    agent: ureq::Agent,
}

impl Client {
    pub fn new(base: &str, token: Option<String>) -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(30)))
            .http_status_as_error(false)
            .user_agent(format!("dif/{}", env!("CARGO_PKG_VERSION")))
            .build()
            .into();
        Client {
            base: base.trim_end_matches('/').to_string(),
            token,
            agent,
        }
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    pub fn get(&self, path: &str) -> Result<Value, ApiError> {
        let mut req = self.agent.get(format!("{}{path}", self.base));
        if let Some(t) = &self.token {
            req = req.header("Authorization", format!("Bearer {t}"));
        }
        read(req.call())
    }

    pub fn post(&self, path: &str, body: &Value) -> Result<Value, ApiError> {
        let mut req = self
            .agent
            .post(format!("{}{path}", self.base))
            .header("Content-Type", "application/json");
        if let Some(t) = &self.token {
            req = req.header("Authorization", format!("Bearer {t}"));
        }
        read(req.send(body.to_string()))
    }
}

fn read(result: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<Value, ApiError> {
    let mut resp = result.map_err(|e| ApiError::Unreachable(e.to_string()))?;
    let status = resp.status().as_u16();
    let retry_after = resp
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse().ok());
    let text = resp.body_mut().read_to_string().unwrap_or_default();
    let body: Option<Value> = serde_json::from_str(&text).ok().filter(Value::is_object);
    if (200..300).contains(&status) {
        return body.ok_or(ApiError::BadBody);
    }
    let body = match body {
        Some(Value::Object(map)) => map,
        _ => Map::new(),
    };
    let text_field = |k: &str| body.get(k).and_then(Value::as_str).map(String::from);
    Err(ApiError::Status {
        status,
        code: text_field("error"),
        retry_after: retry_after.or_else(|| body.get("retry_after").and_then(Value::as_u64)),
        hint: text_field("hint"),
        body,
    })
}

/// A contract error: stable `error` code, message and exit code.
#[derive(Debug)]
pub struct Failure {
    pub code: &'static str,
    pub message: String,
    pub exit: u8,
    pub extra: Map<String, Value>,
}

impl Failure {
    pub fn new(code: &'static str, exit: u8, message: impl Into<String>) -> Self {
        Failure {
            code,
            message: message.into(),
            exit,
            extra: Map::new(),
        }
    }

    pub fn with(mut self, key: &str, value: Value) -> Self {
        self.extra.insert(key.to_string(), value);
        self
    }

    pub fn to_json(&self) -> Value {
        let mut obj = self.extra.clone();
        obj.insert("ok".into(), json!(false));
        obj.insert("error".into(), json!(self.code));
        obj.insert("message".into(), json!(self.message));
        Value::Object(obj)
    }

    pub fn report(&self, json: bool) -> ExitCode {
        if json {
            println!("{}", serde_json::to_string_pretty(&self.to_json()).unwrap());
        } else {
            eprintln!("{} {}", style("✗").red().bold(), self.message);
        }
        ExitCode::from(self.exit)
    }
}

/// Map an authenticated call's error. Drop a rejected file token.
pub fn rejected(env: &CloudEnv, session: &Session, e: ApiError) -> Failure {
    let failure = e.into_failure();
    if failure.code == "token_invalid" && session.source == Source::File {
        // The token_invalid code matters more than a failed delete.
        let _ = env.delete_credential();
    }
    failure
}

/// Print a success object in JSON mode.
/// Return true when printed.
pub fn print_json(json: bool, value: &Value) -> bool {
    if json {
        println!("{}", serde_json::to_string_pretty(value).unwrap());
    }
    json
}

#[cfg(test)]
mod tests {
    use super::credentials::StoredCredential;
    use super::fake_server::FakeServer;
    use super::*;

    fn status(status: u16) -> ApiError {
        ApiError::Status {
            status,
            code: None,
            retry_after: None,
            hint: None,
            body: Map::new(),
        }
    }

    fn server_error(status: u16, body: &'static str) -> Failure {
        let server = FakeServer::start(move |_| (status, body.into()));
        Client::new(&server.url, None)
            .get("/v1/cli/projects/x/site")
            .unwrap_err()
            .into_failure()
    }

    fn env_with_file(dir: &std::path::Path, token: Option<&str>) -> CloudEnv {
        let env = CloudEnv {
            config_dir: Some(dir.join("dif")),
            token: token.map(String::from),
            cloud_url: None,
        };
        env.save_credential(&StoredCredential {
            token: "dif_cli_file".into(),
            cloud_url: DEFAULT_CLOUD_URL.into(),
            user: None,
            expires_at: None,
        })
        .unwrap();
        env
    }

    #[test]
    fn only_a_401_drops_the_file_credential() {
        let tmp = tempfile::tempdir().unwrap();
        let env = env_with_file(tmp.path(), None);
        let session = env.session().unwrap();

        let f = rejected(&env, &session, status(403));
        assert_eq!((f.code, f.exit), ("forbidden", 1));
        assert!(env.load_credential().is_some());

        let f = rejected(&env, &session, status(401));
        assert_eq!((f.code, f.exit), ("token_invalid", 2));
        assert!(env.load_credential().is_none());
    }

    #[test]
    fn a_rejected_env_token_keeps_the_file_credential() {
        let tmp = tempfile::tempdir().unwrap();
        let env = env_with_file(tmp.path(), Some("dif_cli_env"));
        let session = env.session().unwrap();

        let f = rejected(&env, &session, status(401));
        assert_eq!((f.code, f.exit), ("token_invalid", 2));
        assert!(env.load_credential().is_some());
    }

    #[test]
    fn rate_limit_takes_retry_after_from_the_body() {
        let server =
            FakeServer::start(|_| (429, r#"{"error":"rate_limited","retry_after":30}"#.into()));
        let f = Client::new(&server.url, None)
            .get("/v1/cli/whoami")
            .unwrap_err()
            .into_failure();
        assert_eq!((f.code, f.exit), ("rate_limited", 1));
        assert_eq!(f.to_json()["retry_after"], 30);
    }

    #[test]
    fn missing_scope_is_exit_2_with_hint() {
        let f = server_error(403, r#"{"error":"missing_scope","hint":"dif auth login"}"#);
        assert_eq!((f.code, f.exit), ("missing_scope", 2));
        assert_eq!(f.to_json()["hint"], "dif auth login");
    }

    #[test]
    fn missing_scope_keeps_the_file_credential() {
        let tmp = tempfile::tempdir().unwrap();
        let env = env_with_file(tmp.path(), None);
        let session = env.session().unwrap();
        let e = ApiError::Status {
            status: 403,
            code: Some("missing_scope".into()),
            retry_after: None,
            hint: None,
            body: Map::new(),
        };
        let f = rejected(&env, &session, e);
        assert_eq!(f.code, "missing_scope");
        assert!(env.load_credential().is_some());
    }

    #[test]
    fn other_403_is_still_forbidden() {
        let f = server_error(403, r#"{"error":"nope"}"#);
        assert_eq!((f.code, f.exit), ("forbidden", 1));
    }

    #[test]
    fn forbidden_keeps_the_server_message() {
        let f = server_error(
            403,
            r#"{"error":"forbidden","message":"Ask an org admin."}"#,
        );
        assert_eq!(
            (f.code, f.message.as_str()),
            ("forbidden", "Ask an org admin.")
        );
    }

    #[test]
    fn manager_and_analytics_403s_are_exit_1() {
        let f = server_error(403, r#"{"error":"not_project_manager"}"#);
        assert_eq!((f.code, f.exit), ("not_project_manager", 1));
        let f = server_error(403, r#"{"error":"site_analytics_unavailable"}"#);
        assert_eq!((f.code, f.exit), ("site_analytics_unavailable", 1));
    }

    #[test]
    fn project_not_found_and_bad_request_are_exit_2() {
        let f = server_error(404, r#"{"error":"project_not_found"}"#);
        assert_eq!((f.code, f.exit), ("project_not_found", 2));
        let f = server_error(400, r#"{"error":"bad_request","hint":"origins"}"#);
        assert_eq!((f.code, f.exit), ("bad_request", 2));
        assert_eq!(f.to_json()["hint"], "origins");
    }

    #[test]
    fn site_not_set_up_is_exit_1() {
        let f = server_error(409, r#"{"error":"site_not_set_up"}"#);
        assert_eq!((f.code, f.exit), ("site_not_set_up", 1));
    }

    #[test]
    fn unclaimed_route_codes_map_to_their_own_failures() {
        for (status, code, exit) in [
            (401, "claim_token_invalid", 2),
            (404, "claim_token_invalid", 2),
            (410, "already_claimed", 2),
            (409, "org_not_eligible", 1),
            (503, "unclaimed_unavailable", 1),
        ] {
            let e = ApiError::Status {
                status,
                code: Some(code.into()),
                retry_after: None,
                hint: None,
                body: Map::new(),
            };
            let f = e.into_failure();
            assert_eq!((f.code, f.exit), (code, exit), "{status}");
        }
    }

    #[test]
    fn a_dead_claim_token_keeps_the_login() {
        let tmp = tempfile::tempdir().unwrap();
        let env = env_with_file(tmp.path(), None);
        let session = env.session().unwrap();
        let e = ApiError::Status {
            status: 401,
            code: Some("claim_token_invalid".into()),
            retry_after: None,
            hint: None,
            body: Map::new(),
        };
        assert_eq!(rejected(&env, &session, e).code, "claim_token_invalid");
        assert!(env.load_credential().is_some());
    }

    #[test]
    fn unauthenticated_401_is_token_invalid() {
        let f = server_error(401, r#"{"error":"unauthenticated"}"#);
        assert_eq!((f.code, f.exit), ("token_invalid", 2));
    }

    #[test]
    fn service_unavailable_is_its_own_code() {
        let f = server_error(503, r#"{"error":"service_unavailable","retry_after":30}"#);
        assert_eq!((f.code, f.exit), ("service_unavailable", 1));
        assert!(f.message.contains("try again"), "{}", f.message);
        assert_eq!(f.to_json()["retry_after"], 30);
    }

    #[test]
    fn events_503_is_cloud_error() {
        let f = server_error(503, r#"{"error":"unavailable"}"#);
        assert_eq!((f.code, f.exit), ("cloud_error", 1));
        assert!(f.message.contains("unavailable"));
    }
}
