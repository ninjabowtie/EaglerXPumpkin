# Testing and debugging

Run the commands below from the repository root unless indicated otherwise.
The Rust crates and probe scripts live in `rust/`. The
[test evidence index](../tests/README.md) links to results and client inventories.

## Local checks without Pumpkin

The workspace defaults to `wasm32-wasip2`. Use the native host target to execute
Rust tests, including the integration tests that bind local loopback sockets:

```sh
cd rust
host_target=$(rustc -vV | sed -n 's/^host: //p')
cargo fmt --all -- --check
cargo test --locked --workspace --target "$host_target"
cargo clippy --locked --workspace --all-targets --target "$host_target" -- -D warnings
cargo clippy --locked --lib -p eaglerx-pumpkin --target wasm32-wasip2 -- -D warnings
cd ..
python3 -m unittest discover -s rust/tests
./rust/build.sh
```

The [November 27 release checks](../tests/results/2026-11-27-release-checks/README.md)
passed 89 Rust tests and 13 Python tests on Apple Silicon macOS with Rust 1.100.0.
Rust tests cover WebSocket and TCP framing, compression, configuration reload,
runtime limits, and session behavior. Session regressions exercise game
protocols 755 through 777 with compression disabled or with thresholds of 1
and 256 bytes. Coverage includes handshake and Login Start injection, Login
Acknowledged for protocol 764 and later, profile-stage buffering, and
bidirectional relay. Malformed requests, backend login failures, and unsupported
versions are covered separately. These simulated packets do not establish
real-client gameplay compatibility for every admitted protocol.

The `eagler-ws` frame codec micro-benchmark (`frame_codec_micro_benchmark`) times
masked-client decoding and server-reply encoding for payloads from 64 B through
256 KiB. It reports payload throughput and mean time per iteration. Two
manual benchmarks measure coalesced WebSocket and Minecraft packet decoding.
Run them separately from `rust/`.

```sh
host_target=$(rustc -vV | sed -n 's/^host: //p')
cargo test --locked --release --workspace --target "$host_target" \
  coalesced_batch_benchmark -- --ignored --nocapture
```

These timings cover codec work in memory. The
[dev review](../rust/tests/results/dev-review/README.md) records an earlier
benchmark and explains its scope.

