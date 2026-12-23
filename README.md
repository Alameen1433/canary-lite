# canary-lite

[![CI](https://github.com/Alameen1433/canary-lite/actions/workflows/ci.yml/badge.svg)](https://github.com/Alameen1433/canary-lite/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/Alameen1433/canary-lite?label=release)](https://github.com/Alameen1433/canary-lite/releases/latest)

A minimal self-hosted canary token server, written in Rust.

A canary token is a unique URL that nobody has a reason to open. Plant one
somewhere private, such as a password file, a wiki page or a backup. If it is
ever opened, someone is looking where they shouldn't, and you get a Discord
alert with the time, IP address and user agent. A token can also be a Word
document that sets off the alert when it is opened.

## Download

Choose the archive for your machine from the [latest release][latest].
Download links become available when the first release is published.

| Platform | Download |
|---|---|
| Linux x86-64 | [canary-lite-linux-x86_64.tar.gz][linux-x64] |
| Linux ARM64 | [canary-lite-linux-arm64.tar.gz][linux-arm] |
| macOS Apple Silicon | [canary-lite-macos-arm64.tar.gz][mac-arm] |
| macOS Intel | [canary-lite-macos-x86_64.tar.gz][mac-x64] |
| Windows x86-64 | [canary-lite-windows-x86_64.zip][win-x64] |

Compare the archive's SHA-256 hash with [SHA256SUMS][hashes] before extracting.
Use `sha256sum` on Linux, `shasum -a 256` on macOS or `Get-FileHash` in PowerShell.

Extract the archive and open a terminal in the extracted folder. Run
`./canary-lite --version` and `./canary-lite demo` (use `.\canary-lite.exe`
in PowerShell). To run the server, set the [environment variables](#settings)
in your shell and run `./canary-lite serve`. The binary does not read `.env`.

[latest]: https://github.com/Alameen1433/canary-lite/releases/latest
[linux-x64]: https://github.com/Alameen1433/canary-lite/releases/latest/download/canary-lite-linux-x86_64.tar.gz
[linux-arm]: https://github.com/Alameen1433/canary-lite/releases/latest/download/canary-lite-linux-arm64.tar.gz
[mac-arm]: https://github.com/Alameen1433/canary-lite/releases/latest/download/canary-lite-macos-arm64.tar.gz
[mac-x64]: https://github.com/Alameen1433/canary-lite/releases/latest/download/canary-lite-macos-x86_64.tar.gz
[win-x64]: https://github.com/Alameen1433/canary-lite/releases/latest/download/canary-lite-windows-x86_64.zip
[hashes]: https://github.com/Alameen1433/canary-lite/releases/latest/download/SHA256SUMS

## Try the offline demo

![A rotating terminal globe follows simulated visits to Northstar’s files as the incident timeline fills in.](docs/demo.gif)

```sh
cargo run --locked -- demo
```

Follow 34 seconds of activity on a fictional company drive. Watch what
happens when a Slack preview fetches a link three seconds before a browser
does. Both visits count. The preview triggers an alert and the browser visit
waits for the cooldown to end.

The demo runs the real visitor classifier and alert rules against an in-memory
SQLite database. The files, locations and visits are fictional. It never opens
your configured database, creates documents or contacts Discord.

Use a UTF-8 terminal at least 78 columns by 23 rows. Press **Space** to pause
or resume, **← / →** to step between visits, **+ / −** to change speed,
**R** to replay and **Q** to quit. For a plain transcript, run
`canary-lite demo --plain`. Piping the output also selects this mode.

## Docker setup

You need Docker with Compose, and a Discord webhook (Channel settings >
Integrations > Webhooks).

```sh
cp .env.example .env    # then set DISCORD_WEBHOOK_URL
docker compose up -d    # the first build takes several minutes
docker compose exec canary canary-lite test-alert
```

## Usage

```sh
docker compose exec canary canary-lite create --note "AWS keys file on the NAS"
docker compose exec canary canary-lite list
docker compose exec canary canary-lite hits 1
docker compose exec canary canary-lite revoke 1
```

`create` prints the URL to plant. Opening it shows an ordinary "404 Not Found"
page. Revoking a token keeps its history but ignores later visits.

Use the ID from `list` with `canary-lite hits <id>` to see every stored visit,
newest first. Each row shows the UTC time, IP address, likely kind of visitor and
user agent (`-` if absent). Expired visits are gone. Visits over the storage
limit appear only as a total.

Don't paste a token URL into a chat app: its link preview may set off the token.

### Document tokens

```sh
docker compose exec -T canary canary-lite create --docx --note "HR folder" > salaries.docx
```

The Word footer uses an `INCLUDEPICTURE` field and a linked image pointing to
the same token URL. Readers that load external images can trigger an alert on
open without a click. Every `.gif` path returns a transparent 1×1 GIF with
caching disabled, even for revoked or unknown tokens. Older documents with
plain URLs still record visits and receive the original 404 response.

Upgrade the server before generating new documents. Keep `-T` in the Docker
command to avoid corrupting the file.

| Program | Result |
|---|---|
| ONLYOFFICE 10 on Linux | Requested the footer GIF on open in a local test |
| Microsoft Word | Not tested. Protected View is expected to block it until editing is enabled |
| LibreOffice, Google Docs, phone previews | Not tested |

Edit the text to suit the place you plant it, then test the edited copy: some
programs replace the linked picture with an embedded one when saving. Anyone who
inspects the file can find the URL.

### Settings

| Variable | Default | Purpose |
|---|---|---|
| `DISCORD_WEBHOOK_URL` | required | Where alerts go. Treat it like a password |
| `BASE_URL` | required | Public address, used to print token URLs |
| `TRUSTED_PROXIES` | none | Address ranges allowed to set `X-Forwarded-For` |
| `HIT_RETENTION_DAYS` | `90` | How long hits are kept |
| `BIND_ADDRESS` | `127.0.0.1:8080` | Address to listen on (the image uses `0.0.0.0:8080`) |
| `DATABASE_PATH` | `canary.db` | SQLite file (the image uses `/data/canary.db`) |

### Going public

Compose publishes the server on `127.0.0.1:8080` only. To expose it, run a
reverse proxy such as Caddy or nginx on the same machine to provide HTTPS, and
have it set `X-Forwarded-For`. Then:

1. Set `BASE_URL` to the public `https://` address.
2. Find the range the proxy's connections appear to come from:
   `docker network inspect canary-lite_default`, under "Subnet".
3. Set `TRUSTED_PROXIES` to that range and run `docker compose up -d`.

Keep port 8080 itself private when you do this. Anyone who can reach it
directly through a trusted range can fake their IP address.

**Rootless Podman** makes every visitor appear to have the container network's
own address, so use the setup above if you want real IPs there.

## How alerts behave

- The first hit on a token alerts within about a second.
- Further hits on that token are held for 5 minutes, then sent as one summary.
- At most 20 alerts are sent per minute overall. Extra ones wait their turn.
- Failed alerts are retried until Discord accepts them, including after a
  restart. A crash at the wrong moment can repeat an alert, but not lose it.
- Each token stores up to 10 hits per minute. Hits above that are only counted,
  so nobody can fill your disk.

## Limitations

- Link previewers, scanners and crawlers trigger tokens too. Alerts say what kind
  of visitor it probably was, but user agents are easy to fake, so this is only a
  hint. No visit is ever ignored because of it.
- An IP address may belong to a VPN, a proxy or a shared network. It is a clue,
  not an identity.
- Token URLs are stored unencrypted so that `list` can show them. Anyone who can
  read the database can see your tokens and hits.
- Opening an active token writes to the database before replying. Someone
  measuring response times very carefully might notice.
- There is no protection against floods of traffic beyond the limits above.
  Leave that to the reverse proxy.
- An alert that can't be delivered before its hits expire is deleted with them.

## Privacy

Each hit stores an IP address, a user agent and the time. In many places,
including the EU, an IP address counts as personal data, so you may have legal
duties as the operator.

- Hits are deleted after `HIT_RETENTION_DAYS`, checked hourly. Backups are not.
- Alerts copy the same details to Discord, where this setting has no effect.
- The application's logs contain token IDs only, never IP addresses, token URLs
  or request paths. Your reverse proxy probably does log these.

## Development

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

To run it without Docker, set the variables above and use `cargo run -- serve`.
The binary does not read `.env` itself.

| File | Contents |
|---|---|
| `src/cli.rs` | Commands and settings |
| `src/demo/` | Offline scenario, globe and replay controls |
| `src/server.rs` | The HTTP handler |
| `src/client_ip.rs` | `X-Forwarded-For` rules |
| `src/db.rs` | All SQL, including which alert is due next |
| `src/alert/` | Alert worker and Discord client |
| `src/retention.rs` | Deletes old hits |
| `src/docx.rs`, `src/docx/` | Builds document tokens |
| `src/token.rs` | Token secrets and notes |
| `src/visitor.rs` | Guesses the kind of visitor |

### Publishing a release

Push a stable tag matching the package version in `Cargo.toml`, such as
`v0.1.0`. The release workflow runs CI and tests each optimized binary with
`--version` and `demo --plain`. Once all checks pass, it publishes the five
archives, `SHA256SUMS` and generated release notes to GitHub Releases.

## Credit

The idea comes from [Canarytokens](https://canarytokens.org) by Thinkst, which
offers many more token types and a free hosted service. This is a small,
independent learning project that is not affiliated with Thinkst.

## Licence

[MIT](LICENSE)
