#![forbid(unsafe_code)]
mod report;
mod usage;
use chrono::{DateTime, Local};
use report::Report;
use rune::{AppSpec, Color, Cx, El, Latest, ScrollSpec, TextStyle, col, el, row, text};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, fs, path::PathBuf};
use usage::{Data, Totals};

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
enum Metric {
    Cost,
    Tokens,
    Limits,
}
#[derive(Serialize, Deserialize)]
struct Preferences {
    days: usize,
    metric: Metric,
    hidden: HashSet<String>,
}
struct State {
    data: Data,
    now: DateTime<Local>,
    prefs: Preferences,
    settings: Option<PathBuf>,
    by_time: bool,
    detail: Option<String>,
    hover: Option<usize>,
    latest: Latest<Data>,
    loading: bool,
}
impl State {
    fn new() -> Self {
        let headless = std::env::args_os().any(|arg| arg == "--snap" || arg == "--script");
        let settings = if headless {
            None
        } else {
            std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .or_else(|| std::env::home_dir().map(|home| home.join(".config")))
                .map(|dir| dir.join("tokengauge/preferences.json"))
        };
        let prefs = settings
            .as_ref()
            .and_then(|p| fs::read(p).ok())
            .and_then(|bytes| serde_json::from_slice::<Preferences>(&bytes).ok())
            .filter(|p| matches!(p.days, 1 | 7 | 30 | 90))
            .unwrap_or(Preferences {
                days: 30,
                metric: Metric::Tokens,
                hidden: HashSet::new(),
            });
        Self {
            data: if headless {
                usage::load()
            } else {
                Data::default()
            },
            now: Local::now(),
            prefs,
            settings,
            by_time: false,
            detail: None,
            hover: None,
            latest: Latest::default(),
            loading: false,
        }
    }
    fn save(&self) {
        let Some(path) = &self.settings else { return };
        if let Some(parent) = path.parent()
            && let Ok(data) = serde_json::to_vec(&self.prefs)
            && let Err(e) = fs::create_dir_all(parent).and_then(|_| fs::write(path, data))
        {
            eprintln!("Unable to save TokenGauge preferences: {e}");
        }
    }
    fn refresh(&mut self) {
        if !self.loading {
            self.loading = true;
            self.latest.request((), |_| usage::load());
        }
    }
    fn value(&self, t: &Totals) -> f64 {
        if self.prefs.metric == Metric::Cost {
            t.cost
        } else {
            t.tokens() as f64
        }
    }
    fn format(&self, v: f64) -> String {
        if self.prefs.metric == Metric::Cost {
            usd(v)
        } else {
            compact(v)
        }
    }
}
fn compact(v: f64) -> String {
    for (factor, suffix) in [(1e9, "B"), (1e6, "M"), (1e3, "K")] {
        if v >= factor {
            return format!("{:.2}{suffix}", v / factor);
        }
    }
    format!("{v:.0}")
}
fn usd(v: f64) -> String {
    format!("${v:.2}")
}
fn cost(t: &Totals) -> String {
    if t.requests > 0 && t.requests == t.unpriced {
        "Unpriced".into()
    } else {
        usd(t.cost)
    }
}
fn pct(n: f64, d: f64) -> String {
    if d > 0. {
        format!("{:.1}%", 100. * n / d)
    } else {
        "—".into()
    }
}
const BG: u32 = 0x141416;
const FG: u32 = 0xf4f4f5;
const MUTED: u32 = 0xa1a1aa;
const LINE: u32 = 0x303034;
const PANEL: u32 = 0x212124;
fn provider(p: &str) -> (&str, u32) {
    match p {
        "codex" => ("Codex", 0xe4e4e7),
        "pi" => ("Pi", 0x4d9f8a),
        "claude" => ("Claude Code", 0xd97757),
        "cursor" => ("Cursor", 0x898991),
        "opencode" => ("OpenCode", 0x5b9bbd),
        "antigravity" => ("Antigravity", 0x8c7bd1),
        "grok" => ("Grok", 0xb4b4b8),
        "muse" => ("Muse Code", 0x0866ff),
        _ => (p, MUTED),
    }
}
fn label(s: impl Into<String>, size: f32, weight: f32, c: u32) -> El {
    text(s.into())
        .font(TextStyle::new(size, weight))
        .color(Color::srgb(c))
}
fn small(s: impl Into<String>) -> El {
    label(s, 12., 400., MUTED)
}
fn body(s: impl Into<String>) -> El {
    label(s, 14., 500., FG)
}
fn heading(s: impl Into<String>) -> El {
    label(s, 15., 600., FG)
}
fn space() -> El {
    el().grow(1.)
}
fn line() -> El {
    el().w_full().h(1.).fill(Color::srgb(LINE))
}
fn dot(c: u32) -> El {
    el().size(8., 8.).radius(4.).fill(Color::srgb(c))
}
fn group() -> El {
    row()
        .gap(2.)
        .padding(3.)
        .radius(9.)
        .fill(Color::srgb(PANEL))
}
fn button(name: &str, on: bool) -> El {
    el().key(name.to_owned())
        .h(28.)
        .px(11.)
        .center()
        .radius(6.)
        .fill(if on {
            Color::srgb(0x39393e)
        } else {
            Color::default()
        })
        .hover(Color::srgb(0x414146))
        .child(label(name, 13., 500., if on { FG } else { 0xb5b5be }))
}
fn header(s: &State) -> El {
    let mut head = row()
        .w_full()
        .center_y()
        .gap(12.)
        .child(label("Usage", 22., 650., FG))
        .child(space());
    if s.prefs.metric != Metric::Limits {
        let mut periods = group().key("periods");
        for (days, name) in [
            (1, "Past 24h"),
            (7, "7 days"),
            (30, "30 days"),
            (90, "90 days"),
        ] {
            periods = periods.child(button(name, s.prefs.days == days).on_press(
                move |s: &mut State| {
                    s.prefs.days = days;
                    s.save();
                    s.hover = None;
                    s.detail = None;
                },
            ));
        }
        head = head.child(periods);
    }
    let mut metrics = group().key("metrics");
    for (m, name) in [
        (Metric::Cost, "Cost"),
        (Metric::Tokens, "Tokens"),
        (Metric::Limits, "Limits"),
    ] {
        metrics = metrics.child(button(name, s.prefs.metric == m).on_press(
            move |s: &mut State| {
                s.prefs.metric = m;
                s.save();
                s.hover = None;
            },
        ));
    }
    head.child(metrics).child(
        button(if s.loading { "Loading…" } else { "Refresh" }, false)
            .border(1., Color::srgb(LINE))
            .on_press(State::refresh),
    )
}
fn main() {
    let mut spec = AppSpec::new("TokenGauge", (1030., 840.), State::new, view);
    spec.min_size = Some((800., 510.));
    spec.setup = Some(|s, w| {
        s.latest.set_waker(w);
        if s.settings.is_some() || (s.data.records.is_empty() && s.data.limits.is_none()) {
            s.refresh();
        }
    });
    spec.poll = Some(|s, _, _| {
        let Some(data) = s.latest.take() else {
            return false;
        };
        s.data = data;
        s.now = Local::now();
        s.loading = false;
        true
    });
    rune::run(spec);
}

