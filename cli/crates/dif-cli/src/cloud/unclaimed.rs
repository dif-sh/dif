//! Claim tokens of unclaimed projects, one per cloud URL and folder.

use super::credentials::{create_private_dir, write_private};
use super::CloudEnv;
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};

const UNCLAIMED_FILE: &str = "unclaimed.json";
const CLAIM_TOKEN_PREFIX: &str = "dif_claim_";
const CLAIM_TOKEN_BODY_LEN: usize = 43;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub cloud_url: String,
    pub root: String,
    pub project: String,
    pub claim_token: String,
    pub claim_url: String,
    pub ingest_until: String,
    pub delete_after: String,
}

/// The claim token that applies to one folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claim {
    pub token: String,
    pub claim_url: String,
    /// `None` for a `DIF_CLAIM_TOKEN` with no stored entry.
    pub project: Option<String>,
}

/// The stored entries, plus `DIF_CLAIM_TOKEN`.
/// Tests set both without the real env.
#[derive(Debug, Clone)]
pub struct Store {
    pub path: Option<PathBuf>,
    pub env_token: Option<String>,
    pub cloud_url: String,
}

impl Store {
    pub fn from_process(env: &CloudEnv) -> Self {
        let raw = std::env::var("DIF_CLAIM_TOKEN")
            .ok()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());
        let env_token = raw.clone().filter(|t| is_claim_token(t));
        if raw.is_some() && env_token.is_none() {
            eprintln!("note: DIF_CLAIM_TOKEN is not a dif_claim_ token; it is ignored");
        }
        Store {
            path: env.config_dir.as_ref().map(|d| d.join(UNCLAIMED_FILE)),
            env_token,
            cloud_url: env.login_url(),
        }
    }

    fn file(&self) -> io::Result<&Path> {
        self.path.as_deref().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "no config directory: set HOME or XDG_CONFIG_HOME",
            )
        })
    }

    /// A bad file is an error, not an empty list.
    /// A write of an empty list loses every token.
    fn entries(&self) -> io::Result<Vec<Entry>> {
        let Some(path) = &self.path else {
            return Ok(Vec::new());
        };
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        // The serde message can quote a token. Give the place only.
        serde_json::from_str(&text).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "{} does not parse at line {}, column {}; fix or remove it",
                    path.display(),
                    e.line(),
                    e.column()
                ),
            )
        })
    }

    /// Change the list while no other dif process does.
    fn update(&self, change: impl FnOnce(&mut Vec<Entry>) -> bool) -> io::Result<()> {
        let path = self.file()?;
        create_private_dir(path)?;
        let lock = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(path.with_extension("lock"))?;
        let mut lock = fd_lock::RwLock::new(lock);
        let _guard = lock.write()?;
        let mut entries = self.entries()?;
        if !change(&mut entries) {
            return Ok(());
        }
        write_private(path, &entries)
    }

    fn matches(&self, e: &Entry, root: &Path) -> bool {
        e.cloud_url == self.cloud_url && Path::new(&e.root) == root
    }

    /// `DIF_CLAIM_TOKEN` wins over the stored entry.
    pub fn find(&self, root: &Path) -> Option<Claim> {
        let stored = self
            .entries()
            .unwrap_or_default()
            .into_iter()
            .find(|e| self.matches(e, root));
        if let Some(token) = &self.env_token {
            return Some(Claim {
                claim_url: format!("{}/claim/{token}", self.cloud_url),
                project: stored
                    .filter(|e| &e.claim_token == token)
                    .map(|e| e.project),
                token: token.clone(),
            });
        }
        stored.map(|e| Claim {
            token: e.claim_token,
            claim_url: e.claim_url,
            project: Some(e.project),
        })
    }

    /// A folder has one entry per cloud URL.
    /// A new entry replaces the old one.
    pub fn save(&self, entry: Entry) -> io::Result<()> {
        self.update(|entries| {
            entries.retain(|e| !self.matches(e, Path::new(&entry.root)));
            entries.push(entry);
            true
        })
    }

    /// Drop the entries that hold a dead token.
    pub fn remove(&self, token: &str) -> io::Result<()> {
        // A lock needs the config dir. Do not make it for nothing.
        if !self.path.as_deref().is_some_and(Path::exists) {
            return Ok(());
        }
        self.update(|entries| {
            let before = entries.len();
            entries.retain(|e| e.claim_token != token);
            entries.len() != before
        })
    }
}

