from database import init_db, save_metrics
import subprocess
import socket
import time
import statistics
from datetime import datetime


ROUTER = "192.168.0.1"
INTERNET = "1.1.1.1"
DNS_TEST_DOMAIN = "google.com"

PING_COUNT = 5


def ping_stats(host):
    result = subprocess.run(
        [
            "ping",
            "-c", str(PING_COUNT),
            "-W", "2",
            host
        ],
        capture_output=True,
        text=True
    )

    latencies = []

    for line in result.stdout.splitlines():
        if "time=" in line:
            try:
                value = line.split("time=")[1].split()[0]
                latencies.append(float(value))
            except (ValueError, IndexError):
                pass

    packet_loss = (
        (PING_COUNT - len(latencies)) / PING_COUNT
    ) * 100

    if not latencies:
        return {
            "status": False,
            "avg": None,
            "min": None,
            "max": None,
            "loss": 100.0,
            "jitter": None,
        }

    jitter = (
        statistics.stdev(latencies)
        if len(latencies) > 1
        else 0
    )

    return {
        "status": True,
        "avg": statistics.mean(latencies),
        "min": min(latencies),
        "max": max(latencies),
        "loss": packet_loss,
        "jitter": jitter,
    }


def dns_check(domain):
    start = time.perf_counter()

    try:
        socket.gethostbyname(domain)
        latency = (time.perf_counter() - start) * 1000
        return latency

    except socket.gaierror:
        return None


def check_network():

    router = ping_stats(ROUTER)

    internet = ping_stats(INTERNET)

    dns = dns_check(DNS_TEST_DOMAIN)

    return {
        "timestamp": datetime.now().isoformat(
            timespec="seconds"
        ),
        "router": router,
        "internet": internet,
        "dns": dns,
    }


def print_ping(name, data):

    if not data["status"]:
        print(f"{name}: ✗")
        return

    print(f"{name}: ✓")

    print(
        f"  Avg latency: {data['avg']:.2f} ms"
    )

    print(
        f"  Min latency: {data['min']:.2f} ms"
    )

    print(
        f"  Max latency: {data['max']:.2f} ms"
    )

    print(
        f"  Packet loss: {data['loss']:.1f}%"
    )

    print(
        f"  Jitter:      {data['jitter']:.2f} ms"
    )


def print_status(data):

    print("\n" + "=" * 50)

    print(
        f"NETWORK MONITOR  {data['timestamp']}"
    )

    print("=" * 50)

    print_ping(
        "Router",
        data["router"]
    )

    print()

    print_ping(
        "Internet",
        data["internet"]
    )

    print()

    if data["dns"] is None:

        print("DNS: ✗")

    else:

        print("DNS: ✓")

        print(
            f"  Resolution:  {data['dns']:.2f} ms"
        )

if __name__ == "__main__":

    init_db()

    while True:

        data = check_network()

        save_metrics(data)

        print_status(data)

        time.sleep(10)
