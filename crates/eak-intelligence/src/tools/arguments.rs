//! Strict checking of tool arguments against the schema the tool publishes. Serde ignores a field
//! it does not know, so a misspelt optional argument used to be dropped without a word, and its
//! errors name a Rust type rather than what to send. This check runs first: it refuses unknown
//! fields, wrong types, values outside a list or range and lengths in the wrong unit, says what
//! the valid form is, and gives the corrected arguments when there is only one sensible reading.
//! Nothing is corrected silently: a refused call is sent again by the caller.

use super::commands::{command_schema, BATCH_STEP};
use super::schema::{circuit_block_kind, CIRCUIT_BLOCK, COPPER_LAYER, NANOMETRES};
use eak_engineering::circuit_blocks::CATALOGUE;
use serde::Serialize;
use serde_json::{json, Map, Value};

/// Options and fields quoted in a message; the rest is counted.
const LISTED: usize = 24;
/// A coordinate this close to the origin (0.1 mm) without being on it was not meant in nm.
const NEAR_ORIGIN: i64 = 100_000;
/// No length in a design is under a micrometre.
const SHORTEST: i64 = 1_000;

/// Other names callers use for a field.
const ALIASES: &[(&str, &str)] = &[
    ("current", "amps"),
    ("current_a", "amps"),
    ("voltage", "volts"),
    ("voltage_v", "volts"),
    ("polygon", "outline"),
    ("polygon", "points"),
    ("vertices", "points"),
    ("vertices", "outline"),
    ("outline", "points"),
    ("points", "outline"),
    ("q", "query"),
    ("search", "query"),
    ("keyword", "query"),
    ("keywords", "query"),
    ("from", "a"),
    ("start", "a"),
    ("to", "b"),
    ("end", "b"),
    ("part", "component_id"),
    ("symbol", "symbol_id"),
    ("footprint", "footprint_id"),
    ("designator", "refdes"),
    ("reference", "refdes"),
    ("angle", "rotation"),
    ("orientation", "rotation"),
    ("p", "positive"),
    ("n", "negative"),
    ("label", "name"),
    ("net", "name"),
    ("text", "name"),
    ("args", "arguments"),
    ("params", "arguments"),
    ("parameters", "arguments"),
    ("input", "arguments"),
    ("name", "tool"),
    ("block", "kind"),
    ("steps", "commands"),
    ("message", "body"),
    ("message", "text"),
    ("msg", "body"),
    ("content", "body"),
    ("text", "body"),
    ("body", "text"),
    ("summary", "body"),
    ("subject", "title"),
    ("recipient", "to"),
    ("type", "kind"),
    ("timeout", "wait_s"),
    ("timeout", "timeout_s"),
];

/// One thing wrong with the arguments: the field path and what to send instead.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Problem {
    pub field: String,
    pub problem: String,
}

/// Refused arguments. `corrected` is present only when every problem has one sensible reading.
#[derive(Debug, Clone, PartialEq)]
pub struct Rejected {
    pub problems: Vec<Problem>,
    pub corrected: Option<Value>,
}

impl Rejected {
    pub fn message(&self, tool: &str) -> String {
        let shown = self.problems.iter().take(6).map(|p| {
            if p.field.is_empty() {
                p.problem.clone()
            } else {
                format!("{}: {}", p.field, p.problem)
            }
        });
        let mut text = shown.collect::<Vec<_>>().join("; ");
        if self.problems.len() > 6 {
            text += &format!("; and {} more", self.problems.len() - 6);
        }
        format!("invalid arguments for {tool}: {text}")
    }
}

/// Check `args` against `schema`. Returns the arguments to use: null given for an optional field
/// that takes no null counts as omitted, and 3.0 is the integer 3. `lengths` also refuses lengths
/// that can only be millimetres, mils or micrometres written where nanometres belong.
pub fn check(schema: &Value, args: &Value, lengths: bool) -> Result<Value, Rejected> {
    let mut walk = Walk {
        problems: vec![],
        lengths,
    };
    let used = walk.value(schema, args, "");
    match (walk.problems.is_empty(), used) {
        (true, used) => Ok(used.unwrap_or_else(|| args.clone())),
        (false, corrected) => Err(Rejected {
            problems: walk.problems,
            corrected,
        }),
    }
}

