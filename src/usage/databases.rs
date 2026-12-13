use super::*;
use prost::Message;
use rusqlite::{Connection, OpenFlags};

fn open(path: &Path) -> rusqlite::Result<Connection> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(std::time::Duration::from_millis(150))?;
    Ok(db)
}

pub(super) fn go_key(path: &Path) -> Option<String> {
    let db = open(path).ok()?;
    for id in ["opencode-go", "opencode"] {
        let Ok(raw) = db.query_row(
            "SELECT value FROM credential WHERE integration_id=? AND active IS NOT 0
             ORDER BY active DESC, time_created DESC, id DESC LIMIT 1",
            [id],
            |row| row.get::<_, String>(0),
        ) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        let server = &value["metadata"]["server"];
        if value["type"] == "key"
            && (server.is_null()
                || server
                    .as_str()
                    .is_some_and(|s| s.trim_end_matches('/') == "https://opencode.ai/console"))
            && let Some(key) = value["key"].as_str().filter(|key| !key.trim().is_empty())
        {
            return Some(key.trim().into());
        }
    }
    None
}

impl Reader {
    pub(super) fn databases(&mut self, home: &Path) {
        let data = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share"));
        let root = data.join("opencode");
        let files = if let Some(name) = std::env::var_os("OPENCODE_DB") {
            vec![root.join(name)]
        } else {
            entries(&root)
                .filter(|p| {
                    p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                        n == "opencode.db" || n.starts_with("opencode-") && n.ends_with(".db")
                    })
                })
                .collect()
        };
        for file in files {
            if file.is_file() && self.opencode(&file).is_err() {
                self.data
                    .warnings
                    .push("Could not read an OpenCode usage database.".into());
            }
        }
        let profiles = [
            home.join(".gemini/antigravity"),
            home.join(".gemini/antigravity-cli"),
            home.join(".gemini/antigravity-acp"),
        ];
        for profile in profiles {
            for file in entries(&profile.join("conversations"))
                .filter(|p| p.extension().is_some_and(|ext| ext == "db"))
            {
                if self.antigravity(&file).is_err() {
                    self.data
                        .warnings
                        .push("Could not read an Antigravity conversation database.".into());
                }
            }
        }
        self.data.warnings.dedup();
    }

    fn opencode(&mut self, path: &Path) -> rusqlite::Result<()> {
        let db = open(path)?;
        for (table, condition) in [
            ("message", "1"),
            ("session_message", "type IN ('assistant','compaction')"),
        ] {
            if !db.table_exists(None, table)? {
                continue;
            }
            let mut stmt=db.prepare(&format!("SELECT id,session_id,time_created,json_extract(data,'$.time.created'),
            coalesce(json_extract(data,'$.model.id'),json_extract(data,'$.model.modelID'),json_extract(data,'$.modelID')),
            json_extract(data,'$.tokens'),json_extract(data,'$.cost')
            FROM {table} WHERE time_created>=? AND {condition} AND json_valid(data)
            AND coalesce(json_extract(data,'$.role'),'assistant')='assistant'"))?;
            let mut rows =
                stmt.query([(Local::now() - chrono::Duration::days(91)).timestamp_millis()])?;
            while let Some(row) = rows.next()? {
                let Some(at) = DateTime::from_timestamp_millis(
                    row.get::<_, Option<i64>>(3)?.unwrap_or(row.get(2)?),
                ) else {
                    continue;
                };
                let Some(model) = row.get::<_, Option<String>>(4)? else {
                    continue;
                };
                let Some(tokens) = row.get::<_, Option<String>>(5)? else {
                    continue;
                };
                let Ok(t) = serde_json::from_str::<Value>(&tokens) else {
                    continue;
                };
                let reasoning = number(&t["reasoning"]);
                let mut usage = Totals {
                    input: number(&t["input"]),
                    read: number(&t["cache"]["read"]),
                    write: number(&t["cache"]["write"]),
                    output: number(&t["output"]) + reasoning,
                    reasoning,
                    requests: 1,
                    ..Default::default()
                };
                if usage.tokens() == 0
                    || !self
                        .seen
                        .insert(format!("opencode:{}", row.get::<_, String>(0)?))
                {
                    continue;
                }
                let reported = row
                    .get::<_, Option<f64>>(6)?
                    .filter(|&v| v > 0. || v == 0. && model.ends_with("-free"));
                usage.price(self.rate(&model), reported, 0, 0);
                self.data.records.push(Record {
                    at: at.with_timezone(&Local),
                    provider: "opencode".into(),
                    session: row.get(1)?,
                    model,
                    usage,
                });
            }
        }
        Ok(())
    }

    fn antigravity(&mut self, path: &Path) -> rusqlite::Result<()> {
        let db = open(path)?;
        let session = path.file_stem().unwrap_or_default().to_string_lossy();
        let mut models = std::collections::HashMap::new();
        for (table, sql) in [
            ("gen_metadata", "SELECT data FROM gen_metadata"),
            (
                "steps",
                "SELECT metadata FROM steps WHERE metadata IS NOT NULL",
            ),
        ] {
            if !db.table_exists(None, table)? {
                continue;
            }
            let mut stmt = db.prepare(sql)?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let Ok(bytes) = row.get_ref(0)?.as_blob() else {
                    continue;
                };
                let (at, model, usage, retries) = if table == "gen_metadata" {
                    let Some(g) = Generation::decode(bytes).ok().and_then(|g| g.metadata) else {
                        continue;
                    };
                    (
                        g.timing.and_then(|t| t.created),
                        g.model,
                        g.usage,
                        g.retries,
                    )
                } else {
                    let Ok(s) = Step::decode(bytes) else { continue };
                    (
                        s.completed.or(s.created),
                        s.model.map(|m| m.name).unwrap_or_default(),
                        s.usage,
                        s.retries,
                    )
                };
                // Generation metadata may only have the model. Its matching step supplies time.
                if !model.is_empty()
                    && let Some(u) = &usage
                {
                    models.insert(u.model_id, model.clone());
                }
                let Some(at) = at.and_then(|t| DateTime::from_timestamp(t.seconds, t.nanos)) else {
                    continue;
                };
                for u in usage
                    .into_iter()
                    .chain(retries.into_iter().filter_map(|r| r.usage))
                {
                    let output = u.output.max(u.reasoning + u.answer);
                    let mut usage = Totals {
                        input: u.input,
                        read: u.read,
                        write: u.write,
                        output,
                        reasoning: u.reasoning.min(output),
                        requests: 1,
                        ..Default::default()
                    };
                    if usage.tokens() == 0 {
                        continue;
                    }
                    // The same call can occur in generation and step metadata.
                    let mut duplicate = false;
                    for (tag, id) in [(11, u.request), (12, u.response), (7, u.call)] {
                        if !id.is_empty() && !self.seen.insert(format!("antigravity:{tag}:{id}")) {
                            duplicate = true;
                        }
                    }
                    if duplicate {
                        continue;
                    }

                    let model = models
                        .get(&u.model_id)
                        .cloned()
                        .unwrap_or_else(|| format!("antigravity-model-{}", u.model_id));
                    let rate_model = match model.as_str() {
                        "gemini-pro-orchestrator-neon" => "gemini-4-neon",
                        "gemini-pro-orchestrator-argon" | "gemini-pro-orchestrator-g1-pro" => {
                            "gemini-4-argon"
                        }
                        "gemini-pro-orchestrator" => "gemini-4-carbon",
                        m => strip_effort(m),
                    };
                    usage.price(self.rate(rate_model), None, 0, 0);
                    self.data.records.push(Record {
                        at: at.with_timezone(&Local),
                        provider: "antigravity".into(),
                        session: session.to_string(),
                        model,
                        usage,
                    });
                }
            }
        }
        Ok(())
    }
}

