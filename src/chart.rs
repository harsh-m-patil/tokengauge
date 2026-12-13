use super::*;
use rune::{Shape, canvas};

const AXIS: f32 = 62.;

fn ceiling(peak: f64) -> f64 {
    if peak <= 0. {
        return 4.;
    }
    let unit = 10f64.powf((peak / 4.).log10().floor());
    for step in [1., 1.5, 2., 2.5, 3., 4., 5., 6., 8., 10.] {
        let top = 4. * step * unit;
        if top >= peak {
            return top;
        }
    }
    peak
}

pub(super) fn chart(s: &State, r: &Report, width: f32, height: f32) -> El {
    let peak = r
        .buckets
        .iter()
        .map(|b| s.value(&b.total))
        .fold(0., f64::max);
    let top = ceiling(peak).max(if s.prefs.metric == Metric::Tokens {
        4.
    } else {
        0.04
    });
    let plot_width = width - AXIS;
    let step = plot_width / r.buckets.len() as f32;
    let bar_width = (step * 0.7).min(48.);
    let mut grid = Shape::new();
    let mut plot = el().size(width, height + 29.);
    for tick in 0..=4 {
        let y = height * tick as f32 / 4.;
        grid = grid.stroke(vec![[AXIS, y], [width, y]], 1., Color::srgb(LINE));
        let value = top * (4 - tick) as f64 / 4.;
        let tick_label = if tick == 4 {
            "0".into()
        } else {
            s.format(value).replace(".00", "")
        };
        plot =
            plot.child(cell(label(tick_label, 11., 400., MUTED), AXIS - 10.).absolute(0., y - 7.));
    }
    plot = plot.child(canvas(grid).size(width, height).absolute(0., 0.));
    let mut providers = r.providers.iter().collect::<Vec<_>>();
    providers.sort_by(|a, b| s.value(&b.1.totals).total_cmp(&s.value(&a.1.totals)));
    for (i, b) in r.buckets.iter().enumerate() {
        let x = AXIS + step * i as f32;
        let mut bar = el()
            .absolute(x, 0.)
            .size(step, height)
            .key(format!("point-{i}"))
            .on_hover_change(move |s: &mut State, h, tx| {
                tx.instant();
                if h {
                    s.hover = Some(i)
                } else if s.hover == Some(i) {
                    s.hover = None
                }
            });
        if s.hover == Some(i) {
            bar = bar.fill(Color::srgb(PANEL));
        }
        let mut y = height;
        for &(p, _) in &providers {
            let Some(t) = b.providers.get(p) else {
                continue;
            };
            let h = height * (s.value(t) / top) as f32;
            if h <= 0. {
                continue;
            }
            y -= h;
            bar = bar.child(
                el().absolute((step - bar_width) / 2., y)
                    .size(bar_width, h)
                    .radius(2f32.min(h / 2.))
                    .fill(Color::srgb(provider_color(r, p))),
            );
        }
        plot = plot.child(bar);
    }
    let last = r.buckets.len() - 1;
    let intervals = if last == 6 {
        6
    } else if width > 940. {
        9
    } else {
        6
    };
    for tick in 0..=intervals {
        let i = (last * tick + intervals / 2) / intervals;
        let x = (AXIS + (i as f32 + 0.5) * step - 30.).min(width - 60.);
        plot = plot.child(
            el().absolute(x, height + 10.)
                .size(60., 18.)
                .center()
                .child(small(&r.buckets[i].label)),
        );
    }
    plot
}

pub(super) fn ring(parts: &[(f64, u32)], size: f32, center: El) -> El {
    use std::f32::consts::{FRAC_PI_2, TAU};
    let sum: f64 = parts.iter().map(|p| p.0).sum();
    let mut shape = Shape::new();
    let mut angle = -FRAC_PI_2;
    let radius = size / 2. - 8.;
    for &(value, color) in parts {
        if value <= 0. {
            continue;
        }
        let span = TAU * (value / sum) as f32;
        let segments = ((span * 32.).ceil() as usize).max(1);
        // Fill a single sector so adjacent stroke caps cannot obscure narrow slices.
        let point = |i: usize, r: f32| {
            let a = angle + span * i as f32 / segments as f32;
            [size / 2. + r * a.cos(), size / 2. + r * a.sin()]
        };
        let mut path = rune::Path::new().move_to(point(0, radius + 6.5));
        for i in 1..=segments {
            path = path.line_to(point(i, radius + 6.5));
        }
        for i in (0..=segments).rev() {
            path = path.line_to(point(i, radius - 6.5));
        }
        shape = shape.fill_path(&path.close(), Color::srgb(color));
        angle += span;
    }
    el().size(size, size)
        .center()
        .child(canvas(shape).absolute(0., 0.).size(size, size))
        .child(center)
}

#[cfg(test)]
mod tests {
    use super::ceiling;

    #[test]
    fn chart_scale_covers_empty_fractional_and_large_totals() {
        assert!(ceiling(0.) > 0.);
        for peak in [0.008, 0.03, 1., 17.99, 120_000_000., 120_000_001.] {
            let top = ceiling(peak);
            assert!(top >= peak && top <= peak * 1.5);
        }
    }
}
