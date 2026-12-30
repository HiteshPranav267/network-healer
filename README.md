# Network Healer

![The demo network drawn as a chart: the router in the middle, devices on rings around it, the internet above](docs/screenshot.png)

See your home network as a live chart, from your own laptop. One small program,
no admin rights, nothing installed on the router, and the page is only reachable
from the computer it runs on. (The picture is the built-in demo. Every device in
it is made up.)

## Run it

You need [Rust](https://rustup.rs). There are no ready-made downloads yet.

    cargo run --release                  # your own network
    cargo run --release -- --demo        # a made-up household
    cargo run --release -- --demo-outage # the same, with the internet down
    cargo run --release -- --demo-dns    # the same, with a dead DNS server
    cargo run --release -- --help

It opens your browser. Press Ctrl+C in the terminal to stop it.

Maker names come from IEEE's public list, which is not included here because
IEEE's terms do not clearly allow redistributing it. Press the button on the
page, or run `cargo run --release -- --get-makers`, to download it once (about
4 MB, with your system's `curl`).

## What it does

- Finds your network and lists what is on it: ping sweep plus the system's
  address table. Names come from mDNS, reverse DNS, NetBIOS and UPnP when a
  device offers one.
- Shows arrivals and departures as they happen.
- Measures delay, jitter and loss to your router and to the internet
  (1.1.1.1), and how fast DNS servers answer.
- Shows your laptop's Wi-Fi band, channel, signal and rates, and the access
  points your system can hear.

- Says what is wrong, with the numbers, the limit and how sure it is, and lists
  what it could not check.
- On Windows, if your DNS server fails or is slow, offers to change this
  laptop's DNS servers (Cloudflare by default, or Quad9 or Google), and to undo
  it. The offer appears only when a DNS fault is found.

![The diagnosis in the demo: a dead DNS server, and the offer to use another](docs/diagnosis.png)

## Ping one device

Pick a device on the chart or in the list, or type a private address, and press
**Ping**: one a second, live, with lost replies, lowest, median, highest and
jitter. It stops after 60, when you close the panel or pick another device.
Public addresses and whole-network (broadcast) addresses are refused. A device
that stays silent may still be there.

## Privacy and exposure

Press **Run the privacy check**. It shows which programs are connected to the
internet, which are listening for the network and whether the firewall lets
others in, firewall rules that allow a program on any port, who sees your DNS
lookups, what the router accepts, and the Wi-Fi encryption. It only reads, needs
no admin rights, and changes nothing. Windows is the only system it has run on.

![The privacy view in the demo, with a made-up laptop](docs/privacy.png)

The check runs only when you press the button, and sends:

| what | to | why |
|---|---|---|
| lookup of `whoami.akamai.net` | your DNS server | to learn which resolver really answers |
| reverse lookup of that resolver | your DNS server | to name it |
| lookup of one random made-up name | your DNS server | to see whether missing names are rewritten |
| `CHAOS TXT id.server` | 1.1.1.1 and 9.9.9.9 | to see whether the real server answers |
| TCP connections to ports 21, 22, 23, 53, 80, 443, 7547, 8080 | your router | what it accepts |
| one `GET /` | your router, if port 80 is open | is its page encrypted |
| UPnP search, description, `GetGenericPortMappingEntry` | your router | ports opened into your network |

The result lists your programs, so it is only given to a page opened with the
key, and it is never saved.

## History

The program writes one line a minute to `history.jsonl` in its data folder
(`%LOCALAPPDATA%\network-healer` on Windows,
`~/.local/state/network-healer` on Linux,
`~/Library/Application Support/network-healer` on macOS): pings sent and lost,
delay and jitter for the router and the internet, how many devices were there,
and which came or went, with their names and addresses. It is kept for 7 days
and never sent anywhere. The page draws the last hour, day or week; time when
nothing was measured is left as a break in the line. **Delete history** removes
the file. `--no-history` records nothing.

## Wi-Fi channels

The networks this laptop can hear, by band and channel, and whether another
channel would be clearly quieter. The program cannot change your router; you do
that in the router's settings. The list is what your system heard at its last
scan, so it can be short. Channel width is shown only where the system reports
it (macOS), so in 5 GHz a whole 80 MHz block is counted as shared.

## Building for release

`cargo build --release`. On 30 Dec 2026, with Rust 1.98.1 on Windows 11:

| System | Command | Size |
| --- | --- | --- |
| Windows x86-64 | `cargo build --release` | 1,318,912 bytes |
| Linux x86-64, static | `CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld cargo build --release --target x86_64-unknown-linux-musl` | 1,443,248 bytes |
| macOS | not built: needs Apple's linker. The code passes `cargo check` | none |

`.github/workflows/release.yml` would build all three on GitHub's machines. It
has never been run.

## Changing DNS

Nothing is changed unless you choose servers, read what will change, press the
button and accept Windows' administrator prompt. The old settings are saved to
a file first (`%LOCALAPPDATA%\network-healer\dns-undo.json`). If names cannot
be looked up afterwards, they are put back (Windows asks again). The Undo
button still works after a restart.

**This has not yet been run on a real computer.** The steps are tested against
a made-up one. Try `--demo-dns` to see them.

## What is sent where

Pings and name questions go to devices on your own network. Pings and DNS
questions (for `example.com`) go to 1.1.1.1, and DNS questions also to 8.8.8.8
and 9.9.9.9. If 1.1.1.1 ignores a ping, one TCP connection to it on port 443 is
tried. The maker list is fetched only when you ask. There is no telemetry and
the page loads nothing from the internet. After a DNS change, `example.com`,
`iana.org` and `wikipedia.org` are looked up to check it.

Only private address ranges are searched, at most 1022 addresses (a /22), with
about 100 probes a second at the most. Run it on networks that are yours.

## How the numbers are defined

- **Delay** is the median round trip over the last 60 pings (two minutes).
- **Jitter** is the average difference between one reply's delay and the next,
  after [RFC 4689, 3.2.5](https://www.rfc-editor.org/rfc/rfc4689#section-3.2.5),
  applied to round trips.
- **Loss** is the share of pings with no reply.
- **Internet limits** are TRAI's benchmarks for wireline broadband (QoS
  Regulations 2024, regulation 9(1)): latency 50 ms, packet loss 1 %, jitter
  40 ms. Loss is counted over up to 600 pings (20 minutes). Below 300 a
  result over the limit is only "low" confidence and the top line says "not
  sure yet". TRAI's latency is one way and ping is a round trip, so over 100 ms is
  "slow", 50 ms or less is within, and between the two the page says it cannot
  tell. TRAI also measures over far more packets, so read this as a yardstick.
- **Router limits** (20 ms, 5 % loss, 30 ms jitter) are my own heuristic, as
  are the Wi-Fi and slow-DNS ones.
- Anything not measured says so. It is never shown as 0.

## What is tested

Nothing here is formally proved.

| What | Windows 11 | Linux | macOS |
|---|---|---|---|
| Unit tests (`cargo test`, 88 on Windows, 86 on Linux) | pass | pass (musl build, run in WSL) | not run |
| DNS change, for real | never run | never run, switched off | never run, switched off |
| Real network: discovery, health, DNS | run on a home Wi-Fi | run in WSL's virtual network only | never run |
| Wi-Fi details | run, English Windows | parser tests only | parser tests only |
| Page | headless Edge, widths 320 to 1280 px, keyboard | not tried | not tried |
| Compiles | yes | yes (musl) | yes (`cargo check`) |

The readers for each system's command output are tested against made-up samples
in that layout. A passing test shows the sample is read correctly, not that
every version of every system prints it that way.

## Known limits

- Two copies running at once share the history file and may lose lines.
- IPv4 only. IPv6 DNS servers handed out by a network are left alone, and
  Windows may keep using them after a change.
- IP address conflicts are not detected.
- On Windows, the Wi-Fi panel understands English output only. Windows may also
  require location access for it; the page then says so.
- The list of nearby access points is whatever the system last scanned.
- A device that sleeps, or a phone saving power, can show as gone and come back.
- Phones using a private MAC address have no maker, and may appear as a new
  device if they change it.
- A guest network or "AP isolation" hides devices from each other.
- A VPN that takes over the default route with a private address would be
  scanned instead of your home. Use `--address` to choose.
- Maker lookup uses the 24-bit (MA-L) list only.
- Anyone else logged in to the same computer can open the page. Changing
  settings also needs the key in the address the program opened.

## What I learned

Notes are in [docs/notes.md](docs/notes.md).

The earlier version, a Python agent for a Raspberry Pi, is in the git history
under the tag `pi-version`.
