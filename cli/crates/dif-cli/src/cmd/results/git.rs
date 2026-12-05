//! `definition_commit` and `definition_dirty` of a metric file.

use std::path::Path;
use std::process::{Command, Stdio};

fn git(root: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status.success().then_some(out.stdout)
}

pub fn in_repo(root: &Path) -> bool {
    git(root, &["rev-parse", "--is-inside-work-tree"]).is_some_and(|o| o.starts_with(b"true"))
}

fn has_commit(root: &Path, rev: &str) -> bool {
    git(root, &["cat-file", "-e", &format!("{rev}^{{commit}}")]).is_some()
}

/// `rel` is relative to `root`.
fn file_at(root: &Path, rev: &str, rel: &str) -> Option<Vec<u8>> {
    git(root, &["show", &format!("{rev}:./{rel}")])
}

fn last_commit(root: &Path, base: &str, rel: &str) -> Option<String> {
    let out = git(root, &["log", "-1", "--format=%H", base, "--", rel])?;
    let sha = String::from_utf8(out).ok()?.trim().to_string();
    (!sha.is_empty()).then_some(sha)
}

/// The definition for the `dif-db` and `connector` sources: base `HEAD`.
pub fn local(root: &Path, rel: &str) -> (Option<String>, bool) {
    if !in_repo(root) {
        return (None, false);
    }
    let commit = last_commit(root, "HEAD", rel);
    let dirty = match &commit {
        Some(c) => file_at(root, c, rel) != std::fs::read(root.join(rel)).ok(),
        None => true,
    };
    (commit, dirty)
}

/// The definition for the hosted source: base `synced_commit`.
pub fn hosted(root: &Path, rel: &str, synced: Option<&str>) -> (Option<String>, bool) {
    let Some(synced) = synced.filter(|s| has_commit(root, s)) else {
        return (None, true);
    };
    let at_synced = file_at(root, synced, rel);
    let dirty =
        at_synced != file_at(root, "HEAD", rel) || at_synced != std::fs::read(root.join(rel)).ok();
    (last_commit(root, synced, rel), dirty)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(root: &Path, args: &[&str]) {
        let ok = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "git {args:?}");
    }

    fn head(root: &Path) -> String {
        String::from_utf8(git(root, &["rev-parse", "HEAD"]).unwrap())
            .unwrap()
            .trim()
            .to_string()
    }

    const REL: &str = "dif/metrics/m.yaml";

    #[test]
    fn local_and_hosted_follow_the_contract() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("dif/metrics")).unwrap();
        assert_eq!(local(root, REL), (None, false));

        run(root, &["init", "-q"]);
        std::fs::write(root.join(REL), "a\n").unwrap();
        assert_eq!(local(root, REL), (None, true));

        run(root, &["add", "."]);
        run(root, &["commit", "-qm", "one"]);
        let first = head(root);
        assert_eq!(local(root, REL), (Some(first.clone()), false));
        assert_eq!(
            hosted(root, REL, Some(&first)),
            (Some(first.clone()), false)
        );
        assert_eq!(hosted(root, REL, None), (None, true));
        assert_eq!(
            hosted(root, REL, Some("0123456789abcdef0123456789abcdef01234567")),
            (None, true)
        );

        std::fs::write(root.join(REL), "b\n").unwrap();
        assert_eq!(local(root, REL), (Some(first.clone()), true));
        assert_eq!(hosted(root, REL, Some(&first)), (Some(first.clone()), true));

        run(root, &["commit", "-qam", "two"]);
        let second = head(root);
        assert_eq!(local(root, REL), (Some(second.clone()), false));
        assert_eq!(hosted(root, REL, Some(&first)), (Some(first), true));
        assert_eq!(hosted(root, REL, Some(&second)), (Some(second), false));
    }
}
