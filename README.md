<img src="assets/icon.svg" width="64" height="64" alt="">

# TokenGauge

TokenGauge is a standalone Rust dashboard built with [Rune](https://github.com/anomalyco/rune). It reads local session logs and databases, and can query signed-in providers directly.

![TokenGauge showing 30 days of sample usage by provider, model, token type, and cost](assets/dashboard.png)

## Run

```sh
cargo run
```

Start in **Tokens** for the last 30 days. Choose **Cost** for estimated API pricing, or **Limits** for the latest provider quota windows. Click provider chips to toggle them, hover over the chart for a period total, and click a model to expand its token details. Switch the breakdown to **Day** or **Hour** for provider costs over time.

The 24-hour view ends at the last complete minute. Longer periods count local calendar days including today. **Refresh** rereads local files and checks configured providers. The desktop app saves the period, metric and hidden providers under `$XDG_CONFIG_HOME/tokengauge/preferences.json` (default `~/.config/tokengauge/preferences.json`).

## Data sources

- Codex sessions come from `$CODEX_HOME/sessions` (default `~/.codex/sessions`). The Limits tab shows the most recent valid quota windows recorded in Codex session events. Check the recorded time to see how current they are.
- Claude Code sessions come from `~/.claude/projects`.
- Pi sessions come from `~/.pi/agent/sessions`. TokenGauge reads usage and costs from assistant messages.
- OpenCode usage comes from SQLite databases in `$XDG_DATA_HOME/opencode` (default `~/.local/share/opencode`). Both message schemas are supported. Set `OPENCODE_DB` to select a database.
- Antigravity usage comes from conversation databases under `~/.gemini/antigravity`, `~/.gemini/antigravity-cli` and `~/.gemini/antigravity-acp`. Both SQLite readers use read-only connections.

## Account history and limits

On startup and refresh, TokenGauge checks the following sources when available. Set `TOKENGAUGE_OFFLINE=1` to skip all network requests and CLI probes, including price downloads. Local sessions, Codex limits and saved model prices still work offline.

- **Cursor** uses the dashboard API for personal and signed-in user team history over the last 91 days. It reads reported costs in cents and the Overall, Cursor Models and Other Models plan percentages. Authentication priority is `CURSOR_AUTH_TOKEN`, `CURSOR_API_KEY`, then the Cursor CLI sign-in at `$XDG_CONFIG_HOME/cursor/auth.json` (default `~/.config/cursor/auth.json`). Renew an expired sign-in with the Cursor CLI.
- **Antigravity** runs `agy usage --json` with the current profile. Install and sign in to the standalone CLI (1.5.22 or later). Set `TOKENGAUGE_AGY` if the executable is outside your PATH.
- **Claude Code** checks Anthropic's OAuth usage endpoint using `CLAUDE_CODE_OAUTH_TOKEN` or the Claude Code OAuth session in `$CLAUDE_CONFIG_DIR/.credentials.json` (default `~/.claude/.credentials.json`).
- **OpenCode Go** checks the Go usage endpoint using `OPENCODE_API_KEY` or the `opencode-go` key in `OPENCODE_AUTH_CONTENT` or OpenCode's active first-party connection in its database or local `auth.json`.

TokenGauge sends each credential only to its provider over HTTPS. It does not store account credentials or upload local transcripts. Provider failures leave local usage available.

## Pricing

Reported costs take precedence. TokenGauge downloads the [LiteLLM model price table](https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json) from GitHub, with the GitHub Contents API as a fallback. It caches the table in `$XDG_CACHE_HOME/tokengauge/rates.json` (default `~/.cache/tokengauge/rates.json`). After 24 hours the next refresh checks for new prices. A failed update keeps the last valid table.

To override the download, save a LiteLLM JSON model map as `$XDG_CONFIG_HOME/tokengauge/rates.json` (default `~/.config/tokengauge/rates.json`) or set `TOKENGAUGE_RATES` to a file path. The environment variable overrides the default. Each model entry needs `input_cost_per_token` and `output_cost_per_token` in USD. Refresh after changing the file.

Records without a reported cost or matching price still contribute tokens. The dashboard flags them as unpriced and excludes them from cost estimates. Estimates can differ from subscription charges.

## Agent logos

TokenGauge embeds [SVGL](https://svgl.app/?search=pi) logos from [assets/agents](assets/agents) for offline use. Each file keeps its original name from `https://svgl.app/library/`. Logos identify the provider that recorded the usage, which may differ from the model developer. Unknown providers use a colored dot. Bundling a logo does not add a usage data source.

## Verification

Headless snapshots use the default filters and configured data sources. Keep them private if they contain sensitive details.

```sh
cargo test
cargo run -- --snap /tmp/tokengauge.png
```

## Rune pin

Rune is pinned to a `dev` revision in [`Cargo.toml`](Cargo.toml). When bumping, align `rev` and every `[patch.crates-io]` entry with [Rune’s depending guide](https://github.com/anomalyco/rune/blob/dev/crates/rune/README.md#depending-on-rune).

## Attribution

The dashboard and parts of the aggregation and pricing logic were adapted from the [T3 Code Usage page](https://github.com/pingdotgg/t3code/tree/a57c2c9ca5bea8d758b2678ce53fb117935a42c6/apps/web/src/components/usage) under the [MIT license](https://github.com/pingdotgg/t3code/blob/main/LICENSE).