/// The claim for the current folder.
pub fn for_cwd(env: &CloudEnv) -> Option<Claim> {
    let cwd = std::env::current_dir().ok()?;
    Store::from_process(env).find(&folder_root(&cwd))
}

/// `dif_claim_` plus 43 base64url characters.
pub fn is_claim_token(s: &str) -> bool {
    s.strip_prefix(CLAIM_TOKEN_PREFIX).is_some_and(|body| {
        body.len() == CLAIM_TOKEN_BODY_LEN
            && body
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    })
}

/// The folder an entry belongs to: the dif workspace root,
/// else the git top level, else `cwd`.
pub fn folder_root(cwd: &Path) -> PathBuf {
    dif_core::workspace::find_workspace_root(cwd)
        // Git prints another form of the path on Windows.
        .or_else(|| git_top_level(cwd).and_then(|top| top.canonicalize().ok()))
        .or_else(|| cwd.canonicalize().ok())
        .unwrap_or_else(|| cwd.to_path_buf())
}

fn git_top_level(cwd: &Path) -> Option<PathBuf> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(["rev-parse", "--show-toplevel"])
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let top = String::from_utf8(out.stdout).ok()?;
    let top = top.trim_end_matches(['\r', '\n']);
    (!top.is_empty()).then(|| PathBuf::from(top))
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub const TOKEN: &str = "dif_claim_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    pub const OTHER_TOKEN: &str = "dif_claim_BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";

    pub fn store_in(dir: &Path, cloud_url: &str) -> Store {
        Store {
            path: Some(dir.join("dif").join(UNCLAIMED_FILE)),
            env_token: None,
            cloud_url: cloud_url.into(),
        }
    }

    pub fn entry(cloud_url: &str, root: &Path, token: &str) -> Entry {
        Entry {
            cloud_url: cloud_url.into(),
            root: root.display().to_string(),
            project: "u-k3j9x2m4qa".into(),
            claim_token: token.into(),
            claim_url: format!("{cloud_url}/claim/{token}"),
            ingest_until: "2026-12-17T18:04:00Z".into(),
            delete_after: "2027-01-09T18:04:00Z".into(),
        }
    }

    const CLOUD: &str = "https://cloud.dif.sh";

    #[test]
    fn claim_token_shape() {
        assert!(is_claim_token(TOKEN));
        assert!(is_claim_token(
            "dif_claim_abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNO_-"
        ));
        for bad in [
            "",
            "dif_claim_",
            "dif_cli_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
            &TOKEN[..TOKEN.len() - 1],
            &format!("{TOKEN}A"),
            &format!("{}/", &TOKEN[..TOKEN.len() - 1]),
        ] {
            assert!(!is_claim_token(bad), "{bad}");
        }
    }

    #[test]
    fn an_entry_matches_its_cloud_url_and_root_only() {
        let tmp = tempfile::tempdir().unwrap();
        let (a, b) = (tmp.path().join("a"), tmp.path().join("b"));
        let store = store_in(tmp.path(), CLOUD);
        store.save(entry(CLOUD, &a, TOKEN)).unwrap();

        let claim = store.find(&a).unwrap();
        assert_eq!(claim.token, TOKEN);
        assert_eq!(claim.project.as_deref(), Some("u-k3j9x2m4qa"));
        assert_eq!(claim.claim_url, format!("{CLOUD}/claim/{TOKEN}"));

        assert_eq!(store.find(&b), None);
        let local = store_in(tmp.path(), "http://localhost:4321");
        assert_eq!(local.find(&a), None);
    }

    #[test]
    fn a_new_entry_replaces_the_one_for_the_same_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let (a, b) = (tmp.path().join("a"), tmp.path().join("b"));
        let store = store_in(tmp.path(), CLOUD);
        store.save(entry(CLOUD, &a, TOKEN)).unwrap();
        store.save(entry(CLOUD, &b, TOKEN)).unwrap();
        store.save(entry(CLOUD, &a, OTHER_TOKEN)).unwrap();

        assert_eq!(store.find(&a).unwrap().token, OTHER_TOKEN);
        assert_eq!(store.find(&b).unwrap().token, TOKEN);
        assert_eq!(store.entries().unwrap().len(), 2);
    }

    #[test]
    fn the_env_token_wins_over_the_stored_entry() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("a");
        let mut store = store_in(tmp.path(), CLOUD);
        store.save(entry(CLOUD, &root, TOKEN)).unwrap();
        store.env_token = Some(OTHER_TOKEN.into());

        let claim = store.find(&root).unwrap();
        assert_eq!(claim.token, OTHER_TOKEN);
        assert_eq!(claim.claim_url, format!("{CLOUD}/claim/{OTHER_TOKEN}"));
        // The stored slug belongs to another token.
        assert_eq!(claim.project, None);

        store.env_token = Some(TOKEN.into());
        assert_eq!(
            store.find(&root).unwrap().project.as_deref(),
            Some("u-k3j9x2m4qa")
        );
    }

    #[test]
    fn the_env_token_applies_with_no_file() {
        let store = Store {
            path: None,
            env_token: Some(TOKEN.into()),
            cloud_url: CLOUD.into(),
        };
        assert_eq!(store.find(Path::new("/x")).unwrap().token, TOKEN);
    }

    #[test]
    fn remove_drops_only_the_entries_with_that_token() {
        let tmp = tempfile::tempdir().unwrap();
        let (a, b) = (tmp.path().join("a"), tmp.path().join("b"));
        let store = store_in(tmp.path(), CLOUD);
        store.save(entry(CLOUD, &a, TOKEN)).unwrap();
        store.save(entry(CLOUD, &b, OTHER_TOKEN)).unwrap();

        store.remove(TOKEN).unwrap();
        assert_eq!(store.find(&a), None);
        assert_eq!(store.find(&b).unwrap().token, OTHER_TOKEN);
    }

    #[test]
    fn remove_with_no_file_is_not_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        store_in(tmp.path(), CLOUD).remove(TOKEN).unwrap();
        assert!(!tmp.path().join("dif").exists());
    }

    #[test]
    fn parallel_saves_keep_every_entry() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store_in(tmp.path(), CLOUD);
        let roots: Vec<PathBuf> = (0..8).map(|i| tmp.path().join(i.to_string())).collect();
        std::thread::scope(|s| {
            for root in &roots {
                let store = &store;
                s.spawn(move || store.save(entry(CLOUD, root, TOKEN)).unwrap());
            }
        });
        for root in &roots {
            assert!(store.find(root).is_some(), "{}", root.display());
        }
    }

    #[test]
    fn a_file_that_does_not_parse_is_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store_in(tmp.path(), CLOUD);
        let path = store.path.clone().unwrap();
        store.save(entry(CLOUD, tmp.path(), TOKEN)).unwrap();
        let whole = std::fs::read_to_string(&path).unwrap();
        for bad in [
            &whole[..whole.len() / 2],
            &whole.replace("\"project\"", "\"slug\""),
        ] {
            std::fs::write(&path, bad).unwrap();
            assert_eq!(store.find(tmp.path()), None);

            let other = tmp.path().join("other");
            let err = store.save(entry(CLOUD, &other, OTHER_TOKEN)).unwrap_err();
            assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
            assert!(!err.to_string().contains(TOKEN), "{err}");
            assert!(store.remove(TOKEN).is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), bad);
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_file_is_mode_0600() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let store = store_in(tmp.path(), CLOUD);
        store.save(entry(CLOUD, tmp.path(), TOKEN)).unwrap();
        let mode = std::fs::metadata(store.path.as_ref().unwrap())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn folder_root_prefers_the_workspace_then_git_then_cwd() {
        let tmp = tempfile::tempdir().unwrap();
        let top = tmp.path().canonicalize().unwrap();
        let sub = top.join("apps").join("web");
        std::fs::create_dir_all(&sub).unwrap();
        // The temp dir can sit inside a git work tree.
        let outside_git = git_top_level(&top).is_none();
        if outside_git {
            assert_eq!(folder_root(&sub), sub);
        }

        let git = std::process::Command::new("git")
            .arg("-C")
            .arg(&top)
            .args(["init", "-q"])
            .status();
        if git.is_ok_and(|s| s.success()) {
            assert_eq!(folder_root(&sub), top);
        }

        let ws = top.join("apps");
        std::fs::create_dir_all(ws.join("dif")).unwrap();
        std::fs::write(ws.join(dif_core::paths::CONFIG_FILE), "project: x\n").unwrap();
        assert_eq!(folder_root(&sub), ws);
    }
}