/// One rectangle, however it is written. `render_board` draws `[x0, y0, x1, y1]`, `run_check` takes
/// `{min, max}` and a routing run `{rect: {min, max}}`; each of them takes all three. Everything else
/// is left for `check` to judge.
pub fn one_region(tool: &str, args: &mut Value) {
    if tool == "Batch" {
        let steps = args.get_mut("commands").and_then(Value::as_array_mut);
        for step in steps.into_iter().flatten() {
            let step_type = step["type"].as_str().unwrap_or("").to_string();
            one_region(&step_type, step);
        }
        return;
    }
    let routes = ["AutoRoute", "StitchZones", "analyze_unrouted"].contains(&tool);
    if !routes && !["run_check", "render_board"].contains(&tool) {
        return;
    }
    let Some(region) = args.get_mut("region") else {
        return;
    };
    if let Ok([x0, y0, x1, y1]) = serde_json::from_value::<[i64; 4]>(region.clone()) {
        *region = json!({"min": {"x": x0.min(x1), "y": y0.min(y1)},
                         "max": {"x": x0.max(x1), "y": y0.max(y1)}});
    }
    let Some(fields) = region.as_object_mut() else {
        return;
    };
    if !routes {
        // Only a bare rectangle: these tools have no outline and no layers to keep.
        if fields.len() == 1 && fields.get("rect").is_some_and(Value::is_object) {
            *region = region["rect"].take();
        }
    } else if !fields.contains_key("rect") && fields.contains_key("min") {
        let corners = ["min", "max"].map(|k| (k.to_string(), fields.remove(k)));
        let rect = corners.into_iter().filter_map(|(k, v)| Some((k, v?)));
        let rect: Map<String, Value> = rect.collect();
        fields.insert("rect".into(), Value::Object(rect));
    }
}

fn plain(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = (diagonal + usize::from(x != *y))
                .min(above + 1)
                .min(row[j] + 1);
            diagonal = above;
        }
    }
    row[b.len()]
}

/// The one candidate that `name` most likely means; `None` when nothing is close or two are.
pub fn nearest<'a>(name: &str, candidates: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let wanted = plain(name);
    if wanted.is_empty() {
        return None;
    }
    let mut best: Option<(usize, &str)> = None;
    let mut tied = false;
    for c in candidates {
        let have = plain(c);
        let long = have.len().max(wanted.len());
        let short = have.len().min(wanted.len());
        let d = distance(&wanted, &have);
        let extends = have.starts_with(&wanted) || wanted.starts_with(&have);
        let close = d <= (long / 4).max(1) && short >= 2;
        if d > 0 && !close && !(extends && short >= 3) {
            continue;
        }
        match best {
            Some((s, _)) if s < d => {}
            Some((s, _)) if s == d => tied = true,
            _ => {
                best = Some((d, c));
                tied = false;
            }
        }
    }
    best.filter(|_| !tied).map(|(_, c)| c)
}

/// The candidates most like `name`, best first, by the letter pairs they share: a part of an id
/// (`LM358`), one with a word too many and one with a typing error all find it. Empty when nothing
/// is alike.
pub fn alike<'a>(
    name: &str,
    candidates: impl IntoIterator<Item = &'a str>,
    most: usize,
) -> Vec<&'a str> {
    let pairs = |s: &str| -> Vec<(char, char)> {
        let c: Vec<char> = plain(s).chars().collect();
        c.windows(2).map(|w| (w[0], w[1])).collect()
    };
    let wanted = pairs(name);
    let score = |candidate: &str| {
        let mut have = pairs(candidate);
        let all = (wanted.len() + have.len()).max(1) as f64;
        let before = have.len();
        for pair in &wanted {
            if let Some(i) = have.iter().position(|h| h == pair) {
                have.swap_remove(i);
            }
        }
        let shared = (before - have.len()) as f64;
        0.5 * shared / wanted.len().max(1) as f64 + shared / all
    };
    let scored = candidates.into_iter().map(|c| (score(c), c));
    let mut scored: Vec<(f64, &str)> = scored.filter(|(s, _)| *s >= 0.5).collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(b.1)));
    scored.truncate(most);
    scored.into_iter().map(|(_, c)| c).collect()
}

fn short(v: &Value) -> String {
    let s = v.to_string();
    if s.chars().count() > 60 {
        format!("{}...", s.chars().take(57).collect::<String>())
    } else {
        s
    }
}

fn describe(schema: &Value) -> &str {
    let own = schema.get("description").and_then(Value::as_str);
    own.or_else(|| {
        let branches = schema.get("anyOf")?.as_array()?;
        branches.iter().find_map(|b| b.get("description")?.as_str())
    })
    .unwrap_or("")
}

fn takes_null(schema: &Value) -> bool {
    let branches = schema.get("anyOf").and_then(Value::as_array);
    schema.get("type") == Some(&json!("null"))
        || schema.get("type").is_none() && branches.is_none()
        || branches.is_some_and(|b| b.iter().any(takes_null))
}

/// The schema behind `nullable`.
fn inner(schema: &Value) -> &Value {
    match schema.get("anyOf").and_then(Value::as_array) {
        Some(b) if b.len() == 2 && b[1] == json!({"type": "null"}) => inner(&b[0]),
        _ => schema,
    }
}

