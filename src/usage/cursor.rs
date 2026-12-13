use super::*;
use limits::{Snapshot, Window};
use serde_json::json;
use std::time::{Duration, Instant};

const HOST: &str = "https://api2.cursor.sh";

fn post(client: &ureq::Agent, path: &str, token: &str, body: Value) -> Option<Value> {
    let mut res = client
        .post(format!("{HOST}/{path}"))
        .header("Authorization", format!("Bearer {token}"))
        .header("connect-protocol-version", "1")
        .header("x-cursor-client-type", "cli")
        .send_json(body)
        .ok()?;
    if !res.status().is_success() {
        return None;
    }
    let v: Value = res
        .body_mut()
        .with_config()
        .limit(16 * 1024 * 1024)
        .read_json()
        .ok()?;
    (v.is_object()
        && ["error", "code", "message"]
            .iter()
            .all(|k| v.get(k).is_none()))
    .then_some(v)
}

fn millis(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_str()?.parse().ok())
}

fn quota(v: &Value) -> Option<Snapshot> {
    let end = millis(&v["billingCycleEnd"]).filter(|n| *n > 0);
    let start = millis(&v["billingCycleStart"]).filter(|n| *n > 0);
    let duration = end
        .zip(start)
        .filter(|(e, s)| e > s)
        .map(|(e, s)| ((e - s) as u64 + 30000) / 60000);
    let windows = [
        ("totalPercentUsed", "Overall"),
        ("autoPercentUsed", "Cursor Models"),
        ("apiPercentUsed", "Other Models"),
    ]
    .into_iter()
    .filter_map(|(key, label)| {
        Some(Window {
            label: label.into(),
            used_percent: v["planUsage"][key].as_f64()?.clamp(0., 100.),
            resets_at: end
                .and_then(DateTime::from_timestamp_millis)
                .map(|t| t.with_timezone(&Local)),
            window_duration_mins: duration,
        })
    })
    .collect();
    Snapshot::new(windows)
}

fn rate_name(model: &str) -> String {
    let name = model.strip_prefix("cursor-").unwrap_or(model);
    let name = strip_effort(name.strip_suffix("-fast").unwrap_or(name));
    let name = name.strip_suffix("-thinking").unwrap_or(name);
    if name.starts_with("grok-") {
        format!("xai/{name}")
    } else {
        name.into()
    }
}

impl Reader {
    fn cursor_event(&self, event: &Value, start: i64, end: i64) -> Option<Record> {
        let stamp = millis(&event["timestamp"])?;
        if !(start..=end).contains(&stamp) {
            return None;
        }
        let model = event["model"].as_str()?;
        let u = &event["tokenUsage"];
        if !u.is_object() {
            return None;
        }
        let mut usage = Totals {
            input: number(&u["inputTokens"]),
            read: number(&u["cacheReadTokens"]),
            write: number(&u["cacheWriteTokens"]),
            output: number(&u["outputTokens"]),
            requests: 1,
            ..Default::default()
        };
        let rate = self.rate(&rate_name(model));
        usage.price(
            if rate.is_null() {
                self.rate(model)
            } else {
                rate
            },
            u["totalCents"].as_f64().map(|c| c / 100.),
            0,
            0,
        );
        Some(Record {
            at: DateTime::from_timestamp_millis(stamp)?.with_timezone(&Local),
            provider: "cursor".into(),
            model: model.into(),
            session: event["conversationId"].as_str().unwrap_or_default().into(),
            usage,
        })
    }
}

// Cursor supplies no event IDs. Only remove boundary copies proved by the reported count.
fn pages(size: usize, mut fetch: impl FnMut(usize) -> Option<Value>) -> Option<Vec<Value>> {
    let mut all = Vec::new();
    let mut total = None;
    let mut boundaries = vec![];
    for page in 1..=1000 {
        let mut body = fetch(page)?;
        let count = body
            .get("totalUsageEventsCount")
            .map(|c| c.as_u64().map(|n| n as usize));
        if let Some(n) = count {
            let n = n?;
            if total.is_some_and(|t| t != n) {
                return None;
            }
            total = Some(n);
        }
        let rows = match body["usageEventsDisplay"].take() {
            Value::Array(rows) if rows.len() <= size => rows,
            Value::Null
                if total == Some(all.len()) || body.as_object()?.len() == 1 && all.is_empty() =>
            {
                vec![]
            }
            _ => return None,
        };
        let overlap = (1..=rows.len().min(all.len()))
            .rev()
            .find(|&n| all[all.len() - n..] == rows[..n])
            .unwrap_or(0);
        if overlap > 0 {
            boundaries.push((all.len(), overlap));
        }
        let done = rows.len() < size;
        all.extend(rows);
        if done {
            let mut excess = all.len().checked_sub(total.unwrap_or(all.len()))?;
            for (index, n) in boundaries.into_iter().rev() {
                let remove = n.min(excess);
                all.drain(index..index + remove);
                excess -= remove;
            }
            return (excess == 0).then_some(all);
        }
    }
    None
}

