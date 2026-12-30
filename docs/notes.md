# Notes

## Stage 1

### How a laptop finds its neighbours (worked example)

Say the laptop is `192.168.1.23/24` and the router is `192.168.1.1`.

1. `/24` means the first 24 bits name the network, so the network is
   `192.168.1.0` and the hosts are `.1` to `.254`: 2^(32-24) - 2 = 254.
2. To send anything to `192.168.1.40`, the laptop first needs its hardware (MAC)
   address. It asks everyone on the link "who has .40?" (ARP). The owner answers
   and the operating system writes the pair into its neighbour table.
3. So we ping all 254 addresses. A device may ignore the ping, but it cannot
   ignore ARP and still be on the network. Afterwards we read the table.

| address | ping | table | what we say |
|---|---|---|---|
| .1  | 2 ms     | reachable   | here |
| .40 | silent   | reachable   | here, ignores ping |
| .41 | silent   | stale       | not confirmed |
| .42 | silent   | unreachable | nobody |

The table needs no admin rights to read. Sending raw ARP packets would.

A MAC whose first byte has bit `0x02` set is "locally administered": phones
make one up for privacy. `da` = 1101 1010, the bit is set, so the maker is
hidden. `d8` = 1101 1000, it is clear, so the first three bytes name a maker.

### Jitter (worked example)

Definition used: RFC 4689, section 3.2.5: the absolute difference between the
delays of two consecutive *received* packets, |D(i) - D(i-1)|. The RFC talks
about one-way forwarding delay. We only have round trips (ping), so this is
jitter of the round trip, averaged over the window.

Pings: 4, 6, 5, 12, lost, 4 ms.
Received: 4, 6, 5, 12, 4. Steps: 2, 1, 7, 8. Jitter = 18 / 4 = **4.5 ms**.
Loss = 1 of 6 = 16.7 %. With fewer than two replies jitter is "not measured",
which is not the same as 0.

### Here, not confirmed, gone
A device is **here** if it answered a ping or the system has just confirmed its
address. **Not confirmed** means only an old table entry says so. It is **gone**
after two sweeps in a row without it, so one dropped packet raises no alarm.

A trap met while building: the address table remembers a router for a while
after it dies, so "it is in the table" cannot excuse a router that used to
answer ping and stopped. There is a test for it in `src/monitor.rs`.

### The chart
Router in the middle, the internet at the top. The ring a device sits on is its
ping delay from this laptop (median of the last five), not its place in the
house. Each device keeps its number, and with it its direction.

### Rust and C++, as they come up

| Rust | closest C++ | difference that matters |
|---|---|---|
| `Option<f64>` | `std::optional<double>` | you cannot read the value without handling "nothing" |
| `Result<T, E>` and `?` | `std::expected`, or exceptions | errors are return values; `?` returns early |
| `&str` / `String` | `std::string_view` / `std::string` | the compiler checks the view does not outlive the string |
| `Vec<T>`, `&[T]` | `std::vector`, `std::span` | indexing is bounds checked |
| `Arc<Mutex<State>>` | `shared_ptr` + `mutex` | the data is inside the mutex, so you cannot forget to lock |
| `thread::spawn(move \|\| ..)` | `std::thread` with a lambda | the compiler rejects data races |
| `#[cfg(windows)]` | `#ifdef _WIN32` | works on whole items, checked syntax |
| `unsafe { .. }` | ordinary C++ | marks the few lines the compiler cannot check |
| `#[derive(Serialize)]` | code generator / macros | writes the JSON code for a struct |
| `impl Drop` | destructor | same idea (RAII) |

### Why the page cannot lie in the old ways
- One live stream carries the whole picture, numbered. There is no second
  request that could arrive late and overwrite a newer answer.
- A health state starts as "unknown" and only a measurement changes it.
- If messages stop, the page says how old its picture is.

### Check yourself
1. Why does a ping sweep help find a device that never answers ping?
2. A host shows 10, 30, lost, 30 ms. What are the loss and the jitter?
3. Why does the server check the `Host` header although it only listens on
   127.0.0.1?

## Stage 2

### The rule engine (worked example)

`diagnose()` in `src/diagnose.rs` takes numbers in and gives sentences out. It
does not ping, read the clock or touch a file, so a test can hand it any house
it likes.

Say the pings to 1.1.1.1 gave: 30 lost of the last 300, median 120 ms, jitter
12 ms, and the router is fine.

| check | measured | limit | goes to |
|---|---|---|---|
| loss | 30 of 300 = 10 % | 1 % | findings, medium confidence |
| delay | 120 ms round trip | over 100 ms | findings, medium |
| jitter | 12 ms | 40 ms | "checked and within limits" |

