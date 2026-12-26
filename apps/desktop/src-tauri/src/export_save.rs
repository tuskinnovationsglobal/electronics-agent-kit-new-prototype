//! Where an export goes (ADR-0120): the person chooses the file or folder in the operating
//! system's own dialog, every time.
//!
//! Every export of the window is a [`Package`]: complete bytes, made and validated before anything
//! is asked. A refused export has no package, so it never shows a dialog. The dialog is opened here,
//! on the Rust side, inside the command the person started; no command takes a destination from the
//! webview, so page code (or an agent that reached it) cannot name one.
//!
//! * One file: Save As. The file is written beside its destination under a temporary name and then
//!   renamed, so a failure leaves the old file, or none.
//! * Several files: a folder picker. They go into a **new** folder inside the chosen one
//!   (`name`, `name-2`, …), so nothing that is already there is changed or deleted.
//! * Cancel: `None`. Nothing is written or remembered.
//!
//! The last folder is remembered per kind of export in `export-folders.json`, beside the app's other
//! settings.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

/// Relative path and content of each file of a package.
pub type Files = Vec<(PathBuf, Vec<u8>)>;

/// What is exported; the last folder is remembered for each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Fabrication,
    FabricatorBundle,
    Bom,
    Documents,
    Findings,
    Report,
    Library,
    ViewImage,
}

impl Kind {
    pub fn key(self) -> &'static str {
        match self {
            Kind::Fabrication => "fabrication",
            Kind::FabricatorBundle => "fabricator-bundle",
            Kind::Bom => "bom",
            Kind::Documents => "documents",
            Kind::Findings => "findings",
            Kind::Report => "report",
            Kind::Library => "library",
            Kind::ViewImage => "view-image",
        }
    }
}

/// What the dialog asks for, with the suggested name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "ask", rename_all = "snake_case")]
pub enum Target {
    /// Save As. `ext` is the file-type filter.
    File { name: String, ext: String },
    /// Folder picker; the files go into a new folder `name` inside the chosen one.
    Folder { name: String },
}

/// The name the operating system's dialog shows for a file type.
pub fn filter_label(ext: &str) -> &'static str {
    match ext {
        "pdf" => "PDF document",
        "png" => "PNG image",
        "svg" => "SVG drawing",
        "csv" => "CSV table",
        "xlsx" => "Excel workbook",
        "json" => "JSON file",
        "ipc" => "IPC-D-356 netlist",
        _ => "File",
    }
}

/// A finished export, waiting for its destination.
#[derive(Debug, Clone)]
pub struct Package {
    pub kind: Kind,
    pub title: &'static str,
    pub target: Target,
    pub files: Files,
}

impl Package {
    /// One file, saved under the name the person chooses.
    pub fn file(kind: Kind, title: &'static str, name: String, bytes: Vec<u8>) -> Package {
        let ext = extension(Path::new(&name));
        Package {
            kind,
            title,
            files: vec![(PathBuf::from(&name), bytes)],
            target: Target::File { name, ext },
        }
    }

    /// Several files, saved in a new folder.
    pub fn folder(kind: Kind, title: &'static str, name: String, files: Files) -> Package {
        Package {
            kind,
            title,
            files,
            target: Target::Folder { name },
        }
    }
}

/// What the dialog is opened with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Question {
    pub title: String,
    /// Folder the dialog starts in.
    pub start: Option<PathBuf>,
    #[serde(flatten)]
    pub target: Target,
}