pub(super) fn read(client: &ureq::Agent, home: &Path, reader: &Reader) -> Data {
    let mut data = Data::default();
    let token = if let Some(token) = env_value("CURSOR_AUTH_TOKEN") {
        token
    } else if let Some(key) = env_value("CURSOR_API_KEY") {
        let exchanged = post(client, "auth/exchange_user_api_key", &key, json!({}));
        let Some(token) = exchanged.as_ref().and_then(|v| v["accessToken"].as_str()) else {
            data.warnings
                .push("Cursor rejected the API key or could not be reached.".into());
            return data;
        };
        token.to_owned()
    } else {
        let path = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"))
            .join("cursor/auth.json");
        let Ok(auth) = json(&path) else {
            return data;
        };
        let Some(token) = auth["accessToken"].as_str().filter(|s| !s.is_empty()) else {
            return data;
        };
        token.to_owned()
    };
    let deadline = Instant::now() + Duration::from_secs(60);
    let rpc = |method: &str, body: Value| {
        if Instant::now() >= deadline {
            return None;
        }
        post(
            client,
            &format!("aiserver.v1.DashboardService/{method}"),
            &token,
            body,
        )
    };
    if let Some(snapshot) = rpc("GetCurrentPeriodUsage", json!({}))
        .as_ref()
        .and_then(quota)
    {
        data.quotas.insert("cursor".into(), snapshot);
    } else {
        data.warnings
            .push("Cursor limits unavailable. Check your Cursor sign-in.".into());
    }
    let end = Local::now().timestamp_millis();
    let start = end - 91 * 86400000;
    let scope = |team: Option<(u64, u64)>| {
        pages(1000, |page| {
            let mut body = json!({"page":page,"pageSize":1000,"startDate":start.to_string(),"endDate":end.to_string()});
            if let Some((team, user)) = team {
                body["teamId"] = team.into();
                body["userId"] = user.into();
            }
            rpc("GetFilteredUsageEvents", body)
        })
    };
    let Some(personal) = scope(None) else {
        data.warnings
            .push("Cursor history unavailable. Check your Cursor sign-in or API key.".into());
        return data;
    };
    let mut add = |rows: Vec<Value>| {
        data.records.extend(
            rows.iter()
                .filter_map(|v| reader.cursor_event(v, start, end)),
        )
    };
    add(personal);
    let mut teams = || -> Option<()> {
        let response = rpc("GetTeams", json!({}))?;
        let Some(teams) = response.get("teams") else {
            return Some(());
        };
        let teams = teams.as_array()?;
        if teams.is_empty() {
            return Some(());
        }
        let user = rpc("GetMe", json!({}))?["userId"]
            .as_u64()
            .filter(|id| *id > 0)?;
        let mut seen = HashSet::new();
        for t in teams {
            let id = t["id"].as_u64().filter(|id| *id > 0)?;
            if seen.insert(id) {
                add(scope(Some((id, user)))?);
            }
        }
        Some(())
    };
    if teams().is_none() {
        data.warnings
            .push("Some Cursor team history could not be read.".into());
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn boundary_copies_require_count_evidence() {
        for (count, expected) in [(4, vec![1, 2, 2, 3]), (3, vec![1, 2, 3])] {
            let rows=pages(2,|page|Some(json!({"totalUsageEventsCount":count,"usageEventsDisplay":match page{1=>vec![1,2],2=>vec![2,3],_=>vec![]}}))).unwrap();
            assert_eq!(rows, json!(expected).as_array().unwrap().clone());
        }
        assert!(
            pages(2, |_| Some(
                json!({"totalUsageEventsCount":2,"usageEventsDisplay":[1]})
            ))
            .is_none()
        );
    }
    #[test]
    fn cursor_units_and_windows() {
        let r=Reader::default().cursor_event(&json!({"timestamp":"1234","model":"m","conversationId":"c","tokenUsage":{"inputTokens":1,"cacheReadTokens":2,"cacheWriteTokens":3,"outputTokens":4,"totalCents":12.5}}),0,2000).unwrap();
        assert_eq!(r.usage.tokens(), 10);
        assert_eq!(r.usage.cost, 0.125);
        assert_eq!(
            rate_name("cursor-grok-test-thinking-high-fast"),
            "xai/grok-test"
        );
        let q=quota(&json!({"billingCycleStart":"1000","billingCycleEnd":121000,"planUsage":{"totalPercentUsed":80,"autoPercentUsed":12,"apiPercentUsed":104}})).unwrap();
        assert_eq!(q.windows.len(), 3);
        assert_eq!(q.windows[2].used_percent, 100.);
        assert_eq!(q.windows[0].window_duration_mins, Some(2));
    }
}
