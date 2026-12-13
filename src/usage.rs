mod cursor;
mod databases;
mod limits;
mod rates;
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

impl Reader {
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

fn env_value(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

pub struct Accounts {
    home: PathBuf,
    client: ureq::Agent,
    reader: Reader,
}

impl Data {
    pub fn merge(&mut self, mut source: Data) {
        self.records.append(&mut source.records);
        self.quotas.append(&mut source.quotas);
        self.warnings.append(&mut source.warnings);
    }
}

impl Accounts {
    pub fn load(self) -> Data {
        std::thread::scope(|scope| {
            let limits = scope.spawn(|| limits::read(&self.client, &self.home));
            let mut data = cursor::read(&self.client, &self.home, &self.reader);
            data.merge(limits.join().unwrap());
            data
        })
    }
}

pub fn load() -> Data {
    let (mut data, accounts) = load_local();
    if let Some(accounts) = accounts {
        data.merge(accounts.load());
    }
    data
}

pub fn load_local() -> (Data, Option<Accounts>) {
    let home = std::env::home_dir().unwrap_or_default();
    let codex = std::env::var_os("CODEX_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| home.join(".codex"));
    let mut reader = Reader::default();
    let client = (env_value("TOKENGAUGE_OFFLINE").as_deref() != Some("1")).then(|| {
        ureq::Agent::config_builder()
            .https_only(true)
            .max_redirects(0)
            .timeout_global(Some(std::time::Duration::from_secs(10)))
            .build()
            .new_agent()
    });
    reader.rates = rates::load(&home, client.as_ref(), &mut reader.data.warnings);
    reader.index_rates();
    reader.databases(&home);
    reader.transcripts(&codex.join("sessions"), Source::Codex);
    reader.transcripts(&home.join(".claude/projects"), Source::Claude);
    reader.transcripts(&home.join(".pi/agent/sessions"), Source::Pi);
    let local = std::mem::take(&mut reader.data);
    reader.seen = HashSet::new();
    (
        local,
        client.map(|client| Accounts {
            home,
            client,
            reader,
        }),
    )
}

use std::{
    io::{BufRead, BufReader},
    path::PathBuf,
};

fn gather(root: &Path, files: &mut Vec<(std::time::SystemTime, PathBuf)>) {
    let Ok(dir) = root.read_dir() else { return };
    for item in dir.flatten() {
        let Ok(meta) = item.metadata() else { continue };
        if meta.is_dir() {
            gather(&item.path(), files);
        } else if meta.is_file() && item.path().extension().is_some_and(|e| e == "jsonl") {
            files.push((
                meta.modified().unwrap_or(std::time::UNIX_EPOCH),
                item.path(),
            ));
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Source {
    Codex,
    Claude,
    Pi,
}

impl Reader {
    fn pi_message(&mut self, v: &Value, session: &str) {
        let msg = &v["message"];
        if msg["role"] != "assistant" {
            return;
        }
        let Some(at) = v["timestamp"]
            .as_str()
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        else {
            return;
        };
        let u = &msg["usage"];
        let mut usage = Totals {
            input: number(&u["input"]),
            read: number(&u["cacheRead"]),
            write: number(&u["cacheWrite"]),
            output: number(&u["output"]),
            reasoning: number(&u["reasoning"]),
            requests: 1,
            ..Default::default()
        };
        if usage.tokens() == 0 {
            return;
        }
        if let Some(id) = msg["responseId"].as_str().filter(|id| !id.is_empty())
            && !self.seen.insert(format!("pi:{id}"))
        {
            return;
        }
        let model = msg["model"].as_str().unwrap_or("Unknown");
        usage.price(self.rate(model), u["cost"]["total"].as_f64(), 0, 0);
        self.data.records.push(Record {
            at: at.with_timezone(&Local),
            provider: "pi".into(),
            model: model.into(),
            session: session.into(),
            usage,
        });
    }

    fn transcripts(&mut self, root: &Path, source: Source) {
        let claude = source == Source::Claude;
        let mut files = Vec::new();
        gather(root, &mut files);
        files.sort_unstable_by_key(|a| std::cmp::Reverse(a.0));
        for (modified, path) in files {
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
                if ![
                    "\"token_count\"",
                    "\"token_usage_record\"",
                    "\"session\"",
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
                if source == Source::Pi {
                    if kind == "session" {
                        if let Some(id) = v["id"].as_str() {
                            session = id.into();
                        }
                    } else if kind == "message" {
                        self.pi_message(&v, &session);
                    }
                    continue;
                }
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
                    if model == "<synthetic>" {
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
                    self.data.record_codex_limits(at, &p["rate_limits"]);
                    let total = &p["info"]["total_token_usage"];
                    if ledger || (!total.is_null() && total == &previous) {
                        continue;
                    }
                    previous = total.clone();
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
    fn model_aliases_require_consistent_rates() {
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
        assert_eq!(reader.rate("model")["input_cost_per_token"], 2.);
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
    fn pi_reads_assistant_usage_and_reported_cost() {
        let dir = std::env::temp_dir().join(format!("tokengauge-pi-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let row = json!({"type":"message","timestamp":Local::now(),"message":{"role":"assistant","responseId":"r","model":"m","usage":{"input":1,"cacheRead":2,"cacheWrite":3,"output":4,"cost":{"total":0.25}}}});
        let header = json!({"type":"session","id":"pi-session"});
        fs::write(dir.join("test.jsonl"), format!("{header}\n{row}\n{row}\n")).unwrap();
        let mut reader = Reader::default();
        reader.transcripts(&dir, Source::Pi);
        fs::remove_dir_all(dir).unwrap();
        assert_eq!(reader.data.records.len(), 1);
        let record = &reader.data.records[0];
        assert_eq!(record.session, "pi-session");
        assert_eq!(record.usage.tokens(), 10);
        assert_eq!(record.usage.cost, 0.25);
    }

    #[test]
    fn reads_full_codex_ledger_once_and_keeps_limits() {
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
        reader.transcripts(&dir, Source::Codex);
        fs::remove_file(file).unwrap();
        fs::remove_dir(dir).unwrap();
        assert_eq!(reader.data.records.len(), 2);
        assert_eq!(reader.data.records[0].usage.tokens(), 15);
        assert_eq!(reader.data.quotas["codex"].windows[0].used_percent, 32.);
    }
}

#[test]
#[ignore = "requires a signed-in Cursor CLI and network access"]
fn live_cursor_check() {
    let data = load();
    eprintln!(
        "Quota providers {:?}, Cursor windows {}, Cursor records {}, warnings {:?}",
        data.quotas.keys(),
        data.quotas.get("cursor").map_or(0, |q| q.windows.len()),
        data.records
            .iter()
            .filter(|r| r.provider == "cursor")
            .count(),
        data.warnings
    );
    assert!(data.quotas.contains_key("cursor"));
    assert!(!data.warnings.iter().any(|s| s.contains("Cursor")));
}
