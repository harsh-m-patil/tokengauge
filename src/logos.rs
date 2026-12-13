use rune::{El, Image, ImageCache, SurfaceFit, el};
use std::collections::HashMap;

const LOGOS: &[(&str, &[u8])] = &[
    ("codex", include_bytes!("../assets/agents/codex_dark.svg")),
    ("claude", include_bytes!("../assets/agents/claude-code.svg")),
    ("cursor", include_bytes!("../assets/agents/cursor_dark.svg")),
    ("pi", include_bytes!("../assets/agents/pi.svg")),
    (
        "opencode",
        include_bytes!("../assets/agents/opencode-dark.svg"),
    ),
    (
        "antigravity",
        include_bytes!("../assets/agents/antigravity.svg"),
    ),
    ("grok", include_bytes!("../assets/agents/grok-dark.svg")),
    ("muse", include_bytes!("../assets/agents/muse.svg")),
    (
        "copilot",
        include_bytes!("../assets/agents/copilot_dark.svg"),
    ),
    ("gemini", include_bytes!("../assets/agents/gemini.svg")),
    (
        "windsurf",
        include_bytes!("../assets/agents/windsurf-dark.svg"),
    ),
    ("kiro", include_bytes!("../assets/agents/kiro.svg")),
];

#[derive(Default)]
pub struct Logos(HashMap<&'static str, Image>);

impl Logos {
    pub fn load(cache: &ImageCache) -> Self {
        // Rasterize once at 3x the largest display size, including for single-frame snapshots.
        Self(
            LOGOS
                .iter()
                .filter_map(|&(key, svg)| {
                    let (w, h, mut rgba) = rune::image::svg_rgba(svg, 60).ok()?;
                    // Preserve the original SVGs and alpha, including internal cutouts.
                    for [r, g, b, _] in rgba.as_chunks_mut::<4>().0 {
                        let gray = ((54 * u16::from(*r) + 183 * u16::from(*g) + 19 * u16::from(*b))
                            >> 8) as u8;
                        (*r, *g, *b) = (gray, gray, gray);
                    }
                    Some((key, cache.rgba(w, h, rgba)))
                })
                .collect(),
        )
    }

    pub fn icon(&self, key: &str, size: f32) -> El {
        match self.0.get(key) {
            Some(img) => el()
                .size(size, size)
                .pixels_fit(img.pixels(), SurfaceFit::Fit),
            None => el()
                .size(size, size)
                .center()
                .child(super::dot(super::MUTED)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_logos_render_visible_pixels() {
        for &(key, svg) in LOGOS {
            let (_, _, rgba) = rune::image::svg_rgba(svg, 60).unwrap();
            assert!(
                rgba.as_chunks::<4>()
                    .0
                    .iter()
                    .any(|p| p[3] > 128 && p[..3].iter().any(|&c| c > 80)),
                "{key}"
            );
        }
    }
}