mod chart;
fn summary(s: &State, r: &Report) -> El {
    let t = &r.total;
    let sessions: usize = r.providers.values().map(|p| p.sessions.len()).sum();
    let mut summary = col().w(268.).gap(15.).child(
        col()
            .gap(3.)
            .child(label(
                if s.prefs.metric == Metric::Cost {
                    cost(t)
                } else {
                    compact(t.tokens() as f64)
                },
                36.,
                650.,
                FG,
            ))
            .child(small(format!(
                "{sessions} sessions{}",
                if s.prefs.metric == Metric::Cost {
                    "  ·  API estimate"
                } else {
                    ""
                }
            ))),
    );
    let mut providers = r.providers.iter().collect::<Vec<_>>();
    providers.sort_by(|a, b| s.value(&b.1.totals).total_cmp(&s.value(&a.1.totals)));
    for (key, g) in providers {
        let (name, c) = provider(key);
        let v = &g.totals;
        let (primary, other) = if s.prefs.metric == Metric::Cost {
            (cost(v), format!("{} tokens", compact(v.tokens() as f64)))
        } else {
            (compact(v.tokens() as f64), cost(v))
        };
        summary = summary.child(
            col()
                .gap(3.)
                .child(
                    row()
                        .w_full()
                        .center_y()
                        .gap(7.)
                        .child(dot(c))
                        .child(body(name))
                        .child(small(format!("{} sessions", g.sessions.len())))
                        .child(space())
                        .child(body(primary)),
                )
                .child(small(format!(
                    "{} of {}  ·  {other}",
                    pct(s.value(v), s.value(t)),
                    if s.prefs.metric == Metric::Cost {
                        "cost"
                    } else {
                        "tokens"
                    }
                ))),
        );
    }
    summary
}