fn entries(root: &Path) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
}

// Decode only usage metadata. Prost skips unrelated fields and message contents.
#[derive(Message)]
struct Generation {
    #[prost(message, optional, tag = "1")]
    metadata: Option<Metadata>,
}
#[derive(Message)]
struct Metadata {
    #[prost(message, optional, tag = "4")]
    usage: Option<Usage>,
    #[prost(message, optional, tag = "9")]
    timing: Option<Timing>,
    #[prost(message, repeated, tag = "17")]
    retries: Vec<Retry>,
    #[prost(string, tag = "19")]
    model: String,
}
#[derive(Message)]
struct Step {
    #[prost(message, optional, tag = "1")]
    created: Option<Timestamp>,
    #[prost(message, optional, tag = "8")]
    completed: Option<Timestamp>,
    #[prost(message, optional, tag = "9")]
    usage: Option<Usage>,
    #[prost(message, optional, tag = "24")]
    model: Option<Model>,
    #[prost(message, repeated, tag = "28")]
    retries: Vec<Retry>,
}
#[derive(Message)]
struct Model {
    #[prost(string, tag = "12")]
    name: String,
}
#[derive(Message)]
struct Retry {
    #[prost(message, optional, tag = "2")]
    usage: Option<Usage>,
}
#[derive(Message)]
struct Timing {
    #[prost(message, optional, tag = "4")]
    created: Option<Timestamp>,
}
#[derive(Message)]
struct Timestamp {
    #[prost(int64, tag = "1")]
    seconds: i64,
    #[prost(uint32, tag = "2")]
    nanos: u32,
}
#[derive(Clone, Message)]
struct Usage {
    #[prost(uint64, tag = "1")]
    model_id: u64,
    #[prost(uint64, tag = "2")]
    input: u64,
    #[prost(uint64, tag = "3")]
    output: u64,
    #[prost(uint64, tag = "4")]
    write: u64,
    #[prost(uint64, tag = "5")]
    read: u64,
    #[prost(string, tag = "7")]
    call: String,
    #[prost(uint64, tag = "9")]
    reasoning: u64,
    #[prost(uint64, tag = "10")]
    answer: u64,
    #[prost(string, tag = "11")]
    request: String,
    #[prost(string, tag = "12")]
    response: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params;
    use serde_json::json;

