//! Fetching repositories at a ref: a shallow fetch of exactly that ref (tag, branch or commit)
//! into a cache directory, or a local checkout used as it is.

use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, thiserror::Error)]
pub enum FetchError {
    #[error("git {args} failed in {dir}: {stderr}")]
    Git {
        args: String,
        dir: String,
        stderr: String,
    },
    #[error("cannot run git: {0}")]
    Spawn(#[from] std::io::Error),
}

fn git(dir: &Path, args: &[&str]) -> Result<String, FetchError> {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()?;
    if !output.status.success() {
        return Err(FetchError::Git {
            args: args.join(" "),
            dir: dir.display().to_string(),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// The checked-out commit of a repository.
pub fn head_commit(dir: &Path) -> Result<String, FetchError> {
    git(dir, &["rev-parse", "HEAD"])
}

/// `cache/<name>` checked out at `git_ref` from `url`, fetched shallowly. A cache already at
/// that commit is reused without network access when `git_ref` is a full commit id.
pub fn fetch(cache: &Path, name: &str, url: &str, git_ref: &str) -> Result<PathBuf, FetchError> {
    let dir = cache.join(name);
    std::fs::create_dir_all(&dir)?;
    if !dir.join(".git").exists() {
        git(&dir, &["init", "-q"])?;
    }
    if is_commit(git_ref) && head_commit(&dir).is_ok_and(|head| head == git_ref) {
        return Ok(dir);
    }
    git(
        &dir,
        &["fetch", "-q", "--depth", "1", "--no-tags", url, git_ref],
    )?;
    git(&dir, &["checkout", "-q", "--force", "FETCH_HEAD"])?;
    git(&dir, &["clean", "-qfdx"])?;
    Ok(dir)
}

pub fn is_commit(git_ref: &str) -> bool {
    git_ref.len() == 40 && git_ref.chars().all(|c| c.is_ascii_hexdigit())
}

/// The version shown in citations: the tag itself, or the first 7 characters of the commit.
pub fn version_label(git_ref: &str, commit: &str) -> String {
    if is_commit(git_ref) || git_ref.is_empty() {
        commit.chars().take(7).collect()
    } else {
        git_ref.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_are_versions_and_commits_are_shortened() {
        let commit = "93e0fc413d70180b1ffcd4afc8b5db40bac3314a";
        assert_eq!(version_label("v1.1.0", commit), "v1.1.0");
        assert_eq!(version_label(commit, commit), "93e0fc4");
        assert_eq!(version_label("", commit), "93e0fc4");
        assert!(is_commit(commit));
        assert!(!is_commit("main"));
    }

    #[test]
    fn a_local_repository_is_fetched_at_a_tag() {
        let base = std::env::temp_dir().join(format!("docs-rag-fetch-{}", std::process::id()));
        let origin = base.join("origin");
        std::fs::create_dir_all(&origin).unwrap();
        let run = |args: &[&str]| git(&origin, args).unwrap();
        run(&["init", "-q", "-b", "main"]);
        std::fs::write(origin.join("README.md"), "# One\n").unwrap();
        run(&["add", "."]);
        run(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-qm",
            "one",
        ]);
        run(&["tag", "v1.0.0"]);
        std::fs::write(origin.join("README.md"), "# Two\n").unwrap();
        run(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-qam",
            "two",
        ]);

        let url = origin.to_str().unwrap();
        let dir = fetch(&base.join("cache"), "repo", url, "v1.0.0").unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("README.md")).unwrap(),
            "# One\n"
        );
        let dir = fetch(&base.join("cache"), "repo", url, "main").unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("README.md")).unwrap(),
            "# Two\n"
        );
        assert!(fetch(&base.join("cache"), "repo", url, "v9.9.9").is_err());
        std::fs::remove_dir_all(&base).unwrap();
    }
}