fn is_length(schema: &Value) -> bool {
    let s = inner(schema);
    s["type"] == "integer" && describe(s).contains(NANOMETRES)
}

fn is_point(schema: &Value) -> bool {
    let props = schema.get("properties").and_then(Value::as_object);
    props.is_some_and(|p| {
        p.len() == 2 && p.get("x").is_some_and(is_length) && p.get("y").is_some_and(is_length)
    })
}

/// Nanometres per unit of a field-name or value suffix.
fn unit_nm(unit: &str) -> Option<f64> {
    Some(match unit.trim().to_lowercase().as_str() {
        "nm" => 1.0,
        "um" | "µm" | "μm" => 1e3,
        "mil" | "mils" | "thou" => 25_400.0,
        "mm" => 1e6,
        "cm" => 1e7,
        "in" | "inch" => 25_400_000.0,
        _ => return None,
    })
}

/// `"0.2 mm"` as nanometres.
fn length_text(s: &str) -> Option<i64> {
    let s = s.trim();
    let split = s.find(|c: char| c.is_alphabetic())?;
    let n: f64 = s[..split].trim().parse().ok()?;
    Some((n * unit_nm(&s[split..])?).round() as i64)
}

fn field(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_string()
    } else {
        format!("{path}.{key}")
    }
}

fn quoted<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let all: Vec<&str> = names.collect();
    let mut text = all
        .iter()
        .take(LISTED)
        .copied()
        .collect::<Vec<_>>()
        .join(", ");
    if all.len() > LISTED {
        text += &format!(" and {} more", all.len() - LISTED);
    }
    text
}

struct Walk {
    problems: Vec<Problem>,
    lengths: bool,
}

impl Walk {
    fn refuse(&mut self, path: &str, problem: String) {
        self.problems.push(Problem {
            field: path.to_string(),
            problem,
        });
    }

    /// Check one value. Returns it as it should be sent, or `None` when that is not clear.
    fn value(&mut self, schema: &Value, v: &Value, path: &str) -> Option<Value> {
        if describe(schema) == COPPER_LAYER && schema.get("enum").is_none() && !v.is_null() {
            if let Some(layer) = layer_name(v) {
                self.refuse(
                    path,
                    format!(
                        "EAK names copper layers \"top\", \"bottom\" or {{\"inner\": 1}}; send {layer}, not {}",
                        short(v)
                    ),
                );
                return Some(layer);
            }
        }
        if let Some(any) = schema.get("anyOf").and_then(Value::as_array) {
            return self.any_of(any, v, path);
        }
        if let Some(options) = schema.get("enum").and_then(Value::as_array) {
            return self.option(options, v, path);
        }
        match schema.get("type") {
            Some(Value::String(t)) => self.typed(schema, t, v, path),
            Some(Value::Array(types)) => {
                let fits = types.iter().filter_map(Value::as_str).any(|t| {
                    let mut probe = self.probe();
                    probe.typed(schema, t, v, path);
                    probe.problems.is_empty()
                });
                if !fits {
                    self.refuse(
                        path,
                        format!("must be {}, got {}", describe(schema), short(v)),
                    );
                }
                fits.then(|| v.clone())
            }
            _ => Some(v.clone()),
        }
    }

    fn probe(&self) -> Walk {
        Walk {
            problems: vec![],
            lengths: self.lengths,
        }
    }

    fn any_of(&mut self, any: &[Value], v: &Value, path: &str) -> Option<Value> {
        if v.is_null() && any.iter().any(takes_null) {
            return Some(Value::Null);
        }
        let mut best: Option<(Walk, Option<Value>)> = None;
        for branch in any.iter().filter(|b| b["type"] != "null") {
            let mut walk = self.probe();
            let used = walk.value(branch, v, path);
            if walk.problems.is_empty() {
                return used;
            }
            let rank = |w: &Walk, u: &Option<Value>| (u.is_none(), w.problems.len());
            if best
                .as_ref()
                .is_none_or(|(w, u)| rank(&walk, &used) < rank(w, u))
            {
                best = Some((walk, used));
            }
        }
        let (walk, used) = best?;
        self.problems.extend(walk.problems);
        used
    }

    fn option(&mut self, options: &[Value], v: &Value, path: &str) -> Option<Value> {
        if options.contains(v) {
            return Some(v.clone());
        }
        let names = || options.iter().filter_map(Value::as_str);
        let said = match v {
            // A rotation in degrees.
            Value::Number(n) => format!("R{n}"),
            Value::String(s) if s.trim().parse::<u32>().is_ok() => format!("R{}", s.trim()),
            Value::String(s) => s.clone(),
            _ => String::new(),
        };
        let meant = nearest(&said, names());
        let hint = meant.map_or(String::new(), |m| format!("; did you mean \"{m}\"?"));
        self.refuse(
            path,
            format!("must be one of {}; got {}{hint}", quoted(names()), short(v)),
        );
        meant.map(|m| json!(m))
    }