fn totals(t: &Totals) -> El {
    let mut metrics = row().w_full();
    for (k, v) in [
        ("Processed tokens", compact(t.tokens() as f64)),
        ("Cached input", compact(t.read as f64)),
        ("Uncached input", compact(t.input as f64)),
        ("Output", compact(t.output as f64)),
        (
            "Cache savings",
            if t.unpriced == t.requests {
                "—".into()
            } else {
                usd(t.savings)
            },
        ),
    ] {
        metrics = metrics.child(
            col()
                .w(0.)
                .grow(1.)
                .gap(5.)
                .child(small(k))
                .child(label(v, 20., 600., FG)),
        );
    }
    col().gap(13.).child(heading("Totals")).child(metrics)
}

fn share(s: &State, title: &str, labels: &[&str], values: &[f64]) -> El {
    let colors = [0x9e9ea6, 0x595961, 0xb8b8bc, 0xf4f4f5, 0x787881];
    let mut bar = row().w_full().h(10.).radius(5.).clip_rounded(5.);
    let mut entries = row().w_full().gap(20.);
    let sum = values.iter().sum::<f64>();
    for (i, (name, &value)) in labels.iter().zip(values).enumerate() {
        if value <= 0. {
            continue;
        }
        bar = bar.child(
            el().w(0.)
                .grow((value / sum * 100.) as f32)
                .h_full()
                .fill(Color::srgb(colors[i])),
        );
        entries = entries.child(
            row()
                .center_y()
                .gap(6.)
                .child(dot(colors[i]))
                .child(small(*name))
                .child(body(s.format(value)))
                .child(small(pct(value, sum))),
        );
    }
    col()
        .w_full()
        .gap(10.)
        .child(heading(title))
        .child(bar)
        .child(entries)
}

