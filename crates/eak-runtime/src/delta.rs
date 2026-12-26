//! Reversible deltas computed by diffing the IR before and after a transaction.
//! Undo applies `before` values, redo applies `after` values — no per-command inverse
//! code that could drift out of sync.

use eak_core::Project;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeSet;

/// Keyed collections inside EAK-IR.
const COLLECTIONS: &[&[&str]] = &[
    &["library"],
    &["schematic", "sheets"],
    &["schematic", "symbols"],
    &["schematic", "wires"],
    &["schematic", "labels"],
    &["schematic", "no_connects"],
    &["schematic", "graphics"],
    &["schematic", "buses"],
    &["schematic", "bus_entries"],
    &["schematic", "groups"],
    &["schematic", "serves"],
    &["pcb", "footprints"],
    &["pcb", "tracks"],
    &["pcb", "vias"],
    &["pcb", "zones"],
    &["pcb", "regions"],
    &["pcb", "floor_zones"],
    &["pcb", "texts"],
    &["pcb", "dimensions"],
    &["pcb", "cutouts"],
];
/// Whole-value sections.
const SECTIONS: &[&[&str]] = &[
    &["name"],
    &["requirements"],
    // Schema v9 (ADR-0057): the structured requirement record; one undo step per change.
    &["requirement_set"],
    &["pcb", "board"],
    // Schema v5 (ADR-0044): the route tool's saved options; one undo step per change.
    &["pcb", "routing"],
    &["constraints"],
    &["manufacturing"],
    &["properties"],
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub path: Vec<String>,
    /// Entry key for collections; `None` for whole sections.
    pub key: Option<String>,
    pub before: Option<Value>,
    pub after: Option<Value>,
}

fn get<'a>(v: &'a Value, path: &[&str]) -> Option<&'a Value> {
    path.iter().try_fold(v, |acc, k| acc.get(*k))
}

pub fn diff(before: &Project, after: &Project) -> Vec<Change> {
    let (b, a) = (
        serde_json::to_value(before).expect("ser"),
        serde_json::to_value(after).expect("ser"),
    );
    let mut out = vec![];
    let empty = Map::new();
    for path in COLLECTIONS {
        let bm = get(&b, path).and_then(Value::as_object).unwrap_or(&empty);
        let am = get(&a, path).and_then(Value::as_object).unwrap_or(&empty);
        for (k, bv) in bm {
            match am.get(k) {
                Some(av) if av == bv => {}
                av => out.push(Change {
                    path: path.iter().map(|s| s.to_string()).collect(),
                    key: Some(k.clone()),
                    before: Some(bv.clone()),
                    after: av.cloned(),
                }),
            }
        }
        for (k, av) in am {
            if !bm.contains_key(k) {
                out.push(Change {
                    path: path.iter().map(|s| s.to_string()).collect(),
                    key: Some(k.clone()),
                    before: None,
                    after: Some(av.clone()),
                });
            }
        }
    }
    for path in SECTIONS {
        let (bv, av) = (get(&b, path), get(&a, path));
        if bv != av {
            out.push(Change {
                path: path.iter().map(|s| s.to_string()).collect(),
                key: None,
                before: bv.cloned(),
                after: av.cloned(),
            });
        }
    }
    out
}

/// Apply the `before` (undo) or `after` (redo) side of `changes` to a project.
pub fn apply(p: &Project, changes: &[Change], use_before: bool) -> Result<Project, String> {
    let mut v = serde_json::to_value(p).map_err(|e| e.to_string())?;
    for c in changes {
        let val = if use_before { &c.before } else { &c.after };
        set(&mut v, c, val.clone())?;
    }
    serde_json::from_value(v).map_err(|e| e.to_string())
}

