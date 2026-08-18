from fastapi import FastAPI, WebSocket, WebSocketDisconnect
from fastapi.middleware.cors import CORSMiddleware
from fastapi.responses import FileResponse
from fastapi.staticfiles import StaticFiles

from pathlib import Path
import sqlite3
import asyncio


# ============================================================
# APP
# ============================================================

app = FastAPI(
    title="Network Healer API",
    description="API for the Raspberry Pi self-healing network monitor",
    version="1.0.0"
)


# ============================================================
# PATHS
# ============================================================

BASE_DIR = Path(__file__).resolve().parent
DIST_DIR = BASE_DIR / "dist"
ASSETS_DIR = DIST_DIR / "assets"

DB_PATH = BASE_DIR / "network.db"


# ============================================================
# STATIC FRONTEND
# ============================================================

if ASSETS_DIR.exists():
    app.mount(
        "/assets",
        StaticFiles(directory=ASSETS_DIR),
        name="assets"
    )


# ============================================================
# CORS
# ============================================================

app.add_middleware(
    CORSMiddleware,
    allow_origins=["*"],
    allow_credentials=True,
    allow_methods=["*"],
    allow_headers=["*"],
)


# ============================================================
# DATABASE
# ============================================================

def get_db():
    conn = sqlite3.connect(
        DB_PATH,
        check_same_thread=False
    )

    conn.row_factory = sqlite3.Row

    return conn


# ============================================================
# FRONTEND
# ============================================================

@app.get("/")
def root():
    return FileResponse(DIST_DIR / "index.html")


# ============================================================
# HEALTH
# ============================================================

@app.get("/health")
def health():
    return {
        "status": "healthy"
    }


# ============================================================
# STATUS
# ============================================================

@app.get("/status")
def status():

    conn = get_db()

    device_count = conn.execute(
        "SELECT COUNT(*) FROM devices"
    ).fetchone()[0]

    latest_incident = conn.execute("""
        SELECT
            id,
            timestamp,
            problem,
            severity,
            confidence,
            action,
            result
        FROM incidents
        ORDER BY id DESC
        LIMIT 1
    """).fetchone()

    conn.close()

    return {
        "network": "online",
        "router": "online",
        "dns": "monitored",
        "devices": device_count,
        "latest_incident":
            dict(latest_incident)
            if latest_incident
            else None
    }


# ============================================================
# HEALTH SCORE
# ============================================================

def calculate_health_score():

    conn = get_db()

    row = conn.execute("""
        SELECT
            router_avg,
            router_loss,
            router_jitter,
            internet_avg,
            internet_loss,
            internet_jitter,
            dns_latency
        FROM network_metrics
        ORDER BY id DESC
        LIMIT 1
    """).fetchone()

    conn.close()

    if row is None:
        return {
            "score": 0,
            "status": "unknown",
            "router": 0,
            "internet": 0,
            "dns": 0,
            "packet_loss": 0,
            "jitter": 0
        }

    def latency_score(value, good, bad):

        if value is None:
            return 0

        if value <= good:
            return 100

        if value >= bad:
            return 0

        return 100 * (
            1 - (value - good) / (bad - good)
        )

    router_latency = latency_score(
        row["router_avg"],
        10,
        100
    )

    internet_latency = latency_score(
        row["internet_avg"],
        30,
        200
    )

    dns_latency = latency_score(
        row["dns_latency"],
        50,
        500
    )

    router_loss_score = max(
        0,
        100 - (row["router_loss"] or 0) * 10
    )

    internet_loss_score = max(
        0,
        100 - (row["internet_loss"] or 0) * 10
    )

    router_jitter_score = latency_score(
        row["router_jitter"],
        10,
        100
    )

    internet_jitter_score = latency_score(
        row["internet_jitter"],
        10,
        100
    )

    score = (
        router_latency * 0.20 +
        internet_latency * 0.20 +
        dns_latency * 0.15 +
        router_loss_score * 0.15 +
        internet_loss_score * 0.15 +
        router_jitter_score * 0.075 +
        internet_jitter_score * 0.075
    )

    score = round(score)

    if score >= 90:
        status = "healthy"
    elif score >= 70:
        status = "degraded"
    elif score >= 40:
        status = "poor"
    else:
        status = "critical"

    return {
        "score": score,
        "status": status,
        "router": round(router_latency),
        "internet": round(internet_latency),
        "dns": round(dns_latency),
        "packet_loss": round(
            (router_loss_score + internet_loss_score) / 2
        ),
        "jitter": round(
            (router_jitter_score + internet_jitter_score) / 2
        )
    }


@app.get("/health-score")
def health_score():
    return calculate_health_score()


# ============================================================
# METRICS
# ============================================================

