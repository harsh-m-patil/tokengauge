use super::*;
pub struct Window {
    pub label: String,
    pub used_percent: f64,
    pub resets_at: Option<DateTime<Local>>,
    pub window_duration_mins: Option<u64>,
}

pub struct Snapshot {
    pub checked_at: DateTime<Local>,
    pub windows: Vec<Window>,
    pub plan: String,
}

impl Data {
    pub(super) fn record_codex_limits(&mut self, at: DateTime<Local>, v: &Value) {
        if v["limit_id"].as_str().unwrap_or("codex") != "codex"
            || self.quotas.get("codex").is_some_and(|q| q.checked_at >= at)
        {
            return;
        }
        let windows = [("primary", "Session"), ("secondary", "Weekly")]
            .into_iter()
            .filter_map(|(key, label)| {
                let w = &v[key];
                Some(Window {
                    label: label.into(),
                    used_percent: w["used_percent"].as_f64()?,
                    window_duration_mins: w["window_minutes"].as_u64(),
                    resets_at: w["resets_at"]
                        .as_i64()
                        .and_then(DateTime::from_timestamp_secs)
                        .map(|d| d.with_timezone(&Local)),
                })
            })
            .collect::<Vec<_>>();
        if !windows.is_empty() {
            self.quotas.insert(
                "codex".into(),
                Snapshot {
                    checked_at: at,
                    windows,
                    plan: v["plan_type"].as_str().unwrap_or_default().to_owned(),
                },
            );
        }
    }
}

impl Snapshot {
    pub(super) fn new(windows: Vec<Window>) -> Option<Self> {
        (!windows.is_empty()).then(|| Self {
            checked_at: Local::now(),
            windows,
            plan: String::new(),
        })
    }
}

fn window(label: &str, percent: f64, reset: &Value, minutes: Option<u64>) -> Window {
    Window {
        label: label.into(),
        used_percent: percent.clamp(0., 100.),
        window_duration_mins: minutes,
        resets_at: reset
            .as_str()
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .filter(|t| t.timestamp() > 0)
            .map(|t| t.with_timezone(&Local)),
    }
}

fn antigravity(v: &Value) -> Option<Snapshot> {
    if v["status"] != "SUCCESS" {
        return None;
    }
    let mut windows = Vec::new();
    for group in v["command"]["data"]["groups"].as_array()? {
        let name = group["name"].as_str().unwrap_or("Antigravity");
        for bucket in group["buckets"].as_array().into_iter().flatten() {
            let Some(remaining) = bucket["remaining_fraction"].as_f64() else {
                continue;
            };
            let (kind, minutes) = match bucket["window"].as_str() {
                Some("5h") => ("5-hour", Some(300)),
                Some("weekly") => ("Weekly", Some(10080)),
                _ => (bucket["name"].as_str().unwrap_or("Quota"), None),
            };
            windows.push(window(
                &format!("{name} · {kind}"),
                (1. - remaining) * 100.,
                &bucket["reset_time"],
                minutes,
            ));
        }
    }
    Snapshot::new(windows)
}

