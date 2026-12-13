mod databases;
mod limits;
use chrono::{DateTime, Local};
use serde_json::Value;
use std::{collections::HashSet, fs, path::Path};

#[derive(Clone, Default, Debug)]
pub struct Totals {
    pub input: u64,
    pub read: u64,
    pub write: u64,
    pub output: u64,
    pub reasoning: u64,
    pub requests: u64,
    pub cost: f64,
    pub savings: f64,
    pub categories: [f64; 5],
    pub speeds: [f64; 3],
    pub unpriced: u64,
}

impl Totals {
    pub fn tokens(&self) -> u64 {
        self.input + self.read + self.write + self.output
    }

    pub fn add(&mut self, other: &Self) {
        self.input += other.input;
        self.read += other.read;
        self.write += other.write;
        self.output += other.output;
        self.reasoning += other.reasoning;
        self.requests += other.requests;
        self.cost += other.cost;
        self.savings += other.savings;
        for (a, b) in self.categories.iter_mut().zip(other.categories) {
            *a += b;
        }
        for (a, b) in self.speeds.iter_mut().zip(other.speeds) {
            *a += b;
        }
        self.unpriced += other.unpriced;
    }
}

pub struct Record {
    pub at: DateTime<Local>,
    pub provider: String,
    pub model: String,
    pub session: String,
    pub usage: Totals,
}

fn json(path: &Path) -> Result<Value, String> {
    let data = fs::read(path).map_err(|e| e.to_string())?;
    serde_json::from_slice(&data).map_err(|e| e.to_string())
}

fn number(v: &Value) -> u64 {
    v.as_u64().unwrap_or_default()
}

impl Totals {
    pub fn types(&self) -> [f64; 5] {
        [
            self.input as f64,
            self.read as f64,
            self.write as f64,
            self.output as f64,
            0.,
        ]
    }
    fn price(&mut self, rate: &Value, reported: Option<f64>, speed: usize, one_hour: u64) {
        let input = self.input + self.read + self.write;
        let threshold = rate
            .as_object()
            .into_iter()
            .flat_map(|r| r.keys())
            .filter_map(|k| {
                k.strip_prefix("input_cost_per_token_above_")?
                    .strip_suffix("k_tokens")?
                    .parse::<u64>()
                    .ok()
            })
            .filter(|n| input > n.saturating_mul(1000).saturating_mul(self.requests.max(1)))
            .max();
        let tier = threshold
            .map(|n| format!("_above_{n}k_tokens"))
            .unwrap_or_default();
        let suffix = ["", "_priority", "_ultrafast"][speed];
        let lookup = |key: &str| {
            rate[format!("{key}{tier}{suffix}")]
                .as_f64()
                .or_else(|| {
                    (!suffix.is_empty())
                        .then(|| rate[format!("{key}{suffix}")].as_f64())
                        .flatten()
                })
                .or_else(|| rate[format!("{key}{tier}")].as_f64())
                .or_else(|| rate[key].as_f64())
        };
        if let (Some(i), Some(o)) = (
            lookup("input_cost_per_token"),
            lookup("output_cost_per_token"),
        ) {
            let read = lookup("cache_read_input_token_cost").unwrap_or(i);
            let write = lookup("cache_creation_input_token_cost").unwrap_or(i);
            let hour = lookup("cache_creation_input_token_cost_above_1hr").unwrap_or(write);
            self.savings = self.read as f64 * (i - read);
            self.categories = [
                self.input as f64 * i,
                self.read as f64 * read,
                self.write as f64 * write + one_hour.min(self.write) as f64 * (hour - write),
                self.output as f64 * o,
                0.,
            ];
        } else if reported.is_none() {
            self.unpriced = self.requests.max(1);
        }
        let list: f64 = self.categories.iter().sum();
        self.cost = reported.unwrap_or(list);
        if list > 0. {
            for v in &mut self.categories {
                *v *= self.cost / list;
            }
        } else {
            self.categories[4] = self.cost;
        }
        self.speeds[speed] = self.cost;
    }
}

#[derive(Default)]
pub struct Data {
    pub quotas: std::collections::BTreeMap<String, limits::Snapshot>,
    pub records: Vec<Record>,
    pub limits: Option<(DateTime<Local>, Value)>,
    pub warnings: Vec<String>,
}