Change one thing, the router now loses packets too, and both internet findings
drop to **low**: the trouble may start at your own Wi-Fi.

Every check ends in one of three lists: findings, within limits, or not
checked. A missing number can only reach the third.

### TRAI's limits, and why delay needs care

Source: The Standards of Quality of Service of Access (Wirelines and Wireless)
and Broadband (Wireline and Wireless) Service Regulations, 2024 (06 of 2024),
dated 2 August 2024, **regulation 9(1)**, table serials (ii), (iii) and (vi):
[gazette PDF](https://www.trai.gov.in/sites/default/files/2024-10/Regulation_02082024.pdf),
page 105.

| parameter | benchmark |
|---|---|
| latency | at most 50 ms |
| packet drop rate | at most 1 % |
| jitter | at most 40 ms |

The [2026 amendment](https://www.trai.gov.in/sites/default/files/2026-12/Regulation_01122026.pdf)
changes other rows of that table, not these three.

The numbers match what you gave. What differs is how they are measured
(Schedule-I, 6.2):

| | TRAI | this program |
|---|---|---|
| latency | median **one-way** delay, UDP test packets | ping **round trip** |
| loss | 90th percentile over test calls, at least 1000 packets | 60 pings |
| jitter | mean deviation of one-way delay | RFC 4689 steps of the round trip |
| when and where | busiest hour, across a service area | two minutes, one home, through Wi-Fi |

So a finding is a yardstick, never proof that a provider broke the rule, and
internet findings are never "high" confidence.

One-way delay cannot be got from a round trip, but it can be bounded:

    round trip = there + back
    round trip <= 50 ms   ->  there <= 50 and back <= 50     within
    round trip > 100 ms   ->  at least one of them > 50      over
    in between            ->  cannot tell

The router limits (20 ms, 5 %, 30 ms) are my heuristic. TRAI says nothing about
the hop inside your home, and the page says "heuristic".

**Loss and sample size.** In 60 pings the smallest loss you can see is 1.7 %,
already over 1 %. So loss has its own longer count, the last 600 pings (20
minutes), and:

| pings so far | lost | verdict |
|---|---|---|
| 60 | 2 (3.3 %) | finding, **low**: too small a sample |
| 299 | 4 (1.3 %) | finding, **low** |
| 300 | 3 (1.0 %) | within the limit |
| 300 | 4 (1.3 %) | finding, medium |
| any | 1 | one lost ping is never a finding |

A caution about 300: a link losing exactly 1 % still shows 4 or more lost in
300 pings about 35 % of the time (Poisson with mean 3). 300 clean pings do show
loss is under 1 % (the "rule of three"), but proving it is over needs about 7
lost. So "medium", never "high".

### Apply, check, roll back (worked example)

The laptop is on automatic DNS from a router whose DNS server has died.

| step | what happens | the undo record |
|---|---|---|
| 1. plan | read the adapter: manual servers = none | none |
| 2. you agree | read again; stop if it differs from what you saw | none |
| 3. save | write `before = none, after = 1.1.1.1, 1.0.0.1` and flush | on disk |
| 4. change | Windows' own admin prompt, then `Set-DnsClientServerAddress` | on disk |
| 5. check | read back; ask 1.1.1.1 directly; look up 3 names, 2 must work | on disk |
| 6a. passes | done, Undo button shown | kept |
| 6b. fails | second prompt, `-ResetServerAddresses`, read back | removed once it matches |

Why this order:
- Saved **before** changing, so a crash at step 4 or 5 still leaves a way back.
- A second change is refused while a record exists, or it would overwrite your
  original settings with the first new ones.
- The record is deleted only after the system shows the old settings again. If
  you refuse the second prompt, it stays, and so does the button.
- The record is a file anything running as you can edit, and its contents end
  up in a command run as administrator. So the interface ID must look exactly
  like a GUID and every server must parse as an address, or nothing runs.

"Automatic" and "typed in by hand" look the same in `ipconfig`. The registry's
`NameServer` value holds only hand-set servers, so that is what is read.

### Rust and C++, as they come up

| Rust | closest C++ | difference that matters |
|---|---|---|
| `trait Runner` | abstract class with pure virtual functions | implemented outside the type (`impl Runner for Fake`), no inheritance of data |
| `&dyn Runner` | `Runner&` with a vtable | the `dyn` makes the run-time dispatch visible |
| `Box<dyn Runner>` | `std::unique_ptr<Runner>` | same ownership idea |
| `trait Runner: Send + Sync` | a comment saying "thread safe" | the compiler enforces it |
| `enum Outcome { Stuck(String), .. }` | `std::variant` | `match` must handle every case |
| `impl FnOnce() + Send + 'static` | a moved-from `std::function` | may be called once; may not borrow locals that could die |
| `AtomicBool::swap` | `std::atomic<bool>::exchange` | same; used as "only one change at a time" |
| `cfg!(test)` | `#ifdef UNIT_TEST` | the real admin call returns an error in tests |

### What has not been tested
- **The fix has never been run for real.** No admin prompt has been raised and
  no setting changed. Tested: the flow against a made-up machine; that
  PowerShell can parse every script; the two-process quoting with a harmless
  script and no elevation; reading the real adapter on one Windows 11 laptop.
- Not tested: what Windows does when you click No (assumed: a non-zero exit),
  whether `Set-DnsClientServerAddress` behaves as described, restoring hand-set
  IPv6 servers, a laptop whose network hands out IPv6 DNS (Windows may keep
  using it, and the name check could pass because of it).
- macOS and Linux commands: written from their manuals, never run, switched off.
- The rules: made-up numbers only. No real fault has been diagnosed.
- A second user logged in to the same computer can read the page, but changes
  need the key from the address the program opened.

### Sources
- TRAI regulation and amendment, linked above.
- [Cloudflare's addresses](https://developers.cloudflare.com/1.1.1.1/ip-addresses/),
  [Google's](https://developers.google.com/speed/public-dns/docs/using),
  [Quad9's](https://quad9.net/service/service-addresses-and-features/).
- [Set-DnsClientServerAddress](https://learn.microsoft.com/powershell/module/dnsclient/set-dnsclientserveraddress).
- [RFC 3927](https://www.rfc-editor.org/rfc/rfc3927) (169.254 addresses).

### Decisions (30 Dec 2026)
- Default servers: Cloudflare, Quad9 second; Google stays listed third.
- The DNS change is offered only when the diagnosis finds a DNS fault.
- Loss over 1 % is "low" confidence below 300 pings.

### Check yourself
1. A ping to the internet takes 80 ms. Why does the page say it cannot tell
   whether TRAI's 50 ms is met?
2. Why is the undo record written before the change and not after it succeeds?
3. Why can the tests run the whole apply and roll back flow without being able
   to change your computer?

## Stage 3, part 1: privacy and exposure

### Can someone on the cafe Wi-Fi reach my laptop? (worked example)

Three things must all be true, and each is read separately.

| question | where it is read | example |
|---|---|---|
| is a program listening? | the TCP table | `python.exe` on `0.0.0.0:8000` |
| beyond this computer? | the address it listens on | `0.0.0.0` means every adapter; `127.0.0.1` means only me |
| does the firewall let it in? | Windows Firewall's allow rules | `python.exe`, any port, Public |

All three: **high** confidence, "serving to more than this computer". If the
rules cannot be read, the answer is "listening, reachability not measured", not
"safe". `python -m http.server` listens on everything by default;
`--bind 127.0.0.1` removes the second yes.

A rule that allows a program on **any port** is wider than it looks: it covers
whatever that program starts later, on whatever network the rule's profile
names. "Public" is the cafe and college case.

### Who sees my lookups
- Plain DNS: the DNS server, and anyone on the path, reads every name.
- Encrypted DNS (DoH): the path cannot; the chosen server still can.
- Either way most encrypted connections still send the site's name in the first
  packet (SNI), so the provider can see which sites you visit.
- `whoami.akamai.net` answers with the address of whoever asked it, which is
  the resolver that really did the work.
- `CHAOS TXT id.server` asks a server which instance it is
  ([RFC 4892](https://www.rfc-editor.org/rfc/rfc4892)). If something else is
  answering for 1.1.1.1, it usually cannot say.
- A random name should get "no such name". An address back means someone
  rewrites answers.

### Reading without admin
| what | how | note |
|---|---|---|
| connections | `Get-NetTCPConnection`, `tasklist /svc` | a moment in time |
| firewall rules | the `HNetCfg.FwPolicy2` COM object | the port-filter cmdlet says "Access is denied" without admin |
| DoH per adapter | a registry key | missing key is read as "not set up" |
| browser secure DNS | `dns_over_https.mode` in "Local State" | only that one value is taken |
| router | TCP connects, one page, UPnP `Get` calls | nothing is logged in to |

Rules naming "System" or no program, on any port, are ignored: Windows' own
Wi-Fi Direct rules look like that but are limited in ways the rule list does
not show, and counting them made file sharing look open when it was not.

### Loss on few pings, on the top line
The headline now follows the same rule as the finding. With 4 lost of 120
pings it says "Not sure yet", not "slow". From 300 pings it may say slow.

### Rust and C++, as they come up

| Rust | closest C++ | difference that matters |
|---|---|---|
| `Option` field for every reading | a `bool valid` beside each value | you cannot forget to look at the flag |
| `BTreeMap<u32, Proc>` | `std::map` | same, sorted by key |
| `let [a, b] = v[..] else { return }` | check `size()` then index | the length check and the names are one line |
| `thread::scope` | `std::jthread` | threads may borrow locals, since they cannot outlive the block |
| `include_str!` in a test | reading the source file | done at compile time |

### Not tested
- The privacy check has run on one Windows 11 laptop. macOS and Linux readers
  are written and parse made-up samples only; their firewall is not read.
- No finding was confirmed from a second device.
- The router there did not answer UPnP, so the forwarding-list reader has only
  seen made-up replies.
- Block rules, remote-address limits and UDP listeners are not read.

### Check yourself
1. A server listens on `127.0.0.1:8000` and the firewall allows Python on any
   port. Can a phone on the same Wi-Fi open it? Why?
2. You switch on encrypted DNS. What can your provider still see?
3. Why does "the firewall rules could not be read" go under "not measured"
   instead of "no rule found"?

## Stage 3: ping on demand

Example: four pings give 4 ms, 6 ms, lost, 5 ms. Sent 4, lost 1, loss 25 %,
lowest 4, median 5, highest 6, jitter (|6-4| + |5-6|) / 2 = 1.5 ms. The lost
one is in no average: it is not 0 ms.

One rate limit is shared by every run, so pressing Ping and Stop quickly cannot
send faster than one a second. Each run has a number; the old thread sees that
the number changed and ends (C++: like a generation counter checked before
using shared state).

## Stage 3: history

### Worked example

Every 60 s the program writes one line about the minute just gone. 30 pings
went to the internet and one got no reply:

    {"t":1767072000000,"i":{"s":30,"l":1,"m":24.0,"j":2.1},"d":11}

To draw the last day it cuts 24 hours into 144 ten-minute buckets and adds up
the lines in each. A bucket with no line is `null`, and the chart breaks its
line there. Writing 0 instead would say "the delay was 0 ms", which is false.

Loss is judged on the sum, not minute by minute. 4 lost of 270 pings is 1.5 %
but stays "not sure". 4 of 300 is 1.3 % and is "over" TRAI's 1 %. A week has
about 300,000 pings, so there the number means something.

### Why this format

- One JSON object a line: adding is one append, and a crash damages only the
  last line, which is skipped on the next start.
- 7 days, the longest chart. About 1.3 MB. A line cap (15,000) is the backstop
  if the clock does something strange.
- Deleting or trimming writes a new file and renames it over the old one.

### Rust, coming from C++

- `Option<Stat>` is `std::optional<Stat>`, but the compiler will not let you
  read it without handling the empty case. That is what keeps gaps as gaps.
- `#[derive(Serialize, Deserialize)]` writes the JSON code at compile time.
  C++ has no built-in equal; you would use a macro or write it by hand.
- `lines.retain(|l| ...)` is the erase-remove idiom in one call.

### Check yourself

1. Why is a minute with no pings left out instead of stored as 0 % loss?
2. Why can the last line of the file be broken, and what happens to it?
3. The router ignores ping but works. Why is that not recorded as 100 % loss?

## Stage 3: Wi-Fi channels

### Worked example

In 2.4 GHz, channel centres are 5 MHz apart but a signal is 20 MHz wide. So
channel 6 spills onto 4, 5, 7 and 8, and only 1, 6 and 11 stay clear of each
other. We score a channel by adding, for each neighbour, how much it overlaps
times how strong it is. On channel 6 with a neighbour also on 6 at 70 % and
one on 4 at 60 %: 1.0 x 0.7 + 0.5 x 0.6 = 1.0. On channel 11: 0. Suggest 11.

A move is suggested only if the new score is under 70 % of the old one, and the
old one is above 0.3. Both numbers are our own choice, not a standard.

In 5 GHz the 20 MHz channels do not overlap, but routers often use 80 MHz (four
channels together), and netsh does not say the width. So the whole block of
four counts as shared.

### Check yourself

1. Why is channel 3 a bad choice even if nobody is exactly on it?
2. Why can the program not change the channel itself?
3. The list shows only your own network. Is the air really empty?

