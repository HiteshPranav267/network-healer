import time
from datetime import datetime

from monitor import check_network, print_status
from dns_monitor import test_dns, DNS_SERVERS
from device_scanner import scan_network
from database import ( 
    init_db, 
    save_metrics, 
    update_devices,
    save_incident,
    update_incident
)
from diagnosis import diagnose
from healing import (
    recommend_recovery,
    print_actions,
    heal_dns
)


SCAN_INTERVAL = 30


def collect_dns():
    results = []

    for name, server in DNS_SERVERS.items():
        result = test_dns(name, server)
        results.append(result)

    return results


def print_dns_status(results):
    print("\nDNS")

    for dns in results:
        if dns["status"]:
            print(
                f"  {dns['name']:12} "
                f"✓ {dns['latency']:.2f} ms"
            )
        else:
            print(
                f"  {dns['name']:12} ✗"
            )


def print_devices(devices):
    print("\nDEVICES")
    print(f"  {len(devices)} discovered")

    for device in devices:
        print(
            f"  {device['ip']:16}"
            f"{device['vendor']}"
        )


def print_diagnosis(diagnoses):
    print("\n" + "=" * 60)
    print("DIAGNOSIS")
    print("=" * 60)

    for diagnosis in diagnoses:
        print(f"\n{diagnosis['problem']}")
        print(f"Severity:   {diagnosis['severity']}")
        print(
            f"Confidence: "
            f"{diagnosis['confidence'] * 100:.0f}%"
        )

        print("Evidence:")

        for evidence in diagnosis["evidence"]:
            print(f"  • {evidence}")


def run_cycle():
    print("\n\n" + "#" * 60)
    print(
        f"NETWORK AGENT  "
        f"{datetime.now().isoformat(timespec='seconds')}"
    )
    print("#" * 60)

    # ----------------------------------------
    # Network monitoring
    # ----------------------------------------

    network = check_network()

    save_metrics(network)

    print_status(network)

    # ----------------------------------------
    # DNS monitoring
    # ----------------------------------------

    dns_results = collect_dns()

    print_dns_status(dns_results)

    # ----------------------------------------
    # Device discovery
    # ----------------------------------------

    devices = scan_network()

    update_devices(devices)

    print_devices(devices)

    # ----------------------------------------
    # Diagnosis
    # ----------------------------------------

    diagnoses = diagnose(
        network["router"],
        network["internet"],
        dns_results
    )

    print_diagnosis(diagnoses)

    # ----------------------------------------
    # Incident recording
    # ----------------------------------------

    incident_ids = {}

    for diagnosis in diagnoses:

        if diagnosis["severity"] != "normal":

            evidence = "; ".join(
                diagnosis["evidence"]
            )

            incident_id = save_incident(
                timestamp=datetime.now().isoformat(
                    timespec="seconds"
                ),
                problem=diagnosis["problem"],
                severity=diagnosis["severity"],
                confidence=diagnosis["confidence"],
                details=evidence
            )

            incident_ids[
                diagnosis["problem"]
            ] = incident_id

    # ----------------------------------------
    # Recovery recommendation
    # ----------------------------------------

    actions = recommend_recovery(
        diagnoses,
        dns_results
    )

    print_actions(actions)

    # ----------------------------------------
    # Automatic recovery
    # ----------------------------------------

    for action in actions:

        if action["type"] == "dns_failover":

            replacement = action[
                "replacement_provider"
            ]

            print(
                f"\nExecuting DNS recovery: "
                f"{replacement}"
            )

            start_time = time.time()

            success = heal_dns(replacement)

            recovery_time = (
                time.time() - start_time
            )

            incident_id = incident_ids.get(
                "DNS provider failure"
            )

            action_description = (
                f"DNS failover → {replacement}"
            )

            result = (
                "SUCCESS"
                if success
                else "FAILED"
            )

            if incident_id:

                update_incident(
                    incident_id=incident_id,
                    action=action_description,
                    result=result,
                    recovery_time=round(
                        recovery_time,
                        2
                    )
                )

            if success:

                print(
                    "\n✓ Automatic DNS recovery "
                    "successful."
                )

            else:

                print(
                    "\n✗ Automatic DNS recovery "
                    "failed."
                )
def main():
    init_db()

    print("Starting Network Healing Agent...")

    while True:

        try:
            run_cycle()

        except KeyboardInterrupt:
            print("\nAgent stopped.")
            break

        except Exception as e:
            print(f"\nAgent error: {e}")

        time.sleep(SCAN_INTERVAL)


if __name__ == "__main__":
    main()
