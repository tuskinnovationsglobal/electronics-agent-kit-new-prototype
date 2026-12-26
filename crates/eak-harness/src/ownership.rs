//! Whose an object is (ADR-0131), read from the project's journal.
//!
//! * An object belongs to the actor who created it. Undo, redo and a restored checkpoint bring an
//!   object back to the owner it had.
//! * What is derived from a symbol (its footprint, its no-connect marks, the pin a capacitor
//!   serves) belongs to the author of the symbol, whoever ran the synchronisation.
//! * Another agent's change of substance (a value, a part, a zone's shape, a lock) makes the object
//!   shared, and nobody deletes a shared object alone. Moving, turning, numbering and
//!   synchronising are not changes of substance: a layout agent does not take the parts it places.
//! * What a person created or arranged by hand is the person's.

use crate::context::CallContext;
use eak_runtime::delta::Change;
use eak_runtime::store::{self, EntryKind, EntryState, JournalEntry};
use eak_runtime::Actor;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Calls without a session (`cli-<pid>`) count as one agent at work for this long.
pub(crate) const SAME_WORK_MS: u128 = 12 * 3_600_000;

/// An object: its collection and its id.
pub(crate) type Key = (String, String);

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Whose {
    Mine,
    /// Another agent's, by its journal label.
    Agent(String),
    /// More than one agent put work into it.
    Shared(Vec<String>),
    Person,
    /// The journal does not say who made it.
    Unknown,
}

impl Whose {
    /// For a person reading a request.
    pub(crate) fn label(&self) -> String {
        match self {
            Whose::Mine => "the asking agent".into(),
            Whose::Agent(a) => a.clone(),
            Whose::Shared(who) => who.join(" and "),
            Whose::Person => "a person".into(),
            Whose::Unknown => "not recorded".into(),
        }
    }
}

struct Held {
    author: (String, u128),
    /// Agents that changed its substance. The creator is among them: whoever ran the sync is not
    /// the author of the footprint, and a lock it sets later is still its work.
    others: Vec<(String, u128)>,
    /// A person changed it.
    person: bool,
}

pub(crate) struct Owners(BTreeMap<Key, Held>);

fn is_agent(label: &str) -> bool {
    label.starts_with("agent:")
}

/// Whether the journal label `actor` is the calling agent.
pub(crate) fn is_caller(ctx: &CallContext, actor: &str, age_ms: u128) -> bool {
    let me = Actor::agent_in_session(&ctx.agent, &ctx.session_id).label();
    if actor == me {
        return true;
    }
    // An agent EAK launched under a name could be recorded under its tool's name (ADR-0129).
    let before = ctx.launched.iter();
    let mut before = before.map(|t| Actor::agent_in_session(t, &ctx.session_id).label());
    if before.any(|b| b == actor) {
        return true;
    }
    // Without a session every CLI call has a session id of its own.
    let nameless = |label: &str| {
        let (who, session) = label.rsplit_once('@')?;
        session.starts_with("cli-").then(|| who.to_string())
    };
    age_ms < SAME_WORK_MS && nameless(actor).is_some() && nameless(actor) == nameless(&me)
}

/// Fields of an object whose change is arrangement or a copy, not substance.
fn arrangement(path: &str) -> Option<&'static [&'static str]> {
    Some(match path {
        "schematic.symbols" => &[
            "position",
            "rotation",
            "mirror",
            "refdes",
            "field_visibility",
            "field_placement",
        ],
        "pcb.footprints" => &[
            "position",
            "rotation",
            "side",
            "refdes",
            "component_id",
            "pad_nets",
        ],
        _ => return None,
    })
}

/// Fields of a footprint the synchronisation copies from the schematic.
const COPIED: &[&str] = &["refdes", "component_id", "pad_nets"];

/// Lines and names: they have an author, and no share for who bends them.
fn is_line(path: &str) -> bool {
    matches!(
        path,
        "pcb.tracks" | "pcb.vias" | "schematic.wires" | "schematic.labels"
    )
}

/// Whether `before` and `after` differ outside `ignored`.
fn differs(before: &Value, after: &Value, ignored: &[&str]) -> bool {
    let (Some(b), Some(a)) = (before.as_object(), after.as_object()) else {
        return before != after;
    };
    b.keys()
        .chain(a.keys())
        .any(|k| !ignored.contains(&k.as_str()) && b.get(k) != a.get(k))
}

impl Owners {
    pub(crate) fn read(dir: &Path) -> Owners {
        Owners::replay(&store::read_journal(dir))
    }

    fn replay(journal: &[JournalEntry]) -> Owners {
        let committed: BTreeSet<&str> = journal
            .iter()
            .filter(|e| e.state == EntryState::Committed)
            .map(|e| e.op_id.as_str())
            .collect();
        let mut held: BTreeMap<Key, Held> = BTreeMap::new();
        for e in journal {
            if e.state != EntryState::Pending || !committed.contains(e.op_id.as_str()) {
                continue;
            }
            // Undo and redo restore an earlier state; they are nobody's work.
            if matches!(e.kind, EntryKind::Undo | EntryKind::Redo) {
                continue;
            }
            for c in &e.changes {
                note(&mut held, e, c);
            }
        }
        Owners(held)
    }

