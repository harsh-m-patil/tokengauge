#![forbid(unsafe_code)]
mod logos;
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
    logos: logos::Logos,
    data: Data,
    now: DateTime<Local>,
    prefs: Preferences,
    settings: Option<PathBuf>,
    by_time: bool,
    detail: Option<String>,
    hover: Option<usize>,
    local: Latest<(Data, Option<usage::Accounts>)>,
    accounts: Latest<Data>,
    loading: bool,
}
fn config_dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::home_dir().unwrap_or_default().join(".config"))
        .join("tokengauge")
}

impl State {
    fn new() -> Self {
        let headless = std::env::args_os().any(|arg| arg == "--snap" || arg == "--script");
        let settings = if headless {
            None
        } else {
            Some(config_dir().join("preferences.json"))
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
            logos: logos::Logos::default(),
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
            local: Latest::default(),
            accounts: Latest::default(),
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
            self.local.request((), |_| usage::load_local());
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
const ACCENT: u32 = 0x96b8ed;
const BG: u32 = 0x101113;
const FG: u32 = 0xf0f0f1;
const MUTED: u32 = 0xa3a5aa;
const LINE: u32 = 0x303135;
const SURFACE: u32 = 0x191a1d;
const PANEL: u32 = 0x232428;
const SERIES: [u32; 5] = [ACCENT, 0xdedfe1, 0x74777f, 0x55739e, 0xa1a4ab];

fn provider_color(r: &Report, key: &str) -> u32 {
    // Include hidden providers so toggling a filter never recolors the other bars.
    let index = r.all.iter().position(|&p| p == key).unwrap_or_default();
    SERIES[index % SERIES.len()]
}

fn provider_name(p: &str) -> &str {
    match p {
        "codex" => "Codex",
        "pi" => "Pi",
        "claude" => "Claude Code",
        "cursor" => "Cursor",
        "opencode" => "OpenCode",
        "antigravity" => "Antigravity",
        "grok" => "Grok",
        "muse" => "Muse Code",
        "kiro" => "Kiro",
        "windsurf" => "Windsurf",
        "gemini" => "Gemini",
        "copilot" => "GitHub Copilot",
        _ => p,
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
        .px(9.)
        .center()
        .radius(6.)
        .fill(if on {
            Color::srgb(0x393b41)
        } else {
            Color::default()
        })
        .hover(Color::srgb(if on { 0x45474e } else { LINE }))
        .press_fill(Color::srgb(0x35363b))
        .child(label(name, 13., 500., if on { FG } else { MUTED }))
}
fn header(s: &State) -> El {
    let mark = rune::Shape::new().stroke_svg(
        "M3 20V14 M11 20V4 M19 20V9",
        5.,
        rune::LineCap::Round,
        Color::srgb(ACCENT),
    );
    let mut head = row()
        .w_full()
        .center_y()
        .gap(10.)
        .child(rune::canvas(mark).size(23., 24.))
        .child(label("TokenGauge", 18., 700., FG))
        .child(el().w(20.));
    for (metric, name) in [
        (Metric::Tokens, "Tokens"),
        (Metric::Cost, "Cost"),
        (Metric::Limits, "Limits"),
    ] {
        let active = s.prefs.metric == metric;
        head = head.child(
            col()
                .key(name)
                .w(78.)
                .h(62.)
                .hover(Color::srgb(SURFACE))
                .child(el().w_full().grow(1.).center().child(label(
                    name,
                    14.,
                    600.,
                    if active { ACCENT } else { MUTED },
                )))
                .child(
                    el().w_full()
                        .h(2.)
                        .fill(Color::srgb(if active { ACCENT } else { BG })),
                )
                .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                    tx.instant();
                    s.prefs.metric = metric;
                    s.hover = None;
                    s.save();
                }),
        );
    }
    head.child(space())
        .child(small(format!("Local data  ·  {}", s.now.format("%H:%M"))))
        .child(
            button(if s.loading { "Loading…" } else { "Refresh" }, false)
                .w(86.)
                .h(32.)
                .border(1., Color::srgb(LINE))
                .on_press(State::refresh),
        )
}

fn periods(s: &State) -> El {
    let mut periods = group().key("periods");
    for (days, name) in [
        (1, "Past 24h"),
        (7, "7 days"),
        (30, "30 days"),
        (90, "90 days"),
    ] {
        periods = periods.child(button(name, s.prefs.days == days).on_press(
            move |s: &mut State, tx: &mut rune::Tx| {
                tx.instant();
                s.prefs.days = days;
                s.hover = None;
                s.detail = None;
                s.save();
            },
        ));
    }
    periods
}

fn main() {
    let mut spec = AppSpec::new("TokenGauge", (1030., 840.), State::new, view);
    spec.min_size = Some((800., 510.));
    spec.setup = Some(|s, w| {
        s.logos = logos::Logos::load(&rune::ImageCache::new(w.clone()));
        s.local.set_waker(w.clone());
        s.accounts.set_waker(w);
        if s.settings.is_some() {
            s.refresh();
        }
    });
    spec.poll = Some(|s, _, _| {
        if let Some((data, accounts)) = s.local.take() {
            s.data = data;
            s.loading = accounts.is_some();
            if let Some(accounts) = accounts {
                s.accounts.request((), move |_| accounts.load());
            }
        } else if let Some(data) = s.accounts.take() {
            s.data.merge(data);
            s.loading = false;
        } else {
            return false;
        }
        s.now = Local::now();
        true
    });
    rune::run(spec);
}

mod chart;
fn panel() -> El {
    col()
        .padding(18.)
        .gap(16.)
        .radius(12.)
        .fill(Color::srgb(SURFACE))
        .border(1., Color::srgb(LINE))
}

fn summary(s: &State, r: &Report) -> El {
    let t = &r.total;
    let sessions: usize = r.providers.values().map(|g| g.sessions.len()).sum();
    let tokens = compact(t.tokens() as f64);
    let (primary, secondary) = if s.prefs.metric == Metric::Tokens {
        (("Total tokens", tokens), ("Estimated cost", cost(t)))
    } else {
        (("Estimated API cost", cost(t)), ("Total tokens", tokens))
    };
    let mut metrics = row().w_full().center_y().child(
        col()
            .w(0.)
            .grow(1.55)
            .gap(3.)
            .child(label(primary.0, 13., 500., MUTED))
            .child(label(primary.1, 38., 650., FG)),
    );
    for (k, v) in [
        secondary,
        ("Sessions", sessions.to_string()),
        ("Requests", compact(t.requests as f64)),
        (
            "Cache hit rate",
            pct(t.read as f64, (t.read + t.input + t.write) as f64),
        ),
    ] {
        metrics = metrics
            .child(el().w(1.).h(44.).fill(Color::srgb(LINE)))
            .child(
                col()
                    .w(0.)
                    .grow(1.)
                    .pl(18.)
                    .gap(7.)
                    .child(small(k))
                    .child(label(v, 20., 600., FG)),
            );
    }
    metrics
}

fn token_totals(t: &Totals) -> El {
    let mut row = row().w_full().center_y();
    for (name, value) in [
        ("Processed tokens", compact(t.tokens() as f64)),
        ("Cached input", compact(t.read as f64)),
        ("Uncached input", compact(t.input as f64)),
        ("Output", compact(t.output as f64)),
        (
            "Cache savings",
            if t.requests == t.unpriced {
                "—".to_owned()
            } else {
                usd(t.savings)
            },
        ),
    ] {
        row = row.child(
            col()
                .w(0.)
                .grow(1.)
                .gap(5.)
                .child(small(name))
                .child(label(value, 18., 600., FG)),
        );
    }
    row
}

fn track(fraction: f32, c: u32) -> El {
    let mut track = row().w_full().h(4.).fill(Color::srgb(LINE)).radius(2.);
    if fraction > 0. {
        track = track.child(
            el().w(0.)
                .grow(100. * fraction)
                .h_full()
                .radius(2.)
                .fill(Color::srgb(c)),
        );
    }
    if fraction < 1. {
        track = track.child(el().w(0.).grow(100. * (1. - fraction)));
    }
    track
}
fn providers(s: &State, r: &Report) -> El {
    let mut ranked = r.providers.iter().collect::<Vec<_>>();
    ranked.sort_by(|a, b| s.value(&b.1.totals).total_cmp(&s.value(&a.1.totals)));
    let mut list = panel().w(0.).grow(1.).gap(11.).child(heading("Providers"));
    for (key, g) in ranked {
        let name = provider_name(key);
        let c = provider_color(r, key);
        let v = s.value(&g.totals);
        let total = s.value(&r.total);
        let fraction = if total > 0. { (v / total) as f32 } else { 0. };
        let amount = if s.prefs.metric == Metric::Tokens {
            compact(v)
        } else {
            cost(&g.totals)
        };
        let other = if s.prefs.metric == Metric::Tokens {
            cost(&g.totals)
        } else {
            format!("{} tokens", compact(g.totals.tokens() as f64))
        };
        let track = track(fraction, c);
        list = list.child(
            col()
                .gap(7.)
                .child(
                    row()
                        .w_full()
                        .center_y()
                        .gap(7.)
                        .child(s.logos.icon(key, 18.))
                        .child(body(name))
                        .child(space())
                        .child(body(amount))
                        .child(cell(small(pct(v, total)), 48.)),
                )
                .child(
                    row()
                        .w_full()
                        .center_y()
                        .child(small(format!(
                            "{} {}",
                            g.sessions.len(),
                            if g.sessions.len() == 1 {
                                "session"
                            } else {
                                "sessions"
                            }
                        )))
                        .child(space())
                        .child(small(other)),
                )
                .child(track),
        );
    }
    list
}

fn share(metric: Metric, title: &str, labels: &[&str], values: &[f64], compact_layout: bool) -> El {
    let format = |v| {
        if metric == Metric::Cost {
            usd(v)
        } else {
            compact(v)
        }
    };
    let sum = values.iter().sum::<f64>();
    let parts = values.iter().copied().zip(SERIES).collect::<Vec<_>>();
    let mut legend = col().grow(1.).gap(11.);
    for (name, &(value, color)) in labels.iter().zip(&parts) {
        if value <= 0. {
            continue;
        }
        legend = legend.child(
            row()
                .w_full()
                .center_y()
                .gap(6.)
                .child(dot(color))
                .child(label(*name, 12., 500., FG))
                .child(space())
                .child(label(format(value), 12., 600., FG))
                .child(cell(small(pct(value, sum)), 46.)),
        );
    }
    let mut content = row()
        .w_full()
        .center_y()
        .gap(if compact_layout { 12. } else { 24. });
    if sum > 0. {
        content = content.child(chart::ring(
            &parts,
            if compact_layout { 96. } else { 122. },
            col()
                .center()
                .child(label(
                    format(sum),
                    if compact_layout { 13. } else { 16. },
                    600.,
                    FG,
                ))
                .child(small("Total")),
        ));
    } else {
        legend = legend.child(small("No priced usage in this period."));
    }
    panel()
        .w(0.)
        .grow(1.)
        .child(heading(title))
        .child(content.child(legend))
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
            .child(heading(if s.by_time {
                "Usage over time"
            } else {
                "Model usage"
            }))
            .child(space())
            .child(
                group()
                    .child(button("Model", !s.by_time).on_press(
                        |s: &mut State, tx: &mut rune::Tx| {
                            tx.instant();
                            s.by_time = false
                        },
                    ))
                    .child(
                        button(time, s.by_time).on_press(|s: &mut State, tx: &mut rune::Tx| {
                            tx.instant();
                            s.by_time = true
                        }),
                    ),
            ),
    );
    if s.by_time {
        let mut header = row()
            .w_full()
            .px(8.)
            .h(32.)
            .fill(Color::srgb(SURFACE))
            .radius(6.)
            .center_y()
            .child(small(time))
            .child(space());
        let w = (440. / r.providers.len() as f32).min(105.);
        for p in r.providers.keys() {
            header = header.child(cell(small(provider_name(p)), w));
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
                .h(38.)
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
                .h(32.)
                .fill(Color::srgb(SURFACE))
                .radius(6.)
                .px(8.)
                .center_y()
                .child(el().w(22.))
                .child(small("Model"))
                .child(space())
                .child(cell(small("Requests"), 84.))
                .child(cell(small("Cost"), 96.))
                .child(cell(small("Tokens"), 96.))
                .child(cell(
                    small(if s.prefs.metric == Metric::Tokens {
                        "Token share"
                    } else {
                        "Cost share"
                    }),
                    104.,
                )),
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
    for (&(p, m), group) in rows {
        let t = &group.totals;
        let id = format!("{p}/{m}");
        let expanded = s.detail.as_ref() == Some(&id);
        let name = provider_name(p);
        let entry = row()
            .w_full()
            .h(38.)
            .px(8.)
            .center_y()
            .key(id.clone())
            .hover(Color::srgb(PANEL))
            .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                tx.instant();
                s.detail = (!expanded).then(|| id.clone())
            })
            .child(small(if expanded { "▾" } else { "▸" }).w(22.))
            .child(
                row()
                    .w(0.)
                    .grow(1.)
                    .center_y()
                    .gap(7.)
                    .child(s.logos.icon(p, 16.))
                    .child(body(m).shrink().truncate_fade())
                    .child(small(name)),
            )
            .child(cell(small(t.requests.to_string()), 84.))
            .child(cell(body(cost(t)), 96.))
            .child(cell(body(compact(t.tokens() as f64)), 96.))
            .child(cell(
                label(pct(s.value(t), s.value(&r.total)), 13., 500., FG),
                104.,
            ));
        section = section.child(entry);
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
                    .child(body(m).w_full().wrap())
                    .child(small(stats))
                    .child(small(tokens).w_full().wrap()),
            );
        }
        section = section.child(line());
    }
    section
}

