from database import init_db, update_devices
import subprocess
import re
from datetime import datetime


NETWORK = "192.168.0.0/24"


def scan_network():

    result = subprocess.run(
        ["sudo", "nmap", "-sn", NETWORK],
        capture_output=True,
        text=True
    )

    output = result.stdout

    devices = []

    current_ip = None
    current_mac = None
    current_vendor = None

    for line in output.splitlines():

        if line.startswith("Nmap scan report for"):

            # Save previous device
            if current_ip and current_mac:

                devices.append({
                    "ip": current_ip,
                    "mac": current_mac,
                    "vendor": current_vendor,
                    "timestamp": datetime.now().isoformat(
                        timespec="seconds"
                    )
                })

            current_ip = line.split()[-1]
            current_mac = None
            current_vendor = None

        elif "MAC Address:" in line:

            match = re.search(
                r"MAC Address:\s+([0-9A-F:]+)\s*(?:\((.*?)\))?$",
                line,
                re.IGNORECASE
            )

            if match:

                current_mac = match.group(1)

                current_vendor = (
                    match.group(2)
                    if match.group(2)
                    else "Unknown"
                )

    # Save final device
    if current_ip and current_mac:

        devices.append({
            "ip": current_ip,
            "mac": current_mac,
            "vendor": current_vendor,
            "timestamp": datetime.now().isoformat(
                timespec="seconds"
            )
        })

    return devices


if __name__ == "__main__":

    init_db()

    devices = scan_network()

    update_devices(devices)

    print("\nNETWORK DEVICES")
    print("=" * 70)

    for device in devices:

        print(
            f"{device['ip']:16}"
            f"{device['mac']:20}"
            f"{device['vendor']}"
        )

    print("=" * 70)

    print(
        f"Found {len(devices)} network entries."
    )