/// A finished export, for the confirmation.
#[derive(Debug, Clone, Serialize)]
pub struct Saved<T> {
    /// Names this export in `export_open`; the webview never sends a path back.
    pub id: u64,
    /// The file written, or the new folder.
    pub path: String,
    pub is_folder: bool,
    /// A document the person's own program can show (PDF, picture, table).
    pub can_open: bool,
    pub files: usize,
    /// Folder of the copy kept with the project, when there is one.
    pub record_dir: Option<String>,
    /// Why the project's own record of this export is incomplete; the export itself is saved.
    pub note: Option<String>,
    pub result: T,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Folders {
    #[serde(default)]
    last: Option<PathBuf>,
    #[serde(default)]
    by_kind: BTreeMap<String, PathBuf>,
}

/// Managed state: remembered folders, and the exports of this session that may be opened.
pub struct ExportState {
    file: Option<PathBuf>,
    folders: Mutex<Folders>,
    saved: Mutex<Vec<(u64, PathBuf, bool)>>,
    asking: Mutex<()>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // Plain data replaced whole; a panic elsewhere cannot leave it half-written.
    m.lock().unwrap_or_else(|p| p.into_inner())
}

static NEXT: AtomicU64 = AtomicU64::new(1);

fn next() -> u64 {
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl ExportState {
    /// `file` keeps the remembered folders; a missing or unreadable one means none.
    pub fn load(file: Option<PathBuf>) -> ExportState {
        let folders = file
            .as_ref()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        ExportState {
            file,
            folders: Mutex::new(folders),
            saved: Mutex::new(vec![]),
            asking: Mutex::new(()),
        }
    }

    /// The last folder of this kind, else the last of any kind, else `documents`; a folder that is
    /// gone is passed over.
    pub fn start(&self, kind: Kind, documents: Option<PathBuf>) -> Option<PathBuf> {
        let f = lock(&self.folders).clone();
        [f.by_kind.get(kind.key()).cloned(), f.last, documents]
            .into_iter()
            .flatten()
            .find(|d| d.is_dir())
    }

    fn remember(&self, kind: Kind, dir: &Path) {
        let mut folders = lock(&self.folders);
        folders.last = Some(dir.to_path_buf());
        folders.by_kind.insert(kind.key().into(), dir.to_path_buf());
        let Some(file) = &self.file else { return };
        // A convenience: failing to keep it never fails the export.
        let kept = serde_json::to_string_pretty(&*folders)
            .map_err(|e| e.to_string())
            .and_then(|json| {
                if let Some(d) = file.parent() {
                    std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
                }
                write_file(file, json.as_bytes())
            });
        if let Err(e) = kept {
            eprintln!("eak-desktop: export folder not remembered: {e}");
        }
    }

    /// Ask where `package` goes and write it there. `None` when the person cancels.
    pub fn save(
        &self,
        package: &Package,
        documents: Option<PathBuf>,
        ask: impl FnOnce(&Question) -> Result<Option<PathBuf>, String>,
    ) -> Result<Option<Saved<()>>, String> {
        let _one = self
            .asking
            .try_lock()
            .map_err(|_| "another export is waiting for a folder: answer that dialog first")?;
        let question = Question {
            title: package.title.into(),
            start: self.start(package.kind, documents),
            target: package.target.clone(),
        };
        let Some(chosen) = ask(&question)? else {
            return Ok(None);
        };
        let into = match &package.target {
            Target::File { .. } => chosen.clone(),
            Target::Folder { name } => chosen.join(name),
        };
        // An export is a copy for the person; only the engine writes its own project files.
        if crate::workspace::engine_owned(&into) {
            return Err(format!(
                "Not saved: {}: EAK keeps the project's own data there. Choose another place.",
                chosen.display()
            ));
        }
        let (path, dir, is_folder) = match &package.target {
            Target::File { .. } => {
                let bytes = &package.files.first().ok_or("nothing to export")?.1;
                write_file(&chosen, bytes)?;
                let dir = chosen.parent().map(Path::to_path_buf);
                (chosen, dir, false)
            }
            Target::Folder { name } => {
                let made = write_folder(&chosen, name, &package.files)?;
                (made, Some(chosen), true)
            }
        };
        if let Some(d) = dir {
            self.remember(package.kind, &d);
        }
        let id = next();
        lock(&self.saved).push((id, path.clone(), is_folder));
        Ok(Some(Saved {
            id,
            path: path.display().to_string(),
            is_folder,
            can_open: !is_folder && opens(&path),
            files: package.files.len(),
            record_dir: None,
            note: None,
            result: (),
        }))
    }

    /// The path of an export of this session, if it is still there.
    pub fn saved_path(&self, id: u64) -> Result<(PathBuf, bool), String> {
        let (path, is_folder) = lock(&self.saved)
            .iter()
            .find(|(i, _, _)| *i == id)
            .map(|(_, p, f)| (p.clone(), *f))
            .ok_or("EAK did not save this export in this session")?;
        if !path.exists() {
            return Err(format!(
                "{} is no longer there: it was moved or deleted",
                path.display()
            ));
        }
        Ok((path, is_folder))
    }
}

fn extension(path: &Path) -> String {
    path.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

/// Types that "Open file" hands to the person's own program: documents, never something that runs.
fn opens(path: &Path) -> bool {
    ["pdf", "png", "svg", "csv", "xlsx"].contains(&extension(path).as_str())
}

/// Text as part of a file name on every system: letters of any language stay; characters Windows
/// refuses, control characters, and dots or spaces at the ends do not.
pub fn safe_name(text: &str) -> String {
    let clean: String = text
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c if c.is_whitespace() => ' ',
            c => c,
        })
        .collect();
    let ends = |c: char| c == '.' || c == ' ';
    let short: String = clean.trim_matches(ends).chars().take(60).collect();
    let name = short.trim_matches(ends);
    if name.is_empty() {
        return "untitled".into();
    }
    // Windows reads CON, CON.txt and "CON .txt" as the console, whatever follows the first dot.
    let base = name.split('.').next().unwrap_or(name).trim_end();
    let base = base.to_ascii_uppercase();
    let port = |p: &str| {
        base.strip_prefix(p)
            .is_some_and(|n| n.len() == 1 && n.chars().all(|c| c.is_ascii_digit()))
    };
    if ["CON", "PRN", "AUX", "NUL"].contains(&base.as_str()) || port("COM") || port("LPT") {
        return format!("_{name}");
    }
    name.to_string()
}

/// Plain words for a failed write, naming the path.
fn explain(path: &Path, e: &std::io::Error) -> String {
    use std::io::ErrorKind;
    let code = e.raw_os_error().unwrap_or(0);
    let is = |windows: &[i32], unix: &[i32]| {
        if cfg!(windows) {
            windows.contains(&code)
        } else {
            unix.contains(&code)
        }
    };
    let why = if is(&[32, 33], &[26]) {
        "it is open in another program. Close it there and export again".to_string()
    } else if is(&[39, 112], &[28]) {
        "the disk is full".to_string()
    } else if is(&[206, 111], &[36, 63]) {
        "the path is too long. Choose a shorter name or folder".to_string()
    } else if e.kind() == ErrorKind::PermissionDenied {
        "permission denied. Choose a folder you may write to, and close the file if it is open"
            .to_string()
    } else if e.kind() == ErrorKind::NotFound {
        "the folder is no longer there".to_string()
    } else {
        e.to_string()
    };
    format!("Not saved: {}: {why}.", path.display())
}

/// Write one file whole or not at all: a temporary file in the same folder, then a rename.
pub fn write_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let not = |why: &str| format!("Not saved: {}: {why}.", path.display());
    let dir = match (path.is_absolute(), path.parent(), path.file_name()) {
        (true, Some(dir), Some(_)) => dir,
        _ => return Err(not("this is not a full file path")),
    };
    if let Ok(meta) = std::fs::metadata(path) {
        if meta.is_dir() {
            return Err(not("this is a folder"));
        }
        // A rename would replace a read-only file on Linux and macOS.
        if meta.permissions().readonly() {
            return Err(not("the file is read-only"));
        }
    }
    let tmp = dir.join(format!(".eak-{}-{}.tmp", std::process::id(), next()));
    let write = || -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)
    };
    write().map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        explain(path, &e)
    })
}

