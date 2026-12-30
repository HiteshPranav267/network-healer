# Network Healer

A program anyone can run on their own laptop to see their home network as a
live map, learn what is wrong, and (only if they agree) fix it. One Rust binary
for Windows, macOS and Linux, no admin rights, page served on 127.0.0.1.

Shared rules are in `../CLAUDE.md`. The old Raspberry Pi version is the git tag
`pi-version`.

## Stages (stop after each)
1. Discovery, health and the live map.
2. Diagnosis with evidence and confidence; a DNS fix the user approves, with
   undo, verify and roll back. Built and unit tested, never run live without
   Hitesh.
3. History over time, Wi-Fi channel view, polish, release builds for 3 OSes.
4. README, explainer PDF, publishing only if Hitesh agrees.

## Rules
- No change to any network or system setting without the user's click and the
  OS admin prompt. Never automatic.
- Only private ranges are scanned (RFC 1918, 169.254/16), at most a /22.
- Nothing leaves the machine except the probes. No telemetry, no CDN.
- "Not measured" is never shown as 0, and nothing is shown as fine without a
  measurement behind it.
- Never commit real MACs, addresses, device names, Wi-Fi names or screenshots
  of a real network. Test fixtures are made up. Screenshots come from `--demo`.
- Text from the network (names) is untrusted: the page uses `textContent` only.
- Dependencies: serde, serde_json, windows-sys. Ask before adding one.
- The maker list is not committed (IEEE's terms do not clearly allow it).

## Layout
    src/    the program (parsers are pure functions, tested on every OS)
    web/    the page, compiled into the binary
    docs/   notes and the demo screenshot

This project is not split into model/, rtl/, tb/: it has no hardware.

## Status
- [x] Stage 1 (30 Dec 2026). Run for real on Windows 11. Linux build and unit
      tests run in WSL (wired only). macOS compiles, never run. Waiting for
      Hitesh's check-question answers and go-ahead.
- [x] Stage 2 (30 Dec 2026). Rule engine and DNS fix (Windows live, macOS and
      Linux written but switched off). NEVER run live: no prompt raised, no
      setting changed. Decided by Hitesh: Cloudflare default with Quad9 second;
      DNS change offered only on a DNS fault; loss under 300 pings is "low"
      confidence. Still waiting for his check-question answers and a
      supervised first live run.
- [x] Stage 3 (30 Dec 2026). Privacy and exposure view, on-demand ping, local
      history (7 days, `history.jsonl`), Wi-Fi channel view, release builds for
      Windows and Linux musl. macOS not built (no linker here); the workflow in
      `.github/workflows/release.yml` has never run. Waiting for Hitesh's
      check-question answers.
- [ ] Stage 4
