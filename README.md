<img src="assets/icon.svg" width="64" height="64" alt="">

# TokenGauge

A local Rust dashboard built with [Rune](https://github.com/anomalyco/rune). It adapts the [T3 Code Usage page](https://github.com/pingdotgg/t3code/tree/a57c2c9ca5bea8d758b2678ce53fb117935a42c6/apps/web/src/components/usage) and its aggregation and pricing logic. See [T3’s MIT license](LICENSE-T3).

## Run

```sh
cargo run
```

Start in **Tokens** for the last 30 days. Choose **Cost** for estimated API pricing, or **Limits** for the last recorded Codex quota snapshot. Click provider chips to toggle them, hover over the chart for a period total, and click a model to expand its token details. Switch the breakdown to **Day** or **Hour** for provider costs over time.

The 24-hour view ends at the last complete minute. Longer periods count local calendar days including today. **Refresh** rereads local files. The desktop app saves the period, metric and hidden providers under `$XDG_CONFIG_HOME/tokengauge/preferences.json` (default `~/.config/tokengauge/preferences.json`).

## Data sources

- Codex sessions under `$CODEX_HOME/sessions` (default `~/.codex/sessions`) and Claude Code sessions under `~/.claude/projects` supply local usage even without T3 Code.
- When available, `$T3_USERDATA` (default `~/.t3/userdata`) supplies T3 scan cache v18 or v17, Cursor account cache v2, and model prices. Other providers depend on the latest T3 cache. TokenGauge reads these files without modifying them.
- Reported costs take precedence. To supply prices independently, set `TOKENGAUGE_RATES` to a LiteLLM model price JSON file. The file can contain a model map or a T3-style `document` wrapper. Unpriced records still contribute tokens. Estimates can differ from subscription charges.
- Limits come from local Codex events. No provider login, remote environment sync, or live quota request is performed.

## Verification

Headless snapshots use the default filters and local usage data. Keep them private if they contain sensitive details.

```sh
cargo test
cargo run -- --snap /tmp/tokengauge.png
```

## Rune pin

Rune is pinned to a `dev` revision in [`Cargo.toml`](Cargo.toml). When bumping, align `rev` and every `[patch.crates-io]` entry with [Rune’s depending guide](https://github.com/anomalyco/rune/blob/dev/crates/rune/README.md#depending-on-rune).

Created in [T3 Code](https://t3.codes).
