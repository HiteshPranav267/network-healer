# Network Healer

A self-healing network monitoring and recovery system built to run on a Raspberry Pi.

Network Healer continuously monitors network health, detects failures, diagnoses problems, performs recovery actions, stores historical data, and provides a real-time web dashboard.

## Features

- Network latency monitoring
- Packet loss monitoring
- Jitter monitoring
- DNS monitoring
- Network health scoring
- Automatic problem diagnosis
- Automated recovery actions
- Network device discovery
- Device online/offline tracking
- Incident logging
- Recovery timeline
- Historical network metrics
- Real-time WebSocket updates
- React dashboard
- FastAPI backend
- SQLite database
- Remote access through Tailscale

## Architecture

```text
Network
   |
   v
Network Monitor
   |
   +---- Router latency
   +---- Internet latency
   +---- Packet loss
   +---- Jitter
   +---- DNS
   +---- Device discovery
   |
   v
Diagnosis
   |
   v
Healing / Recovery
   |
   v
SQLite Database
   |
   v
FastAPI
   |
   +---- REST API
   |
   +---- WebSocket
   |
   v
React Dashboard
```

## Project Structure

```text
network-healer/
├── agent.py
├── api.py
├── database.py
├── device_scanner.py
├── diagnosis.py
├── dns_monitor.py
├── healing.py
├── monitor.py
├── monitor/
├── .gitignore
└── README.md
```

## Components

### `agent.py`

Main network monitoring and self-healing agent.

It coordinates:

- Network monitoring
- DNS monitoring
- Device discovery
- Diagnosis
- Recovery
- Incident recording
- Database updates

### `monitor.py`

Collects network metrics including:

- Router latency
- Internet latency
- Packet loss
- Jitter

### `dns_monitor.py`

Tests DNS providers and measures DNS resolution latency.

### `device_scanner.py`

Discovers devices connected to the local network and tracks their status.

### `diagnosis.py`

Analyzes collected metrics and determines possible network problems, severity, and confidence.

### `healing.py`

Contains recovery strategies for detected network problems.

### `database.py`

Handles SQLite persistence for:

- Network metrics
- Devices
- Device addresses
- Incidents
- Recovery results

### `api.py`

FastAPI backend providing REST endpoints and WebSocket communication with the dashboard.

## API Endpoints

| Endpoint | Purpose |
|---|---|
| `/` | Dashboard |
| `/health` | API health check |
| `/status` | Current network status |
| `/health-score` | Current health score |
| `/metrics` | Historical network metrics |
| `/devices` | Discovered devices |
| `/incidents` | Incident history |
| `/recovery-timeline` | Recovery history |
| `/ws` | Real-time WebSocket updates |

## Health Score

The network health score combines:

- Router latency
- Internet latency
- DNS latency
- Router packet loss
- Internet packet loss
- Router jitter
- Internet jitter

The resulting score is classified as:

```text
90 - 100   Healthy
70 - 89    Degraded
40 - 69    Poor
0  - 39    Critical
```

## Real-Time Dashboard

The dashboard receives live updates through WebSockets.

Example:

```json
{
  "type": "network_update",
  "metric": {},
  "incident": {},
  "devices": 15,
  "health": {}
}
```

This allows network metrics, incidents, device counts, and health status to update without manually refreshing the page.

## Installation

Clone the repository:

```bash
git clone https://github.com/HiteshPranav267/network-healer.git
cd network-healer
```

Create a virtual environment:

```bash
python3 -m venv venv
source venv/bin/activate
```

Install dependencies:

```bash
pip install fastapi uvicorn websockets dnspython
```

## Running the Backend

Start FastAPI:

```bash
python -m uvicorn api:app --host 0.0.0.0 --port 8000
```

The API will run on:

```text
http://127.0.0.1:8000
```

## Running the Agent

In another terminal:

```bash
source venv/bin/activate
python agent.py
```

The agent continuously monitors the network and updates the database.

## Raspberry Pi Deployment

The system is designed to run continuously on a Raspberry Pi.

```text
              Raspberry Pi
                   |
        +----------+----------+
        |          |          |
        v          v          v
      Agent     FastAPI    SQLite
        |          |
        |          v
        |      Dashboard
        |          |
        +----------+
                   |
                   v
               Tailscale
                   |
                   v
             Remote Browser
```

Tailscale can be used to access the dashboard remotely without exposing the Raspberry Pi directly to the public internet.

Example:

```bash
tailscale serve --bg 8000
```

## Database

Runtime database files are intentionally excluded from Git.

The SQLite database stores:

- Network metrics
- Connected devices
- Device addresses
- Incidents
- Recovery actions
- Recovery results

## Security

Before deploying this system outside a trusted private network:

- Add authentication
- Do not expose port `8000` directly to the public internet
- Keep secrets out of source code
- Keep runtime database files out of Git
- Restrict remote access to trusted devices

## Current Status

- [x] Network monitoring
- [x] Router monitoring
- [x] Internet monitoring
- [x] DNS monitoring
- [x] Device discovery
- [x] SQLite persistence
- [x] Network health scoring
- [x] Automatic diagnosis
- [x] Recovery actions
- [x] Incident logging
- [x] Recovery timeline
- [x] Historical metrics
- [x] Metric time ranges
- [x] FastAPI backend
- [x] React dashboard
- [x] WebSocket real-time updates
- [x] Tailscale remote access

## Future Improvements

- Authentication
- Configurable thresholds
- Additional recovery strategies
- Improved device identification
- Alert notifications
- Automated tests
- CI/CD
- Docker deployment
- Long-term metric aggregation

---

Network Healer

**Monitor → Diagnose → Recover → Verify**