#[derive(Default)]
struct Reader {
    data: Data,
    seen: HashSet<String>,
    rates: Value,
    aliases: std::collections::HashMap<String, String>,
}

fn strip_effort(model: &str) -> &str {
    match model.rsplit_once('-') {
        Some((base, "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max")) => base,
        _ => model,
    }
}

fn cursor_rate_model(model: &str) -> String {
    let name = model.strip_prefix("cursor-").unwrap_or(model);
    let name = strip_effort(name.strip_suffix("-fast").unwrap_or(name));
    let name = name.strip_suffix("-thinking").unwrap_or(name);
    if name.starts_with("grok-") {
        format!("xai/{name}")
    } else {
        name.to_string()
    }
}

impl Reader {
    fn cached(&mut self, cache: &Value, cursor: bool) {
        let (files, models, sessions) = if cursor {
            (&cache["accounts"], &cache["strings"], &cache["strings"])
        } else {
            (&cache["files"], &cache["models"], &cache["sessions"])
        };
        for file in files.as_object().into_iter().flat_map(|m| m.values()) {
            let provider = if cursor {
                "cursor"
            } else {
                file["p"].as_str().unwrap_or("unknown")
            };
            let rows = if cursor { ["records", ""] } else { ["r", "t"] };
            for r in rows.iter().filter_map(|k| file[*k].as_array()).flatten() {
                let Some(at) = r[0].as_i64().and_then(DateTime::from_timestamp_millis) else {
                    continue;
                };
                let Some(model) = r[1].as_u64().and_then(|n| models[n as usize].as_str()) else {
                    continue;
                };
                let Some(session) = r[2].as_u64().and_then(|n| sessions[n as usize].as_str())
                else {
                    continue;
                };
                // Cursor's compact tuple skips reasoning, so reported cost occupies slot 7.
                let (reported, speed) = if cursor {
                    (7, 0)
                } else {
                    (9, number(&r[10]).min(2) as usize)
                };
                if let Some(k) = r[8].as_str()
                    && !self.seen.insert(k.to_string())
                {
                    continue;
                }
                let cursor_model = cursor.then(|| cursor_rate_model(model));
                let rate_model = cursor_model
                    .as_deref()
                    .or_else(|| r[11].as_u64().and_then(|n| models[n as usize].as_str()))
                    .unwrap_or(model);
                let mut usage = Totals {
                    input: number(&r[3]),
                    read: number(&r[4]),
                    write: number(&r[5]),
                    output: number(&r[6]),
                    reasoning: if cursor { 0 } else { number(&r[7]) },
                    requests: number(&r[14]).max(1),
                    ..Default::default()
                };
                let rate = self.rate(rate_model);
                usage.price(
                    if rate.is_null() {
                        self.rate(model)
                    } else {
                        rate
                    },
                    r[reported].as_f64(),
                    speed,
                    number(&r[13]),
                );
                self.data.records.push(Record {
                    at: at.with_timezone(&Local),
                    provider: provider.into(),
                    model: model.into(),
                    session: session.into(),
                    usage,
                });
            }
        }
    }

    fn index_rates(&mut self) {
        // Prefer first-party prices. A bare alias is safe only if equally ranked suppliers agree.
        let Some(table) = self.rates.as_object() else {
            return;
        };
        let mut names = std::collections::HashMap::new();
        for (key, rate) in table {
            if !rate["input_cost_per_token"].is_number()
                || !rate["output_cost_per_token"].is_number()
            {
                continue;
            }
            let Some((_, name)) = key.rsplit_once('/') else {
                continue;
            };
            if table.contains_key(name) {
                continue;
            }
            let direct = matches!(
                key.split('/').next(),
                Some("anthropic" | "deepseek" | "gemini" | "meta" | "mistral" | "openai" | "xai")
            );
            let (preferred, alias) = names.entry(name).or_insert((direct, Some(key)));
            if direct && !*preferred {
                *preferred = true;
                *alias = Some(key);
            } else if direct == *preferred
                && let Some(other) = alias
                && *other != key
            {
                let old = &table[other.as_str()];
                if [rate, old].iter().any(|r| {
                    r.as_object().is_some_and(|fields| {
                        fields
                            .keys()
                            .any(|k| k.contains("cost") && k.contains("token") && rate[k] != old[k])
                    })
                }) {
                    *alias = None;
                }
            }
        }
        self.aliases = names
            .into_iter()
            .filter_map(|(name, (_, key))| Some((name.to_owned(), key?.clone())))
            .collect();
    }