fn limits(s: &State) -> El {
    let mut pane = col().gap(16.).w_full().child(
        row()
            .w_full()
            .center_y()
            .child(label("Usage limits", 24., 650., FG))
            .child(space())
            .child(small("Latest provider readings")),
    );
    if s.data.quotas.is_empty() {
        return pane.child(
            panel()
                .w_full()
                .h(180.)
                .center()
                .child(heading("No limits recorded"))
                .child(small("Sign in to a supported provider and refresh.")),
        );
    }
    for (key, q) in &s.data.quotas {
        let mut header = row()
            .w_full()
            .gap(9.)
            .center_y()
            .child(s.logos.icon(key, 20.))
            .child(heading(provider_name(key)));
        if !q.plan.is_empty() {
            header = header.child(small(&q.plan));
        }
        let mut card = panel()
            .w_full()
            .child(header.child(space()).child(small(format!(
                "Recorded {}",
                q.checked_at.format("%b %-d at %H:%M")
            ))));
        for w in &q.windows {
            let remaining = (100. - w.used_percent).clamp(0., 100.);
            let stale = w.resets_at.is_some_and(|reset| reset <= s.now);
            let reset = w
                .resets_at
                .map(|reset| {
                    format!(
                        "{} {}",
                        if stale { "Ended" } else { "Resets" },
                        reset.format("%b %-d at %H:%M")
                    )
                })
                .unwrap_or_else(|| "Reset unknown".into());
            let duration = match w.window_duration_mins {
                Some(n) if n >= 1440 && n % 1440 == 0 => format!("{} days", n / 1440),
                Some(n) if n % 60 == 0 => format!("{} hours", n / 60),
                Some(n) => format!("{n} min"),
                None => String::new(),
            };
            card = card.child(
                row()
                    .w_full()
                    .gap(12.)
                    .center_y()
                    .child(
                        col()
                            .w(166.)
                            .gap(3.)
                            .child(body(&w.label).w_full().wrap())
                            .child(small(duration)),
                    )
                    .child(
                        track(remaining as f32 / 100., if stale { MUTED } else { ACCENT })
                            .w(0.)
                            .grow(1.)
                            .h(7.),
                    )
                    .child(cell(body(format!("{remaining:.1}% left")), 90.))
                    .child(cell(small(format!("{:.1}% used", w.used_percent)), 82.))
                    .child(cell(small(reset), 162.)),
            );
        }
        pane = pane.child(card);
    }
    pane
}

