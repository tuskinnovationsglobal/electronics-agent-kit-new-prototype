//! The shared command engine: one per open project. Every mutation — from the UI, the
//! CLI or the AI agent — goes through `Engine::execute`.
//!
//! Pipeline: revision check, or comparison with what changed since the plan (ADR-0125) → approval policy → apply on a clone (transaction) →
//! integrity check → diff → journal(pending) → atomic persist → journal(committed) →
//! swap in-memory state → event.

use crate::command::{apply, Command, CommandError, OperationClass};
use crate::conflict::{self, Conflict, Since, Step};
use crate::delta::{self, Change};
use crate::route_checkpoint;
use crate::store::{self, EntryKind, EntryState, JournalEntry, ProjectLock, RecoveryReport};
use eak_core::{Id, Project};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActorKind {
    Human,
    Agent,
    Cli,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Actor {
    pub kind: ActorKind,
    pub name: String,
    /// Session the actor works in (e.g. the EAK terminal session an external coding agent
    /// runs in, ADR-0018). Recorded in the journal label so agent edits stay attributable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
}

impl Actor {
    pub fn human() -> Actor {
        Actor {
            kind: ActorKind::Human,
            name: "user".into(),
            session: None,
        }
    }
    pub fn agent(name: &str) -> Actor {
        Actor {
            kind: ActorKind::Agent,
            name: name.into(),
            session: None,
        }
    }
    /// An agent acting inside an identified session (harness calls).
    pub fn agent_in_session(name: &str, session: &str) -> Actor {
        Actor {
            session: Some(session.into()),
            ..Actor::agent(name)
        }
    }
    /// Journal label: `kind:name`, plus `@session` when the actor has one.
    pub fn label(&self) -> String {
        let base = format!("{:?}:{}", self.kind, self.name).to_lowercase();
        match &self.session {
            Some(s) => format!("{base}@{s}"),
            None => base,
        }
    }
}

/// Authorisation attached to a request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Approval {
    pub approved_by: String,
    /// Highest operation class this approval covers.
    pub max_class: OperationClass,
    #[serde(default)]
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommandRequest {
    pub expected_revision: u64,
    pub actor: Actor,
    pub command: Command,
    #[serde(default)]
    pub approval: Option<Approval>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommandResponse {
    pub op_id: String,
    pub project_id: Id,
    pub command: String,
    pub class: OperationClass,
    pub accepted: bool,
    pub revision_before: u64,
    pub revision_after: u64,
    pub created: Vec<Id>,
    pub affected: Vec<String>,
    pub warnings: Vec<String>,
    /// Outcome of `AutoRoute`: totals and, per net, routed or why not (ADR-0080).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<eak_engineering::router::RouteReport>,
    /// Outcome of `ReplicateLayout`: the pairing, what was copied and what is in the way (ADR-0135).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replication: Option<Box<crate::replicate::Replication>>,
    pub error: Option<CommandError>,
    pub approval: Option<Approval>,
    /// Journal reference for undo.
    pub undo_ref: Option<String>,
    /// Command acknowledgement is not validation: verification runs separately.
    pub validation_note: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub seq: u64,
    pub project_id: Id,
    pub op_id: String,
    pub kind: String,
    pub actor: String,
    pub summary: String,
    pub revision: u64,
    pub timestamp_ms: u128,
}

const MAX_EVENTS: usize = 1000;
const MAX_UNDO: usize = 500;
/// Changes kept to compare a plan with; an older plan has to be made again.
const MAX_HISTORY: usize = 2000;
/// Calls without a session (`cli-<pid>`) count as one agent at work for this long.
pub const SAME_WORK_MS: u128 = 12 * 3_600_000;

/// Whether the journal label `actor`, recorded `age_ms` ago, is the caller with label `me`. Without
/// a session every CLI call has a session id of its own; such calls of one agent count as the same
/// for 12 hours.
pub fn same_actor(actor: &str, me: &str, age_ms: u128) -> bool {
    if actor == me {
        return true;
    }
    let nameless = |label: &str| {
        let (who, session) = label.rsplit_once('@')?;
        session.starts_with("cli-").then(|| who.to_string())
    };
    age_ms < SAME_WORK_MS && nameless(actor).is_some() && nameless(actor) == nameless(me)
}

/// The state a call was planned on (ADR-0125).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plan {
    /// The revision its geometry was drawn against. Copper that now collides with anything added
    /// since is refused.
    pub made_at: u64,
    /// The revision the caller has read since: at least `made_at`. Objects others changed after it
    /// are conflicts; what they changed before it, the caller knows.
    pub read_at: u64,
}

impl Plan {
    pub fn at(revision: u64) -> Plan {
        Plan {
            made_at: revision,
            read_at: revision,
        }
    }
}

/// Who did something and when.
#[derive(Debug, Clone)]
struct Who {
    actor: String,
    at_ms: u128,
}

impl Who {
    fn now(actor: &Actor) -> Who {
        Who {
            actor: actor.label(),
            at_ms: store::now_ms(),
        }
    }
    fn is(&self, me: &str, now: u128) -> bool {
        same_actor(&self.actor, me, now.saturating_sub(self.at_ms))
    }
}

/// One committed change, as undo and the comparison with a plan need it.
#[derive(Debug, Clone)]
struct Done {
    op_id: String,
    by: Who,
    command: String,
    /// The revision it made; for a change that was undone and made again, the last one.
    revision: u64,
    /// An undo: `changes` were taken back.
    reversed: bool,
    changes: Arc<Vec<Change>>,
}

/// The event stream of one engine. Read-only views of the engine write to the same stream, so a
/// check that ran beside the writer is seen by whoever follows the project (ADR-0124).
#[derive(Debug, Default)]
struct EventLog {
    events: VecDeque<Event>,
    seq: u64,
}

/// One committed state of a project: what a read-only view is made of.
#[derive(Clone)]
struct Committed {
    project: Arc<Project>,
    dir: Option<PathBuf>,
    can_undo: bool,
    can_redo: bool,
    blocked: Option<String>,
}

/// Read access to the last committed state of an engine from any thread, also while the engine is
/// busy with an edit (ADR-0124). Nothing here waits for the engine: the state is replaced in one
/// step after each commit.
#[derive(Clone)]
pub struct Reader {
    last: Weak<Mutex<Committed>>,
    log: Weak<Mutex<EventLog>>,
}

impl Reader {
    /// A read-only engine at the last committed revision, or `None` when the engine is closed. It
    /// stays at that revision whatever is committed afterwards, and refuses every commit.
    pub fn latest(&self) -> Option<Engine> {
        let (last, log) = (self.last.upgrade()?, self.log.upgrade()?);
        let state = last.lock().unwrap_or_else(|e| e.into_inner()).clone();
        Some(Engine::view_of(state, log))
    }
}

pub struct Engine {
    project: Arc<Project>,
    dir: Option<PathBuf>,
    _lock: Option<ProjectLock>,
    undo: Vec<Done>,
    /// Undone changes and who undid them.
    redo: Vec<(Done, Who)>,
    /// Every change in order, undos included.
    history: VecDeque<Done>,
    log: Arc<Mutex<EventLog>>,
    /// What `Reader`s are given.
    last: Arc<Mutex<Committed>>,
    /// Set on a read-only view: whether the engine it was taken from could undo and redo.
    view: Option<(bool, bool)>,
    blocked: Option<String>,
    pub recovery: RecoveryReport,
}

fn op_id() -> String {
    eak_core::new_id("op")
}

impl Engine {
    /// In-memory engine (tests, previews). Nothing is persisted.
    pub fn in_memory(project: Project) -> Engine {
        let state = Committed {
            project: Arc::new(project),
            dir: None,
            can_undo: false,
            can_redo: false,
            blocked: None,
        };
        let mut e = Engine::view_of(state, Arc::default());
        e.view = None;
        e
    }

    fn view_of(state: Committed, log: Arc<Mutex<EventLog>>) -> Engine {
        Engine {
            project: state.project.clone(),
            dir: state.dir.clone(),
            _lock: None,
            undo: vec![],
            redo: vec![],
            history: VecDeque::new(),
            log,
            view: Some((state.can_undo, state.can_redo)),
            blocked: state.blocked.clone(),
            last: Arc::new(Mutex::new(state)),
            recovery: RecoveryReport::default(),
        }
    }

    /// Read access for other threads that does not wait for this engine.
    pub fn reader(&self) -> Reader {
        Reader {
            last: Arc::downgrade(&self.last),
            log: Arc::downgrade(&self.log),
        }
    }

    /// Leave a note in the lock file on what this engine is doing, for whoever waits for it.
    pub fn describe_work(&self, work: &str) {
        if let Some(lock) = &self._lock {
            lock.describe(work);
        }
    }

    fn committed(&self) -> Committed {
        Committed {
            project: self.project.clone(),
            dir: self.dir.clone(),
            can_undo: self.can_undo(),
            can_redo: self.can_redo(),
            blocked: self.blocked.clone(),
        }
    }

    fn events(&self) -> MutexGuard<'_, EventLog> {
        self.log.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Create a new project folder. Refuses to overwrite an existing project.
    pub fn create(dir: &Path, name: &str) -> Result<Engine, String> {
        if dir.join(store::PROJECT_FILE).exists() {
            return Err(format!("{} already contains an EAK project", dir.display()));
        }
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let lock = store::acquire_lock(dir, false)?;
        let p = Project::new(name);
        store::write_project(dir, &p).map_err(|e| e.to_string())?;
        let mut e = Engine::in_memory(p);
        e.dir = Some(dir.to_path_buf());
        e._lock = Some(lock);
        e.emit(
            "project_created",
            "-",
            &Actor::human().label(),
            format!("created project {name}"),
        );
        Ok(e)
    }

    /// Open a project folder, reconcile interrupted operations and rebuild undo history.
    pub fn open(dir: &Path, take_over_lock: bool) -> Result<Engine, String> {
        let lock = store::acquire_lock(dir, take_over_lock)?;
        let project = store::read_project(dir)?;
        let recovery = store::recover(dir, &project).map_err(|e| e.to_string())?;
        let mut e = Engine::in_memory(project);
        e.dir = Some(dir.to_path_buf());
        e._lock = Some(lock);
        // Reconciliation records the UNKNOWN_OUTCOME in the journal, so a later open no
        // longer sees it as pending. The write block is therefore persisted separately and
        // only cleared by an explicit acknowledgement: reopening never lifts it silently.
        let block_file = dir.join(store::RECOVERY_BLOCK_FILE);
        let unknown: Vec<&str> = recovery
            .reconciled
            .iter()
            .filter(|(_, s)| *s == EntryState::UnknownOutcome)
            .map(|(op, _)| op.as_str())
            .collect();
        if !unknown.is_empty() {
            let reason = format!(
                "interrupted operation(s) {} have an unknown outcome; inspect the project and acknowledge recovery before editing",
                unknown.join(", ")
            );
            store::atomic_write(&block_file, reason.as_bytes())
                .map_err(|err| format!("cannot persist the recovery block: {err}"))?;
        }
        if block_file.exists() {
            let reason = std::fs::read_to_string(&block_file)
                .map_err(|err| format!("cannot read {}: {err}", block_file.display()))?;
            e.blocked = Some(reason);
        }
        e.recovery = recovery;
        e.rebuild_history();
        e.emit(
            "project_opened",
            "-",
            "system",
            format!("opened at revision {}", e.project.revision),
        );
        Ok(e)
    }

    /// Open the project as it is on disk without its lock, to read it while another process works
    /// on it (ADR-0104). The project file is replaced in one step, so it is always whole. Every
    /// commit is refused.
    pub fn snapshot(dir: &Path) -> Result<Engine, String> {
        let project = Arc::new(store::read_project(dir)?);
        let (can_undo, can_redo) = store::undo_state(dir, MAX_UNDO);
        let state = Committed {
            project,
            dir: Some(dir.to_path_buf()),
            can_undo,
            can_redo,
            blocked: std::fs::read_to_string(dir.join(store::RECOVERY_BLOCK_FILE)).ok(),
        };
        Ok(Engine::view_of(state, Arc::default()))
    }

    fn rebuild_history(&mut self) {
        let Some(dir) = &self.dir else { return };
        let journal = store::read_journal(dir);
        let committed: std::collections::BTreeSet<String> = journal
            .iter()
            .filter(|e| e.state == EntryState::Committed)
            .map(|e| e.op_id.clone())
            .collect();
        for e in journal {
            if e.state != EntryState::Pending || !committed.contains(&e.op_id) {
                continue;
            }
            let who = Who {
                actor: e.actor,
                at_ms: e.timestamp_ms,
            };
            let done = Done {
                op_id: e.op_id,
                by: who.clone(),
                command: e.command,
                revision: e.revision_after,
                reversed: false,
                changes: Arc::new(e.changes),
            };
            let target = |op: &str| Some(op) == e.target_op.as_deref();
            match e.kind {
                EntryKind::Do | EntryKind::Restore => self.did(done),
                EntryKind::Undo => {
                    if let Some(at) = self.undo.iter().rposition(|d| target(&d.op_id)) {
                        self.turned(at, true, done);
                    }
                }
                EntryKind::Redo => {
                    if let Some(at) = self.redo.iter().rposition(|(d, _)| target(&d.op_id)) {
                        self.turned(at, false, done);
                    }
                }
            }
        }
    }

    /// Record a new change.
    fn did(&mut self, done: Done) {
        self.undo.push(done.clone());
        if self.undo.len() > MAX_UNDO {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.remember(done);
    }

    /// Record that entry `at` of the undo (or redo) list was taken back (or made again) by `step`.
    fn turned(&mut self, at: usize, undo: bool, mut step: Done) {
        step.reversed = undo;
        if undo {
            let mut item = self.undo.remove(at);
            step.changes = item.changes.clone();
            item.revision = step.revision;
            self.redo.push((item, step.by.clone()));
        } else {
            let (mut item, _) = self.redo.remove(at);
            step.changes = item.changes.clone();
            item.revision = step.revision;
            self.undo.push(item);
        }
        self.remember(step);
    }

    fn remember(&mut self, done: Done) {
        self.history.push_back(done);
        while self.history.len() > MAX_HISTORY {
            self.history.pop_front();
        }
    }

    /// What changed after `revision`, as `actor` sees it. Refused when the project was never at
    /// that revision or its journal does not reach back that far: nothing can be compared then.
    fn since(&self, revision: u64, actor: &Actor) -> Result<Since<'_>, CommandError> {
        let actual = self.project.revision;
        let steps: Vec<&Done> = self
            .history
            .iter()
            .filter(|d| d.revision > revision)
            .collect();
        if !self.reaches(revision) {
            return Err(CommandError::StaleRevision {
                expected: revision,
                actual,
            });
        }
        let me = actor.label();
        let now = store::now_ms();
        Ok(Since::new(steps.into_iter().map(|d| Step {
            revision: d.revision,
            actor: &d.by.actor,
            command: &d.command,
            own: d.by.is(&me, now),
            reversed: d.reversed,
            changes: &d.changes,
        })))
    }

    /// Whether the changes made after `revision` are known, so that a plan made at it can be compared.
    pub fn reaches(&self, revision: u64) -> bool {
        let later = self.history.iter().filter(|d| d.revision > revision);
        self.project.revision.checked_sub(revision) == Some(later.count() as u64)
    }

    /// Whether anything `call` names was changed by somebody else, or is gone, since the plan was
    /// made at `planned_at`. A quick look before the call itself is worked out; `execute_planned`
    /// compares its result as well.
    pub fn check_plan(
        &self,
        planned_at: u64,
        actor: &Actor,
        call: &serde_json::Value,
    ) -> Result<(), CommandError> {
        let found = self.since(planned_at, actor)?.named_by(&self.project, call);
        self.agree(planned_at, found)
    }

    fn agree(&self, planned_at: u64, objects: Vec<Conflict>) -> Result<(), CommandError> {
        if objects.is_empty() {
            return Ok(());
        }
        Err(CommandError::Conflict {
            planned_at,
            actual: self.project.revision,
            objects,
        })
    }

    /// The last change to a library part after `revision`: its revision and who made it.
    pub fn part_changed_since(&self, revision: u64, component_id: &str) -> Option<(u64, String)> {
        let touches = |d: &&Done| {
            let mut all = d.changes.iter();
            all.any(|c| c.path == ["library"] && c.key.as_deref() == Some(component_id))
        };
        let last = self.history.iter().rev().find(touches)?;
        (last.revision > revision).then(|| (last.revision, last.by.actor.clone()))
    }

    pub fn project(&self) -> &Project {
        &self.project
    }
    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }
    pub fn can_undo(&self) -> bool {
        self.view.map_or(!self.undo.is_empty(), |v| v.0)
    }
    pub fn can_redo(&self) -> bool {
        self.view.map_or(!self.redo.is_empty(), |v| v.1)
    }
    pub fn blocked_reason(&self) -> Option<&str> {
        self.blocked.as_deref()
    }
    /// The user accepts the on-disk state after an UNKNOWN_OUTCOME recovery; lifts the
    /// persisted write block.
    pub fn acknowledge_recovery(&mut self) -> Result<(), String> {
        if let Some(dir) = &self.dir {
            match std::fs::remove_file(dir.join(store::RECOVERY_BLOCK_FILE)) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("cannot clear the recovery block: {e}")),
            }
        }
        self.blocked = None;
        self.emit(
            "recovery_acknowledged",
            "-",
            &Actor::human().label(),
            "user accepted the on-disk state after recovery".into(),
        );
        Ok(())
    }
    /// The project as it was at an earlier revision, worked out from the journal.
    pub fn project_at(&self, revision: u64) -> Result<Project, String> {
        let now = self.project.revision;
        if revision > now {
            return Err(format!(
                "revision {revision} is not reached yet: this is {now}"
            ));
        }
        if revision == now {
            return Ok(Project::clone(&self.project));
        }
        let dir = self.dir.as_deref().ok_or("the project has no journal")?;
        let journal = store::read_journal(dir);
        let committed: std::collections::BTreeSet<&str> = journal
            .iter()
            .filter(|e| e.state == EntryState::Committed)
            .map(|e| e.op_id.as_str())
            .collect();
        // An undo or redo is journalled without its changes: they are those of the entry it names,
        // which need not be the last one (ADR-0125).
        let (mut undo, mut redo): (Vec<&JournalEntry>, Vec<&JournalEntry>) = (vec![], vec![]);
        // (revision, its changes, whether they were taken back)
        let mut steps: Vec<(u64, &[Change], bool)> = vec![];
        let kept = |e: &&JournalEntry| {
            e.state == EntryState::Pending && committed.contains(e.op_id.as_str())
        };
        for e in journal.iter().filter(kept) {
            let (from, to) = match e.kind {
                EntryKind::Undo => (&mut undo, &mut redo),
                EntryKind::Redo => (&mut redo, &mut undo),
                EntryKind::Do | EntryKind::Restore => {
                    steps.push((e.revision_after, &e.changes[..], false));
                    undo.push(e);
                    redo.clear();
                    continue;
                }
            };
            let target = |x: &&JournalEntry| Some(&x.op_id) == e.target_op.as_ref();
            let at = from
                .iter()
                .rposition(target)
                .ok_or("the journal does not say what was undone")?;
            let done = from.remove(at);
            to.push(done);
            let back = matches!(e.kind, EntryKind::Undo);
            steps.push((e.revision_after, &done.changes[..], back));
        }
        let mut p = Project::clone(&self.project);
        // A read-only view may stand behind the end of the journal.
        let known = steps.into_iter().rev().filter(|(after, ..)| *after <= now);
        for (after, changes, back) in known {
            if after <= revision {
                break;
            }
            if after != p.revision {
                return Err(format!("the journal has no revision {}", p.revision));
            }
            p = delta::revert(&p, changes, !back, false)?;
            p.revision = after - 1;
        }
        match p.revision == revision {
            true => Ok(p),
            false => Err(format!(
                "the journal does not reach back to revision {revision}"
            )),
        }
    }

    pub fn events_since(&self, seq: u64) -> Vec<Event> {
        self.events()
            .events
            .iter()
            .filter(|e| e.seq > seq)
            .cloned()
            .collect()
    }

    fn emit(&mut self, kind: &str, op: &str, actor: &str, summary: String) {
        // Every change of the engine ends in an event, so this is where readers get to see it. A
        // view has an older state than the engine it came from and never publishes it.
        if self.view.is_none() {
            let state = self.committed();
            *self.last.lock().unwrap_or_else(|e| e.into_inner()) = state;
        }
        let mut log = self.events();
        log.seq += 1;
        let seq = log.seq;
        log.events.push_back(Event {
            seq,
            project_id: self.project.id.clone(),
            op_id: op.into(),
            kind: kind.into(),
            actor: actor.into(),
            summary,
            revision: self.project.revision,
            timestamp_ms: store::now_ms(),
        });
        while log.events.len() > MAX_EVENTS {
            log.events.pop_front();
        }
    }

    fn check_policy(req: &CommandRequest, class: OperationClass) -> Result<(), CommandError> {
        match req.actor.kind {
            // A human acting directly in the editor authorises their own edit; the UI
            // confirms destructive actions before submitting them.
            ActorKind::Human | ActorKind::Cli => Ok(()),
            ActorKind::Agent => match &req.approval {
                Some(a) if a.max_class >= class => Ok(()),
                _ if class == OperationClass::ReadOnly => Ok(()),
                _ => Err(CommandError::ApprovalRequired(format!(
                    "agent operation of class {class:?} needs an explicit approval"
                ))),
            },
        }
    }

    /// Persist a transaction: pending record → project file → committed record.
    fn commit(
        &mut self,
        next: Project,
        kind: EntryKind,
        target: Option<String>,
        op: &str,
        actor: &str,
        command: &str,
        commands: Vec<String>,
        changes: &[Change],
    ) -> Result<(), CommandError> {
        let unlocked = self.dir.is_some() && self._lock.is_none();
        if self.view.is_some() || unlocked {
            return Err(CommandError::Storage(
                "this copy of the project was opened for reading only".into(),
            ));
        }
        if let Some(dir) = self.dir.clone() {
            let mut entry = JournalEntry {
                op_id: op.into(),
                state: EntryState::Pending,
                kind,
                target_op: target,
                revision_before: self.project.revision,
                revision_after: next.revision,
                actor: actor.into(),
                command: command.into(),
                commands,
                changes: changes.to_vec(),
                timestamp_ms: store::now_ms(),
            };
            store::append_journal(&dir, &entry)
                .map_err(|e| CommandError::Storage(e.to_string()))?;
            if let Err(e) = store::write_project(&dir, &next) {
                entry.state = EntryState::Aborted;
                entry.changes.clear();
                let _ = store::append_journal(&dir, &entry);
                return Err(CommandError::Storage(e.to_string()));
            }
            entry.state = EntryState::Committed;
            entry.changes.clear();
            store::append_journal(&dir, &entry).map_err(|e| {
                CommandError::Storage(format!("project saved but journal commit failed: {e}"))
            })?;
        }
        self.project = Arc::new(next);
        Ok(())
    }

    /// What to compare a request with: the changes since its copper was drawn, and those since the
    /// caller last read the project. Nothing when it was planned on the project as it is.
    #[allow(clippy::type_complexity)]
    fn compare(
        &self,
        req: &CommandRequest,
        plan: Option<Plan>,
    ) -> Result<(Option<(u64, Since<'_>)>, Option<(u64, Since<'_>)>), CommandError> {
        let actual = self.project.revision;
        let expected = req.expected_revision;
        let library = expected < actual && conflict::edits_library_only(&req.command);
        let plan = match plan {
            Some(p) if expected <= actual => p,
            None if library || expected == actual => Plan::at(expected),
            _ => return Err(CommandError::StaleRevision { expected, actual }),
        };
        let since = |revision: u64| -> Result<Option<(u64, Since<'_>)>, CommandError> {
            if revision == actual {
                return Ok(None);
            }
            let since = self.since(revision, &req.actor)?;
            Ok((!since.is_empty()).then_some((revision, since)))
        };
        Ok((since(plan.made_at.min(plan.read_at))?, since(plan.read_at)?))
    }

    /// Run a command planned on exactly `expected_revision`. A command that only adds library parts
    /// may be planned on an older one: two imports do not depend on each other (ADR-0125).
    pub fn execute(&mut self, req: CommandRequest) -> CommandResponse {
        self.execute_planned(req, None)
    }

    /// [`Engine::execute`] for a command planned on an older revision: accepted when nothing it
    /// names, changes or draws over was changed since, otherwise refused with the objects that
    /// were. `expected_revision` then only says which revision the caller saw last.
    pub fn execute_planned(&mut self, req: CommandRequest, plan: Option<Plan>) -> CommandResponse {
        let op = op_id();
        let class = req.command.class();
        let name = req.command.name();
        let inner = req.command.inner_names();
        let before_rev = self.project.revision;
        let mut resp = CommandResponse {
            op_id: op.clone(),
            project_id: self.project.id.clone(),
            command: name.clone(),
            class,
            accepted: false,
            revision_before: before_rev,
            revision_after: before_rev,
            created: vec![],
            affected: vec![],
            warnings: vec![],
            route: None,
            replication: None,
            error: None,
            approval: req.approval.clone(),
            undo_ref: None,
            validation_note:
                "command accepted is not engineering validation; run ERC/DRC for evidence".into(),
        };
        let result =
            (|| -> Result<(Project, crate::command::Applied, Vec<Change>), CommandError> {
                if let Some(b) = &self.blocked {
                    return Err(CommandError::Precondition(b.clone()));
                }
                let (made, read) = self.compare(&req, plan)?;
                Self::check_policy(&req, class)?;
                if req.actor.kind == ActorKind::Agent {
                    if let Some(m) = crate::command::human_only(&self.project, &req.command) {
                        return Err(CommandError::Precondition(m));
                    }
                }
                if let Some((at, since)) = &read {
                    let call = serde_json::to_value(&req.command)
                        .map_err(|e| CommandError::Invalid(e.to_string()))?;
                    self.agree(*at, since.named_by(&self.project, &call))?;
                }
                let mut next = Project::clone(&self.project);
                let dir = self.dir.as_deref();
                let applied = route_checkpoint::guarded(dir, &self.project, &req.command, || {
                    apply(&mut next, &req.command)
                })?;
                if req.command.is_dry_run() {
                    return Ok((next, applied, vec![]));
                }
                let problems = eak_core::integrity::check(&next);
                if !problems.is_empty() {
                    return Err(CommandError::Integrity(problems.join("; ")));
                }
                let changes = delta::diff(&self.project, &next);
                if changes.is_empty() {
                    return Err(CommandError::NothingTo(format!("{name}: no change")));
                }
                let mut found = vec![];
                if let Some((_, since)) = &read {
                    let drawn = conflict::draws_copper(&req.command);
                    found = since.outdated(&self.project, &next, &changes, drawn);
                }
                if let Some((_, since)) = &made {
                    found.extend(since.collisions(&self.project, &next, &changes));
                }
                if let Some((at, _)) = made.or(read) {
                    self.agree(at, found)?;
                }
                next.revision += 1;
                Ok((next, applied, changes))
            })();
        match result {
            // Nothing changed, so nothing is written and nothing can be undone.
            Ok((_, applied, _)) if req.command.is_dry_run() => {
                resp.accepted = true;
                resp.warnings = applied.warnings;
                resp.route = applied.route;
                resp.replication = applied.replication;
            }
            Ok((next, applied, changes)) => {
                let actor = req.actor.label();
                let result = self.commit(
                    next,
                    EntryKind::Do,
                    None,
                    &op,
                    &actor,
                    &name,
                    inner,
                    &changes,
                );
                if let Err(e) = result {
                    resp.error = Some(e);
                    self.emit(
                        "command_failed",
                        &op,
                        &actor,
                        format!("{name} failed to persist"),
                    );
                    return resp;
                }
                resp.accepted = true;
                resp.revision_after = self.project.revision;
                resp.created = applied.created;
                resp.warnings = applied.warnings;
                resp.route = applied.route;
                resp.replication = applied.replication;
                resp.affected = delta::affected_ids(&changes);
                resp.undo_ref = Some(op.clone());
                self.did(Done {
                    op_id: op.clone(),
                    by: Who::now(&req.actor),
                    command: name.clone(),
                    revision: self.project.revision,
                    reversed: false,
                    changes: Arc::new(changes),
                });
                self.emit(
                    "command_applied",
                    &op,
                    &actor,
                    format!("{name} → revision {}", self.project.revision),
                );
            }
            Err(e) => {
                self.emit(
                    "command_rejected",
                    &op,
                    &req.actor.label(),
                    format!("{name}: {e}"),
                );
                resp.error = Some(e);
            }
        }
        resp
    }

    /// The project with entry `at` of the undo (or redo) list taken back (or made again), and the
    /// entry. With `own` the entry need not be the last one: it is refused when what others did
    /// since rests on it.
    fn turn(
        &self,
        at: usize,
        undo: bool,
        own: Option<&Actor>,
    ) -> Result<(Project, Done), CommandError> {
        let done = match undo {
            true => &self.undo[at],
            false => &self.redo[at].0,
        };
        let Some(actor) = own else {
            let next = delta::revert(&self.project, &done.changes, undo, false)
                .map_err(CommandError::Integrity)?;
            return Ok((next, done.clone()));
        };
        let since = self.since(done.revision, actor)?;
        let mine = delta::objects(&done.changes, undo);
        self.agree(done.revision, since.same_objects(&mine))?;
        let next = delta::revert(&self.project, &done.changes, undo, true)
            .map_err(CommandError::Precondition)?;
        let problems = eak_core::integrity::check(&next);
        if !problems.is_empty() {
            return Err(CommandError::Integrity(problems.join("; ")));
        }
        if !since.is_empty() {
            let changes = delta::diff(&self.project, &next);
            let mut found = since.outdated(&self.project, &next, &changes, false);
            found.extend(since.collisions(&self.project, &next, &changes));
            self.agree(done.revision, found)?;
        }
        Ok((next, done.clone()))
    }

    fn reverse(
        &mut self,
        expected_revision: u64,
        actor: &Actor,
        is_undo: bool,
        own: bool,
    ) -> CommandResponse {
        let op = op_id();
        let what = if is_undo { "Undo" } else { "Redo" };
        let mut resp = CommandResponse {
            op_id: op.clone(),
            project_id: self.project.id.clone(),
            command: what.into(),
            class: OperationClass::ReversibleLocal,
            accepted: false,
            revision_before: self.project.revision,
            revision_after: self.project.revision,
            created: vec![],
            affected: vec![],
            warnings: vec![],
            route: None,
            replication: None,
            error: None,
            approval: None,
            undo_ref: None,
            validation_note: "re-run ERC/DRC after undo/redo".into(),
        };
        if let Some(b) = &self.blocked {
            resp.error = Some(CommandError::Precondition(b.clone()));
            return resp;
        }
        // The caller's own last change is the same one whatever others did meanwhile.
        let actual = self.project.revision;
        let current = expected_revision == actual
            || own && expected_revision < actual && !self.acted_since(expected_revision, actor);
        if !current {
            resp.error = Some(CommandError::StaleRevision {
                expected: expected_revision,
                actual,
            });
            return resp;
        }
        let at = match (own, is_undo) {
            (true, true) => self.own_undo(actor),
            (true, false) => self.own_redo(actor),
            (false, true) => self.undo.len().checked_sub(1),
            (false, false) => self.redo.len().checked_sub(1),
        };
        let Some(at) = at else {
            let verb = what.to_lowercase();
            resp.error = Some(CommandError::NothingTo(match own {
                true => format!("{verb}: no change of yours is left to {verb}"),
                false => verb,
            }));
            return resp;
        };
        let (mut next, done) = match self.turn(at, is_undo, own.then_some(actor)) {
            Ok(x) => x,
            Err(e) => {
                resp.error = Some(e);
                return resp;
            }
        };
        next.revision = actual + 1;
        let kind = if is_undo {
            EntryKind::Undo
        } else {
            EntryKind::Redo
        };
        let target = done.op_id.clone();
        if let Err(e) = self.commit(
            next,
            kind,
            Some(target.clone()),
            &op,
            &actor.label(),
            what,
            vec![],
            &[],
        ) {
            resp.error = Some(e);
            return resp;
        }
        resp.affected = delta::affected_ids(&done.changes);
        let step = Done {
            op_id: op.clone(),
            by: Who::now(actor),
            command: what.into(),
            revision: self.project.revision,
            reversed: is_undo,
            changes: done.changes.clone(),
        };
        self.turned(at, is_undo, step);
        resp.accepted = true;
        resp.revision_after = self.project.revision;
        resp.undo_ref = Some(target.clone());
        self.emit(
            &what.to_lowercase(),
            &op,
            &actor.label(),
            format!(
                "{what} of {target} ({} by {}) → revision {}",
                done.command, done.by.actor, self.project.revision
            ),
        );
        resp
    }

    fn own_undo(&self, actor: &Actor) -> Option<usize> {
        let (me, now) = (actor.label(), store::now_ms());
        self.undo.iter().rposition(|d| d.by.is(&me, now))
    }

    fn own_redo(&self, actor: &Actor) -> Option<usize> {
        let (me, now) = (actor.label(), store::now_ms());
        self.redo.iter().rposition(|(_, by)| by.is(&me, now))
    }

    fn acted_since(&self, revision: u64, actor: &Actor) -> bool {
        let (me, now) = (actor.label(), store::now_ms());
        let mut later = self.history.iter().filter(|d| d.revision > revision);
        later.any(|d| d.by.is(&me, now))
    }

    /// Undo the latest change, whoever made it: the Undo button of the editor, where one person
    /// works on what is on the screen. An agent uses [`Engine::undo_own`].
    pub fn undo(&mut self, expected_revision: u64, actor: &Actor) -> CommandResponse {
        self.reverse(expected_revision, actor, true, false)
    }
    /// Make the latest undone change again, whoever undid it (the editor's Redo button).
    pub fn redo(&mut self, expected_revision: u64, actor: &Actor) -> CommandResponse {
        self.reverse(expected_revision, actor, false, false)
    }
    /// Undo the latest change `actor` made itself and has not undone yet (ADR-0125). Later changes
    /// of others stay; where they rest on it, the undo is refused with the objects that hold it.
    pub fn undo_own(&mut self, expected_revision: u64, actor: &Actor) -> CommandResponse {
        self.reverse(expected_revision, actor, true, true)
    }
    /// Make the latest change again that `actor` itself undid.
    pub fn redo_own(&mut self, expected_revision: u64, actor: &Actor) -> CommandResponse {
        self.reverse(expected_revision, actor, false, true)
    }

    /// Save a named full snapshot.
    pub fn create_checkpoint(&mut self, name: &str) -> Result<String, String> {
        self.create_checkpoint_as(name, &Actor::human())
    }

    /// [`Engine::create_checkpoint`] recorded under the actor who asked for it.
    pub fn create_checkpoint_as(&mut self, name: &str, actor: &Actor) -> Result<String, String> {
        let dir = self
            .dir
            .clone()
            .ok_or("in-memory project has no checkpoints")?;
        let safe: String = name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let cp_dir = dir.join("checkpoints");
        std::fs::create_dir_all(&cp_dir).map_err(|e| e.to_string())?;
        let id = format!("r{:06}-{safe}", self.project.revision);
        store::atomic_write(
            &cp_dir.join(format!("{id}.json")),
            eak_core::to_json(&self.project).as_bytes(),
        )
        .map_err(|e| e.to_string())?;
        self.emit(
            "checkpoint_created",
            "-",
            &actor.label(),
            format!("checkpoint {id}"),
        );
        Ok(id)
    }

    pub fn list_checkpoints(&self) -> Vec<String> {
        let Some(dir) = &self.dir else { return vec![] };
        let mut v: Vec<String> = std::fs::read_dir(dir.join("checkpoints"))
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .filter_map(|e| {
                        e.file_name()
                            .to_str()
                            .and_then(|s| s.strip_suffix(".json"))
                            .map(String::from)
                    })
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    }

    /// Restore a checkpoint as a new, undoable revision (history is never rewritten).
    pub fn restore_checkpoint(
        &mut self,
        id: &str,
        expected_revision: u64,
        actor: &Actor,
    ) -> CommandResponse {
        let op = op_id();
        let mut resp = CommandResponse {
            op_id: op.clone(),
            project_id: self.project.id.clone(),
            command: "RestoreCheckpoint".into(),
            class: OperationClass::Destructive,
            accepted: false,
            revision_before: self.project.revision,
            revision_after: self.project.revision,
            created: vec![],
            affected: vec![],
            warnings: vec![],
            route: None,
            replication: None,
            error: None,
            approval: None,
            undo_ref: None,
            validation_note: "re-run ERC/DRC after restore".into(),
        };
        if expected_revision != self.project.revision {
            resp.error = Some(CommandError::StaleRevision {
                expected: expected_revision,
                actual: self.project.revision,
            });
            return resp;
        }
        let Some(dir) = self.dir.clone() else {
            resp.error = Some(CommandError::Precondition("in-memory project".into()));
            return resp;
        };
        let snap = match std::fs::read_to_string(dir.join("checkpoints").join(format!("{id}.json")))
            .map_err(|e| e.to_string())
            .and_then(|s| eak_core::from_json(&s).map_err(|e| e.to_string()))
        {
            Ok(s) => s,
            Err(e) => {
                resp.error = Some(CommandError::NotFound(format!("checkpoint {id}: {e}")));
                return resp;
            }
        };
        if snap.id != self.project.id {
            resp.error = Some(CommandError::Precondition(
                "checkpoint belongs to another project".into(),
            ));
            return resp;
        }
        let changes = delta::diff(&self.project, &snap);
        let mut next = match delta::apply(&self.project, &changes, false) {
            Ok(n) => n,
            Err(e) => {
                resp.error = Some(CommandError::Integrity(e));
                return resp;
            }
        };
        next.revision = self.project.revision + 1;
        if let Err(e) = self.commit(
            next,
            EntryKind::Restore,
            None,
            &op,
            &actor.label(),
            "RestoreCheckpoint",
            vec![],
            &changes,
        ) {
            resp.error = Some(e);
            return resp;
        }
        resp.affected = delta::affected_ids(&changes);
        self.did(Done {
            op_id: op.clone(),
            by: Who::now(actor),
            command: "RestoreCheckpoint".into(),
            revision: self.project.revision,
            reversed: false,
            changes: Arc::new(changes),
        });
        resp.accepted = true;
        resp.revision_after = self.project.revision;
        resp.undo_ref = Some(op.clone());
        self.emit(
            "checkpoint_restored",
            &op,
            &actor.label(),
            format!("restored {id} → revision {}", self.project.revision),
        );
        resp
    }

    /// Store a verification report under evidence/ (bound to its revision).
    pub fn save_evidence(&mut self, check: &str, json: &str) -> Option<PathBuf> {
        let dir = self.dir.clone()?;
        let ev = dir.join("evidence");
        std::fs::create_dir_all(&ev).ok()?;
        let path = ev.join(format!(
            "{}-r{:06}.json",
            check.to_lowercase(),
            self.project.revision
        ));
        store::atomic_write(&path, json.as_bytes()).ok()?;
        self.emit(
            "evidence_recorded",
            "-",
            "system",
            format!("{check} evidence for revision {}", self.project.revision),
        );
        Some(path)
    }

    /// Write one project record that is not design data (ADR-0039): supplier sourcing records
    /// and fabricator assembly classes under `<project>/sourcing/`. They are evidence about
    /// parts, not part of EAK-IR, so they carry no revision or undo step; instead every write is
    /// appended to the area's own journal (`<area>/journal.jsonl`) and emitted as an event.
    ///
    /// `file` is a `/`-separated path relative to the area, each component limited to
    /// letters, digits, `_`, `-` and `.` with no leading dot, ending in `.json`. Refused while
    /// the project is blocked by recovery, for projects without a folder, and for agent actors
    /// (an agent never records supplier or assembly evidence on its own).
    pub fn write_project_record(
        &mut self,
        actor: &Actor,
        area: &str,
        file: &str,
        data: &[u8],
        summary: &str,
    ) -> Result<PathBuf, CommandError> {
        if let Some(b) = &self.blocked {
            return Err(CommandError::Precondition(b.clone()));
        }
        if actor.kind == ActorKind::Agent {
            return Err(CommandError::ApprovalRequired(
                "agents do not record sourcing or assembly evidence; a person does".into(),
            ));
        }
        if !RECORD_AREAS.contains(&area) {
            return Err(CommandError::Invalid(format!(
                "{area:?} is not a project record area"
            )));
        }
        let parts = record_path(file)?;
        let dir = self.dir.clone().ok_or_else(|| {
            CommandError::Precondition("recording this needs a saved project folder".into())
        })?;
        let area_dir = dir.join(area);
        let path = parts.iter().fold(area_dir.clone(), |p, c| p.join(c));
        let storage = |e: std::io::Error| CommandError::Storage(e.to_string());
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(storage)?;
        }
        store::atomic_write(&path, data).map_err(storage)?;
        let op = op_id();
        let entry = RecordWrite {
            op_id: op.clone(),
            actor: actor.label(),
            area: area.into(),
            file: parts.join("/"),
            bytes: data.len() as u64,
            revision: self.project.revision,
            summary: summary.into(),
            timestamp_ms: store::now_ms(),
        };
        let mut line =
            serde_json::to_string(&entry).map_err(|e| CommandError::Storage(e.to_string()))?;
        line.push('\n');
        {
            use std::io::Write;
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(area_dir.join(RECORD_JOURNAL))
                .and_then(|mut f| f.write_all(line.as_bytes()))
                .map_err(storage)?;
        }
        self.emit(
            "project_record_written",
            &op,
            &actor.label(),
            format!("{area}/{}: {summary}", entry.file),
        );
        Ok(path)
    }
}