    fn held(&self, path: &str, id: &str) -> Option<&Held> {
        self.0.get(&(path.to_string(), id.to_string()))
    }

    /// Whose the object `id` of the collection `path` is; `value` is its present content.
    pub(crate) fn whose(&self, ctx: &CallContext, path: &str, id: &str, value: &Value) -> Whose {
        let own = self.held(path, id);
        let symbol = match path {
            "pcb.footprints" | "schematic.no_connects" => value["symbol_id"].as_str(),
            "schematic.serves" => Some(id),
            _ => None,
        };
        let source = symbol.and_then(|s| self.held("schematic.symbols", s));
        // The author comes from the symbol; the work on the object itself still counts.
        let Some(author) = source.or(own) else {
            return Whose::Unknown;
        };
        let by_hand = |h: &Held| h.person;
        if author.person || !is_agent(&author.author.0) || own.is_some_and(by_hand) {
            return Whose::Person;
        }
        let now = store::now_ms();
        let mine = |(who, at): &(String, u128)| is_caller(ctx, who, now.saturating_sub(*at));
        let mut others: Vec<&(String, u128)> = author.others.iter().collect();
        if let (Some(_), Some(own)) = (source, own) {
            others.extend(own.others.iter());
        }
        let author_mine = mine(&author.author);
        others.retain(|&o| o.0 != author.author.0 && !(author_mine && mine(o)));
        if others.is_empty() {
            return match author_mine {
                true => Whose::Mine,
                false => Whose::Agent(author.author.0.clone()),
            };
        }
        let names: BTreeSet<String> = others
            .iter()
            .map(|o| o.0.clone())
            .chain([author.author.0.clone()])
            .collect();
        Whose::Shared(names.into_iter().collect())
    }
}

