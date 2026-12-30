//! One ICMP echo, without admin rights on every OS.

use std::net::Ipv4Addr;
use std::time::Duration;

/// Windows has a system call for it. We time it ourselves, because the reply
/// only carries whole milliseconds.
#[cfg(windows)]
pub fn ping(target: Ipv4Addr, timeout: Duration) -> Option<f64> {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        ICMP_ECHO_REPLY, IP_SUCCESS, IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho,
    };

    let data = *b"network-healer";
    // u64 elements give the reply structure the alignment it needs.
    let mut reply = [0u64; 32];
    let address = u32::from_ne_bytes(target.octets());
    // SAFETY: the pointers and lengths describe `data` and `reply`, which live
    // across the call, and the handle is closed on every path.
    unsafe {
        let handle = IcmpCreateFile();
        if handle == INVALID_HANDLE_VALUE {
            return None;
        }
        let start = std::time::Instant::now();
        let count = IcmpSendEcho(
            handle,
            address,
            data.as_ptr().cast(),
            data.len() as u16,
            std::ptr::null(),
            reply.as_mut_ptr().cast(),
            std::mem::size_of_val(&reply) as u32,
            timeout.as_millis() as u32,
        );
        let ms = start.elapsed().as_secs_f64() * 1000.0;
        IcmpCloseHandle(handle);
        let answer = &*reply.as_ptr().cast::<ICMP_ECHO_REPLY>();
        // "Destination unreachable" also counts as a reply, so check both.
        (count > 0 && answer.Status == IP_SUCCESS && answer.Address == address).then_some(ms)
    }
}

/// Elsewhere the system's `ping` is already allowed to send echoes.
#[cfg(not(windows))]
pub fn ping(target: Ipv4Addr, timeout: Duration) -> Option<f64> {
    // macOS takes -W in milliseconds, Linux in seconds.
    let wait = if cfg!(target_os = "macos") {
        timeout.as_millis()
    } else {
        timeout.as_millis().div_ceil(1000)
    };
    let out = std::process::Command::new("ping")
        .args(["-n", "-c", "1", "-W", &wait.to_string(), &target.to_string()])
        .env("LC_ALL", "C")
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    crate::parse::unix_ping_ms(&String::from_utf8_lossy(&out.stdout))
}