    fn typed(&mut self, schema: &Value, ty: &str, v: &Value, path: &str) -> Option<Value> {
        // Some clients send an object or a list as text.
        if let (true, Value::String(s)) = (ty == "object" || ty == "array", v) {
            if let Ok(parsed @ (Value::Object(_) | Value::Array(_))) = serde_json::from_str(s) {
                self.refuse(path, format!("must be a JSON {ty}, not text holding one"));
                return self.typed(schema, ty, &parsed, path);
            }
        }
        match ty {
            "object" => self.object(schema, v, path),
            "array" => self.list(schema, v, path),
            "integer" => self.integer(schema, v, path),
            "number" => {
                let n = v.as_f64();
                let Some(n) = n else {
                    let text = v.as_str().and_then(|s| s.trim().parse::<f64>().ok());
                    self.refuse(
                        path,
                        format!("must be a number without quotes or unit, got {}", short(v)),
                    );
                    return text.map(|n| json!(n));
                };
                self.range(schema, n, path).then(|| v.clone())
            }
            "string" => match v {
                Value::String(_) => Some(v.clone()),
                Value::Number(n) => {
                    self.refuse(path, format!("must be text: send \"{n}\" with quotes"));
                    Some(json!(n.to_string()))
                }
                _ => {
                    self.refuse(path, format!("must be text, got {}", short(v)));
                    None
                }
            },
            "boolean" => {
                if v.is_boolean() {
                    return Some(v.clone());
                }
                self.refuse(path, format!("must be true or false, got {}", short(v)));
                match v.as_str().map(str::to_lowercase).as_deref() {
                    Some("true") => Some(json!(true)),
                    Some("false") => Some(json!(false)),
                    _ => None,
                }
            }
            "null" if !v.is_null() => {
                self.refuse(path, "must be null".into());
                None
            }
            _ => Some(v.clone()),
        }
    }

    fn range(&mut self, schema: &Value, n: f64, path: &str) -> bool {
        let limit = |k: &str| schema.get(k).and_then(Value::as_f64);
        let (low, high) = (limit("minimum"), limit("maximum"));
        if low.is_some_and(|l| n < l) || high.is_some_and(|h| n > h) {
            let text = match (low, high) {
                (Some(l), Some(h)) => format!("from {l} to {h}"),
                (Some(l), None) => format!("at least {l}"),
                (_, h) => format!("at most {}", h.unwrap_or(n)),
            };
            self.refuse(path, format!("must be {text}, got {n}"));
            return false;
        }
        true
    }

    fn integer(&mut self, schema: &Value, v: &Value, path: &str) -> Option<Value> {
        let length = is_length(schema);
        // x and y are judged together, in `point`.
        let coordinate = path.ends_with(".x") || path.ends_with(".y");
        let whole = v.as_i64().or_else(|| {
            let whole = v.as_f64().filter(|f| f.fract() == 0.0 && f.abs() < 9e15);
            whole.map(|f| f as i64)
        });
        if let Some(n) = whole {
            if length && self.lengths && !coordinate && n != 0 && n.abs() < SHORTEST {
                self.refuse(
                    path,
                    format!(
                        "{n} nm is shorter than anything on a board. Lengths are integer nanometres: {n} mm = {}, {n} mil = {}, {n} µm = {}",
                        n * 1_000_000, n * 25_400, n * 1_000
                    ),
                );
                return None;
            }
            return self.range(schema, n as f64, path).then(|| json!(n));
        }
        if v.is_u64() {
            return Some(v.clone());
        }
        if !length {
            self.refuse(path, format!("must be a whole number, got {}", short(v)));
            let text = v.as_str().and_then(|s| s.trim().parse::<i64>().ok());
            return text.map(|n| json!(n));
        }
        let meant = match v {
            Value::String(s) => length_text(s).or_else(|| s.trim().parse().ok()),
            Value::Number(n) => n
                .as_f64()
                .filter(|f| f.abs() < 10_000.0)
                .map(|f| (f * 1e6).round() as i64),
            _ => None,
        };
        let send = meant.map_or(String::new(), |n| {
            format!("; for {} send {n}", mm(v.as_str(), n))
        });
        self.refuse(
            path,
            format!(
                "lengths are integer nanometres (1 mm = 1000000), got {}{send}",
                short(v)
            ),
        );
        meant.map(|n| json!(n))
    }

