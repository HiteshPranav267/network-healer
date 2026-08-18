import subprocess
import time


CONNECTION = "netplan-wlan0-Hitesh Wifi_5g"

DNS_PROVIDERS = {
    "Cloudflare": ["1.1.1.1", "1.0.0.1"],
    "Google": ["8.8.8.8", "8.8.4.4"],
}


def run_command(command):
    result = subprocess.run(
        command,
        capture_output=True,
        text=True
    )

    return result.returncode, result.stdout, result.stderr


# ============================================================
# RECOVERY RECOMMENDATION
# ============================================================

def recommend_recovery(diagnoses, dns_results):

    actions = []

    for diagnosis in diagnoses:

        problem = diagnosis["problem"]

        if problem == "DNS provider failure":

            healthy_dns = [
                dns for dns in dns_results
                if dns["status"]
            ]

            failed_dns = [
                dns for dns in dns_results
                if not dns["status"]
            ]

            if healthy_dns and failed_dns:

                replacement = healthy_dns[0]

                actions.append({
                    "type": "dns_failover",
                    "failed_provider": failed_dns[0]["name"],
                    "failed_server": failed_dns[0]["server"],
                    "replacement_provider": replacement["name"],
                    "replacement_server": replacement["server"],
                    "mode": "ACTIVE"
                })

        elif problem == "Internet connectivity failure":

            actions.append({
                "type": "internet_failure",
                "action": "investigate_wan",
                "mode": "DRY_RUN"
            })

        elif problem == "Router unreachable":

            actions.append({
                "type": "router_failure",
                "action": "investigate_router",
                "mode": "DRY_RUN"
            })

        elif problem == "High Internet latency":

            actions.append({
                "type": "high_latency",
                "action": "continue_monitoring",
                "mode": "DRY_RUN"
            })

    return actions


# ============================================================
# PRINT RECOVERY ACTIONS
# ============================================================

def print_actions(actions):

    print("\n" + "=" * 60)
    print("RECOVERY ENGINE")
    print("=" * 60)

    if not actions:

        print("\nNo recovery action required.")
        return

    for action in actions:

        print("\nAction:")

        if action["type"] == "dns_failover":

            print(
                f"  Failed DNS: "
                f"{action['failed_provider']} "
                f"({action['failed_server']})"
            )

            print(
                f"  Replacement: "
                f"{action['replacement_provider']} "
                f"({action['replacement_server']})"
            )

            print(
                f"  Mode: {action['mode']}"
            )

            print("  Action: Switch DNS provider.")

        else:

            print(
                f"  Type: {action['type']}"
            )

            print(
                f"  Action: {action['action']}"
            )

            print(
                f"  Mode: {action['mode']}"
            )


# ============================================================
# NETWORKMANAGER HELPERS
# ============================================================

def get_current_dns():

    code, output, error = run_command([
        "nmcli",
        "device",
        "show",
        "wlan0"
    ])

    if code != 0:
        return []

    dns = []

    for line in output.splitlines():

        if "IP4.DNS[" in line:

            value = line.split(":", 1)[1].strip()
            dns.append(value)

    return dns


def set_dns(dns_servers):

    dns_string = " ".join(dns_servers)

    print(
        f"Setting DNS to: {dns_string}"
    )

    code, output, error = run_command([
        "sudo",
        "nmcli",
        "connection",
        "modify",
        CONNECTION,
        "ipv4.ignore-auto-dns",
        "yes",
        "ipv4.dns",
        dns_string
    ])

    if code != 0:

        print("Failed to modify DNS:")
        print(error)

        return False

    print("DNS configuration saved.")

    code, output, error = run_command([
        "sudo",
        "nmcli",
        "connection",
        "down",
        CONNECTION
    ])

    if code != 0:

        print("Failed to disconnect Wi-Fi:")
        print(error)

        return False

    time.sleep(2)

    code, output, error = run_command([
        "sudo",
        "nmcli",
        "connection",
        "up",
        CONNECTION
    ])

    if code != 0:

        print("Failed to reconnect Wi-Fi:")
        print(error)

        return False

    time.sleep(3)

    return True


def restore_dhcp():

    print("Restoring DHCP DNS...")

    code, output, error = run_command([
        "sudo",
        "nmcli",
        "connection",
        "modify",
        CONNECTION,
        "ipv4.ignore-auto-dns",
        "no",
        "ipv4.dns",
        ""
    ])

    if code != 0:

        print("Failed to restore DHCP DNS:")
        print(error)

        return False

    run_command([
        "sudo",
        "nmcli",
        "connection",
        "down",
        CONNECTION
    ])

    time.sleep(2)

    code, output, error = run_command([
        "sudo",
        "nmcli",
        "connection",
        "up",
        CONNECTION
    ])

    if code != 0:

        print("Failed to reconnect:")
        print(error)

        return False

    time.sleep(3)

    return True


# ============================================================
# VERIFICATION
# ============================================================

def verify_dns():

    print("Testing DNS...")

    code, output, error = run_command([
        "python3",
        "dns_monitor.py"
    ])

    if code == 0:

        print("DNS verification: PASS")
        return True

    print("DNS verification: FAIL")

    return False


def verify_internet():

    print("Testing Internet...")

    code, output, error = run_command([
        "ping",
        "-c",
        "3",
        "1.1.1.1"
    ])

    if code == 0:

        print("Internet verification: PASS")
        return True

    print("Internet verification: FAIL")

    return False


# ============================================================
# ACTUAL DNS HEALING
# ============================================================

def heal_dns(provider):

    if provider not in DNS_PROVIDERS:

        print(
            f"Unknown DNS provider: {provider}"
        )

        return False

    dns_servers = DNS_PROVIDERS[provider]

    print("\n" + "=" * 60)
    print("DNS HEALING")
    print("=" * 60)

    print(
        f"\nSwitching DNS to {provider}: "
        f"{', '.join(dns_servers)}"
    )

    old_dns = get_current_dns()

    print(
        f"Current DNS: "
        f"{', '.join(old_dns)}"
    )

    print("\nApplying DNS configuration...")

    if not set_dns(dns_servers):

        print("DNS change failed.")

        return False

    print("DNS configuration applied.")

    dns_ok = verify_dns()

    internet_ok = verify_internet()

    if dns_ok and internet_ok:

        print("\n✓ HEALING SUCCESSFUL")

        return True

    print("\n✗ HEALING FAILED")

    print("\nRolling back...")

    rollback_ok = restore_dhcp()

    if rollback_ok:

        print("✓ Rollback successful.")

    else:

        print("✗ Rollback failed.")

    return False


# ============================================================
# MANUAL TEST
# ============================================================

if __name__ == "__main__":

    print("DNS Healing Engine")

    print("\nAvailable providers:")

    for provider in DNS_PROVIDERS:

        print(f"  - {provider}")

    print("\nThis is a manual test.")

    heal_dns("Google")