/// Put `val` where `c` points; `None` removes the entry.
fn set(v: &mut Value, c: &Change, val: Option<Value>) -> Result<(), String> {
    let mut node = v;
    let (last, parents) = match &c.key {
        Some(_) => (None, &c.path[..]),
        None => (c.path.last(), &c.path[..c.path.len() - 1]),
    };
    for k in parents {
        // A collection that is empty may be absent.
        node = match (c.key.is_some(), node) {
            (true, Value::Object(o)) => o
                .entry(k.as_str())
                .or_insert_with(|| Value::Object(Map::new())),
            (_, n) => n
                .get_mut(k.as_str())
                .ok_or_else(|| format!("delta path {:?} missing", c.path))?,
        };
    }
    let obj = node
        .as_object_mut()
        .ok_or("delta parent is not an object")?;
    let key = c
        .key
        .as_deref()
        .or(last.map(String::as_str))
        .ok_or("empty delta path")?;
    match val {
        Some(x) => {
            obj.insert(key.to_string(), x);
        }
        None => {
            obj.remove(key);
        }
    }
    Ok(())
}

/// Take `changes` back (`undo`) or make them again on a project that may have moved on since: the
/// parts of a whole section that somebody else changed meanwhile stay as they are. With `strict`,
/// an object that no longer has the value these changes gave it is an error; otherwise it is
/// overwritten.
pub(crate) fn revert(
    p: &Project,
    changes: &[Change],
    undo: bool,
    strict: bool,
) -> Result<Project, String> {
    let mut v = serde_json::to_value(p).map_err(|e| e.to_string())?;
    for c in changes {
        let (from, to) = if undo {
            (c.after.as_ref(), c.before.as_ref())
        } else {
            (c.before.as_ref(), c.after.as_ref())
        };
        let path: Vec<&str> = c.path.iter().map(String::as_str).collect();
        let whole = get(&v, &path);
        let current = match &c.key {
            Some(k) => whole.and_then(|w| w.get(k)),
            None => whole,
        };
        let merged = match &c.key {
            Some(_) if current == from => Ok(to.cloned()),
            Some(k) => Err(format!("{} {k} changed since", c.path.join("."))),
            None => merge(current, from, to).map_err(|e| format!("{}{e}", c.path.join("."))),
        };
        let val = match merged {
            Ok(val) => val,
            Err(e) if strict => return Err(e),
            Err(_) => to.cloned(),
        };
        set(&mut v, c, val)?;
    }
    serde_json::from_value(v).map_err(|e| e.to_string())
}

/// `current` with the step `from` -> `to` made on it, leaving everything else in it alone.
fn merge(
    current: Option<&Value>,
    from: Option<&Value>,
    to: Option<&Value>,
) -> Result<Option<Value>, String> {
    if current == from || current == to {
        return Ok(to.cloned());
    }
    if from == to {
        return Ok(current.cloned());
    }
    if let (Some(c), Some(f), Some(t)) = (fields(current), fields(from), fields(to)) {
        let mut out = c.clone();
        let keys: BTreeSet<&String> = f.keys().chain(t.keys()).collect();
        for k in keys {
            match merge(c.get(k), f.get(k), t.get(k)).map_err(|e| format!(" {k}{e}"))? {
                Some(x) => out.insert(k.clone(), x),
                None => out.remove(k),
            };
        }
        return Ok(Some(Value::Object(out)));
    }
    if let (Some(c), Some(f), Some(t)) = (elements(current), elements(from), elements(to)) {
        let mut out = vec![];
        for (k, x) in &c {
            out.extend(merge_element(Some(*x), named(&f, k), named(&t, k), k)?);
        }
        for (k, x) in &t {
            if named(&c, k).is_none() {
                out.extend(merge_element(None, named(&f, k), Some(*x), k)?);
            }
        }
        return Ok(Some(Value::Array(out)));
    }
    Err(" changed since".into())
}

fn merge_element(
    current: Option<&Value>,
    from: Option<&Value>,
    to: Option<&Value>,
    name: &str,
) -> Result<Option<Value>, String> {
    if current == from || current == to {
        Ok(to.cloned())
    } else if from == to {
        Ok(current.cloned())
    } else {
        Err(format!(" {name} changed since"))
    }
}

fn named<'a>(list: &[(String, &'a Value)], key: &str) -> Option<&'a Value> {
    list.iter().find(|(k, _)| k == key).map(|(_, v)| *v)
}

