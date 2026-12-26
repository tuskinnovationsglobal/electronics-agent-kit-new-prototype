//! Check results kept between calls (ADR-0124), in the person's local application data:
//! `%LOCALAPPDATA%\EAK\cache\<project id>\<key>.json` on Windows. Not in the project folder: that one
//! is often synchronised, and a sync client that uploads these files would also hold them open.
//!
//! The key is a hash of the project, the arguments, the rule or tool and the identity of this
//! build, so a changed design, another profile or a new EAK version never meets an old result.
//! The folder is safe to delete at any time and is bounded in size.
//!
//! Reads and checks use it. An edit gate or an export does not: a file anybody can write must not
//! decide whether fabrication files are released, so those see only results of their own process.

use eak_validation::memo::{self, Entry, Shelf, Use};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::SystemTime;

/// Where earlier versions kept them, in the project folder. Never read, written or deleted.
pub const OLD_DIR: &str = ".eak-cache";
const FILES: usize = 200;
const BYTES: u64 = 64 << 20;
/// A run shorter than this is repeated rather than stored.
const MIN_MS: u64 = 250;
/// Overrides [`MIN_MS`], for tests.
pub const ENV_MIN_MS: &str = "EAK_CACHE_MIN_MS";

/// The person's own folder for data that can be made again and is not synchronised.
fn local_data() -> Option<PathBuf> {
    let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let base = if cfg!(windows) {
        var("LOCALAPPDATA")?.join("EAK").join("cache")
    } else if cfg!(target_os = "macos") {
        var("HOME")?.join("Library/Caches/EAK")
    } else {
        let home = || var("HOME").map(|h| h.join(".cache"));
        var("XDG_CACHE_HOME").or_else(home)?.join("eak")
    };
    base.is_absolute().then_some(base)
}

/// The folder of one project. `None` without a local data folder: then nothing is stored.
pub fn home(project_id: &str) -> Option<PathBuf> {
    // The id comes from a file and becomes part of a path.
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    let safe = (1..=80).contains(&project_id.len()) && project_id.chars().all(plain);
    let name = match safe {
        true => project_id.to_string(),
        false => format!("id-{}", crate::design::fingerprint(&project_id.into())),
    };
    Some(local_data()?.join(name))
}

/// The id of the project saved in `dir`.
pub(crate) fn project_id(dir: &Path) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct Head {
        id: String,
    }
    let text = std::fs::read(dir.join(eak_runtime::store::PROJECT_FILE)).ok()?;
    serde_json::from_slice::<Head>(&text).ok().map(|h| h.id)
}

/// What to say about the folder of an earlier version, if the project still has one.
pub(crate) fn old_folder(project: &Path) -> Option<String> {
    let old = project.join(OLD_DIR);
    old.is_dir().then(|| {
        let old = old.display();
        format!("{old} is from an earlier version and no longer used; it can be deleted")
    })
}

struct Disk {
    dir: PathBuf,
    min_ms: u64,
}

impl Shelf for Disk {
    fn load(&self, key: &str) -> Option<Entry> {
        let path = self.dir.join(format!("{key}.json"));
        let entry: Entry = serde_json::from_str(&std::fs::read_to_string(&path).ok()?).ok()?;
        // The oldest files go first: one that is used counts as new.
        if let Ok(f) = std::fs::OpenOptions::new().append(true).open(&path) {
            let _ = f.set_modified(SystemTime::now());
        }
        Some(entry)
    }

    /// Best effort: a result that cannot be stored is computed again next time.
    fn store(&self, entry: &Entry) {
        if entry.compute_ms < self.min_ms || std::fs::create_dir_all(&self.dir).is_err() {
            return;
        }
        let Ok(text) = serde_json::to_string(entry) else {
            return;
        };
        let path = self.dir.join(format!("{}.json", entry.key));
        if eak_runtime::store::atomic_write(&path, text.as_bytes()).is_ok() {
            trim(&self.dir, FILES, BYTES);
        }
    }
}

/// Remove the results used longest ago until the folder is within its bounds.
fn trim(dir: &Path, files: usize, bytes: u64) {
    let Ok(list) = std::fs::read_dir(dir) else {
        return;
    };
    let mut kept: Vec<(SystemTime, u64, PathBuf)> = list
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| {
            let m = e.metadata().ok().filter(|m| m.is_file())?;
            Some((m.modified().ok()?, m.len(), e.path()))
        })
        .collect();
    kept.sort_by_key(|f| std::cmp::Reverse(f.0));
    let mut sum = 0;
    for (i, (_, len, path)) in kept.iter().enumerate() {
        sum += len;
        if i >= files || sum > bytes {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// What tells this build from every other one. A development build has no commit in its version,
/// so there the program file itself stands for it.
fn engine_id() -> &'static str {
    static ID: OnceLock<String> = OnceLock::new();
    ID.get_or_init(|| {
        let version = eak_core::version::build_version();
        if !version.contains("development build") {
            return version;
        }
        let exe = std::env::current_exe().and_then(std::fs::metadata).ok();
        let file = exe.map(|m| (m.len(), m.modified().ok()));
        format!("{version} {file:?}")
    })
}

/// Run `work` with stored results in use. `project` is the id of the project whose stored results
/// may be used; `None` for work that decides about an edit or an export.
pub fn scoped<T>(project: Option<&str>, work: impl FnOnce() -> T) -> (T, Vec<Use>) {
    let shelf = project.and_then(home).map(|dir| {
        let min_ms = std::env::var(ENV_MIN_MS).ok().and_then(|v| v.parse().ok());
        Arc::new(Disk {
            dir,
            min_ms: min_ms.unwrap_or(MIN_MS),
        }) as Arc<dyn Shelf>
    });
    memo::scoped(engine_id(), shelf, work)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(key: &str, compute_ms: u64) -> Entry {
        Entry {
            key: key.into(),
            compute_ms,
            computed_at_ms: 1,
            text: "{}".into(),
        }
    }

    #[test]
    fn a_project_id_names_one_folder_and_never_a_path() {
        let base = local_data().unwrap();
        assert_eq!(home("proj_1a-b").unwrap(), base.join("proj_1a-b"));
        let long = "a".repeat(81);
        for id in ["", "..", "../../x", "a\\b", "C:\\x", long.as_str()] {
            let dir = home(id).unwrap();
            assert_eq!(dir.parent(), Some(&*base), "{id}");
            let name = dir.file_name().unwrap().to_str().unwrap();
            assert!(name.starts_with("id-"), "{id}: {name}");
        }
        #[cfg(windows)]
        assert!(base.ends_with("EAK\\cache"), "{base:?}");
    }

    #[test]
    fn costly_results_are_kept_and_the_folder_stays_small() {
        let dir = std::env::temp_dir().join(format!("eak-cache-{}", uuid::Uuid::new_v4()));
        let disk = Disk {
            dir: dir.clone(),
            min_ms: 250,
        };
        disk.store(&entry("quick", 249));
        assert!(disk.load("quick").is_none());
        for key in ["a", "b", "c"] {
            disk.store(&entry(key, 250));
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(disk.load("a").unwrap().compute_ms, 250);
        // "a" was used last, so "b" is the oldest.
        trim(&dir, 2, BYTES);
        let left = |k: &str| dir.join(format!("{k}.json")).exists();
        assert_eq!((left("a"), left("b"), left("c")), (true, false, true));
        std::fs::write(dir.join("a.json"), "{torn").unwrap();
        assert!(disk.load("a").is_none());
        let _ = std::fs::remove_dir_all(dir);
    }
}