fn cell(value: El, w: f32) -> El {
    row().w(w).center_y().child(space()).child(value)
}
fn breakdown(s: &State, r: &Report) -> El {
    let time = if s.prefs.days == 1 { "Hour" } else { "Day" };
    let mut section = col().w_full().child(
        row()
            .w_full()
            .center_y()
            .child(heading("Breakdown"))
            .child(space())
            .child(
                group()
                    .child(button("Model", !s.by_time).on_press(|s: &mut State| s.by_time = false))
                    .child(button(time, s.by_time).on_press(|s: &mut State| s.by_time = true)),
            ),
    );
    if s.by_time {
        let mut header = row()
            .w_full()
            .px(8.)
            .h(35.)
            .center_y()
            .child(small(time))
            .child(space());
        let w = (440. / r.providers.len() as f32).min(105.);
        for p in r.providers.keys() {
            header = header.child(cell(small(provider(p).0), w));
        }
        section = section
            .child(
                header
                    .child(cell(small("Total"), 100.))
                    .child(cell(small("Tokens"), 100.)),
            )
            .child(line());
        for b in r.buckets.iter().rev() {
            let mut entry = row()
                .w_full()
                .px(8.)
                .h(41.)
                .center_y()
                .child(body(&b.label))
                .child(space());
            for p in r.providers.keys() {
                let value = b.providers.get(p).map(cost).unwrap_or_else(|| usd(0.));
                entry = entry.child(cell(small(value), w));
            }
            section = section
                .child(
                    entry
                        .child(cell(body(cost(&b.total)), 100.))
                        .child(cell(body(compact(b.total.tokens() as f64)), 100.)),
                )
                .child(line());
        }
        return section;
    }
    section = section
        .child(
            row()
                .w_full()
                .h(35.)
                .px(8.)
                .center_y()
                .child(small("#").w(34.))
                .child(small("Model"))
                .child(space())
                .child(cell(small("Cost"), 120.))
                .child(cell(small("Share"), 100.))
                .child(cell(small("Tokens"), 115.)),
        )
        .child(line());
    let mut rows = r.models.iter().collect::<Vec<_>>();
    rows.sort_by(|a, b| s.value(&b.1.totals).total_cmp(&s.value(&a.1.totals)));
    if rows.is_empty() {
        return section.child(
            el().h(56.)
                .center()
                .child(small("No activity in this window.")),
        );
    }
    for (i, (&(p, m), group)) in rows.into_iter().enumerate() {
        let t = &group.totals;
        let entry = row()
            .w_full()
            .h(41.)
            .px(8.)
            .center_y()
            .child(small((i + 1).to_string()).w(34.));
        let id = format!("{p}/{m}");
        let expanded = s.detail.as_ref() == Some(&id);
        let (name, c) = provider(p);
        let entry = entry
            .key(id.clone())
            .hover(Color::srgb(PANEL))
            .on_press(move |s: &mut State| s.detail = (!expanded).then(|| id.clone()))
            .child(
                row()
                    .gap(8.)
                    .center_y()
                    .child(dot(c))
                    .child(body(m))
                    .child(small(name))
                    .child(small(if expanded { "−" } else { "+" })),
            );

        section = section.child(
            entry
                .child(space())
                .child(cell(body(cost(t)), 120.))
                .child(cell(small(pct(s.value(t), s.value(&r.total))), 100.))
                .child(cell(body(compact(t.tokens() as f64)), 115.)),
        );
        if expanded {
            let hit_rate = pct(t.read as f64, (t.input + t.read + t.write) as f64);
            let stats = format!(
                "{} sessions    ·    {} requests    ·    {hit_rate} cache hit rate",
                group.sessions.len(),
                t.requests
            );
            let tokens = format!(
                "Input {}     Cache read {}     Cache write {}     Output {}     Reasoning {}",
                t.input, t.read, t.write, t.output, t.reasoning
            );
            section = section.child(
                col()
                    .key("model-details")
                    .padding(15.)
                    .gap(9.)
                    .fill(Color::srgb(PANEL))
                    .child(body(stats))
                    .child(small(tokens).w_full().wrap()),
            );
        }
        section = section.child(line());
    }
    section
}

fn limits(s: &State) -> El {
    let mut pane = col().gap(20.).w_full().child(heading("Usage limits"));
    let Some((at, limits)) = &s.data.limits else {
        return pane.child(small("No Codex limit snapshots found in local sessions."));
    };
    pane = pane.child(
        row()
            .center_y()
            .gap(8.)
            .child(dot(provider("codex").1))
            .child(heading("Codex"))
            .child(small(limits["plan_type"].as_str().unwrap_or_default()))
            .child(space())
            .child(small(format!(
                "Recorded {}",
                at.format("%b %-d, %Y at %H:%M")
            ))),
    );
    for key in ["primary", "secondary"] {
        let v = &limits[key];
        let Some(used) = v["used_percent"].as_f64() else {
            continue;
        };
        let Some(reset) = v["resets_at"]
            .as_i64()
            .and_then(DateTime::from_timestamp_secs)
            .map(|d| d.with_timezone(&Local))
        else {
            continue;
        };
        let remaining = (100. - used).clamp(0., 100.);
        let name = match v["window_minutes"].as_u64() {
            Some(10080) => "Weekly".into(),
            Some(n) if n % 60 == 0 => format!("{} hour", n / 60),
            Some(n) => format!("{n} minute"),
            None => key.into(),
        };
        let stale = reset <= s.now;
        let mut track = row()
            .w_full()
            .h(9.)
            .clip_rounded(5.)
            .fill(Color::srgb(LINE));
        if remaining > 0. {
            track = track.child(
                el().w(0.)
                    .grow(remaining as f32)
                    .h_full()
                    .fill(Color::srgb(if stale { MUTED } else { FG })),
            );
        }
        if remaining < 100. {
            track = track.child(el().w(0.).grow((100. - remaining) as f32));
        }
        pane = pane.child(
            col()
                .gap(12.)
                .padding(18.)
                .radius(12.)
                .border(1., Color::srgb(LINE))
                .child(
                    row()
                        .w_full()
                        .child(body(name))
                        .child(space())
                        .child(body(format!(
                            "{remaining:.0}% remaining{}",
                            if stale { " at last reading" } else { "" }
                        ))),
                )
                .child(track)
                .child(small(format!(
                    "{} {}",
                    if stale { "Window ended" } else { "Resets" },
                    reset.format("%b %-d at %H:%M")
                ))),
        );
    }
    pane.child(small(
        "Refresh reads the latest limit snapshot saved by Codex on this device.",
    ))
}

