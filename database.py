import sqlite3


DB_NAME = "network.db"


def get_connection():
    return sqlite3.connect(DB_NAME)


def init_db():

    conn = get_connection()
    cursor = conn.cursor()

    cursor.execute("""
        CREATE TABLE IF NOT EXISTS network_metrics (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            timestamp TEXT NOT NULL,

            router_avg REAL,
            router_min REAL,
            router_max REAL,
            router_loss REAL,
            router_jitter REAL,

            internet_avg REAL,
            internet_min REAL,
            internet_max REAL,
            internet_loss REAL,
            internet_jitter REAL,

            dns_latency REAL
        )
    """)

    cursor.execute("""
        CREATE TABLE IF NOT EXISTS devices (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            mac TEXT UNIQUE NOT NULL,
            vendor TEXT,
            first_seen TEXT NOT NULL,
            last_seen TEXT NOT NULL,
            status TEXT NOT NULL
        )
    """)

    cursor.execute("""
        CREATE TABLE IF NOT EXISTS device_addresses (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            device_id INTEGER NOT NULL,
            ip TEXT NOT NULL,
            first_seen TEXT NOT NULL,
            last_seen TEXT NOT NULL,

            UNIQUE(device_id, ip),

            FOREIGN KEY(device_id)
                REFERENCES devices(id)
        )
    """)
    cursor.execute("""
	CREATE TABLE IF NOT EXISTS incidents (
		id INTEGER PRIMARY KEY AUTOINCREMENT,
		timestamp TEXT NOT NULL,
                problem TEXT NOT NULL,
                severity TEXT NOT NULL,
                confidence REAL,
                action TEXT,
                result TEXT,
                details TEXT
	)
    """)
    incident_id=cursor.lastrowid
    conn.commit()
    conn.close()
    return incident_id


def save_metrics(data):

    conn = get_connection()
    cursor = conn.cursor()

    router = data["router"]
    internet = data["internet"]

    cursor.execute("""
        INSERT INTO network_metrics (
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
        )
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
    """, (
        data["timestamp"],

        router["avg"],
        router["min"],
        router["max"],
        router["loss"],
        router["jitter"],

        internet["avg"],
        internet["min"],
        internet["max"],
        internet["loss"],
        internet["jitter"],

        data["dns"]
    ))

    conn.commit()
    conn.close()


def update_devices(devices):

    conn = get_connection()
    cursor = conn.cursor()

    now = devices[0]["timestamp"] if devices else None

    if now is None:
        conn.close()
        return

    # Mark everything offline first.
    cursor.execute("""
        UPDATE devices
        SET status = 'offline'
    """)

    for device in devices:

        mac = device["mac"].lower()
        ip = device["ip"]
        vendor = device["vendor"]

        cursor.execute("""
            SELECT id
            FROM devices
            WHERE mac = ?
        """, (mac,))

        row = cursor.fetchone()

        if row:

            device_id = row[0]

            cursor.execute("""
                UPDATE devices
                SET
                    vendor = ?,
                    last_seen = ?,
                    status = 'online'
                WHERE id = ?
            """, (
                vendor,
                now,
                device_id
            ))

        else:

            cursor.execute("""
                INSERT INTO devices (
                    mac,
                    vendor,
                    first_seen,
                    last_seen,
                    status
                )
                VALUES (?, ?, ?, ?, 'online')
            """, (
                mac,
                vendor,
                now,
                now
            ))

            device_id = cursor.lastrowid

        cursor.execute("""
            SELECT id
            FROM device_addresses
            WHERE device_id = ?
            AND ip = ?
        """, (
            device_id,
            ip
        ))

        address = cursor.fetchone()

        if address:

            cursor.execute("""
                UPDATE device_addresses
                SET last_seen = ?
                WHERE id = ?
            """, (
                now,
                address[0]
            ))

        else:

            cursor.execute("""
                INSERT INTO device_addresses (
                    device_id,
                    ip,
                    first_seen,
                    last_seen
                )
                VALUES (?, ?, ?, ?)
            """, (
                device_id,
                ip,
                now,
                now
            ))

    conn.commit()
    conn.close()
def save_incident(
    timestamp,
    problem,
    severity,
    confidence,
    action=None,
    result=None,
    details=None
):

    conn = get_connection()
    cursor = conn.cursor()

    cursor.execute("""
        INSERT INTO incidents (
            timestamp,
            problem,
            severity,
            confidence,
            action,
            result,
            details
        )
        VALUES (?, ?, ?, ?, ?, ?, ?)
    """, (
        timestamp,
        problem,
        severity,
        confidence,
        action,
        result,
        details
    ))

    conn.commit()
    conn.close()
def update_incident(
    incident_id,
    action,
    result,
    recovery_time=None
):

    conn = get_connection()
    cursor = conn.cursor()

    cursor.execute("""
        UPDATE incidents
        SET action = ?,
            result = ?,
            details = COALESCE(details, '') ||
                      CASE
                          WHEN ? IS NOT NULL
                          THEN ' | Recovery time: ' || ? || ' seconds'
                          ELSE ''
                      END
        WHERE id = ?
    """, (
        action,
        result,
        recovery_time,
        recovery_time,
        incident_id
    ))

    conn.commit()
    conn.close()
