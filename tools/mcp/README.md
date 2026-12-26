# OarChat Pulse MCP Server

Zero-dependency Node ESM Model Context Protocol (`stdio` JSON-RPC 2.0) server for querying OarChat Pulse analytics using a read-only `oca_live_*` API token.

## Configuration

Compatible with both `OARCHAT_PULSE_*` and `PVUV_*` environment variables:

```json
{
  "mcpServers": {
    "oarchat-pulse": {
      "command": "node",
      "args": ["tools/mcp/index.mjs"],
      "env": {
        "OARCHAT_PULSE_API_URL": "https://app.oarchat.com",
        "OARCHAT_PULSE_TOKEN": "oca_live_...",
        "OARCHAT_WORKSPACE_ID": "00000000-0000-4000-8000-000000000000"
      }
    }
  }
}
```

## Available Tools

- `pulse_list_sites` — List sites in the workspace with live online counts and today PV/clean ratio.
- `pulse_overview` — Fetch clean UV, clean PV, human/risk ratios, engaged bounce rate, clean pages/UV, and trend series.
- `pulse_breakdown` — Top pages, sources, channels, countries, devices, browsers, OS, campaigns, and custom events.
- `pulse_quality` — 3-layer IVT distribution, triggered bot signals, verified crawlers, and edge HTML gap.
- `pulse_adguard` — Current AdGuard tier, shadow-mode status, and estimated block ratios.
- `pulse_vitals` — Core Web Vitals P75 (LCP, INP, CLS, FCP, TTFB) and slowest pages.
- `pulse_visitors` — Recent visitors sorted by IVT bot score.
- `pulse_ranking` — Multi-site external net clean traffic vs internal mutual referrals.