fn overview(s: &State, width: f32) -> El {
    let r = Report::build(&s.data, s.now, s.prefs.days, &s.prefs.hidden);
    let mut page = col().w_full().gap(24.);
    let mut filters = row().w_full().gap(7.).center_y();
    for &key in &r.all {
        let (name, c) = provider(key);
        let key = key.to_string();
        let hidden = s.prefs.hidden.contains(&key);
        filters = filters.child(
            row()
                .key(format!("filter-{key}"))
                .center_y()
                .h(28.)
                .px(10.)
                .gap(7.)
                .radius(14.)
                .border(1., Color::srgb(LINE))
                .fill(Color::srgb(if hidden { BG } else { PANEL }))
                .hover(Color::srgb(0x36363b))
                .child(dot(if hidden { LINE } else { c }))
                .child(label(name, 12., 500., if hidden { MUTED } else { FG }))
                .on_press(move |s: &mut State| {
                    if !s.prefs.hidden.remove(&key) {
                        s.prefs.hidden.insert(key.clone());
                    }
                    s.save();
                }),
        );
    }
    page = page.child(filters.child(space()).child(small(format!(
        "Local  ·  Updated {}",
        s.now.format("%H:%M")
    ))));
    if r.providers.is_empty() {
        return page.child(el().h(180.).center().child(body(if r.all.is_empty() {
            "No activity in this window."
        } else {
            "Select a provider to see usage."
        })));
    }
    page = page.child(
        row()
            .w_full()
            .gap(32.)
            .child(summary(s, &r))
            .child(chart::chart(s, &r, width - 365.)),
    );
    if r.total.unpriced > 0 {
        page = page.child(small(format!(
            "API estimate excludes {} unpriced records.",
            r.total.unpriced
        )));
    }
    page = page.child(line()).child(totals(&r.total));
    let types = if s.prefs.metric == Metric::Tokens {
        r.total.types()
    } else {
        r.total.categories
    };
    if types.iter().sum::<f64>() > 0. {
        page = page.child(share(
            s,
            if s.prefs.metric == Metric::Tokens {
                "Tokens by type"
            } else {
                "Cost by type"
            },
            &["Input", "Cache read", "Cache write", "Output", "Other"],
            &types,
        ));
    }
    if s.prefs.metric == Metric::Cost && r.total.speeds[1] + r.total.speeds[2] > 0. {
        page = page.child(share(
            s,
            "Cost by speed",
            &["Standard", "Fast", "Ultrafast"],
            &r.total.speeds,
        ));
    }
    page.child(breakdown(s, &r))
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    let width = cx.window_width() - 64.;
    let mut page = col().w_full().px(32.).py(22.).gap(15.);
    for msg in &s.data.warnings {
        page = page.child(small(msg));
    }
    page = page.child(if s.loading && s.data.records.is_empty() {
        el().key("loading")
            .h(180.)
            .center()
            .child(body("Reading local usage…"))
    } else if s.prefs.metric == Metric::Limits {
        limits(s)
    } else {
        overview(s, width)
    });
    col()
        .w_full()
        .h_full()
        .fill(Color::srgb(BG))
        .child(el().w_full().px(32.).py(18.).child(header(s)))
        .child(line())
        .child(
            col()
                .key(if s.prefs.metric == Metric::Limits {
                    "limits"
                } else {
                    "overview"
                })
                .w_full()
                .grow(1.)
                .shrink()
                .scroll(ScrollSpec::default())
                .child(page),
        )
}
