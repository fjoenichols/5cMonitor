# 5cMonitor

A small, faint card for Windows 11 and macOS that shows how hard your computer is working, without getting in the way.

![The 5cMonitor card at rest, and sharpened under the pointer, with sample readings](assets/screenshot.png)

- **CPU, RAM, GPU, GPU temperature, drive space, disk latency and ping** to start with
- **17 more to pick from,** including network speed, drive health, unexpected shutdowns and the busiest app
- 60-second graphs, updated every second
- **Stays out of the way:** it sits on your desktop, behind your windows, and clicks pass straight through
- **There when needed:** press **Ctrl+Alt+M** (**Control+Option+M** on a Mac) to bring it in front, and again to send it back
- **Light:** measured at under 0.1% CPU and about 29 MB of memory on a Ryzen 5 3600X, and
  under 0.1% and about 25 MB on an M2 Pro
- **Private:** none of your readings leave your computer, and it needs no admin rights. It pings `1.1.1.1` to test your
  connection every 5 seconds, which you can change or turn off
- **Prometheus endpoint**, off unless you switch it on, with optional password, HTTPS and mTLS

> **On Windows, AMD and Intel graphics are new, and only tested on an NVIDIA card so far.** Please
> [open an issue](https://github.com/fjoenichols/5cMonitor/issues) if a number looks wrong. They use Windows' own
> readings, the ones in Task Manager. Some graphics report no temperature, so that row shows `–`.
> Graphics built into the processor count the memory they borrow from the PC as VRAM.
> With two graphics cards, NVIDIA's is shown, or else the one with the most memory of its own. A laptop card
> that's idle isn't asked for its temperature, so that it can sleep.
>
> There's no CPU temperature, because Windows can't read it without a kernel driver.

## Install

### Windows

1. Download the zip from [Releases](https://github.com/fjoenichols/5cMonitor/releases).
2. Unzip it somewhere permanent, not your Downloads folder. **It starts with Windows from there**, unless you
   turn that off in its tray menu.
3. Run `5cMonitor.exe`.

**It isn't code-signed yet**, so Windows may warn you about an unknown app, and Smart App Control will
probably block it if you have that on. Please don't turn Smart App Control off just for this. You can check
your download against the `.sha256` file on the release page, or build it yourself.

### Mac

You need a Mac with Apple silicon and macOS 13 or later.

1. Download the `mac-arm64` zip from [Releases](https://github.com/fjoenichols/5cMonitor/releases).
2. Unzip it and move **5cMonitor** to your Applications folder. **It opens at login from there**, unless you turn
   that off in its menu.
3. Open it. There's no Dock icon: look for the three bars in the menu bar.

**It isn't signed with an Apple developer certificate yet**, so macOS blocks it the first time. To allow it, go to
**System Settings > Privacy & Security** and choose **Open Anyway**.

macOS may ask whether 5cMonitor can find devices on your local network. It pings your router, to tell a problem at
home from one on the internet. If you refuse, everything else still works.

## Use

- **Ctrl+Alt+M**, or a click on the tray icon, brings the card in front of your windows and sends it back.
- On the desktop it's faint, and sharpens when you point at it.
- **Right-click the tray icon** (on a Mac, click the menu bar icon) to move or hide the card, edit settings, stop it starting with your computer, or quit.
- On a Mac, a warning sign in the menu bar means 5cMonitor has something to tell you. Click it to read it.
- A number turns **amber** when it needs a look, such as a drive over 90% full.
- **To choose what's on the card,** pick **Edit settings** from that menu. Remove the `#` in front of a line in
  the `show` list to add it, and move lines to reorder them. Changes apply when you save.
  If there's a mistake in the file, 5cMonitor tells you and keeps your last working settings.

The hotkey, opacity and amber levels are in the same file. A few lines worth explaining:

| Line | What it means |
|---|---|
| `space` | Your fullest fixed drive. On a Mac, free space is counted as Finder does |
| `latency` | Your slowest disk's average response over the last 10 seconds |
| `ping` | Time to reach `ping_target`. If it fails, it says whether your router or the internet is out of reach |
| `loss` | Pings lost over the last 5 minutes. With a long `ping_interval`, one lost ping counts for more |
| `disk` | Your busiest disk's active time, not how full it is |
| `throttle` | "OK", or the speed your CPU is held to by heat or power limits |
| `commit` | Memory promised to apps. Apps start failing when it runs out, even with RAM free |
| `web` | "down" means no answer within 5 seconds, or an error page |
| `backup` | Age of the newest file in `backup_folder` or any folder inside it |

A few lines differ on a Mac:

| Line | On a Mac |
|---|---|
| `disk`, `commit` | Not available, because macOS doesn't report them |
| `temp` | The hottest spot on the GPU. Apple doesn't document it, so a new Mac may show `–` at first |
| `vram` | Memory the GPU is using, out of the Mac's RAM, which it shares |
| `throttle` | "OK", or "Hot" once macOS slows the Mac down |
| `top_cpu`, `top_ram` | Only your own apps, not macOS itself |
| `services` | Labels from `launchctl list`, such as `homebrew.mxcl.postgresql@17` |

### Prometheus

Right-click the tray icon and tick **Prometheus endpoint**. The metrics are then at
<http://127.0.0.1:15055/metrics>:

```yaml
scrape_configs:
  - job_name: 5cmonitor
    static_configs:
      - targets: ["127.0.0.1:15055"]
```

Names start with `fivecmonitor_`, because Prometheus doesn't allow a leading digit. Each disk is listed
separately. For example:

| To see | Query |
|---|---|
| CPU load in % | `fivecmonitor_cpu_utilization_ratio * 100` |
| Disk load in % | `rate(fivecmonitor_disk_busy_seconds_total[1m]) * 100` |
| Read IOPS | `rate(fivecmonitor_disk_reads_total[1m])` |
| Download in bytes per second | `rate(fivecmonitor_network_receive_bytes_total[1m])` |

The busiest apps (`top_cpu` and `top_ram`) are never exported, because app names are private.

#### Letting another computer read it

By default only this PC can. To change that, set `endpoint_address = "0.0.0.0:15055"` in the settings file
and allow it through your firewall. **It then won't start without a password or mTLS**,
and it tells you what's missing.

**With a password:** right-click the tray icon and pick **Set endpoint password...**. Only a salted hash is
saved. Set `endpoint_tls_cert` and `endpoint_tls_key` as well, or others on your network could read the password.

```yaml
scrape_configs:
  - job_name: 5cmonitor
    scheme: https
    basic_auth:
      username: prometheus
      password_file: /etc/prometheus/5cmonitor-password
    tls_config:
      ca_file: /etc/prometheus/ca.crt
    static_configs:
      - targets: ["my-pc:15055"]
```

**With a client certificate (mTLS):** set `endpoint_client_ca` too. Only clients with a certificate signed by
that CA get in.

```yaml
scrape_configs:
  - job_name: 5cmonitor
    scheme: https
    tls_config:
      ca_file: /etc/prometheus/ca.crt
      cert_file: /etc/prometheus/client.crt
      key_file: /etc/prometheus/client.key
    static_configs:
      - targets: ["my-pc:15055"]
```

With both a password and mTLS, clients need both. Certificates are read when the endpoint starts, so untick
and tick **Prometheus endpoint** after renewing them.

**To uninstall:** untick **Start with Windows** or **Open at login**, choose **Quit**, then delete the app and
`%APPDATA%\5cMonitor`, or `~/Library/Application Support/5cMonitor` on a Mac.

## Build

You need [Rust](https://rustup.rs) and the Microsoft C++ build tools, or Xcode's command line tools on a Mac.

    cargo test
    cargo build --release

On a Mac, `scripts/package.sh target/release/5cMonitor v0.2.0` then makes the app, in `dist`.

If linking fails with `LNK1104`, the folder's path is too long: move the project somewhere shorter.
`cargo test live -- --ignored --nocapture` prints real readings from your computer.
Windows-only code is in `src/windows`, and Mac-only code in `src/mac`.

[CONTEXT.md](CONTEXT.md) defines the project's terms, and [docs/adr](docs/adr) records its design decisions.

To release a version, set it in `Cargo.toml`, commit, and push a matching tag such as `v0.1.0`. GitHub builds a
draft release to check and publish. After changing dependencies, run `python scripts/third_party_notices.py`.

## Why "5c"?

My last name is Nichols. 5cMonitor is the first in a series of small apps meant to make computing more
enjoyable.

[MIT licence](LICENSE) © F. Joe Nichols