/// Write `files` under `dir`, making folders as needed. Files of the same name are replaced.
pub fn write_files(dir: &Path, files: &[(PathBuf, Vec<u8>)]) -> Result<(), String> {
    for (rel, bytes) in files {
        let path = dir.join(rel);
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).map_err(|e| explain(d, &e))?;
        }
        write_file(&path, bytes)?;
    }
    Ok(())
}

/// Write `files` into a new folder `name` inside `parent` (`name-2`, `name-3`, … when it is taken)
/// and return it. On a failure the new folder is removed again; nothing else is touched.
pub fn write_folder(
    parent: &Path,
    name: &str,
    files: &[(PathBuf, Vec<u8>)],
) -> Result<PathBuf, String> {
    if !parent.is_absolute() {
        return Err(format!(
            "Not saved: {}: this is not a full folder path.",
            parent.display()
        ));
    }
    let mut made = None;
    for n in 1..1000 {
        let dir = match n {
            1 => parent.join(name),
            n => parent.join(format!("{name}-{n}")),
        };
        match std::fs::create_dir(&dir) {
            Ok(()) => {
                made = Some(dir);
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(explain(&dir, &e)),
        }
    }
    let dir = made.ok_or_else(|| {
        format!(
            "Not saved: {} already has too many folders named {name}.",
            parent.display()
        )
    })?;
    if let Err(e) = write_files(&dir, files) {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(e);
    }
    Ok(dir)
}

/// Run `make` on a new, empty temporary folder and return what it wrote there. The folder is gone
/// afterwards.
pub fn staged<T>(make: impl FnOnce(&Path) -> Result<T, String>) -> Result<(T, Files), String> {
    struct Gone(PathBuf);
    impl Drop for Gone {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let dir = std::env::temp_dir().join(format!(
        "eak-export-{}-{}-{}",
        std::process::id(),
        eak_runtime::store::now_ms(),
        next()
    ));
    std::fs::create_dir(&dir).map_err(|e| explain(&dir, &e))?;
    let dir = Gone(dir);
    let made = make(&dir.0)?;
    let mut files = vec![];
    read_tree(&dir.0, Path::new(""), &mut files).map_err(|e| explain(&dir.0, &e))?;
    // Manifests last: a folder with a manifest has every file the manifest lists.
    files.sort_by_key(|(p, _)| (p.to_string_lossy().contains("manifest"), p.clone()));
    Ok((made, files))
}

fn read_tree(root: &Path, rel: &Path, out: &mut Files) -> std::io::Result<()> {
    for entry in std::fs::read_dir(root.join(rel))? {
        let entry = entry?;
        let rel = rel.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            read_tree(root, &rel, out)?;
        } else {
            out.push((rel, std::fs::read(entry.path())?));
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenWhat {
    /// Show the file, or the new folder, in the system's file manager.
    Folder,
    /// Open the document in the person's own program.
    File,
}

/// Explorer reads its own command line and splits an unquoted path at commas, so the path is always
/// quoted. A Windows path never holds a quote.
#[cfg(windows)]
fn explorer(before: &str, path: &Path) -> Command {
    use std::os::windows::process::CommandExt;
    let mut arg = std::ffi::OsString::from(before);
    arg.push("\"");
    arg.push(path.as_os_str());
    arg.push("\"");
    let mut c = Command::new("explorer.exe");
    c.raw_arg(arg);
    c
}

#[cfg(windows)]
fn opener(path: &Path, reveal: bool) -> Command {
    explorer(if reveal { "/select," } else { "" }, path)
}

#[cfg(target_os = "macos")]
fn opener(path: &Path, reveal: bool) -> Command {
    let mut c = Command::new("open");
    if reveal {
        c.arg("-R");
    }
    c.arg(path);
    c
}

/// Linux has no common way to select a file, so its folder is shown.
#[cfg(not(any(windows, target_os = "macos")))]
fn opener(path: &Path, reveal: bool) -> Command {
    let mut c = Command::new("xdg-open");
    c.arg(path.parent().filter(|_| reveal).unwrap_or(path));
    c
}

/// Show or open an export of this session. No shell is involved.
pub fn open_saved(state: &ExportState, id: u64, what: OpenWhat) -> Result<(), String> {
    let (path, is_folder) = state.saved_path(id)?;
    let reveal = match what {
        OpenWhat::Folder => !is_folder,
        OpenWhat::File if !is_folder && opens(&path) => false,
        OpenWhat::File => return Err("EAK opens only documents, pictures and tables".into()),
    };
    let mut child = opener(&path, reveal)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("EAK could not open {} ({e})", path.display()))?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

pub mod cmd {
    use super::*;
    use crate::exports::{record, Prepared};
    use crate::resources::Priority;
    use crate::Session;
    use tauri::{Manager, State, WebviewWindow};
    use tauri_plugin_dialog::DialogExt;

    /// Make the export (on a job slot of `priority`), ask where it goes, write it, and keep the
    /// project's record of it. The slot is free while the dialog is open.
    pub(crate) async fn run<T: Send + 'static>(
        window: WebviewWindow,
        priority: Priority,
        prepare: impl FnOnce(&Session) -> Result<Prepared<T>, String> + Send + 'static,
    ) -> Result<Option<Saved<T>>, String> {
        let app = window.app_handle().clone();
        let ready = crate::cmd::blocking(app.clone(), priority, prepare).await?;
        crate::cmd::blocking(app.clone(), Priority::P1, move |s| {
            let documents = app.path().document_dir().ok();
            let state = app.state::<ExportState>();
            let saved = state.save(&ready.package, documents, |q| ask(&window, q))?;
            Ok(saved.map(|done| record(s, ready, done)))
        })
        .await
    }

    /// The operating system's Save As dialog or folder picker, over the app's window.
    fn ask(window: &WebviewWindow, q: &Question) -> Result<Option<PathBuf>, String> {
        #[cfg(debug_assertions)]
        if let Some(answer) = scripted(q) {
            return answer;
        }
        let mut dialog = window
            .dialog()
            .file()
            .set_title(&q.title)
            .set_parent(window);
        if let Some(start) = &q.start {
            dialog = dialog.set_directory(start);
        }
        let chosen = match &q.target {
            Target::File { name, ext } => dialog
                .set_file_name(name)
                .add_filter(filter_label(ext), &[ext.as_str()])
                .blocking_save_file(),
            Target::Folder { .. } => dialog.blocking_pick_folder(),
        };
        chosen
            .map(|p| p.into_path().map_err(|e| e.to_string()))
            .transpose()
    }

    /// UI scenarios cannot drive the native dialog, so a **debug build** takes the answer from the
    /// file named by `EAK_TEST_EXPORT_DIALOG` while that file exists: `{"into": "<folder>"}` accepts
    /// the suggested name there, `{"cancel": true}` cancels. The question is appended to
    /// `<file>.asked`. Release builds do not have this function.
    #[cfg(debug_assertions)]
    fn scripted(q: &Question) -> Option<Result<Option<PathBuf>, String>> {
        let file = PathBuf::from(std::env::var_os("EAK_TEST_EXPORT_DIALOG")?);
        let answer: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&file).ok()?).ok()?;
        let mut asked = file.into_os_string();
        asked.push(".asked");
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(asked)
            .and_then(|mut f| writeln!(f, "{}", serde_json::to_string(q).unwrap_or_default()));
        if let Err(e) = log {
            return Some(Err(format!("test dialog log: {e}")));
        }
        let into = answer.get("into").and_then(|v| v.as_str());
        Some(Ok(into.map(|dir| match &q.target {
            Target::File { name, .. } => Path::new(dir).join(name),
            Target::Folder { .. } => PathBuf::from(dir),
        })))
    }

    #[tauri::command(async, rename_all = "snake_case")]
    pub fn export_open(
        state: State<'_, ExportState>,
        id: u64,
        what: OpenWhat,
    ) -> Result<(), String> {
        open_saved(&state, id, what)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    impl Dir {
        fn new(name: &str) -> Dir {
            let d = std::env::temp_dir().join(format!(
                "eak-export-save-{name}-{}-{}",
                std::process::id(),
                next()
            ));
            std::fs::create_dir_all(&d).unwrap();
            Dir(d)
        }
        fn sub(&self, name: &str) -> PathBuf {
            let d = self.0.join(name);
            std::fs::create_dir_all(&d).unwrap();
            d
        }
        fn names(&self) -> Vec<String> {
            names(&self.0)
        }
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    fn pdf(kind: Kind) -> Package {
        Package::file(
            kind,
            "Save the schematic",
            "Demo-schematic.pdf".into(),
            b"%PDF-1.4".to_vec(),
        )
    }

    #[test]
    fn names_are_safe_on_every_system_and_keep_their_language() {
        assert_eq!(safe_name("Pump: rev/2 <A>?"), "Pump_ rev_2 _A__");
        assert_eq!(safe_name("  ..Board.. "), "Board");
        assert_eq!(safe_name("प्रोजेक्ट 基板"), "प्रोजेक्ट 基板");
        assert_eq!(safe_name("a\tb\nc"), "a_b_c");
        assert_eq!(safe_name("///"), "___");
        assert_eq!(safe_name(" . "), "untitled");
        assert_eq!(safe_name(""), "untitled");
        for reserved in ["con", "NUL", "Com1", "lpt9", "aux.v2"] {
            assert_eq!(safe_name(reserved), format!("_{reserved}"));
        }
        assert_eq!(safe_name("console"), "console");
        assert_eq!(safe_name("COM12"), "COM12");
        assert_eq!(safe_name(&"é".repeat(300)).chars().count(), 60);
    }

    #[test]
    fn save_as_asks_with_the_name_and_type_and_writes_exactly_there() {
        let d = Dir::new("file");
        let state = ExportState::load(None);
        let chosen = d.0.join("my name.pdf");
        let mut asked = None;
        let saved = state
            .save(&pdf(Kind::Documents), Some(d.0.clone()), |q| {
                asked = Some(q.clone());
                Ok(Some(chosen.clone()))
            })
            .unwrap()
            .unwrap();
        let q = asked.unwrap();
        assert_eq!(q.start, Some(d.0.clone()));
        assert_eq!(
            q.target,
            Target::File {
                name: "Demo-schematic.pdf".into(),
                ext: "pdf".into()
            }
        );
        assert_eq!(filter_label("pdf"), "PDF document");
        assert_eq!(std::fs::read(&chosen).unwrap(), b"%PDF-1.4");
        assert_eq!(d.names(), ["my name.pdf"], "no temporary file stays");
        assert_eq!(saved.path, chosen.display().to_string());
        assert!(saved.can_open && !saved.is_folder);
        assert_eq!(state.saved_path(saved.id).unwrap().0, chosen);
        assert!(state.saved_path(saved.id + 1000).is_err());
        std::fs::remove_file(&chosen).unwrap();
        assert!(state
            .saved_path(saved.id)
            .unwrap_err()
            .contains("no longer there"));
    }

    #[test]
    fn cancel_writes_and_remembers_nothing() {
        let d = Dir::new("cancel");
        let settings = d.0.join("export-folders.json");
        let state = ExportState::load(Some(settings));
        assert!(state
            .save(&pdf(Kind::Documents), Some(d.0.clone()), |_| Ok(None))
            .unwrap()
            .is_none());
        assert!(d.names().is_empty());
        assert_eq!(state.start(Kind::Documents, None), None);
        // The next export asks again.
        assert!(state
            .save(&pdf(Kind::Documents), None, |_| Ok(None))
            .unwrap()
            .is_none());
    }

    #[test]
    fn one_dialog_at_a_time() {
        let state = ExportState::load(None);
        state
            .save(&pdf(Kind::Documents), None, |_| {
                let second = state.save(&pdf(Kind::Bom), None, |_| panic!("a second dialog"));
                assert!(second.unwrap_err().contains("answer that dialog first"));
                Ok(None)
            })
            .unwrap();
    }

    #[test]
    fn the_last_folder_is_kept_per_kind_and_a_missing_one_falls_back() {
        let d = Dir::new("last");
        let (settings, docs) = (d.0.join("cfg/export-folders.json"), d.sub("documents"));
        let (a, b) = (d.sub("a"), d.sub("b"));
        let save = |kind, dir: &Path| {
            ExportState::load(Some(settings.clone()))
                .save(&pdf(kind), None, |_| Ok(Some(dir.join("x.pdf"))))
                .unwrap()
                .unwrap()
        };
        // Every load is a restart of the app.
        let start =
            |kind| ExportState::load(Some(settings.clone())).start(kind, Some(docs.clone()));
        assert_eq!(start(Kind::Bom), Some(docs.clone()));
        save(Kind::Bom, &a);
        save(Kind::Documents, &b);
        assert_eq!(start(Kind::Bom), Some(a.clone()));
        assert_eq!(start(Kind::Documents), Some(b.clone()));
        assert_eq!(start(Kind::Library), Some(b.clone()), "last of any kind");
        std::fs::remove_dir_all(&a).unwrap();
        assert_eq!(start(Kind::Bom), Some(b.clone()));
        std::fs::remove_dir_all(&b).unwrap();
        assert_eq!(start(Kind::Bom), Some(docs.clone()));
        std::fs::write(&settings, "not json").unwrap();
        assert_eq!(start(Kind::Bom), Some(docs.clone()));
    }

    #[test]
    fn a_folder_export_never_touches_what_is_there() {
        let d = Dir::new("folder");
        let mine = d.sub("Demo-gerbers");
        std::fs::write(mine.join("keep.txt"), "mine").unwrap();
        let files: Files = vec![
            ("a.gtl".into(), b"G04".to_vec()),
            (Path::new("sub").join("b.csv"), b"x".to_vec()),
        ];
        let package = Package::folder(
            Kind::Fabrication,
            "Save",
            "Demo-gerbers".into(),
            files.clone(),
        );
        let state = ExportState::load(None);
        let saved = state
            .save(&package, None, |_| Ok(Some(d.0.clone())))
            .unwrap()
            .unwrap();
        assert!(saved.is_folder && !saved.can_open);
        assert_eq!(saved.files, 2);
        let made = d.0.join("Demo-gerbers-2");
        assert_eq!(saved.path, made.display().to_string());
        assert_eq!(names(&made), ["a.gtl", "sub"]);
        assert_eq!(std::fs::read(made.join("sub").join("b.csv")).unwrap(), b"x");
        assert_eq!(names(&mine), ["keep.txt"]);
        assert_eq!(
            state.start(Kind::Fabrication, None),
            Some(d.0.clone()),
            "the chosen folder is remembered, not the new one"
        );
        // A file that cannot be written takes the new folder with it.
        let bad: Files = vec![
            ("ok.txt".into(), vec![1]),
            (Path::new("ok.txt").join("inside-a-file"), vec![2]),
        ];
        assert!(write_folder(&d.0, "Broken", &bad).is_err());
        assert_eq!(d.names(), ["Demo-gerbers", "Demo-gerbers-2"]);
        let gone = write_folder(&d.0.join("nowhere"), "x", &files).unwrap_err();
        assert!(gone.contains("nowhere"), "{gone}");
    }

    #[test]
    fn a_failed_write_names_the_path_and_leaves_no_partial_file() {
        let d = Dir::new("fail");
        let target = d.0.join("locked.pdf");
        std::fs::write(&target, "old").unwrap();
        let writable = std::fs::metadata(&target).unwrap().permissions();
        let mut read_only = writable.clone();
        read_only.set_readonly(true);
        std::fs::set_permissions(&target, read_only).unwrap();
        let state = ExportState::load(None);
        let e = state
            .save(&pdf(Kind::Documents), None, |_| Ok(Some(target.clone())))
            .unwrap_err();
        assert!(e.contains("locked.pdf") && e.contains("read-only"), "{e}");
        assert_eq!(std::fs::read(&target).unwrap(), b"old");
        assert_eq!(d.names(), ["locked.pdf"]);
        assert_eq!(state.start(Kind::Documents, None), None);
        std::fs::set_permissions(&target, writable).unwrap();

        let gone = d.0.join("gone").join("x.pdf");
        let e = write_file(&gone, b"x").unwrap_err();
        assert!(e.contains("x.pdf") && e.contains("no longer there"), "{e}");
        assert!(write_file(&d.0, b"x").unwrap_err().contains("a folder"));
        assert!(write_file(Path::new("x.pdf"), b"x").is_err());
        assert_eq!(d.names(), ["locked.pdf"]);
    }

    /// Save As can point anywhere, so the files only the engine writes are refused by name.
    #[test]
    fn the_engines_own_project_files_are_never_a_destination() {
        let d = Dir::new("owned");
        let project = d.sub("project");
        let ir = project.join(eak_runtime::store::PROJECT_FILE);
        std::fs::write(&ir, "the design").unwrap();
        std::fs::create_dir(project.join("evidence")).unwrap();
        let state = ExportState::load(None);
        let to = |p: PathBuf| state.save(&pdf(Kind::Report), None, |_| Ok(Some(p)));
        for owned in [
            ir.clone(),
            project.join("evidence").join("ERC-r000001.json"),
        ] {
            let e = to(owned).unwrap_err();
            assert!(e.contains("project's own data"), "{e}");
        }
        assert_eq!(std::fs::read(&ir).unwrap(), b"the design");
        assert!(names(&project.join("evidence")).is_empty());
        let bundle = Package::folder(Kind::Fabrication, "Save", "x".into(), vec![]);
        let into = project.join("evidence");
        assert!(state.save(&bundle, None, |_| Ok(Some(into))).is_err());
        // Beside them, and in a folder of that name outside a project, is fine.
        assert!(to(project.join("mine.pdf")).unwrap().is_some());
        assert!(to(d.sub("evidence").join("mine.pdf")).unwrap().is_some());
    }

    /// Another program holds the file open without sharing it, as Excel does.
    #[cfg(windows)]
    #[test]
    fn a_file_open_in_another_program_is_named_and_kept() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = Dir::new("open");
        let target = d.0.join("bom.csv");
        std::fs::write(&target, "old").unwrap();
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&target)
            .unwrap();
        let e = write_file(&target, b"new").unwrap_err();
        assert!(e.contains("bom.csv") && e.contains("open"), "{e}");
        drop(held);
        assert_eq!(std::fs::read(&target).unwrap(), b"old");
        assert_eq!(d.names(), ["bom.csv"]);
    }

    #[test]
    fn long_and_non_ascii_paths_work() {
        let d = Dir::new("long");
        let mut dir = d.0.join("परियोजना 基板 é");
        // Past the 260 characters of old Windows programs.
        for _ in 0..6 {
            dir = dir.join("a-long-folder-name-of-fifty-characters-0123456789ab");
        }
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("दस्तावेज़.pdf");
        assert!(file.as_os_str().len() > 260);
        write_file(&file, b"%PDF").unwrap();
        write_file(&file, b"%PDF-2").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"%PDF-2");
        let made = write_folder(&dir, "出力", &[("a".into(), vec![1])]).unwrap();
        assert_eq!(names(&made), ["a"]);
    }

    #[test]
    fn only_documents_are_opened() {
        assert!(opens(Path::new("/x/a.PDF")) && opens(Path::new("/x/a.xlsx")));
        for no in ["a.exe", "a.bat", "a.json", "a", "a.pdf.lnk"] {
            assert!(!opens(Path::new(no)), "{no}");
        }
        let d = Dir::new("opens");
        let state = ExportState::load(None);
        let saved = state
            .save(&pdf(Kind::Documents), None, |_| Ok(Some(d.0.join("x.bat"))))
            .unwrap()
            .unwrap();
        assert!(!saved.can_open);
        assert!(open_saved(&state, saved.id, OpenWhat::File).is_err());
        assert!(open_saved(&state, 0, OpenWhat::Folder).is_err());
    }

    #[test]
    fn staging_returns_the_files_and_leaves_nothing() {
        let mut at = PathBuf::new();
        let ((), files) = staged(|dir| {
            at = dir.to_path_buf();
            std::fs::create_dir(dir.join("p")).unwrap();
            std::fs::write(dir.join("a-manifest.json"), "{}").unwrap();
            std::fs::write(dir.join("p").join("z.gtl"), "G").unwrap();
            Ok(())
        })
        .unwrap();
        assert!(!at.exists());
        let order: Vec<&Path> = files.iter().map(|(p, _)| p.as_path()).collect();
        assert_eq!(
            order,
            [
                Path::new("p").join("z.gtl").as_path(),
                Path::new("a-manifest.json")
            ]
        );
        assert!(staged(|dir| {
            at = dir.to_path_buf();
            Err::<(), _>("refused".to_string())
        })
        .is_err());
        assert!(!at.exists());
    }
}
