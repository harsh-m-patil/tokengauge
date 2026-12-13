use super::*;
use std::time::Duration;

const RAW: &str =
    "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json";
const API: &str = "https://api.github.com/repos/BerriAI/litellm/contents/model_prices_and_context_window.json?ref=main";

fn valid(table: &Value) -> bool {
    table.as_object().is_some_and(|models| {
        models.values().any(|m| {
            m["input_cost_per_token"].is_number() && m["output_cost_per_token"].is_number()
        })
    })
}

fn download(client: &ureq::Agent) -> Option<Value> {
    [RAW, API].into_iter().find_map(|url| {
        let mut res = client
            .get(url)
            .header("Accept", "application/vnd.github.raw+json")
            .header("User-Agent", "TokenGauge")
            .call()
            .ok()?;
        if !res.status().is_success() {
            return None;
        }
        res.body_mut()
            .with_config()
            .limit(32 * 1024 * 1024)
            .read_json()
            .ok()
            .filter(valid)
    })
}

fn save(path: &Path, rates: &Value) -> std::io::Result<()> {
    let dir = path.parent().unwrap();
    fs::create_dir_all(dir)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    let mut out = std::io::BufWriter::new(&mut file);
    serde_json::to_writer(&mut out, rates)?;
    std::io::Write::flush(&mut out)?;
    drop(out);
    file.persist(path)?;
    Ok(())
}

pub(super) fn load(home: &Path, client: Option<&ureq::Agent>, warnings: &mut Vec<String>) -> Value {
    let manual = crate::config_dir().join("rates.json");
    if let Some(path) = std::env::var_os("TOKENGAUGE_RATES")
        .map(PathBuf::from)
        .or_else(|| manual.exists().then_some(manual))
    {
        return json(&path).ok().filter(valid).unwrap_or_else(|| {
            warnings.push("Could not read the configured model price table.".into());
            Value::Null
        });
    }
    let path = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".cache"))
        .join("tokengauge/rates.json");
    cached(&path, client.map(|c| move || download(c)), warnings)
}

fn cached(
    path: &Path,
    fetch: Option<impl FnOnce() -> Option<Value>>,
    warnings: &mut Vec<String>,
) -> Value {
    let old = json(path).ok().filter(valid);
    let fresh = fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age < Duration::from_secs(86400));
    if let Some(fetch) = fetch
        && (!fresh || old.is_none())
    {
        if let Some(table) = fetch() {
            if save(path, &table).is_err() {
                warnings.push("Could not cache model prices.".into());
            }
            return table;
        }
        warnings.push(
            if old.is_some() {
                "Price update failed. Using saved prices."
            } else {
                "Could not download LiteLLM prices."
            }
            .into(),
        );
    }
    old.unwrap_or_default()
}

#[test]
fn cache_refreshes_only_when_stale_and_survives_failure() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rates.json");
    let rates = serde_json::json!({"m":{"input_cost_per_token":1,"output_cost_per_token":2}});
    let mut warnings = vec![];
    assert_eq!(
        cached(&path, Some(|| Some(rates.clone())), &mut warnings),
        rates
    );
    assert_eq!(cached(&path, Some(|| panic!()), &mut warnings), rates);
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH)
        .unwrap();
    assert_eq!(cached(&path, Some(|| None), &mut warnings), rates);
    assert_eq!(warnings.len(), 1);
    assert_eq!(json(&path).unwrap(), rates);
}