@app.get("/metrics")
def metrics(range: str = "1H"):

    conn = get_db()

    ranges = {
        "1H": 60,
        "6H": 360,
        "24H": 1440,
        "7D": 10080
    }

    selected_range = range.upper()

    limit = ranges.get(
        selected_range,
        60
    )

    rows = conn.execute("""
        SELECT
            id,
            timestamp,

            router_avg,
            router_min,
            router_max,
            router_loss,
            router_jitter,

            internet_avg,
            internet_min,
            internet_max,
            internet_loss,
            internet_jitter,

            dns_latency

        FROM network_metrics

        ORDER BY id DESC

        LIMIT ?
    """, (limit,)).fetchall()

    conn.close()

    rows = list(reversed(rows))

    return {
        "range": selected_range,
        "count": len(rows),
        "metrics": [dict(row) for row in rows]
    }


# ============================================================
# DEVICES
# ============================================================

@app.get("/devices")
def devices():

    conn = get_db()

    rows = conn.execute("""
        SELECT
            d.id,
            d.mac,
            d.vendor,
            d.status,
            d.first_seen,
            d.last_seen,
            a.ip

        FROM devices d

        LEFT JOIN device_addresses a
            ON d.id = a.device_id

        ORDER BY d.id
    """).fetchall()

    conn.close()

    return {
        "count": len(rows),
        "devices": [dict(row) for row in rows]
    }


# ============================================================
# INCIDENTS
# ============================================================

@app.get("/incidents")
def incidents():

    conn = get_db()

    rows = conn.execute("""
        SELECT
            id,
            timestamp,
            problem,
            severity,
            confidence,
            action,
            result,
            details

        FROM incidents

        ORDER BY id DESC

        LIMIT 50
    """).fetchall()

    conn.close()

    return {
        "count": len(rows),
        "incidents": [dict(row) for row in rows]
    }


# ============================================================
# RECOVERY TIMELINE
# ============================================================

@app.get("/recovery-timeline")
def recovery_timeline():

    conn = get_db()

    rows = conn.execute("""
        SELECT
            id,
            timestamp,
            problem,
            severity,
            confidence,
            action,
            result,
            details

        FROM incidents

        ORDER BY id DESC

        LIMIT 50
    """).fetchall()

    conn.close()

    timeline = []

    for row in rows:

        item = dict(row)

        result = (
            str(item["result"])
            if item["result"]
            else ""
        ).lower()

        if result:

            if "success" in result:
                item["state"] = "recovered"

            elif "fail" in result:
                item["state"] = "failed"

            else:
                item["state"] = "resolved"

        elif item["action"]:

            item["state"] = "healing"

        else:

            item["state"] = "detected"

        timeline.append(item)

    return {
        "count": len(timeline),
        "timeline": timeline
    }


# ============================================================
# WEBSOCKET
# ============================================================

connected_clients = set()


async def broadcast_update(data):

    disconnected = set()

    for client in connected_clients:

        try:
            await client.send_json(data)

        except Exception:
            disconnected.add(client)

    for client in disconnected:
        connected_clients.discard(client)


async def get_live_state():

    conn = get_db()

    latest_metric = conn.execute("""
        SELECT *
        FROM network_metrics
        ORDER BY id DESC
        LIMIT 1
    """).fetchone()

    latest_incident = conn.execute("""
        SELECT *
        FROM incidents
        ORDER BY id DESC
        LIMIT 1
    """).fetchone()

    device_count = conn.execute(
        "SELECT COUNT(*) FROM devices"
    ).fetchone()[0]

    conn.close()

    return {
        "metric":
            dict(latest_metric)
            if latest_metric
            else None,

        "incident":
            dict(latest_incident)
            if latest_incident
            else None,

        "devices":
            device_count,

        "health":
            calculate_health_score()
    }


async def database_watcher():

    last_metric_id = None
    last_incident_id = None
    last_device_count = None

    while True:

        try:

            conn = get_db()

            metric = conn.execute("""
                SELECT id
                FROM network_metrics
                ORDER BY id DESC
                LIMIT 1
            """).fetchone()

            incident = conn.execute("""
                SELECT id
                FROM incidents
                ORDER BY id DESC
                LIMIT 1
            """).fetchone()

            device_count = conn.execute(
                "SELECT COUNT(*) FROM devices"
            ).fetchone()[0]

            conn.close()

            metric_id = metric["id"] if metric else None
            incident_id = incident["id"] if incident else None

            changed = (
                metric_id != last_metric_id
                or incident_id != last_incident_id
                or device_count != last_device_count
            )

            if changed:

                state = await get_live_state()

                await broadcast_update({
                    "type": "network_update",
                    "timestamp": asyncio.get_running_loop().time(),
                    **state
                })

                last_metric_id = metric_id
                last_incident_id = incident_id
                last_device_count = device_count

        except Exception as error:

            print(
                "WebSocket watcher error:",
                error
            )

        await asyncio.sleep(2)


@app.on_event("startup")
async def startup_event():

    asyncio.create_task(
        database_watcher()
    )


@app.websocket("/ws")
async def websocket_endpoint(
    websocket: WebSocket
):

    await websocket.accept()

    connected_clients.add(websocket)

    try:

        # Send current state immediately.
        state = await get_live_state()

        await websocket.send_json({
            "type": "network_update",
            **state
        })

        while True:

            # Keep connection alive.
            await websocket.receive_text()

    except WebSocketDisconnect:

        connected_clients.discard(websocket)

    except Exception:

        connected_clients.discard(websocket)
