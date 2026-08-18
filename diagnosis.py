def diagnose(router, internet, dns_results):

    diagnoses = []

    # Router failure
    if not router["status"]:
        diagnoses.append({
            "problem": "Router unreachable",
            "severity": "critical",
            "confidence": 0.99,
            "evidence": [
                "Router did not respond to ping"
            ]
        })
        return diagnoses

    # Internet failure
    if not internet["status"]:
        diagnoses.append({
            "problem": "Internet connectivity failure",
            "severity": "critical",
            "confidence": 0.95,
            "evidence": [
                "Router is reachable",
                "Internet endpoint is unreachable"
            ]
        })

    # High latency
    if internet["status"] and internet["avg"] > 100:
        diagnoses.append({
            "problem": "High Internet latency",
            "severity": "warning",
            "confidence": 0.90,
            "evidence": [
                f"Internet latency: {internet['avg']:.2f} ms"
            ]
        })

    # Packet loss
    if internet["loss"] > 5:
        diagnoses.append({
            "problem": "Internet packet loss",
            "severity": "warning",
            "confidence": 0.90,
            "evidence": [
                f"Packet loss: {internet['loss']:.1f}%"
            ]
        })

    # DNS analysis
    working_dns = []
    failed_dns = []

    for dns in dns_results:
        if dns["status"]:
            working_dns.append(dns)
        else:
            failed_dns.append(dns)

    # Some DNS providers failed
    if failed_dns and working_dns:

        evidence = []

        for dns in failed_dns:
            evidence.append(
                f"{dns['name']} ({dns['server']}) failed"
            )

        for dns in working_dns:
            evidence.append(
                f"{dns['name']} ({dns['server']}) is working"
            )

        diagnoses.append({
            "problem": "DNS provider failure",
            "severity": "warning",
            "confidence": 0.95,
            "evidence": evidence
        })

    # All DNS providers failed
    elif failed_dns and not working_dns:

        diagnoses.append({
            "problem": "DNS resolution failure",
            "severity": "critical",
            "confidence": 0.90,
            "evidence": [
                "All configured DNS providers failed"
            ]
        })

    # Everything normal
    if not diagnoses:

        diagnoses.append({
            "problem": "Network operating normally",
            "severity": "normal",
            "confidence": 0.95,
            "evidence": [
                "Router reachable",
                "Internet reachable",
                "DNS operational",
                "No significant latency or packet loss"
            ]
        })

    return diagnoses
