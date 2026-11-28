# EaglerXPumpkin

EaglerXPumpkin is a Rust WebSocket gateway for Pumpkin Minecraft 26.3. It ships
as a WASI Preview 2 plugin and includes a native CLI for development.

> [!WARNING]
> The gateway requires an offline-mode backend. Player names are self-reported.
> Restrict access to trusted users and run administrative commands from the
> server console.

## Install

From the repository root, build with Rust and the WASI Preview 2 target. The
release workflow pins Rust 1.100.0.

```sh
rustup target add wasm32-wasip2
./rust/build.sh
```

Copy `rust/dist/EaglerXPumpkin.wasm` into Pumpkin's `plugins/` directory. On
first load, the plugin creates `plugins/data/eaglerx-pumpkin/eagler.toml`.
The [setup guide](rust/README.md) covers permissions, the offline backend,
listener addresses, and reload commands. Use the
[example configuration](rust/eagler.example.toml) for available settings.

## Connect

| Client | Default connection for a local test |
| --- | --- |
| Eaglercraft | Use `ws://127.0.0.1:8081/` |
| Gaius 26.3 | Direct Connect to `127.0.0.1:25565`. Gaius opens the WebSocket tunnel on port `8081`. |
| Java TCP | Use `127.0.0.1:8081` to pass through the gateway, or connect directly to the Java listener. |

A standalone installation defaults to Minecraft protocol 777 (26.3). For
mixed Minecraft versions, route the gateway to Multiversion on loopback and set
both protocol bounds. The gateway selects the highest offered protocol in that
range for Eagler login. Multiversion translates the Minecraft stream. See the
[companion setup](rust/README.md#multiversion-companion-setup).

## Verified compatibility

A prior browser play test with Gaius 26.3 portable v0.4.0-c263 and Pumpkin
0.2.2+26.3-26.60 covered world loading, movement, chat, and breaking and placing
blocks.

The November 27, 2026 local checks used Pumpkin 0.2.2+26.3-26.60 and Multiversion
0.6.1. Simulated Eagler 1.17, Eagler 26.3, Gaius tunnel 26.3, and vanilla TCP
26.3 passed concurrent 120-second sessions and same-identity reconnects.
Graphical verification of individual Eaglercraft builds remains open. See the
[release checks](tests/results/2026-11-27-release-checks/README.md) and
[client compatibility matrix](tests/compatibility/README.md).

## Project layout

- `rust/crates/eagler-ws` contains the WebSocket codec and HTTP upgrade logic.
- `rust/crates/eaglerx-pumpkin` contains the plugin, native CLI, configuration,
  session handling, and shared networking runtime.
- `rust/tests` contains executable probes and Python tests.
- [Documentation](docs/README.md) links to setup, testing, and the roadmap.
- [Test evidence](tests/README.md) links to recorded results and client artifacts.

## Manual releases

On GitHub, open **Actions**, select **Manual release**, then choose **Run
workflow** on `main`. Enter a version and select a channel.

| Version input | Channel | Release tag |
| --- | --- | --- |
| `1.0.0` | stable | `v1.0.0` |
| `1.0.0` | beta | `v1.0.0-beta.1` |
| `1.0.0-alpha.2` | alpha | `v1.0.0-alpha.2` |

The workflow runs the Python suite, Rust tests, formatting checks, and native
and WASI Clippy before building. Live Pumpkin and client checks run separately.
Release assets include the WASM plugin, a ZIP with setup docs, example config,
license and build metadata, and `SHA256SUMS`. Verify the downloaded assets with
`sha256sum --check SHA256SUMS` from their directory.

The build embeds the chosen version. Stable runs verify the stamped source
tree, push the version bump to `main`, and tag the resulting commit. Beta and
alpha runs tag the selected source commit and publish a prerelease. Existing
tags and releases are rejected. If publishing fails after creating a tag, the
workflow attempts to clean up the tag and release. A stable version bump may
already be on `main` by that point.

## Attribution

The Eagler handshake is ported from
[lax1dude's EaglerXServer](https://github.com/lax1dude/eaglerxserver).
See [LICENSE](LICENSE) and the ported sources for copyright and license notices.
The former Java/Paper implementation is available in Git history.

This project is made with the help of artificial intelligence.
