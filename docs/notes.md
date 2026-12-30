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