fn overview(s: &State, width: f32) -> El {
    let r = Report::build(&s.data, s.now, s.prefs.days, &s.prefs.hidden);
    let mut page = col().w_full().gap(16.);
    let hourly = s.prefs.days == 1;
    let mut filters = row().center_y().gap(6.);
    let mut filter_rows = col().gap(6.);
    let mut used = 0.;
    for &key in &r.all {
        let name = provider_name(key);
        let c = provider_color(&r, key);
        let key = key.to_owned();
        let hidden = s.prefs.hidden.contains(&key);
        let chip_width = 63. + name.chars().count() as f32 * 8.;
        if used + chip_width > width - 340. && used > 0. {
            filter_rows = filter_rows.child(filters);
            filters = row().center_y().gap(6.);
            used = 0.;
        }
        used += chip_width;
        filters = filters.child(
            row()
                .key(format!("filter-{key}"))
                .center_y()
                .gap(7.)
                .px(9.)
                .h(28.)
                .radius(6.)
                .fill(Color::srgb(if hidden { BG } else { PANEL }))
                .hover(Color::srgb(LINE))
                .child(s.logos.icon(&key, 16.))
                .child(label(name, 12., 500., if hidden { MUTED } else { FG }))
                .child(dot(if hidden { LINE } else { c }))
                .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                    tx.instant();
                    if !s.prefs.hidden.remove(&key) {
                        s.prefs.hidden.insert(key.clone());
                    }
                    s.save();
                }),
        );
    }
    page = page.child(
        row()
            .w_full()
            .center_y()
            .child(filter_rows.child(filters))
            .child(space())
            .child(periods(s)),
    );
    if r.providers.is_empty() {
        return page.child(
            panel()
                .w_full()
                .h(220.)
                .center()
                .child(heading(if r.all.is_empty() {
                    "No activity in this period"
                } else {
                    "Select a provider to see usage"
                })),
        );
    }
    let wide = width >= 930.;
    let chart_width = if wide { width - 364. } else { width };
    let period = if hourly { "Hourly" } else { "Daily" };
    let mut title = row()
        .w_full()
        .center_y()
        .child(heading(format!(
            "{period} {}",
            if s.prefs.metric == Metric::Cost {
                "cost"
            } else {
                "token usage"
            }
        )))
        .child(space());
    if let Some(b) = s.hover.and_then(|i| r.buckets.get(i)) {
        if r.providers.len() as f32 * 83. + 290. <= chart_width {
            for &p in r.providers.keys() {
                let value = b.providers.get(p).map_or(0., |t| s.value(t));
                title = title.child(
                    row()
                        .center_y()
                        .gap(6.)
                        .pr(16.)
                        .child(s.logos.icon(p, 14.))
                        .child(small(s.format(value))),
                );
            }
        }
        title = title.child(label(
            format!("{}    {}", b.label, s.format(s.value(&b.total))),
            13.,
            600.,
            ACCENT,
        ));
    } else {
        title = title.child(small(format!(
            "{} average  ·  {}",
            period,
            s.format(s.value(&r.total) / r.buckets.len() as f64)
        )));
    }
    let graph = panel().w(chart_width).child(title).child(chart::chart(
        s,
        &r,
        chart_width - 38.,
        if wide {
            (r.providers.len() as f32 * 63. - 44.).clamp(176., 320.)
        } else {
            176.
        },
    ));
    page = page.child(summary(s, &r));
    page = if wide {
        page.child(row().w_full().gap(16.).child(providers(s, &r)).child(graph))
    } else {
        page.child(graph)
    };
    page = page.child(token_totals(&r.total));
    if r.total.unpriced > 0 {
        page = page.child(small(format!(
            "API estimate excludes {} unpriced records. Set TOKENGAUGE_RATES to a LiteLLM price file.",
            r.total.unpriced
        )));
    }
    let tokens = s.prefs.metric == Metric::Tokens;
    let costs = share(
        Metric::Cost,
        "Cost by type",
        &["Input", "Cache read", "Cache write", "Output", "Other"],
        &r.total.categories,
        width < 868.,
    );
    let mix = share(
        Metric::Tokens,
        "Token mix",
        &["Input", "Cache read", "Cache write", "Output"],
        &r.total.types(),
        width < 868.,
    );
    let details = row().w_full().gap(16.);
    page = page.child(if wide {
        details.child(costs).child(mix)
    } else {
        let (first, second) = if tokens { (mix, costs) } else { (costs, mix) };
        let mut stack = col()
            .w(0.)
            .grow(1.)
            .gap(12.)
            .child(row().w_full().child(first));
        if r.providers.len() >= 4 {
            stack = stack.child(row().w_full().child(second));
        }
        details.child(providers(s, &r)).child(stack)
    });
    if !tokens && r.total.speeds[1] + r.total.speeds[2] > 0. {
        page = page.child(row().w_full().child(share(
            s.prefs.metric,
            "Cost by speed",
            &["Standard", "Fast", "Ultrafast"],
            &r.total.speeds,
            false,
        )));
    }
    page.child(breakdown(s, &r))
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    let width = cx.window_width() - 48.;
    let mut page = col().w_full().px(24.).py(18.).gap(15.);
    for msg in &s.data.warnings {
        page = page.child(small(msg));
    }
    page = page.child(if s.loading && s.data.records.is_empty() {
        el().key("loading")
            .h(180.)
            .center()
            .child(body("Reading usage…"))
    } else if s.prefs.metric == Metric::Limits {
        limits(s)
    } else {
        overview(s, width)
    });
    col()
        .w_full()
        .h_full()
        .fill(Color::srgb(BG))
        .child(el().w_full().px(24.).child(header(s)))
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