    fn fixture(name: &str) -> (PathBuf, Connection) {
        let path = std::env::temp_dir().join(format!(
            "tokengauge-{name}-{}-{}.db",
            std::process::id(),
            Local::now().timestamp_micros()
        ));
        let db = Connection::open(&path).unwrap();
        (path, db)
    }

    #[test]
    fn go_skips_self_hosted_and_inactive_connections() {
        let (path, db) = fixture("go");
        db.execute_batch("CREATE TABLE credential(id,integration_id,active,time_created,value)")
            .unwrap();
        let insert = |active, server: &str| {
            let value = json!({"type":"key","key":"fixture","metadata":{"server":server}});
            db.execute(
                "INSERT INTO credential VALUES(1,'opencode-go',?,1,?)",
                params![active, value.to_string()],
            )
            .unwrap();
        };
        insert(0, "https://opencode.ai/console");
        insert(1, "https://other.example/console");
        assert!(go_key(&path).is_none());
        db.execute("DELETE FROM credential", []).unwrap();
        insert(1, "https://opencode.ai/console/");
        assert_eq!(go_key(&path).as_deref(), Some("fixture"));
        drop(db);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn opencode_merges_both_schemas_by_message_id() {
        let (path, db) = fixture("opencode");
        db.execute_batch(
            "CREATE TABLE message(id,session_id,time_created,data);
          CREATE TABLE session_message(id,session_id,time_created,data,type);",
        )
        .unwrap();
        let now = Local::now().timestamp_millis();
        let old = json!({"role":"assistant","modelID":"a","tokens":{"input":4,"cache":{"read":5},"output":2,"reasoning":1},"cost":0.5});
        db.execute(
            "INSERT INTO message VALUES ('id','s',?,?)",
            params![now, old.to_string()],
        )
        .unwrap();
        db.execute(
            "INSERT INTO session_message SELECT *, 'assistant' FROM message",
            [],
        )
        .unwrap();
        let new = json!({"model":{"id":"other-free"},"tokens":{"input":8},"cost":0});
        db.execute(
            "INSERT INTO session_message VALUES ('new','s2',?,?,'assistant')",
            params![now, new.to_string()],
        )
        .unwrap();
        drop(db);
        let mut reader = Reader::default();
        reader.opencode(&path).unwrap();
        fs::remove_file(path).unwrap();
        assert_eq!(reader.data.records.len(), 2);
        assert_eq!(reader.data.records[0].usage.tokens(), 12);
        assert_eq!(reader.data.records[0].usage.cost, 0.5);
        assert_eq!(reader.data.records[1].usage.unpriced, 0);
    }

    #[test]
    fn antigravity_joins_model_and_step_without_duplicate_charges() {
        let (path, db) = fixture("agy");
        db.execute_batch("CREATE TABLE gen_metadata(data);CREATE TABLE steps(metadata);")
            .unwrap();
        let usage = Usage {
            model_id: 7,
            request: "request".into(),
            input: 10,
            read: 12,
            output: 3,
            reasoning: 2,
            answer: 3,
            ..Default::default()
        };
        let generation = Generation {
            metadata: Some(Metadata {
                model: "gemini-test".into(),
                usage: Some(usage.clone()),
                ..Default::default()
            }),
        };
        let step = Step {
            usage: Some(usage),
            created: Some(Timestamp {
                seconds: Local::now().timestamp(),
                nanos: 0,
            }),
            ..Default::default()
        };
        db.execute(
            "INSERT INTO gen_metadata VALUES (?)",
            [generation.encode_to_vec()],
        )
        .unwrap();
        db.execute(
            "INSERT INTO steps VALUES (?), (?)",
            params![step.encode_to_vec(), step.encode_to_vec()],
        )
        .unwrap();
        drop(db);
        let mut reader = Reader::default();
        reader.antigravity(&path).unwrap();
        fs::remove_file(path).unwrap();
        assert_eq!(reader.data.records.len(), 1);
        assert_eq!(reader.data.records[0].model, "gemini-test");
        assert_eq!(reader.data.records[0].usage.tokens(), 27);
    }
}
