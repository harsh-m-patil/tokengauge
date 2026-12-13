use super::*;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Window {
    pub label: String,
    pub used_percent: f64,
    pub resets_at: Option<DateTime<Local>>,
    pub window_duration_mins: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub checked_at: DateTime<Local>,
    pub windows: Vec<Window>,
    pub unavailable: Option<Unavailable>,
    pub reset_credits: Option<Credits>,
    #[serde(skip)]
    pub plan: String,
}
#[derive(Deserialize)]
pub struct Unavailable {
    pub message: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Credits {
    pub available_count: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProviderCache {
    driver: String,
    usage_limits: Option<Snapshot>,
}

impl Data {
    pub(super) fn load_limits(&mut self, root: &Path) {
        for entry in fs::read_dir(root).into_iter().flatten().flatten() {
            let path = entry.path();
            if !path.extension().is_some_and(|x| x == "json") {
                continue;
            }
            let Ok(file) = fs::File::open(path) else {
                continue;
            };
            let Ok(ProviderCache {
                driver,
                usage_limits: Some(snapshot),
            }) = serde_json::from_reader(BufReader::new(file))
            else {
                continue;
            };
            let key = if driver == "claudeAgent" {
                "claude".to_owned()
            } else {
                driver
            };
            if self
                .quotas
                .get(&key)
                .is_none_or(|prev| prev.checked_at < snapshot.checked_at)
            {
                self.quotas.insert(key, snapshot);
            }
        }
        let Some((at, v)) = &self.limits else { return };
        let plan = v["plan_type"].as_str().unwrap_or_default().to_owned();
        if let Some(cached) = self.quotas.get_mut("codex") {
            cached.plan = plan.clone();
            if cached.checked_at >= *at && !cached.windows.is_empty() {
                return;
            }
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
            let reset_credits = self.quotas.remove("codex").and_then(|q| q.reset_credits);
            self.quotas.insert(
                "codex".into(),
                Snapshot {
                    checked_at: *at,
                    windows,
                    plan,
                    reset_credits,
                    unavailable: None,
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cursor_windows_are_distinct_and_allow_missing_resets() {
        let cache: ProviderCache = serde_json::from_value(serde_json::json!({
            "driver":"cursor","usageLimits":{"checkedAt":"2026-01-01T00:00:00Z","windows":[
                {"label":"Other Models","usedPercent":100,"resetsAt":"2026-02-01T00:00:00Z"},
                {"label":"Cursor Models","usedPercent":42},
                {"label":"Overall","usedPercent":71.1}
            ]}
        }))
        .unwrap();
        let windows = cache.usage_limits.unwrap().windows;
        assert_eq!(windows.len(), 3);
        assert!(windows[0].resets_at.is_some());
        assert_eq!(windows[2].used_percent, 71.1);
    }
}
