# Local release checks, November 27, 2026

The gateway passed the local checks below in an isolated Pumpkin instance.
The sustained run and final smoke run used separate builds from the local
changes based on commit `b9bed7d`. The later build corrected one diagnostic
fixture and repeated the mixed-client smoke and reconnect checks.

## Environment

| Component | Version or identifier |
| --- | --- |
| Native host and Rust | Apple Silicon macOS, `aarch64-apple-darwin`, Rust 1.100.0 |
| Plugin target | `wasm32-wasip2`, `pumpkin-plugin-api` 0.2.1 |
| Pumpkin 0.2.2+26.3-26.60 | SHA-256 `b9fc3db0dfd41867c60abedc901539ec08da54454d2e8550fbd8e43a1c3447e1` |
| Multiversion 0.6.1 | SHA-256 `d28e81e01b10bab32ce59ea7e6e66856718d3e7aae9321be15a121649dc45775` |
| Sustained-run gateway | SHA-256 `6f938c4ee5693a6814651f10a80fe6e44df9e1e9a8bf50f94c413ddbfba50e07` |
| Final smoke-run gateway | SHA-256 `c879072afe79e1bd464dc44d0f73a067ff9411cf4f489601a03794139027f42c` |

The mixed-client route used temporary loopback ports with the gateway accepting
protocols 755 through 777. Multiversion forwarded the Minecraft stream to an
offline Pumpkin Java listener. The notification checks used a separate
standalone Pumpkin instance.

## Results

- 89 Rust tests, 13 Python tests, both manual codec benchmarks, formatting,
  native and WASI Clippy, and the locked release build passed.
- All 85 built-in gateway diagnostics passed. Console commands worked after two
  plugin unload/load cycles. Configuration reload worked on the same port, an
  occupied replacement port preserved the running configuration, and
  non-operators were denied access to configuration, diagnostics, and reload.
- The standalone notification probe passed show, dismiss, broadcast, and
  non-operator checks. Enabling notifications through reload worked, and a
  separate check confirmed the shared limit across show and dismiss commands.
- The release ZIP contained the documentation, license, config, metadata, and
  the tested WASM. Bundled Markdown links and SHA-256 checksums passed.

| Simulated client | Sustained play | Keepalive replies | Same-identity reconnect | Final smoke and reconnect |
| --- | ---: | ---: | --- | --- |
| Eagler v5 1.17 (755) | 120.000 s | 7 | Pass | Pass |
| Eagler v5 26.3 (777) | 120.002 s | 7 | Pass | Pass |
| Gaius tunnel 26.3 (777) | 120.001 s | 7 | Pass | Pass |
| Vanilla TCP 26.3 (777) | 120.001 s | 7 | Pass | Pass |

The November 27 RustSec scan used advisory database revision `c5279d0b0`.
It reported zero vulnerability entries, nine unsoundness warnings for
`heapless` 0.7.17, and one maintenance warning for `atomic-polyfill`.
The guest uses standard collections for structured logging. The flagged
dependencies remain in the lockfile. This audit covers the project's Rust
dependencies. [RustSec advisory database](https://rustsec.org/advisories/)

## Reproduce

Follow the [testing guide](../../../docs/TESTING.md) for local and host checks.
Run the mixed probe with `--sustain --seconds 120 --reconnect` and pass
`--port` and `--backend-port` for a route on custom ports. Omit
`--sustain` for the final smoke and reconnect sequence.

These results cover the tested host, protocol paths, and duration. Graphical
play with the saved clients, longer production-load testing, and a live GitHub
release workflow run remain outside this check.