    fn list(&mut self, schema: &Value, v: &Value, path: &str) -> Option<Value> {
        let items = schema.get("items").unwrap_or(&Value::Null);
        let Some(a) = v.as_array() else {
            self.refuse(path, format!("must be a list [...], got {}", short(v)));
            let mut probe = self.probe();
            let one = probe.value(items, v, path);
            return one
                .filter(|_| probe.problems.is_empty())
                .map(|x| json!([x]));
        };
        if let Some(least) = schema.get("minItems").and_then(Value::as_u64) {
            let n = a.len();
            if n < least as usize {
                self.refuse(path, format!("has {n} items, it takes at least {least}"));
                return None;
            }
        }
        if let Some(max) = schema.get("maxItems").and_then(Value::as_u64) {
            let (n, max) = (a.len(), max as usize);
            if n > max {
                let calls = n.div_ceil(max);
                self.refuse(
                    path,
                    format!("has {n} items, the limit is {max}: send them as {calls} calls"),
                );
                return None;
            }
        }
        let used: Vec<Option<Value>> = a
            .iter()
            .enumerate()
            .map(|(i, x)| self.value(items, x, &format!("{path}[{i}]")))
            .collect();
        used.into_iter()
            .collect::<Option<Vec<_>>>()
            .map(Value::from)
    }

    /// A point is wrong as a whole: x and y in millimetres are one mistake, not two.
    fn point(&mut self, x: &Value, y: &Value, path: &str) -> Option<Option<Value>> {
        let (fx, fy) = (x.as_f64()?, y.as_f64()?);
        let most = fx.abs().max(fy.abs());
        let last = path.rsplit('.').next().unwrap_or("");
        let fine = path.starts_with("definition") || path.starts_with("footprint");
        let limit = if fine || matches!(last, "by" | "offset") {
            SHORTEST
        } else {
            NEAR_ORIGIN
        };
        let fraction = fx.fract() != 0.0 || fy.fract() != 0.0;
        let tiny = self.lengths && most > 0.0 && most < limit as f64;
        if !fraction && !tiny {
            return None;
        }
        let point = |s: f64| json!({"x": (fx * s).round() as i64, "y": (fy * s).round() as i64});
        // Above that, the numbers may as well be mils or micrometres.
        let sure = most < 1_000.0;
        let mut text = format!(
            "({fx}, {fy}) is not a position in integer nanometres (1 mm = 1000000); if you meant millimetres send {}",
            point(1e6)
        );
        if !sure {
            text += &format!(", mils {}, micrometres {}", point(25_400.0), point(1e3));
        }
        self.refuse(path, text);
        Some(sure.then(|| point(1e6)))
    }

    fn object(&mut self, schema: &Value, v: &Value, path: &str) -> Option<Value> {
        let pair = v.as_array().filter(|a| a.len() == 2 && is_point(schema));
        if let Some(a) = pair {
            self.refuse(path, "must be {\"x\": nm, \"y\": nm}, not a list".into());
            let point = json!({"x": a[0], "y": a[1]});
            return self.object(schema, &point, path);
        }
        let Some(m) = v.as_object() else {
            self.refuse(
                path,
                format!("must be a JSON object {{...}}, got {}", short(v)),
            );
            return None;
        };
        if is_point(schema) && m.len() == 2 {
            if let (Some(x), Some(y)) = (m.get("x"), m.get("y")) {
                if let Some(answer) = self.point(x, y, path) {
                    return answer;
                }
            }
        }
        if describe(schema) == BATCH_STEP {
            return self.step(schema, m, path);
        }
        if describe(schema) == CIRCUIT_BLOCK {
            let block = CATALOGUE
                .iter()
                .find(|b| m.get("kind") == Some(&json!(b.kind)));
            if let Some(b) = block {
                return self.fields(&circuit_block_kind(b), m, path);
            }
        }
        self.fields(schema, m, path)
    }

    /// One command inside a batch: checked like a direct call of that command.
    fn step(&mut self, schema: &Value, m: &Map<String, Value>, path: &str) -> Option<Value> {
        let named = m.get("type").and_then(Value::as_str);
        let Some(step) = named
            .and_then(command_schema)
            .filter(|_| named != Some("Batch"))
        else {
            return self.fields(schema, m, path);
        };
        let mut args = m.clone();
        let ty = args.remove("type");
        let mut used = self.fields(step, &args, path)?;
        used["type"] = ty.unwrap_or_default();
        Some(used)
    }