/// Record one change of a committed operation.
fn note(held: &mut BTreeMap<Key, Held>, e: &JournalEntry, c: &Change) {
    let Some(id) = c.key.as_deref() else { return };
    let path = c.path.join(".");
    let key = (path.clone(), id.to_string());
    let by = (e.actor.clone(), e.timestamp_ms);
    match (&c.before, &c.after) {
        (None, Some(_)) => {
            // A restored checkpoint brings an object back; it stays with its author.
            if e.kind == EntryKind::Restore && held.contains_key(&key) {
                return;
            }
            let new = Held {
                author: by,
                others: vec![],
                person: false,
            };
            held.insert(key, new);
        }
        (Some(before), Some(after)) if e.kind == EntryKind::Do => {
            let Some(h) = held.get_mut(&key) else { return };
            if !is_agent(&e.actor) {
                let copied: &[&str] = match path.as_str() {
                    "pcb.footprints" => COPIED,
                    _ => &[],
                };
                h.person |= differs(before, after, copied);
            } else if !is_line(&path)
                && differs(before, after, arrangement(&path).unwrap_or(&[]))
                && !h.others.iter().any(|o| o.0 == e.actor)
            {
                h.others.push(by);
            }
        }
        // A deleted object keeps its record, in case an undo brings it back.
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::CallContext;
    use serde_json::json;

    fn ctx(agent: &str, session: &str) -> CallContext {
        let mut c = CallContext::from_env();
        c.agent = agent.into();
        c.session_id = session.into();
        c
    }

    struct Log(Vec<JournalEntry>);

    impl Log {
        fn add(&mut self, actor: &str, kind: EntryKind, path: &str, ends: [Option<Value>; 2]) {
            let [before, after] = ends;
            let id = before.as_ref().or(after.as_ref()).unwrap()["id"].clone();
            let mut e = JournalEntry {
                op_id: format!("op{}", self.0.len()),
                state: EntryState::Pending,
                kind,
                target_op: None,
                revision_before: 0,
                revision_after: 1,
                actor: actor.into(),
                command: "Batch".into(),
                commands: vec![],
                changes: vec![Change {
                    path: path.split('.').map(String::from).collect(),
                    key: Some(id.as_str().unwrap().into()),
                    before,
                    after,
                }],
                timestamp_ms: store::now_ms(),
            };
            self.0.push(e.clone());
            e.state = EntryState::Committed;
            e.changes.clear();
            self.0.push(e);
        }
        fn whose(&self, c: &CallContext, path: &str, v: &Value) -> Whose {
            Owners::replay(&self.0).whose(c, path, v["id"].as_str().unwrap(), v)
        }
    }

    const A: &str = "agent:a@s1";
    const B: &str = "agent:b@s2";
    const SYM: &str = "schematic.symbols";
    const FP: &str = "pcb.footprints";

    fn symbol() -> Value {
        json!({"id": "sym", "value": "10k", "position": {"x": 0, "y": 0}, "refdes": "R1"})
    }
    fn footprint() -> Value {
        json!({"id": "fp", "symbol_id": "sym", "position": {"x": 0, "y": 0}, "refdes": "R1", "locked": false})
    }
    fn with(v: &Value, field: &str, to: Value) -> Value {
        let mut v = v.clone();
        v[field] = to;
        v
    }

    #[test]
    fn a_synchronised_footprint_belongs_to_the_author_of_its_symbol() {
        let (a, b) = (ctx("a", "s1"), ctx("b", "s2"));
        let mut log = Log(vec![]);
        log.add(A, EntryKind::Do, SYM, [None, Some(symbol())]);
        log.add(B, EntryKind::Do, FP, [None, Some(footprint())]);
        assert_eq!(log.whose(&a, FP, &footprint()), Whose::Mine);
        assert_eq!(log.whose(&b, FP, &footprint()), Whose::Agent(A.into()));
        // Placing it is not authorship; locking it is a decision somebody made.
        let moved = with(&footprint(), "position", json!({"x": 5, "y": 5}));
        log.add(
            B,
            EntryKind::Do,
            FP,
            [Some(footprint()), Some(moved.clone())],
        );
        assert_eq!(log.whose(&a, FP, &moved), Whose::Mine);
        let locked = with(&moved, "locked", json!(true));
        log.add(B, EntryKind::Do, FP, [Some(moved), Some(locked.clone())]);
        let shared = Whose::Shared(vec![A.into(), B.into()]);
        assert_eq!(log.whose(&a, FP, &locked), shared);
    }

    #[test]
    fn a_change_of_substance_shares_a_symbol_and_a_move_does_not() {
        let a = ctx("a", "s1");
        let mut log = Log(vec![]);
        log.add(A, EntryKind::Do, SYM, [None, Some(symbol())]);
        let moved = with(&symbol(), "position", json!({"x": 9, "y": 9}));
        log.add(B, EntryKind::Do, SYM, [Some(symbol()), Some(moved.clone())]);
        assert_eq!(log.whose(&a, SYM, &moved), Whose::Mine);
        let other = with(&moved, "value", json!("22k"));
        log.add(B, EntryKind::Do, SYM, [Some(moved), Some(other.clone())]);
        assert!(matches!(log.whose(&a, SYM, &other), Whose::Shared(_)));
        // Editing it does not hand it to the editor either.
        let b = ctx("b", "s2");
        assert!(matches!(log.whose(&b, SYM, &other), Whose::Shared(_)));
    }

    #[test]
    fn what_a_person_made_or_arranged_is_the_persons() {
        let a = ctx("a", "s1");
        let mut log = Log(vec![]);
        log.add("human:user", EntryKind::Do, SYM, [None, Some(symbol())]);
        log.add(A, EntryKind::Do, FP, [None, Some(footprint())]);
        assert_eq!(log.whose(&a, FP, &footprint()), Whose::Person);

        let mut log = Log(vec![]);
        log.add(A, EntryKind::Do, SYM, [None, Some(symbol())]);
        log.add("human:user", EntryKind::Do, FP, [None, Some(footprint())]);
        assert_eq!(log.whose(&a, FP, &footprint()), Whose::Mine, "only synced");
        let renamed = with(&footprint(), "refdes", json!("R2"));
        let ends = [Some(footprint()), Some(renamed.clone())];
        log.add("human:user", EntryKind::Do, FP, ends);
        assert_eq!(log.whose(&a, FP, &renamed), Whose::Mine, "synced again");
        let placed = with(&renamed, "position", json!({"x": 1, "y": 1}));
        let ends = [Some(renamed), Some(placed.clone())];
        log.add("human:user", EntryKind::Do, FP, ends);
        assert_eq!(log.whose(&a, FP, &placed), Whose::Person);
        assert_eq!(
            log.whose(&a, "pcb.zones", &json!({"id": "z"})),
            Whose::Unknown
        );
    }

    #[test]
    fn a_restored_object_stays_with_its_author() {
        let a = ctx("a", "s1");
        let mut log = Log(vec![]);
        log.add(A, EntryKind::Do, SYM, [None, Some(symbol())]);
        log.add(B, EntryKind::Do, SYM, [Some(symbol()), None]);
        log.add(
            "human:user",
            EntryKind::Restore,
            SYM,
            [None, Some(symbol())],
        );
        assert_eq!(log.whose(&a, SYM, &symbol()), Whose::Mine);
    }

    #[test]
    fn calls_without_a_session_are_one_agent() {
        let me = ctx("claude", "cli-10");
        assert!(is_caller(&me, "agent:claude@cli-9", 1000));
        assert!(!is_caller(&me, "agent:codex@cli-9", 1000));
        assert!(!is_caller(&me, "agent:claude@s1", 1000));
        assert!(!is_caller(&me, "agent:claude@cli-9", SAME_WORK_MS));
    }
}