/// One object, or one named part of a whole section, with its value on both sides of a change.
#[derive(Debug, Clone)]
pub(crate) struct Object<'a> {
    /// `pcb.tracks`, `constraints`, ...
    pub path: String,
    /// The object's id, or where in the section the part is (`net_currents_a/VBUS`).
    pub key: String,
    pub before: Option<&'a Value>,
    pub after: Option<&'a Value>,
}

/// The objects `changes` touch. A section such as the constraints is split into its parts, so two
/// changes to different nets are changes to different objects. `reversed` swaps the two sides.
pub(crate) fn objects(changes: &[Change], reversed: bool) -> Vec<Object<'_>> {
    let mut out = vec![];
    for c in changes {
        let (mut before, mut after) = (c.before.as_ref(), c.after.as_ref());
        if reversed {
            std::mem::swap(&mut before, &mut after);
        }
        let path = c.path.join(".");
        match &c.key {
            Some(key) => out.push(Object {
                path,
                key: key.clone(),
                before,
                after,
            }),
            None => split(&path, "", before, after, &mut out),
        }
    }
    out
}

fn split<'a>(
    path: &str,
    key: &str,
    before: Option<&'a Value>,
    after: Option<&'a Value>,
    out: &mut Vec<Object<'a>>,
) {
    if before == after {
        return;
    }
    let below = |k: &str| match key {
        "" => k.to_string(),
        _ => format!("{key}/{k}"),
    };
    if let (Some(b), Some(a)) = (fields(before), fields(after)) {
        let keys: BTreeSet<&String> = b.keys().chain(a.keys()).collect();
        for k in keys {
            split(path, &below(k), b.get(k), a.get(k), out);
        }
        return;
    }
    if let (Some(b), Some(a)) = (elements(before), elements(after)) {
        let keys: BTreeSet<&String> = b.iter().chain(&a).map(|(k, _)| k).collect();
        for k in keys {
            let (before, after) = (named(&b, k), named(&a, k));
            if before != after {
                out.push(Object {
                    path: path.to_string(),
                    key: below(k),
                    before,
                    after,
                });
            }
        }
        return;
    }
    out.push(Object {
        path: path.to_string(),
        key: key.to_string(),
        before,
        after,
    });
}

/// The fields of an object; an absent one has none.
fn fields(v: Option<&Value>) -> Option<&Map<String, Value>> {
    static NONE: std::sync::LazyLock<Map<String, Value>> = std::sync::LazyLock::new(Map::new);
    match v {
        None | Some(Value::Null) => Some(&NONE),
        Some(Value::Object(m)) => Some(m),
        Some(_) => None,
    }
}

/// The elements of a list whose members have names of their own (net classes, pairs, layers), by
/// name. `None` for a list whose order is its meaning, such as an outline.
fn elements(v: Option<&Value>) -> Option<Vec<(String, &Value)>> {
    let list = match v {
        None | Some(Value::Null) => return Some(vec![]),
        Some(Value::Array(a)) => a,
        Some(_) => return None,
    };
    let mut out: Vec<(String, &Value)> = Vec::with_capacity(list.len());
    let mut seen = BTreeSet::new();
    for x in list {
        let name = element_name(x)?;
        if !seen.insert(name.clone()) {
            return None;
        }
        out.push((name, x));
    }
    Some(out)
}

fn element_name(v: &Value) -> Option<String> {
    const NAMES: [&str; 11] = [
        "id", "name", "layer", "positive", "negative", "a", "b", "net_a", "net_b", "from", "to",
    ];
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Object(m) => {
            let parts: Vec<String> = NAMES
                .iter()
                .filter_map(|k| m.get(*k))
                .map(|x| x.as_str().map_or_else(|| x.to_string(), String::from))
                .collect();
            (!parts.is_empty()).then(|| parts.join(" / "))
        }
        _ => None,
    }
}

/// Ids touched by a set of changes (for event and evidence records).
pub fn affected_ids(changes: &[Change]) -> Vec<String> {
    changes
        .iter()
        .map(|c| c.key.clone().unwrap_or_else(|| c.path.join(".")))
        .collect()
}