fn agy() -> std::io::Result<Option<Snapshot>> {
    use std::{
        io::Seek,
        process::{Command, Stdio},
        time::Duration,
    };
    use wait_timeout::ChildExt;
    let mut output = tempfile::tempfile()?;
    let mut child =
        Command::new(std::env::var_os("TOKENGAUGE_AGY").unwrap_or_else(|| "agy".into()))
            .args(["usage", "--json"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(output.try_clone()?)
            .spawn()?;
    let Some(status) = child.wait_timeout(Duration::from_secs(10))? else {
        let _ = child.kill();
        let _ = child.wait();
        return Ok(None);
    };
    if !status.success() {
        return Ok(None);
    }
    output.rewind()?;
    Ok(antigravity(&serde_json::from_reader(output)?))
}

fn claude(v: &Value) -> Option<Snapshot> {
    let mut windows = Vec::new();
    for (key, label, mins) in [
        ("five_hour", "Session", 300),
        ("seven_day", "Weekly", 10080),
    ] {
        let w = &v[key];
        if let Some(p) = w["utilization"].as_f64() {
            windows.push(window(label, p, &w["resets_at"], Some(mins)));
        }
    }
    for w in v["limits"].as_array().into_iter().flatten() {
        if w["kind"] == "weekly_scoped"
            && let Some(model) = w["scope"]["model"]["display_name"].as_str()
            && let Some(p) = w["percent"].as_f64()
        {
            windows.push(window(
                &format!("Weekly · {model}"),
                p,
                &w["resets_at"],
                Some(10080),
            ));
        }
    }
    for (k, w) in v.as_object()? {
        if let Some(model) = k.strip_prefix("seven_day_")
            && let Some(p) = w["utilization"].as_f64()
        {
            let label = format!("Weekly · {model}");
            if !windows.iter().any(|w| w.label.eq_ignore_ascii_case(&label)) {
                windows.push(window(&label, p, &w["resets_at"], Some(10080)));
            }
        }
    }
    let extra = &v["extra_usage"];
    if extra["is_enabled"] == true
        && let Some(p) = extra["utilization"].as_f64()
    {
        windows.push(window("Extra usage", p, &extra["resets_at"], None));
    }
    Snapshot::new(windows)
}

fn opencode(v: &Value) -> Option<Snapshot> {
    Snapshot::new(
        [
            ("rolling", "Go · Session", Some(300)),
            ("weekly", "Go · Weekly", Some(10080)),
            ("monthly", "Go · Monthly", None),
        ]
        .into_iter()
        .filter_map(|(key, label, mins)| {
            let w = &v["usage"][key];
            Some(window(label, w["percent"].as_f64()?, &w["resetsAt"], mins))
        })
        .collect(),
    )
}

fn fetch(client: &ureq::Agent, provider: &str, token: &str) -> Option<Snapshot> {
    let request = match provider {
        "claude" => client
            .get("https://api.anthropic.com/api/oauth/usage")
            .header("anthropic-beta", "oauth-2025-04-20"),
        "opencode" => client.get("https://opencode.ai/zen/go/v1/usage"),
        _ => return None,
    };
    let mut res = request
        .header("Authorization", format!("Bearer {token}"))
        .call()
        .ok()?;
    if !res.status().is_success() {
        return None;
    }
    let v = res.body_mut().read_json().ok()?;
    if provider == "claude" {
        claude(&v)
    } else {
        opencode(&v)
    }
}

pub(super) fn read(client: &ureq::Agent, home: &Path) -> Data {
    let mut data = Data::default();
    match agy() {
        Ok(Some(q)) => {
            data.quotas.insert("antigravity".into(), q);
        }
        Err(e)
            if e.kind() == std::io::ErrorKind::NotFound
                && std::env::var_os("TOKENGAUGE_AGY").is_none() => {}
        _ => data
            .warnings
            .push("Could not read Antigravity limits. Check agy usage --json.".into()),
    }
    let claude_token = env_value("CLAUDE_CODE_OAUTH_TOKEN").or_else(|| {
        let config = std::env::var_os("CLAUDE_CONFIG_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".claude"));
        Some(
            json(&config.join(".credentials.json")).ok()?["claudeAiOauth"]["accessToken"]
                .as_str()?
                .to_owned(),
        )
    });
    let go_token = env_value("OPENCODE_API_KEY").or_else(|| {
        let root = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share"));
        let auth = if let Some(content) = env_value("OPENCODE_AUTH_CONTENT") {
            serde_json::from_str(&content).ok()?
        } else {
            let db = root
                .join("opencode")
                .join(std::env::var_os("OPENCODE_DB").unwrap_or_else(|| "opencode.db".into()));
            if let Some(key) = databases::go_key(&db) {
                return Some(key);
            }
            json(&root.join("opencode/auth.json")).ok()?
        };
        if auth["opencode-go"]["type"] != "api" {
            return None;
        }
        Some(auth["opencode-go"]["key"].as_str()?.to_owned())
    });
    for (name, token) in [("claude", claude_token), ("opencode", go_token)] {
        if let Some(token) = token {
            if let Some(q) = fetch(client, name, &token) {
                data.quotas.insert(name.into(), q);
            } else {
                data.warnings.push(format!(
                    "Could not read {} limits.",
                    crate::provider_name(name)
                ));
            }
        }
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn latest_valid_codex_windows_survive_incomplete_events() {
        let mut data = Data::default();
        let now = Local::now();
        let later = now + chrono::Duration::seconds(1);
        let limits = json!({"plan_type":"plus","primary":{"used_percent":32,"resets_at":1000},"secondary":{"used_percent":10}});
        data.record_codex_limits(now, &limits);
        data.record_codex_limits(later, &json!({"primary":{}}));
        data.record_codex_limits(
            later,
            &json!({"limit_id":"other","primary":{"used_percent":99}}),
        );
        data.record_codex_limits(now - chrono::Duration::seconds(1), &limits);
        let q = &data.quotas["codex"];
        assert_eq!(q.checked_at, now);
        assert_eq!(q.plan, "plus");
        assert_eq!(q.windows.len(), 2);
        assert_eq!(q.windows[0].resets_at.unwrap().timestamp(), 1000);
        assert!(q.windows[1].resets_at.is_none());
    }

    #[test]
    fn quota_formats_keep_reset_times_and_distinct_allowances() {
        let q=antigravity(&json!({"status":"SUCCESS","command":{"data":{"groups":[{"name":"Gemini","buckets":[{"window":"weekly","remaining_fraction":0.25,"reset_time":"1970-01-01T00:00:00Z"}]}]}}})).unwrap();
        assert_eq!(q.windows[0].label, "Gemini · Weekly");
        assert_eq!(q.windows[0].used_percent, 75.);
        assert!(q.windows[0].resets_at.is_none());
        let q=claude(&json!({"five_hour":{"utilization":5},"seven_day":{"utilization":99},"limits":[{"kind":"weekly_scoped","scope":{"model":{"display_name":"Opus"}},"percent":50}]})).unwrap();
        assert_eq!(q.windows.len(), 3);
        assert_eq!(q.windows[2].label, "Weekly · Opus");
        let q=opencode(&json!({"usage":{"rolling":{"percent":40,"resetsAt":"2026-11-29T00:00:00Z"},"monthly":{"percent":0}}})).unwrap();
        assert_eq!(q.windows.len(), 2);
        assert!(q.windows[0].resets_at.is_some());
        assert_eq!(q.windows[1].used_percent, 0.);
    }
}
