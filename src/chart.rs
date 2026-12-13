use super::*;
use rune::{LineCap, Path, Shape, canvas};

const HEIGHT: f32 = 158.;

// T3's monotone cubic interpolation, simplified for evenly spaced samples.
fn curve(y: &[f32], dx: f32) -> Path {
    let slopes = y.windows(2).map(|v| v[1] - v[0]).collect::<Vec<_>>();
    let mut tangent = vec![slopes[0]];
    for pair in slopes.windows(2) {
        tangent.push(if pair[0] * pair[1] <= 0. {
            0.
        } else {
            (pair[0] + pair[1]) / 2.
        });
    }
    tangent.push(slopes[slopes.len() - 1]);
    for (i, &slope) in slopes.iter().enumerate() {
        let norm = tangent[i].hypot(tangent[i + 1]);
        if norm > 3. * slope.abs() {
            let factor = 3. * slope.abs() / norm;
            tangent[i] *= factor;
            tangent[i + 1] *= factor;
        }
    }
    let mut path = Path::new().move_to([0., y[0]]);
    for i in 1..y.len() {
        let x = i as f32 * dx;
        path = path.cubic_to(
            [x - 2. * dx / 3., y[i - 1] + tangent[i - 1] / 3.],
            [x - dx / 3., y[i] - tangent[i] / 3.],
            [x, y[i]],
        );
    }
    path
}

pub(super) fn chart(s: &State, r: &Report, width: f32) -> El {
    let peak = r
        .buckets
        .iter()
        .flat_map(|b| b.providers.values())
        .map(|v| s.value(v))
        .fold(0., f64::max);
    let unit = 10f64.powf((peak.max(0.01) / 4.).log10().floor());
    let top = (peak / (unit * 4.)).ceil().max(1.) * unit * 4.;
    let dx = width / (r.buckets.len() - 1) as f32;
    let mut plot = Shape::new();
    let mut axis = col().w(65.).h(HEIGHT);
    for tick in 0..=4 {
        let y = HEIGHT * tick as f32 / 4.;
        plot = plot.stroke(vec![[0., y], [width, y]], 1., Color::srgb(LINE));
        let value = top * (4 - tick) as f64 / 4.;
        axis = axis.child(
            cell(
                label(
                    if tick == 4 {
                        "0".into()
                    } else {
                        s.format(value)
                    },
                    11.,
                    400.,
                    MUTED,
                ),
                56.,
            )
            .absolute(0., y - 7.),
        );
    }
    let mut paths = Vec::new();
    for &p in r.providers.keys() {
        let c = Color::srgb(provider(p).1);
        let values = r
            .buckets
            .iter()
            .map(|b| {
                HEIGHT * (1. - (b.providers.get(p).map(|v| s.value(v)).unwrap_or(0.) / top) as f32)
            })
            .collect::<Vec<_>>();
        let path = curve(&values, dx);
        plot = plot.fill_path(
            &path
                .clone()
                .line_to([width, HEIGHT])
                .line_to([0., HEIGHT])
                .close(),
            c.alpha(0.12),
        );
        paths.push((path, c));
    }
    for (path, c) in paths {
        plot = plot.stroke_path(&path, 2., LineCap::Round, c);
    }
    let mut title = row()
        .w_full()
        .center_y()
        .child(heading(format!(
            "{} {}",
            if s.prefs.days == 1 { "Hourly" } else { "Daily" },
            if s.prefs.metric == Metric::Cost {
                "cost"
            } else {
                "processed tokens"
            }
        )))
        .child(space());
    if let Some(i) = s.hover
        && let Some(b) = r.buckets.get(i)
    {
        let x = dx * i as f32;
        plot = plot.stroke(vec![[x, 0.], [x, HEIGHT]], 1., Color::srgb(MUTED));
        title = title.child(small(format!(
            "{}   ·   {}",
            b.label,
            s.format(s.value(&b.total))
        )));
    }
    let mut graph = el()
        .size(width, HEIGHT)
        .child(canvas(plot).size(width, HEIGHT));
    for i in 0..r.buckets.len() {
        let x = (i as f32 - 0.5) * dx;
        graph = graph.child(
            el().key(format!("point-{i}"))
                .absolute(x.max(0.), 0.)
                .size((x + dx).min(width) - x.max(0.), HEIGHT)
                .on_hover_change(move |s: &mut State, h, _| {
                    if h {
                        s.hover = Some(i)
                    } else if s.hover == Some(i) {
                        s.hover = None
                    }
                }),
        );
    }
    let mut dates = row().w_full().pl(65.);
    for i in [0, r.buckets.len() / 2, r.buckets.len() - 1] {
        if i > 0 {
            dates = dates.child(space());
        }
        dates = dates.child(small(r.buckets[i].label.clone()));
    }
    col()
        .w(width + 65.)
        .gap(13.)
        .child(title)
        .child(row().pt(6.).child(axis).child(graph))
        .child(dates)
}