/// Project sub-folders written only through [`Engine::write_project_record`] (ADR-0039).
pub const RECORD_AREAS: &[&str] = &["sourcing"];
/// Journal file inside each record area.
pub const RECORD_JOURNAL: &str = "journal.jsonl";

/// One line of a record area's journal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecordWrite {
    pub op_id: String,
    pub actor: String,
    pub area: String,
    pub file: String,
    pub bytes: u64,
    /// Design revision the project was at when the record was written.
    pub revision: u64,
    pub summary: String,
    pub timestamp_ms: u128,
}

/// Every entry of `<dir>/<area>/journal.jsonl`, oldest first; unreadable lines are skipped.
pub fn read_record_journal(dir: &Path, area: &str) -> Vec<RecordWrite> {
    std::fs::read_to_string(dir.join(area).join(RECORD_JOURNAL))
        .map(|t| {
            t.lines()
                .filter_map(|l| serde_json::from_str(l).ok())
                .collect()
        })
        .unwrap_or_default()
}

fn record_path(file: &str) -> Result<Vec<String>, CommandError> {
    let bad = || CommandError::Invalid(format!("{file:?} is not a usable record file name"));
    let parts: Vec<String> = file.split('/').map(str::to_string).collect();
    if parts.len() > 4 || !file.ends_with(".json") {
        return Err(bad());
    }
    for c in &parts {
        let ok = !c.is_empty()
            && c.len() <= 80
            && !c.starts_with('.')
            && c.chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.'));
        if !ok {
            return Err(bad());
        }
    }
    Ok(parts)
}