The real-socket integration suite also answers a static MOTD query over a live
WebSocket and checks that the response carries the built-in EaglerXPumpkin
server icon as a boolean JSON flag followed by a separate 16384-byte RGBA
binary frame. Custom PNG data URI overrides and no-icon queries are also covered. See the
[MOTD and animations](../rust/README.md#motd-and-animations) section for the
icon behaviour and the `motd_icon` override.

Python tests cover release-input handling, deadline behavior, and rejection
checks that distinguish a peer close from a timeout. They need no running
server. The manual release workflow runs the full Python suite and the Rust
checks. Run the live probes separately against a Pumpkin instance.

## Live test setup

Start the offline Pumpkin and gateway installation described in the
[Multiversion setup](../rust/README.md#multiversion-companion-setup). The
default probe route is gateway `127.0.0.1:8081`, Multiversion on port 25565,
and Pumpkin on port 25566. Enable client protocols 755 through 777 in the gateway.
The 1.17 probe requires translation; standalone exact-777 mode cannot run it.

The probes default to `--host 127.0.0.1 --port 8081`. When the gateway's
`backend_port` differs from 25565, pass it as `--backend-port` to the mixed
runner or the individual Gaius probe. Use distinct `--name` values for
concurrent individual probes.

## Individual protocol probes

```sh
python3 rust/tests/probe_1_17.py --seconds 30
python3 rust/tests/probe_26_3.py --transport eagler
python3 rust/tests/probe_26_3.py --transport gaius
python3 rust/tests/probe_26_3.py --transport vanilla
```

The 1.17 probe implements protocol 755 play packets only. The 26.3 probe uses
protocol 777 and supports Eagler packet bodies, Gaius `/tunnel` streams and
vanilla TCP through the gateway. The vanilla mode is a simulated TCP client,
not a launched graphical Java client.

Each probe requires login, teleport acknowledgement, chunks, its own unique
chat marker echo and a keepalive reply. The 26.3 modes also complete
configuration/registry exchange. `--json-output PATH` saves a successful play
result; the parent directory must exist. Failure details go to the process
output and the exit status is nonzero. These checks verify that client replies
were sent; they do not inspect a separate server acknowledgement of each reply.

Negotiation checks against the 755–777 configuration:

```sh
python3 rust/tests/probe_1_17.py --handshake-only --protocol 777 --offer 755 776 777
python3 rust/tests/probe_1_17.py --handshake-only --protocol 776 --offer 755 776
python3 rust/tests/probe_1_17.py --expect-mismatch --offer 754
```

`--protocol` specifies the expected selection; the probe fails on a different
selection. `--expect-mismatch` requires a version-mismatch response and stops
before login. Non-755 protocols are allowed for these negotiation-only checks.

## Mixed sessions, sustained play and reconnects

```sh
python3 rust/tests/probe_compatibility.py \
  --output-dir tests/results/NEW-SMOKE-RUN
python3 rust/tests/probe_compatibility.py --sustain --seconds 120 --reconnect \
  --output-dir tests/results/NEW-SUSTAINED-RUN
```

Choose a new directory for each invocation; the runner refuses an existing
output directory. Set `--port` to the gateway port and `--backend-port` to the
gateway's configured backend port when testing with custom ports. The runner
starts four distinct offline identities concurrently:
Eagler 755, Eagler 777, Gaius tunnel 777 and vanilla TCP 777. It saves per-case
JSON/log files and `summary.json`, and exits nonzero on any failed case or
process deadline. `--seconds` bounds each play phase after login.

Without `--sustain`, clients finish when all smoke assertions pass. With it,
they continue receiving packets and replying to keepalives for the full play
duration. `--reconnect` waits until all first sessions close, then repeats smoke
checks with the same identities and a 30-second play budget per case. Result
JSON includes measured play duration, packet counts and keepalive replies.

## Listener health and malformed input

After creating a result directory, record a separate listener check:

```sh
python3 rust/tests/soak_26_3.py --clients 0 --fuzz-clients 1 --seconds 20 \
  --motd-interval 5 --json-output tests/results/NEW-SUSTAINED-RUN/listener-health.json
```

The legacy soak tool also supports `--clients N` for concurrent simulated 26.3
Eagler/Gaius players. Its fuzz workers cycle through six malformed-input vectors;
inspect the `fuzz_vector_0` through `fuzz_vector_5` counters to confirm coverage.
A silent socket timeout is a failed peer-close check, and an MOTD query must
receive a text frame. Connection failures are not successful fuzz rejections.
It prints periodic/final counters and saves failures as well as successes when
`--json-output` is supplied. Its output directory must already exist.

The recorded listener phase ran after the sustained sessions, not during them.
The legacy tool's combined game-client/fuzz mode has not been validated by the
new recorded run. MOTD queries are observed for up to five seconds, so use the
static MOTD or an animation close age within that window for this health check.
Allow for the gateway's per-address rate limit when increasing fuzz/query load;
refused connections must not be mistaken for malformed-packet handling.

## Pumpkin commands and notifications

Use a separate loopback Pumpkin instance for reload and lifecycle checks.
From its console, run `eaglerxpumpkin info`, `eaglerxpumpkin info stats`,
`eaglerxpumpkin info config`, and `eaglerxpumpkin test`. Change a setting
in `eagler.toml` and run `eaglerxpumpkin reload`. Confirm the setting took
effect, then reconnect. Try a listener port occupied by another local service
and verify the old listener and configuration stay active. Restore the config
and confirm commands work after unloading and loading the plugin.

Run the notification probe with a local Pumpkin binary and the built plugin.
It creates a temporary host and world, exercises badge show, update and
dismiss, and checks that an ordinary player cannot send or hide badges.

```sh
RUST_LOG=info python3 rust/tests/probe_notifications.py \
  --pumpkin-binary /path/to/pumpkin-server \
  --artifact rust/dist/EaglerXPumpkin.wasm \
  --output-dir /tmp/NEW-badge-test
```

## Evidence and outstanding checks

- [November 27 release checks](../tests/results/2026-11-27-release-checks/README.md).
- [Client inventory and compatibility matrix](../tests/compatibility/README.md).
- [Mixed smoke results](../tests/results/2026-11-18-mixed-clients/README.md).
- [120-second sessions, reconnects and follow-up health/fuzz results](../tests/results/2026-11-18-mixed-sustained/README.md).
- [Run template](../tests/templates/run.md) for exact versions, source/binary
  hashes, configuration, commands, timestamps, failures and limitations.

The November 27 run identified the gateway, Pumpkin and Multiversion binaries
by SHA-256. The November 18 run also passed a separate listener phase with
four MOTD queries and ten malformed attempts across all six vectors. That
earlier run did not record the translator binary in use.

Graphical verification of individual Eaglercraft builds remains open. The
[roadmap](PUMPKIN_PORT_PLAN.md) tracks world rendering, interaction, skins,
optional UI, longer measurements, golden captures, and graphical Java checks.
