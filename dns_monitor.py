import dns.resolver
import time


DNS_SERVERS = {
    "Cloudflare": "1.1.1.1",
    "Google": "8.8.8.8",
}

TEST_DOMAIN = "google.com"


def test_dns(name, server):
    resolver = dns.resolver.Resolver(configure=False)
    resolver.nameservers = [server]
    resolver.timeout = 2
    resolver.lifetime = 2

    start = time.perf_counter()

    try:
        answers = resolver.resolve(TEST_DOMAIN, "A")

        latency = (time.perf_counter() - start) * 1000

        return {
            "name": name,
            "server": server,
            "status": True,
            "latency": latency,
            "answer": answers[0].to_text(),
        }

    except Exception as e:

        return {
            "name": name,
            "server": server,
            "status": False,
            "latency": None,
            "answer": None,
            "error": str(e),
        }


def main():

    print("\nDNS MONITOR")
    print("=" * 60)

    for name, server in DNS_SERVERS.items():

        result = test_dns(name, server)

        if result["status"]:

            print(
                f"{name:12} "
                f"{server:15} "
                f"✓ "
                f"{result['latency']:.2f} ms "
                f"→ {result['answer']}"
            )

        else:

            print(
                f"{name:12} "
                f"{server:15} "
                f"✗ "
                f"{result['error']}"
            )


if __name__ == "__main__":
    main()