    fn rate(&self, model: &str) -> &Value {
        let model = model.split('[').next().unwrap_or(model);
        let bare = model.rsplit('/').next().unwrap_or(model);
        self.rates
            .get(model)
            .or_else(|| self.rates.get(bare))
            .or_else(|| self.rates.get(self.aliases.get(bare)?))
            .unwrap_or(&Value::Null)
    }
}

pub fn load() -> Data {
    let home = std::env::home_dir().unwrap_or_default();
    let dir = std::env::var_os("T3_USERDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| home.join(".t3/userdata"));
    let codex = std::env::var_os("CODEX_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| home.join(".codex"));
    let mut reader = Reader::default();
    let rates_path = std::env::var_os("TOKENGAUGE_RATES")
        .map(PathBuf::from)
        .unwrap_or_else(|| dir.join("usage-model-rates.json"));
    if rates_path.exists() {
        match json(&rates_path) {
            Ok(mut rates) if rates.is_object() => {
                reader.rates = if rates["document"].is_object() {
                    rates["document"].take()
                } else {
                    rates
                };
            }
            _ => reader
                .data
                .warnings
                .push("Could not read the model price table.".into()),
        }
    }
    reader.index_rates();
    let mut cache = Value::Null;
    for version in [18, 17] {
        let path = dir.join(format!("usage-scan-cache-v{version}.json"));
        if !path.exists() {
            continue;
        }
        match json(&path) {
            Ok(v) if v["version"] == version && v["files"].is_object() => {
                cache = v;
                break;
            }
            _ => reader
                .data
                .warnings
                .push(format!("Could not read usage cache v{version}.")),
        }
    }
    reader.cached(&cache, false);
    let cursor = dir.join("usage-cursor-account-cache-v2.json");
    if cursor.exists() {
        match json(&cursor) {
            Ok(v) if v["version"] == 2 => reader.cached(&v, true),
            _ => reader
                .data
                .warnings
                .push("Could not read Cursor usage.".into()),
        }
    }
    reader.databases(&home, &dir);
    reader.transcripts(&codex.join("sessions"), &cache, false);
    reader.transcripts(&home.join(".claude/projects"), &cache, true);
    if let Some(parent) = dir.parent() {
        reader.data.load_limits(&parent.join("caches"));
    }
    reader.data
}

use std::{
    io::{BufRead, BufReader},
    path::PathBuf,
};

fn gather(root: &Path, files: &mut Vec<(std::time::SystemTime, PathBuf, u64)>) {
    let Ok(dir) = root.read_dir() else { return };
    for item in dir.flatten() {
        let Ok(meta) = item.metadata() else { continue };
        if meta.is_dir() {
            gather(&item.path(), files);
        } else if meta.is_file() && item.path().extension().is_some_and(|e| e == "jsonl") {
            files.push((
                meta.modified().unwrap_or(std::time::UNIX_EPOCH),
                item.path(),
                meta.len(),
            ));
        }
    }
}

impl Reader {
    fn transcripts(&mut self, root: &Path, cache: &Value, claude: bool) {
        let mut files = Vec::new();
        gather(root, &mut files);
        files.sort_unstable_by_key(|a| std::cmp::Reverse(a.0));
        for (modified, path, len) in files {
            let entry = &cache["files"][path.to_string_lossy().as_ref()];
            let complete = entry["s"].as_u64() == Some(len);
            if complete && (claude || self.data.limits.is_some()) {
                continue;
            }
            if DateTime::<Local>::from(modified) < Local::now() - chrono::Duration::days(91) {
                continue;
            }
            let Ok(file) = fs::File::open(&path) else {
                self.data
                    .warnings
                    .push("A session file was unreadable.".into());
                continue;
            };
            let mut session = path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let mut model = String::from("Unknown");
            let mut ledger = false;
            let mut previous = Value::Null;
            let mut offset = 0;
            let mut line = String::new();
            let mut lines = BufReader::new(file);
            loop {
                line.clear();
                let Ok(n) = lines.read_line(&mut line) else {
                    break;
                };
                if n == 0 {
                    break;
                }
                // A partial final line may have been completed since T3 last scanned.
                offset += n as u64;
                let cached = offset <= number(&entry["s"]);
                if ![
                    "\"token_count\"",
                    "\"token_usage_record\"",
                    "\"session_meta\"",
                    "\"turn_context\"",
                    "\"usage\"",
                ]
                .iter()
                .any(|key| line.contains(key))
                {
                    continue;
                }
                let Ok(v) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                let p = &v["payload"];
                let kind = v["type"].as_str().unwrap_or_default();
                if kind == "session_meta" {
                    if let Some(id) = p["id"].as_str() {
                        session = id.into();
                    }
                    continue;
                }
                if kind == "turn_context" {
                    if let Some(m) = p["model"].as_str() {
                        model = m.into();
                    }
                    continue;
                }
                let Some(at) = v["timestamp"]
                    .as_str()
                    .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                    .map(|t| t.with_timezone(&Local))
                else {
                    continue;
                };
                let u = if claude {
                    if kind != "assistant" {
                        continue;
                    }
                    let msg = &v["message"];
                    if let Some(m) = msg["model"].as_str() {
                        model = m.into();
                    }
                    if let Some(id) = v["sessionId"].as_str() {
                        session = id.into();
                    }
                    if cached || model == "<synthetic>" {
                        continue;
                    }
                    if let Some(id) = msg["id"].as_str()
                        && !self.seen.insert(format!("claude:{id}"))
                    {
                        continue;
                    }
                    &msg["usage"]
                } else if kind == "token_usage_record" {
                    ledger = true;
                    if cached {
                        continue;
                    }
                    if let Some(m) = p["model"].as_str() {
                        model = m.into();
                    }
                    if let Some(id) = p["response_id"].as_str() {
                        let key = serde_json::json!([
                            "codex",
                            p["session_id"].as_str().unwrap_or(&session),
                            id
                        ])
                        .to_string();
                        if !self.seen.insert(key) {
                            continue;
                        }
                    }
                    &p["usage"]
                } else if kind == "event_msg" && p["type"] == "token_count" {
                    let limits = &p["rate_limits"];
                    if limits["primary"].is_object()
                        && limits["limit_id"].as_str().unwrap_or("codex") == "codex"
                        && self.data.limits.as_ref().is_none_or(|(t, _)| *t < at)
                    {
                        self.data.limits = Some((at, limits.clone()));
                    }
                    let total = &p["info"]["total_token_usage"];
                    if ledger || (!total.is_null() && total == &previous) {
                        continue;
                    }
                    previous = total.clone();
                    if cached {
                        continue;
                    }
                    &p["info"]["last_token_usage"]
                } else {
                    continue;
                };
                let usage = transcript_usage(u, claude);
                if usage.tokens() == 0 {
                    continue;
                }
                let mut usage = usage;
                usage.price(
                    self.rate(&model),
                    None,
                    0,
                    number(&u["cache_creation"]["ephemeral_1h_input_tokens"]),
                );
                self.data.records.push(Record {
                    at,
                    provider: if claude { "claude" } else { "codex" }.into(),
                    model: model.clone(),
                    session: session.clone(),
                    usage,
                });
            }
        }
    }
}

fn transcript_usage(u: &Value, claude: bool) -> Totals {
    let input = number(&u["input_tokens"]);
    let (input, read, write) = if claude {
        (
            input,
            number(&u["cache_read_input_tokens"]),
            number(&u["cache_creation_input_tokens"]),
        )
    } else {
        let read = number(&u["cached_input_tokens"]).min(input);
        let write = number(&u["cache_write_input_tokens"]).min(input - read);
        (input - read - write, read, write)
    };
    Totals {
        input,
        read,
        write,
        output: number(&u["output_tokens"]),
        reasoning: number(&u["reasoning_output_tokens"]),
        requests: 1,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn cursor_variant_preserves_reported_cost_and_splits_categories() {
        let mut reader = Reader {
            rates: json!({
                "vendor/model":{"input_cost_per_token":2.0,"output_cost_per_token":3.0,"cache_read_input_token_cost":1.0},
                "vendor/ambiguous":{"input_cost_per_token":1.0,"output_cost_per_token":1.0},
                "other/ambiguous":{"input_cost_per_token":2.0,"output_cost_per_token":1.0}
            }),
            ..Default::default()
        };
        reader.index_rates();
        assert!(reader.rate("ambiguous").is_null());
        reader.cached(&json!({"strings":["cursor-model-high-fast","session"],"accounts":{"local":{"records":[[1000,0,1,1,1,0,1,3.0,"call"]]}}}),true);
        let usage = &reader.data.records[0].usage;
        assert_eq!(usage.cost, 3.);
        assert_eq!(usage.categories, [1., 0.5, 0., 1.5, 0.]);
        assert_eq!(usage.savings, 1.);
    }

    #[test]
    fn provider_token_semantics() {
        let codex = transcript_usage(
            &json!({"input_tokens":100,"cached_input_tokens":70,"cache_write_input_tokens":10,"output_tokens":20,"reasoning_output_tokens":5}),
            false,
        );
        let claude = transcript_usage(
            &json!({"input_tokens":20,"cache_read_input_tokens":70,"cache_creation_input_tokens":10,"output_tokens":20}),
            true,
        );
        assert_eq!(codex.tokens(), 120);
        assert_eq!(codex.types(), claude.types());
        assert_eq!(codex.reasoning, 5);
    }

    #[test]
    fn priority_prices_and_reported_costs_reconcile() {
        let mut t = Totals {
            input: 5,
            read: 15,
            output: 4,
            ..Default::default()
        };
        let rate = json!({"input_cost_per_token_priority":2.0,"cache_read_input_token_cost_priority":1.0,"output_cost_per_token_priority":5.0});
        t.price(&rate, Some(9.), 1, 0);
        assert_eq!(t.savings, 15.);
        assert_eq!(t.categories, [2., 3., 0., 4., 0.]);
        assert_eq!(t.speeds, [0., 9., 0.]);
        let mut unpriced = Totals::default();
        unpriced.price(&Value::Null, None, 0, 0);
        assert_eq!(unpriced.unpriced, 1);
    }

    #[test]
    fn long_context_tiers_apply_per_call() {
        let rate = json!({"input_cost_per_token":1.0,"output_cost_per_token":2.0,
            "input_cost_per_token_above_1k_tokens":2.0,"output_cost_per_token_above_1k_tokens":4.0});
        let mut t = Totals {
            input: 1500,
            requests: 2,
            ..Default::default()
        };
        t.price(&rate, None, 0, 0);
        assert_eq!(t.cost, 1500.);
        t.requests = 1;
        t.price(&rate, None, 0, 0);
        assert_eq!(t.cost, 3000.);
    }

    #[test]
    fn cached_tail_and_cursor_have_distinct_cost_layouts() {
        let mut r = Reader::default();
        let row = json!([1000, 0, 0, 1, 2, 3, 4, 2, "id", 1.25, 0]);
        r.cached(&json!({"models":["model"],"sessions":["s"],"files":{"a":{"p":"pi","r":[row],"t":[row]}}}),false);
        r.cached(&json!({"strings":["model","s"],"accounts":{"a":{"records":[[2000,0,1,1,2,3,4,0.35,"cursor-id"]]}}}),true);
        assert_eq!(r.data.records.len(), 2);
        assert_eq!(r.data.records[0].usage.cost, 1.25);
        assert_eq!(r.data.records[1].usage.cost, 0.35);
        assert_eq!(r.data.records[1].usage.reasoning, 0);
    }

    #[test]
    fn only_new_ledger_rows_extend_cached_sessions() {
        let dir = std::env::temp_dir().join(format!("tokengauge-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("test.jsonl");
        let stamp = Local::now().to_rfc3339();
        let row = |id: &str| {
            format!(
                "{}\n",
                json!({"timestamp":stamp,"type":"token_usage_record","payload":{"session_id":"s","response_id":id,"model":"m","usage":{"input_tokens":15}}})
            )
        };
        let first = row("old");
        let snapshot = json!({"timestamp":stamp,"type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":15}},"rate_limits":{"primary":{"used_percent":32}}}});
        fs::write(
            &file,
            format!("{first}{}{}{snapshot}\n{{", row("new"), row("new")),
        )
        .unwrap();
        let mut reader = Reader::default();
        reader.transcripts(
            &dir,
            &json!({"files":{(file.to_string_lossy()):{"s":first.len()}}}),
            false,
        );
        fs::remove_file(file).unwrap();
        fs::remove_dir(dir).unwrap();
        assert_eq!(reader.data.records.len(), 1);
        assert_eq!(reader.data.records[0].usage.tokens(), 15);
        assert_eq!(reader.data.limits.unwrap().1["primary"]["used_percent"], 32);
    }
}