    fn fields(&mut self, schema: &Value, m: &Map<String, Value>, path: &str) -> Option<Value> {
        let none = Map::new();
        let props = schema
            .get("properties")
            .and_then(Value::as_object)
            .unwrap_or(&none);
        let extra = schema.get("additionalProperties");
        let required: Vec<&str> = schema
            .get("required")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let mut out = Map::new();
        let mut clear = true;
        let mut unknown: Vec<(&String, &Value)> = vec![];
        for (k, x) in m {
            let used = match (props.get(k), extra) {
                (Some(s), _)
                    if x.is_null() && !required.contains(&k.as_str()) && !takes_null(s) =>
                {
                    continue
                }
                (Some(s), _) => self.value(s, x, &field(path, k)),
                (None, Some(s @ Value::Object(_))) => self.value(s, x, &field(path, k)),
                (None, Some(Value::Bool(false))) => {
                    unknown.push((k, x));
                    continue;
                }
                (None, _) => Some(x.clone()),
            };
            match used {
                Some(u) => {
                    out.insert(k.clone(), u);
                }
                None => clear = false,
            }
        }
        let absent = |r: &&str| !m.contains_key(*r);
        if let Some(outer) = self.misplaced(props, &required, m, &unknown, path) {
            let (name, used) = outer;
            clear &= used.is_some();
            out.insert(name, used.unwrap_or_default());
            unknown.clear();
        }
        let mut listed = false;
        for (k, x) in unknown {
            let open = || {
                let free = props.keys().map(String::as_str);
                free.filter(|p| !m.contains_key(*p) && !out.contains_key(*p))
            };
            let (stem, scale) = match k.rsplit_once('_') {
                Some((stem, unit)) if unit_nm(unit).is_some() => (stem, unit_nm(unit)),
                _ => (k.as_str(), None),
            };
            let alias = || {
                let known = ALIASES.iter().filter(|(a, _)| *a == stem);
                known.clone().find_map(|(_, n)| open().find(|p| p == n))
            };
            let target = nearest(stem, open()).or_else(alias).or_else(|| {
                let is_id = |p: &&str| k == "id" && p.ends_with("_id") && *p != "project_id";
                let mut ids = open().filter(is_id);
                ids.next().filter(|_| ids.next().is_none())
            });
            let mut text = format!("unknown field \"{k}\"");
            if let Some(t) = target {
                text += &format!("; did you mean \"{t}\"?");
            }
            if !listed {
                let names = quoted(props.keys().map(String::as_str));
                text += &format!(" Valid fields: {names}");
                listed = true;
            }
            self.refuse(path, text);
            let Some(t) = target.map(String::from) else {
                clear = false;
                continue;
            };
            let s = &props[&t];
            let x = match (scale, x.as_f64()) {
                (Some(f), Some(n)) if is_length(s) => json!((n * f).round() as i64),
                _ => x.clone(),
            };
            match self.value(s, &x, &field(path, &t)) {
                Some(u) => {
                    out.insert(t, u);
                }
                None => {
                    clear = false;
                    out.insert(t, Value::Null);
                }
            }
        }
        for r in required.iter().filter(|r| absent(r)) {
            if !out.contains_key(*r) {
                let about = props.get(*r).map(describe).unwrap_or("");
                self.refuse(path, format!("missing required field \"{r}\" ({about})"));
                clear = false;
            }
        }
        clear.then_some(Value::Object(out))
    }

    /// Fields that belong inside a required object argument but were sent beside it, such as
    /// `positive` and `negative` of SetDiffPair's `rule`.
    fn misplaced(
        &mut self,
        props: &Map<String, Value>,
        required: &[&str],
        m: &Map<String, Value>,
        unknown: &[(&String, &Value)],
        path: &str,
    ) -> Option<(String, Option<Value>)> {
        let holder = required.iter().find(|r| {
            let inside = props.get(**r).and_then(|s| s.get("properties"));
            !m.contains_key(**r)
                && !is_point(&props[**r])
                && inside.is_some_and(|p| unknown.iter().any(|(k, _)| p.get(k.as_str()).is_some()))
        })?;
        let names = quoted(unknown.iter().map(|(k, _)| k.as_str()));
        self.refuse(
            path,
            format!("{names} go inside \"{holder}\": send {{\"{holder}\": {{...}}}}"),
        );
        let moved: Map<String, Value> = unknown
            .iter()
            .map(|(k, x)| (k.to_string(), (*x).clone()))
            .collect();
        let used = self.value(&props[*holder], &Value::Object(moved), &field(path, holder));
        Some((holder.to_string(), used))
    }
}

/// `n` nanometres for a message: the caller's own text, or millimetres.
fn mm(said: Option<&str>, n: i64) -> String {
    said.map_or_else(|| format!("{} mm", n as f64 / 1e6), String::from)
}

