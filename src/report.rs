use crate::usage::{Data, Totals};
use chrono::{DateTime, Duration, Local, Timelike};
use std::collections::{BTreeMap, BTreeSet, HashSet};

#[derive(Default)]
pub struct Group<'a> {
    pub totals: Totals,
    pub sessions: HashSet<(&'a str, &'a str)>,
}
#[derive(Default)]
pub struct Bucket<'a> {
    pub label: String,
    pub total: Totals,
    pub providers: BTreeMap<&'a str, Totals>,
}
#[derive(Default)]
pub struct Report<'a> {
    pub all: BTreeSet<&'a str>,
    pub providers: BTreeMap<&'a str, Group<'a>>,
    pub models: BTreeMap<(&'a str, &'a str), Group<'a>>,
    pub buckets: Vec<Bucket<'a>>,
    pub total: Totals,
}

impl<'a> Report<'a> {
    pub fn build(
        data: &'a Data,
        now: DateTime<Local>,
        days: usize,
        hidden: &HashSet<String>,
    ) -> Self {
        let hourly = days == 1;
        let count = if hourly { 24 } else { days };
        // T3 reports 24 complete one-hour buckets ending at the last full minute.
        let until = now
            - Duration::seconds(i64::from(now.second()))
            - Duration::nanoseconds(i64::from(now.nanosecond()));
        let mut report = Self::default();
        for age in (0..count as i64).rev() {
            let label = if hourly {
                (until - Duration::hours(age + 1))
                    .format("%H:%M")
                    .to_string()
            } else {
                (now.date_naive() - Duration::days(age))
                    .format("%b %-d")
                    .to_string()
            };
            report.buckets.push(Bucket {
                label,
                ..Default::default()
            });
        }
        for r in &data.records {
            let age = if hourly {
                (until.timestamp() - 1 - r.at.timestamp()).div_euclid(3600)
            } else {
                (now.date_naive() - r.at.date_naive()).num_days()
            };
            if r.at > now || age < 0 || age >= count as i64 {
                continue;
            }
            let p = r.provider.as_str();
            report.all.insert(p);
            if hidden.contains(p) {
                continue;
            }
            let bucket = &mut report.buckets[count - 1 - age as usize];
            bucket.total.add(&r.usage);
            bucket.providers.entry(p).or_default().add(&r.usage);
            report.total.add(&r.usage);
            for group in [
                report.providers.entry(p).or_default(),
                report.models.entry((p, &r.model)).or_default(),
            ] {
                group.totals.add(&r.usage);
                group.sessions.insert((p, &r.session));
            }
        }
        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::Record;
    fn record(at: DateTime<Local>, provider: &str) -> Record {
        Record {
            at,
            provider: provider.into(),
            session: "session".into(),
            model: "test".into(),
            usage: Totals {
                input: 25,
                requests: 1,
                ..Default::default()
            },
        }
    }

    #[test]
    fn rolling_window_excludes_the_incomplete_minute() {
        let now = Local::now();
        let end = DateTime::from_timestamp_secs(now.timestamp().div_euclid(60) * 60)
            .unwrap()
            .with_timezone(&Local);
        let start = end - Duration::hours(24);
        let data = Data {
            records: [
                start - Duration::milliseconds(1),
                start,
                end - Duration::milliseconds(1),
                end,
            ]
            .map(|at| record(at, "codex"))
            .into(),
            ..Default::default()
        };
        let report = Report::build(&data, now, 1, &HashSet::new());
        assert_eq!(report.buckets.len(), 24);
        assert_eq!(report.buckets[0].total.tokens(), 25);
        assert_eq!(report.buckets[23].total.tokens(), 25);
        assert_eq!(report.total.tokens(), 50);
    }

    #[test]
    fn calendar_days_filter_every_group_and_preserve_empty_days() {
        let now = Local::now();
        let data = Data {
            records: vec![
                record(now, "pi"),
                record(now, "codex"),
                record(now, "codex"),
                record(now - chrono::Days::new(7), "codex"),
            ],
            ..Default::default()
        };
        let r = Report::build(&data, now, 7, &HashSet::from(["pi".into()]));
        assert_eq!(r.all.len(), 2);
        assert_eq!(r.providers.len(), 1);
        assert_eq!(r.models[&("codex", "test")].sessions.len(), 1);
        assert_eq!(r.total.tokens(), 50);
        assert_eq!(r.buckets.len(), 7);
        assert_eq!(r.buckets[0].total.tokens(), 0);
        assert_eq!(r.buckets[6].total.tokens(), 50);
    }
}