/// The EAK form of another tool's copper layer name, such as `F.Cu` or `In1.Cu`.
fn layer_name(v: &Value) -> Option<Value> {
    let name = v.as_str()?;
    if name == "top" || name == "bottom" {
        return None;
    }
    let s = plain(name);
    Some(match s.as_str() {
        "fcu" | "f" | "front" | "top" | "toplayer" | "l1" => json!("top"),
        "bcu" | "b" | "back" | "bottom" | "bottomlayer" => json!("bottom"),
        _ => {
            let digits = s
                .strip_prefix("inner")
                .or_else(|| s.strip_prefix("in"))?
                .trim_end_matches("cu");
            json!({"inner": digits.parse::<u32>().ok().filter(|n| *n > 0)?})
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused(tool: &str, args: Value) -> (String, Option<Value>) {
        let r = check(command_schema(tool).unwrap(), &args, true).unwrap_err();
        (r.message(tool), r.corrected)
    }

    #[test]
    fn a_rectangle_is_taken_in_every_form_by_every_tool() {
        let corner = |x: i64, y: i64| json!({"x": x, "y": y});
        let bare = json!({"min": corner(0, 1), "max": corner(8, 9)});
        let rect = json!({ "rect": bare });
        let (drawn, turned) = (json!([0, 1, 8, 9]), json!([8, 9, 0, 1]));
        let forms = [drawn, turned, bare.clone(), rect.clone()];
        let read = |tool: &str, region: &Value| {
            let mut args = json!({ "region": region });
            one_region(tool, &mut args);
            args["region"].take()
        };
        for form in &forms {
            assert_eq!(read("run_check", form), bare, "{form}");
            assert_eq!(read("render_board", form), bare, "{form}");
            assert_eq!(read("AutoRoute", form), rect, "{form}");
            assert_eq!(read("StitchZones", form), rect, "{form}");
            assert_eq!(read("analyze_unrouted", form), rect, "{form}");
            let mut batch = json!({"commands": [{"type": "AutoRoute", "region": form}]});
            one_region("Batch", &mut batch);
            assert_eq!(batch["commands"][0]["region"], rect, "{form}");
        }
        let layered = json!({"min": corner(0, 1), "max": corner(8, 9), "layers": ["top"]});
        let want = json!({"rect": bare, "layers": ["top"]});
        assert_eq!(read("AutoRoute", &layered), want);
        // What a tool cannot do is not dropped: the check refuses it.
        for odd in [json!([0, 1, 8]), json!({"rect": null}), want, json!("all")] {
            assert_eq!(read("run_check", &odd), odd);
        }
        let args = json!({"region": [0, 0, 8, 9]});
        assert!(super::super::decode_command("AutoRoute", &args).is_ok());
    }

    #[test]
    fn a_misspelt_optional_field_is_refused_not_dropped() {
        let at = json!({"x": 101_600_000, "y": 101_600_000});
        let (m, fixed) = refused(
            "PlaceSymbol",
            json!({"component_id": "R_0603", "position": at, "valu": "10k"}),
        );
        assert_eq!(
            m,
            "invalid arguments for PlaceSymbol: unknown field \"valu\"; did you mean \"value\"? Valid fields: component_id, mirror, no_connects, position, refdes, rotation, sheet_id, value"
        );
        let want = json!({"component_id": "R_0603", "position": at, "value": "10k"});
        assert_eq!(fixed, Some(want));
    }

    #[test]
    fn other_names_units_and_forms_come_back_corrected() {
        let (m, fixed) = refused(
            "PlaceSymbol",
            json!({"component": "R_0603", "position": {"x_mm": 100, "y_mm": 80.5}, "rotation": 90}),
        );
        assert!(m.contains("did you mean \"component_id\""), "{m}");
        assert!(m.contains("did you mean \"R90\""), "{m}");
        let want = json!({"component_id": "R_0603", "rotation": "R90",
            "position": {"x": 100_000_000, "y": 80_500_000}});
        assert_eq!(fixed, Some(want));

        let (m, fixed) = refused("SetNetCurrent", json!({"net": "VBUS", "current": 3}));
        assert!(m.contains("did you mean \"amps\""), "{m}");
        assert_eq!(fixed, Some(json!({"net": "VBUS", "amps": 3})));

        let (_, fixed) = refused(
            "SetDiffPair",
            json!({"positive": "USB_DP", "negative": "USB_DM"}),
        );
        let rule = json!({"rule": {"positive": "USB_DP", "negative": "USB_DM"}});
        assert_eq!(fixed, Some(rule));

        let (_, fixed) = refused("AutoRoute", json!({"net": "GND"}));
        assert_eq!(fixed, Some(json!({"nets": ["GND"]})));
        let (_, fixed) = refused("Batch", json!({"commands": "[{\"type\":\"Annotate\"}]"}));
        assert_eq!(fixed, Some(json!({"commands": [{"type": "Annotate"}]})));
        let steps = vec![json!({"type": "Annotate"}); 1001];
        let (m, _) = refused("Batch", json!({ "commands": steps }));
        assert!(m.contains("the limit is 1000: send them as 2 calls"), "{m}");
    }

    #[test]
    fn lengths_that_are_not_nanometres_are_refused() {
        let outline = json!([{"x": 0, "y": 0}, {"x": 50, "y": 0}, {"x": 50, "y": 40}]);
        let (m, fixed) = refused("SetBoardOutline", json!({ "points": outline }));
        assert!(m.contains("points[1]: (50, 0) is not a position"), "{m}");
        assert_eq!(fixed.unwrap()["points"][2]["x"], 50_000_000);
        // 2000 may be mils or micrometres: say so, guess nothing.
        let at = json!({"position": {"x": 2000, "y": 1500}, "component_id": "R_0603"});
        let (m, fixed) = refused("PlaceSymbol", at);
        assert!(m.contains("mils {\"x\":50800000"), "{m}");
        assert_eq!(fixed, None);
        let track = json!({"layer": "F.Cu", "net": "A", "width": 250,
            "a": {"x": 1_000_000, "y": 0}, "b": {"x": 2_000_000, "y": 0}});
        let (m, fixed) = refused("AddTrack", track);
        assert!(m.contains("send \"top\", not \"F.Cu\""), "{m}");
        assert!(m.contains("250 µm = 250000"), "{m}");
        assert_eq!(fixed, None);
        let by = json!({"track_id": "t", "by": {"x": 50_000, "y": 0}});
        assert!(check(command_schema("MoveTrack").unwrap(), &by, true).is_ok());
    }

    #[test]
    fn a_batch_step_and_a_block_are_checked_like_a_direct_call() {
        let steps = json!({"commands": [
            {"type": "Annotate"},
            {"type": "SetSymbolValue", "symbol_id": "s", "val": "1k"}
        ]});
        let (m, fixed) = refused("Batch", steps);
        assert!(m.contains("commands[1]: unknown field \"val\""), "{m}");
        assert_eq!(fixed.unwrap()["commands"][1]["value"], "1k");
        let (m, _) = refused("Batch", json!({"commands": [{"type": "Batch"}]}));
        assert!(m.contains("commands[0].type: must be one of"), "{m}");
        let block = json!({"block": {"kind": "ldo_regulator", "vin": 5}});
        let (m, _) = refused("AddCircuitBlock", block);
        assert!(m.contains("did you mean \"vin_v\""), "{m}");
        assert!(m.contains("missing required field \"regulator\""), "{m}");
    }

    #[test]
    fn a_list_outside_its_published_length_is_refused() {
        let at = json!({"x": 1_000_000, "y": 1_000_000});
        let path = json!({"net": "A", "layer": "top", "points": [at]});
        let (m, fixed) = refused("AddTracks", json!({"tracks": [path]}));
        assert!(
            m.contains("tracks[0].points: has 1 items, it takes at least 2"),
            "{m}"
        );
        assert_eq!(fixed, None);
        let many = vec![json!({"position": at}); eak_runtime::command::MAX_VIAS + 1];
        let (m, _) = refused("AddVias", json!({"net": "A", "vias": many}));
        assert!(m.contains("vias: has 5001 items, the limit is 5000"), "{m}");
        let most = command_schema("AddVias").unwrap()["properties"]["vias"]["maxItems"].clone();
        assert_eq!(most, json!(eak_runtime::command::MAX_VIAS));
    }

    #[test]
    fn harmless_forms_are_accepted() {
        let args = json!({"component_id": "R_0603", "mirror": null, "refdes": null,
            "position": {"x": 101_600_000.0, "y": 0}});
        let used = check(command_schema("PlaceSymbol").unwrap(), &args, true).unwrap();
        assert!(used.get("mirror").is_none(), "{used}");
        assert_eq!(used["position"]["x"], json!(101_600_000));
    }

    #[test]
    fn the_nearest_name_is_given_only_when_it_is_one() {
        assert_eq!(
            nearest("run_chek", ["run_check", "guide"]),
            Some("run_check")
        );
        assert_eq!(
            nearest("placesymbol", ["PlaceSymbol", "MoveSymbol"]),
            Some("PlaceSymbol")
        );
        assert_eq!(nearest("xrc", ["erc", "drc"]), None);
        assert_eq!(nearest("zebra", ["erc", "drc"]), None);
    }

    #[test]
    fn the_most_alike_names_come_first() {
        let ids = [
            "LM358_SOIC-8",
            "AO3400A_SOT-23",
            "AO3401A_SOT-23",
            "R_0603",
            "USB_C_16P",
        ];
        assert_eq!(alike("LM358", ids, 5), ["LM358_SOIC-8"]);
        let fets = alike("AO3400_SOT23", ids, 5);
        assert_eq!(fets[..2], ["AO3400A_SOT-23", "AO3401A_SOT-23"]);
        assert_eq!(alike("R_0603_10k", ids, 5), ["R_0603"]);
        assert_eq!(alike("AO3400_SOT23", ids, 1).len(), 1);
        assert!(alike("zebra", ids, 5).is_empty());
        assert!(alike("", ids, 5).is_empty());
    }
}
