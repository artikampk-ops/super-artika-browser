#!/usr/bin/env python3
"""ARTIKA admin/control plane server.

This intentionally uses the Python standard library so the server stays small.
It is a control plane only; user machines run the AppImage locally.
"""

from __future__ import annotations

import argparse
import base64
import calendar
import datetime
import hashlib
import hmac
import html
import ipaddress
import json
import os
import re
import secrets
import sqlite3
import threading
import time
from contextlib import contextmanager
from http import HTTPStatus
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any
from urllib.parse import parse_qs, urlparse


DEFAULT_DB = "/var/lib/artika-control-plane/artika.db"
PASSWORD_ITERATIONS = 310_000
# Following counter: follows per report, and how old a follow kept back offline may be.
FOLLOWS_PER_REQUEST = 100
FOLLOW_MAX_AGE = 7 * 86400
# The work day (the 7 PM - 11 AM shift) runs from 11:00 to 11:00 local time; the following
# counter starts again at 11:00. A day is named after the date it starts on.
WORK_DAY_START = 11 * 3600
ROOM_CODE = re.compile(r"^([A-Za-z]+-\d+)")


# The office's time zone for the work day, in minutes east of UTC (Pakistan, UTC+5, no
# daylight saving). Fixed on the server: a PC whose time zone is set wrong (clock set by
# hand) must not move the 11 AM reset to another hour.


def follow_shift(offset_minutes: int) -> int:
    """The work day's UTC offset in seconds (east positive): the office's (Pakistan time),
    whatever the caller's PC reports (`offset_minutes` is ignored)."""
    try:
        minutes = int(os.environ.get("ARTIKA_WORK_DAY_UTC_OFFSET_MINUTES", "") or 300)
    except ValueError:
        minutes = 300
    return max(-840, min(840, minutes)) * 60


def work_day_start(moment: int, shift: int) -> int:
    """When the work day containing `moment` started (UTC seconds)."""
    return (moment + shift - WORK_DAY_START) // 86400 * 86400 + WORK_DAY_START - shift


def room_code(username: str) -> str:
    """The room an agent sits in, from their username: ST-001SE01 -> ST-001. "" if none."""
    match = ROOM_CODE.match(username or "")
    return match.group(1).upper() if match else ""


def _env_int(name: str, default: int, minimum: int = 1) -> int:
    try:
        return max(minimum, int(os.environ.get(name, "") or default))
    except ValueError:
        return default


# App sessions slide while the client is in use, but never outlive the absolute limit.
SESSION_TTL = _env_int("ARTIKA_SESSION_TTL_HOURS", 12) * 60 * 60
SESSION_MAX_LIFETIME = _env_int("ARTIKA_SESSION_MAX_DAYS", 30) * 24 * 60 * 60
ADMIN_SESSION_TTL = _env_int("ARTIKA_ADMIN_SESSION_TTL_HOURS", 12) * 60 * 60
SESSION_RENEW_SLACK = 5 * 60  # extend expiry at most once per five minutes (fewer writes)
PRESENCE_WINDOW = 75  # seconds since the last client poll for a user to count as online
MAX_BODY_BYTES = 8 * 1024 * 1024
ADMIN_ROLES = {"admin", "super_admin"}
ROLE_RANK = {
    "employee": 0,
    "assistant_team_lead": 1,
    "team_lead": 2,
    "sales_head": 3,
    "admin": 4,
    "super_admin": 5,
}
ADMIN_SESSION_COOKIE = "artika_admin_session"
LEGACY_ADMIN_COOKIE = "artika_admin_token"
SALES_HEAD_USERNAME = "ST-001SE01"
APPLICATION_ROLES = {"sales_head", "team_lead", "assistant_team_lead", "employee"}
PARENT_ROLES = {
    "sales_head": {"admin", "super_admin"},
    "team_lead": {"admin", "super_admin", "sales_head"},
    "assistant_team_lead": {"team_lead"},
    "employee": {"sales_head", "team_lead", "assistant_team_lead"},
}

# Per-scope attempt limits for the public internet: (attempts, window seconds).
# Sign-in limits count FAILED attempts only, so an office behind one public IP
# address is not locked out by its own successful sign-ins.
RATE_LIMITS = {
    "register": (10, 10 * 60),          # new device enrolments per IP
    "login": (40, 5 * 60),              # failed app sign-ins per IP
    "login-user": (8, 15 * 60),         # failed app sign-ins per username
    "admin-login": (10, 5 * 60),        # failed admin sign-ins per IP
    "admin-login-user": (8, 15 * 60),   # failed admin sign-ins per username
}


class RateLimiter:
    """In-memory per-key attempt limiter for public endpoints."""

    MAX_KEYS = 10_000

    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._attempts: dict[str, list[float]] = {}

    def _recent(self, key: str, window: int, moment: float) -> list[float]:
        return [stamp for stamp in self._attempts.get(key, []) if stamp > moment - window]

    def check(self, key: str, limit: int, window: int) -> int:
        """Seconds until the caller may retry (0 when allowed) without recording an attempt."""
        moment = time.time()
        with self._lock:
            recent = self._recent(key, window, moment)
            if len(recent) >= limit:
                return max(1, int(recent[0] + window - moment) + 1)
            return 0

    def hit(self, key: str, limit: int, window: int) -> int:
        """Record an attempt; return the seconds until the caller may retry, 0 when allowed."""
        moment = time.time()
        with self._lock:
            recent = self._recent(key, window, moment)
            if len(recent) >= limit:
                self._attempts[key] = recent
                return max(1, int(recent[0] + window - moment) + 1)
            recent.append(moment)
            self._attempts[key] = recent
            if len(self._attempts) > self.MAX_KEYS:
                self._evict()
            return 0

    def forget(self, key: str) -> None:
        with self._lock:
            self._attempts.pop(key, None)

    def _evict(self) -> None:
        # Never clear everything: that would hand every blocked caller a fresh budget.
        oldest_first = sorted(self._attempts, key=lambda name: self._attempts[name][-1] if self._attempts[name] else 0)
        for name in oldest_first[: len(oldest_first) // 2]:
            del self._attempts[name]


RATE_LIMITER = RateLimiter()


class Presence:
    """Who polled recently. Kept in memory so a poll never needs a database write."""

    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._seen: dict[int, float] = {}

    def touch(self, user_id: int) -> None:
        with self._lock:
            self._seen[int(user_id)] = time.time()

    def forget(self, user_id: int) -> None:
        with self._lock:
            self._seen.pop(int(user_id), None)

    def online(self) -> set[int]:
        cutoff = time.time() - PRESENCE_WINDOW
        with self._lock:
            for user_id in [key for key, stamp in self._seen.items() if stamp < cutoff]:
                del self._seen[user_id]
            return set(self._seen)


PRESENCE = Presence()


def device_hash(token: str) -> str:
    """Device tokens are stored hashed, like session tokens."""
    return "sha256:" + hashlib.sha256(str(token).encode("utf-8")).hexdigest()


def would_cycle(conn: sqlite3.Connection, user_id: int, parent_id: int | None) -> bool:
    """True when making parent_id the manager of user_id would create a reporting loop."""
    seen = {user_id}
    current = parent_id
    while current is not None:
        if current in seen:
            return True
        seen.add(current)
        row = conn.execute("SELECT parent_id FROM users WHERE id = ?", (current,)).fetchone()
        current = row[0] if row else None
    return False


def audit(conn: sqlite3.Connection, actor: Any, action: str, details: dict[str, Any] | None = None) -> None:
    """Append-only record of who changed what. `actor` is an app user id or a label."""
    record = dict(details or {})
    user_id = actor if isinstance(actor, int) else None
    if user_id is None:
        record["actor"] = str(actor)
    conn.execute(
        "INSERT INTO audit_log (user_id, action, details) VALUES (?, ?, ?)",
        (user_id, action, json.dumps(record, sort_keys=True, default=str)[:4000]),
    )


def now() -> int:
    return int(time.time())


def normalize_employee_name(value: Any) -> str:
    if not isinstance(value, str) or len(value.strip()) > 200:
        raise ValueError("Employee name must be text up to 200 characters")
    return value.strip()


PHONE = re.compile(r"^\+?[0-9][0-9 ()-]{2,30}$")


def normalize_phone(value: Any) -> str:
    """An agent's phone number ("" = none): digits with an optional +, spaces, dashes."""
    if value is None:
        return ""
    if not isinstance(value, str):
        raise ValueError("Phone number must be text")
    value = value.strip()
    if value and not PHONE.match(value):
        raise ValueError("Phone number may hold digits, +, spaces and dashes only")
    return value


def validate_sales_head(username: str, role: str) -> None:
    if role == "sales_head" and username != SALES_HEAD_USERNAME:
        raise ValueError("Sale Head is reserved for ST-001SE01 (Wajahat Hussain)")


def json_bytes(payload: Any) -> bytes:
    return json.dumps(payload, sort_keys=True, separators=(",", ":")).encode("utf-8")



# ---------- central account records (Super ARTIKA "Accounts") ----------

ACCOUNT_STATUSES = ("Working", "Needs login", "Locked", "Suspended", "Banned")
SHEET_HEADER = [
    "Room Code", "Agent Name", "Agent Code", "X Username", "X Password", "Discord Username",
    "Discord Password", "2FA Status", "2FA Secret", "Account Status", "Account Type", "ARTIKA ID",
]
BASE32_SECRET = re.compile(r"^[A-Z2-7]{16,128}=*$")


def normalize_totp_secret(value: Any) -> str:
    """A 2FA (TOTP) setup key as X shows it: base32, spaces and case ignored ("" = none)."""
    if value is None:
        return ""
    if not isinstance(value, str):
        raise ValueError("2FA secret must be text")
    secret = re.sub(r"[\s-]", "", value).upper()
    if secret and not BASE32_SECRET.match(secret):
        raise ValueError("2FA secret must be the setup key X shows (letters A-Z and digits 2-7)")
    return secret


class SecretBox:
    """Authenticated encryption from the standard library: an HMAC-SHA256 counter-mode
    keystream with an HMAC-SHA256 tag over nonce and ciphertext (encrypt-then-MAC).
    Separate keys for both are derived from one 32-byte master key."""

    def __init__(self, key: bytes) -> None:
        if len(key) != 32:
            raise ValueError("The secret key must be 32 bytes")
        self.enc_key = hmac.new(key, b"artika-accounts-enc", hashlib.sha256).digest()
        self.mac_key = hmac.new(key, b"artika-accounts-mac", hashlib.sha256).digest()

    def _stream(self, nonce: bytes, length: int) -> bytes:
        blocks = []
        for counter in range((length + 31) // 32):
            blocks.append(hmac.new(self.enc_key, nonce + counter.to_bytes(8, "big"), hashlib.sha256).digest())
        return b"".join(blocks)[:length]

    def seal(self, data: bytes) -> str:
        nonce = secrets.token_bytes(16)
        cipher = bytes(a ^ b for a, b in zip(data, self._stream(nonce, len(data))))
        tag = hmac.new(self.mac_key, b"v1" + nonce + cipher, hashlib.sha256).digest()
        return "v1:" + base64.b64encode(nonce + cipher + tag).decode("ascii")

    def open(self, text: str) -> bytes:
        if not text.startswith("v1:"):
            raise ValueError("Unknown secret format")
        raw = base64.b64decode(text[3:])
        nonce, cipher, tag = raw[:16], raw[16:-32], raw[-32:]
        if len(raw) < 48 or not hmac.compare_digest(tag, hmac.new(self.mac_key, b"v1" + nonce + cipher, hashlib.sha256).digest()):
            raise ValueError("The stored secret was altered or the key changed")
        return bytes(a ^ b for a, b in zip(cipher, self._stream(nonce, len(cipher))))


def load_secret_key(db_path: str) -> bytes:
    """ARTIKA_SECRET_KEY (base64, 32 bytes) or a key file beside the database, made once."""
    configured = os.environ.get("ARTIKA_SECRET_KEY", "").strip()
    if configured:
        return base64.b64decode(configured)
    path = Path(db_path).parent / "artika-secret.key"
    if not path.exists():
        fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        with os.fdopen(fd, "wb") as handle:
            handle.write(secrets.token_bytes(32))
    return path.read_bytes()


# ---- Google service account sign-in (RS256 JWT), standard library only ----

def _der_item(data: bytes, pos: int) -> tuple[int, bytes, int]:
    tag, length = data[pos], data[pos + 1]
    pos += 2
    if length & 0x80:
        size = length & 0x7F
        length = int.from_bytes(data[pos:pos + size], "big")
        pos += size
    return tag, data[pos:pos + length], pos + length


def _der_sequence(body: bytes) -> list[tuple[int, bytes]]:
    items, pos = [], 0
    while pos < len(body):
        tag, value, pos = _der_item(body, pos)
        items.append((tag, value))
    return items


def rsa_private_key(pem: str) -> tuple[int, int, int]:
    """(n, e, d) of a PKCS#8 ("BEGIN PRIVATE KEY", as Google issues) or PKCS#1 RSA key."""
    lines = [line.strip() for line in pem.strip().splitlines() if line.strip() and not line.startswith("-----")]
    der = base64.b64decode("".join(lines))
    _, body, _ = _der_item(der, 0)
    items = _der_sequence(body)
    if len(items) >= 3 and items[1][0] == 0x30 and items[2][0] == 0x04:  # PKCS#8 wraps PKCS#1
        _, body, _ = _der_item(items[2][1], 0)
        items = _der_sequence(body)
    numbers = [int.from_bytes(value, "big") for tag, value in items if tag == 0x02]
    if len(numbers) < 4:
        raise ValueError("Not an RSA private key")
    return numbers[1], numbers[2], numbers[3]


SHA256_DIGEST_INFO = bytes.fromhex("3031300d060960864801650304020105000420")


def rs256_sign(key: tuple[int, int, int], message: bytes) -> bytes:
    """RSASSA-PKCS1-v1_5 with SHA-256."""
    n, _, d = key
    size = (n.bit_length() + 7) // 8
    digest = SHA256_DIGEST_INFO + hashlib.sha256(message).digest()
    encoded = b"\x00\x01" + b"\xff" * (size - len(digest) - 3) + b"\x00" + digest
    return pow(int.from_bytes(encoded, "big"), d, n).to_bytes(size, "big")


def b64url(data: bytes) -> str:
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode("ascii")


class SheetSync:
    """Keeps a Google Sheet tab equal to the account records. Every change pokes it; a
    background thread rewrites the tab a few seconds later (repeated pokes coalesce).

    Configured by GOOGLE_SERVICE_ACCOUNT_JSON (the key file's JSON), GOOGLE_SHEET_ID and
    optionally GOOGLE_SHEET_TAB (default "Accounts"). Without them it does nothing.
    """

    TOKEN_URL = "https://oauth2.googleapis.com/token"
    SCOPE = "https://www.googleapis.com/auth/spreadsheets"

    def __init__(self, store: "Store") -> None:
        self.store = store
        self.sheet_id = os.environ.get("GOOGLE_SHEET_ID", "").strip()
        self.tab = os.environ.get("GOOGLE_SHEET_TAB", "").strip() or "Accounts"
        self.account: dict[str, Any] | None = None
        raw = os.environ.get("GOOGLE_SERVICE_ACCOUNT_JSON", "").strip()
        self.error = ""
        if raw:
            try:
                self.account = json.loads(raw)
                self.key = rsa_private_key(self.account["private_key"])
            except (ValueError, KeyError, TypeError) as exc:
                self.account = None
                self.error = f"The service account key could not be read: {exc}"
        self.token = ""
        self.token_expires = 0.0
        self.last_sync = 0
        self.rows = 0
        self.wake = threading.Event()
        self.thread: threading.Thread | None = None

    @property
    def configured(self) -> bool:
        return bool(self.account and self.sheet_id)

    def status(self) -> dict[str, Any]:
        return {
            "configured": self.configured,
            "service_account": (self.account or {}).get("client_email", ""),
            "last_sync": self.last_sync,
            "rows": self.rows,
            "error": self.error,
        }

    def start(self) -> None:
        if not self.configured or self.thread:
            return
        self.thread = threading.Thread(target=self._run, name="sheet-sync", daemon=True)
        self.thread.start()
        self.poke()

    def poke(self) -> None:
        self.wake.set()

    def _run(self) -> None:
        while True:
            self.wake.wait(timeout=1800)  # also a full refresh every half hour
            time.sleep(3)
            self.wake.clear()
            try:
                self.sync()
                self.error = ""
            except Exception as exc:  # keep running; the next poke tries again
                self.error = str(exc)[:300]
                print(f"WARNING: Google Sheet sync failed: {self.error}")
                time.sleep(30)

    def _request(self, method: str, url: str, body: Any = None, form: dict[str, str] | None = None) -> Any:
        import urllib.error
        import urllib.parse
        import urllib.request

        headers = {}
        data = None
        if form is not None:
            data = urllib.parse.urlencode(form).encode("ascii")
            headers["Content-Type"] = "application/x-www-form-urlencoded"
        elif body is not None:
            data = json_bytes(body)
            headers["Content-Type"] = "application/json"
        if not url.startswith(self.TOKEN_URL):
            headers["Authorization"] = f"Bearer {self._access_token()}"
        request = urllib.request.Request(url, data=data, method=method, headers=headers)
        try:
            with urllib.request.urlopen(request, timeout=30) as response:
                text = response.read().decode("utf-8")
        except urllib.error.HTTPError as exc:
            detail = exc.read().decode("utf-8", "replace")[:300]
            raise RuntimeError(f"Google answered {exc.code}: {detail}") from None
        return json.loads(text) if text else {}

    def _access_token(self) -> str:
        if self.token and time.time() < self.token_expires - 60:
            return self.token
        moment = int(time.time())
        header = b64url(json_bytes({"alg": "RS256", "typ": "JWT"}))
        claims = b64url(json_bytes({
            "iss": self.account["client_email"], "scope": self.SCOPE, "aud": self.TOKEN_URL,
            "iat": moment, "exp": moment + 3600,
        }))
        signing_input = f"{header}.{claims}".encode("ascii")
        assertion = f"{header}.{claims}.{b64url(rs256_sign(self.key, signing_input))}"
        answer = self._request("POST", self.TOKEN_URL, form={
            "grant_type": "urn:ietf:params:oauth:grant-type:jwt-bearer", "assertion": assertion,
        })
        self.token = answer["access_token"]
        self.token_expires = time.time() + int(answer.get("expires_in", 3600))
        return self.token

    def sync(self) -> None:
        """Rewrites the all-accounts tab and one tab per room (plus Reserve). Other tabs of
        the spreadsheet are never touched."""
        from urllib.parse import quote

        tabs = {self.tab: [SHEET_HEADER] + self.store.sheet_rows()}
        for title, rows in self.store.sheet_room_tabs().items():
            if title != self.tab:
                tabs[title] = rows
        base = f"https://sheets.googleapis.com/v4/spreadsheets/{quote(self.sheet_id)}"
        sheet = self._request("GET", f"{base}?fields=sheets.properties.title")
        titles = {s["properties"]["title"] for s in sheet.get("sheets", [])}
        missing = [title for title in tabs if title not in titles]
        if missing:
            self._request("POST", f"{base}:batchUpdate", {"requests": [{"addSheet": {"properties": {"title": t}}} for t in missing]})
        ranges = [f"'{title}'" for title in tabs]
        self._request("POST", f"{base}/values:batchClear", {"ranges": ranges})
        self._request("POST", f"{base}/values:batchUpdate", {
            "valueInputOption": "RAW",
            "data": [{"range": f"'{title}'!A1", "values": rows} for title, rows in tabs.items()],
        })
        self.last_sync = now()
        self.rows = len(tabs[self.tab]) - 1

def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


_DIGEST_CACHE: dict[tuple[str, int, int], str] = {}
_DIGEST_LOCK = threading.Lock()


def cached_sha256(path: Path) -> str:
    """Hash a release file once per change instead of on every unauthenticated request."""
    stat = path.stat()
    key = (str(path), stat.st_mtime_ns, stat.st_size)
    with _DIGEST_LOCK:
        if key not in _DIGEST_CACHE:
            _DIGEST_CACHE.clear()
            _DIGEST_CACHE[key] = sha256_file(path)
        return _DIGEST_CACHE[key]


def hash_password(password: str, salt: bytes | None = None) -> str:
    actual_salt = salt or secrets.token_bytes(16)
    digest = hashlib.pbkdf2_hmac("sha256", password.encode("utf-8"), actual_salt, PASSWORD_ITERATIONS)
    return "pbkdf2_sha256${}${}${}".format(
        PASSWORD_ITERATIONS,
        base64.urlsafe_b64encode(actual_salt).decode("ascii"),
        base64.urlsafe_b64encode(digest).decode("ascii"),
    )


def verify_password(password: str, encoded: str) -> bool:
    try:
        algorithm, iterations, salt_text, digest_text = encoded.split("$", 3)
        if algorithm != "pbkdf2_sha256":
            return False
        salt = base64.urlsafe_b64decode(salt_text.encode("ascii"))
        expected = base64.urlsafe_b64decode(digest_text.encode("ascii"))
        actual = hashlib.pbkdf2_hmac("sha256", password.encode("utf-8"), salt, int(iterations))
        return secrets.compare_digest(actual, expected)
    except (ValueError, TypeError):
        return False


class Store:
    def __init__(self, path: str, require_device_approval: bool = False) -> None:
        self.path = path
        self.require_device_approval = require_device_approval
        self._box: SecretBox | None = None
        self.sheet = SheetSync(self)
        Path(path).parent.mkdir(parents=True, exist_ok=True)
        self._init()

    @contextmanager
    def connect(self):
        conn = sqlite3.connect(self.path, timeout=30)
        conn.row_factory = sqlite3.Row
        conn.execute("PRAGMA foreign_keys = ON")
        conn.execute("PRAGMA busy_timeout = 30000")
        conn.execute("PRAGMA synchronous = NORMAL")
        try:
            yield conn
            conn.commit()
        except Exception:
            conn.rollback()
            raise
        finally:
            conn.close()

    def _init(self) -> None:
        try:
            setup = sqlite3.connect(self.path, timeout=30)
            setup.execute("PRAGMA journal_mode = WAL")  # readers no longer block the writer
            setup.close()
        except sqlite3.Error:
            pass  # e.g. a filesystem without shared-memory support; the default journal still works
        with self.connect() as conn:
            migrate_device_users = not conn.execute(
                "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'device_users'"
            ).fetchone()
            conn.executescript(
                """
                CREATE TABLE IF NOT EXISTS devices (
                    id TEXT PRIMARY KEY,
                    name TEXT NOT NULL,
                    hostname TEXT NOT NULL,
                    platform TEXT NOT NULL,
                    token TEXT NOT NULL,
                    session_public_key TEXT,
                    version TEXT,
                    first_seen INTEGER NOT NULL,
                    last_seen INTEGER NOT NULL,
                    disabled INTEGER NOT NULL DEFAULT 0
                );
                CREATE UNIQUE INDEX IF NOT EXISTS idx_devices_token ON devices(token);
                CREATE TABLE IF NOT EXISTS device_users (
                    device_id TEXT NOT NULL REFERENCES devices(id) ON DELETE CASCADE,
                    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                    PRIMARY KEY (device_id, user_id)
                );
                CREATE INDEX IF NOT EXISTS idx_device_users_user ON device_users(user_id);


                CREATE TABLE IF NOT EXISTS users (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    username TEXT UNIQUE NOT NULL,
                    employee_name TEXT NOT NULL DEFAULT '',
                    password_hash TEXT NOT NULL,
                    role TEXT DEFAULT 'employee',
                    application_role TEXT NOT NULL DEFAULT 'employee',
                    parent_id INTEGER,
                    maintenance INTEGER NOT NULL DEFAULT 0,
                    migration_completed INTEGER NOT NULL DEFAULT 0,
                    created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
                    updated_at DATETIME DEFAULT CURRENT_TIMESTAMP,
                    FOREIGN KEY (parent_id) REFERENCES users(id) ON DELETE SET NULL
                );

                CREATE TABLE IF NOT EXISTS profiles (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    name TEXT NOT NULL,
                    created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
                    updated_at DATETIME DEFAULT CURRENT_TIMESTAMP
                );

                CREATE TABLE IF NOT EXISTS discord_accounts (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                    name TEXT NOT NULL,
                    created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
                    updated_at DATETIME DEFAULT CURRENT_TIMESTAMP,
                    UNIQUE(user_id, name)
                );

                CREATE TABLE IF NOT EXISTS profile_assignments (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    profile_id INTEGER NOT NULL,
                    user_id INTEGER NOT NULL,
                    created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
                    FOREIGN KEY (profile_id) REFERENCES profiles(id) ON DELETE CASCADE,
                    FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE,
                    UNIQUE(profile_id, user_id)
                );

                CREATE TABLE IF NOT EXISTS audit_log (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    user_id INTEGER,
                    action TEXT,
                    details TEXT,
                    timestamp DATETIME DEFAULT CURRENT_TIMESTAMP,
                    FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE SET NULL
                );

                CREATE TABLE IF NOT EXISTS sessions (
                    token_hash TEXT PRIMARY KEY,
                    user_id INTEGER NOT NULL,
                    device_id TEXT NOT NULL,
                    expires_at INTEGER NOT NULL,
                    FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE,
                    FOREIGN KEY (device_id) REFERENCES devices(id) ON DELETE CASCADE
                );
                CREATE TABLE IF NOT EXISTS session_bundles (
                    profile_id INTEGER NOT NULL,
                    user_id INTEGER NOT NULL,
                    device_id TEXT NOT NULL,
                    envelope TEXT NOT NULL,
                    updated_at INTEGER NOT NULL,
                    PRIMARY KEY (profile_id, device_id),
                    FOREIGN KEY (profile_id) REFERENCES profiles(id) ON DELETE CASCADE,
                    FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE,
                    FOREIGN KEY (device_id) REFERENCES devices(id) ON DELETE CASCADE
                );
                CREATE TABLE IF NOT EXISTS workspace_session_bundles (
                    profile_id INTEGER NOT NULL,
                    user_id INTEGER NOT NULL,
                    device_id TEXT NOT NULL,
                    envelope TEXT NOT NULL,
                    updated_at INTEGER NOT NULL,
                    PRIMARY KEY (profile_id, user_id, device_id),
                    FOREIGN KEY (profile_id) REFERENCES profiles(id) ON DELETE CASCADE,
                    FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE,
                    FOREIGN KEY (device_id) REFERENCES devices(id) ON DELETE CASCADE
                );

                CREATE TABLE IF NOT EXISTS discord_session_bundles (
                    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                    device_id TEXT NOT NULL REFERENCES devices(id) ON DELETE CASCADE,
                    envelope TEXT NOT NULL,
                    updated_at INTEGER NOT NULL,
                    PRIMARY KEY (user_id, device_id)
                );

                CREATE TABLE IF NOT EXISTS discord_profile_bundles (
                    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                    profile_id INTEGER NOT NULL,
                    device_id TEXT NOT NULL REFERENCES devices(id) ON DELETE CASCADE,
                    envelope TEXT NOT NULL,
                    updated_at INTEGER NOT NULL,
                    PRIMARY KEY (user_id, profile_id, device_id)
                );

                CREATE TABLE IF NOT EXISTS admin_users (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    username TEXT UNIQUE NOT NULL,
                    password_hash TEXT NOT NULL,
                    role TEXT NOT NULL DEFAULT 'admin',
                    created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
                    last_login DATETIME
                );

                CREATE TABLE IF NOT EXISTS admin_sessions (
                    token_hash TEXT PRIMARY KEY,
                    admin_id INTEGER NOT NULL,
                    expires_at INTEGER NOT NULL,
                    FOREIGN KEY (admin_id) REFERENCES admin_users(id) ON DELETE CASCADE
                );
                """
            )
            device_cols = {row["name"] for row in conn.execute("PRAGMA table_info(devices)")}
            if "session_public_key" not in device_cols:
                conn.execute("ALTER TABLE devices ADD COLUMN session_public_key TEXT")
            if "username" not in device_cols:
                conn.execute("ALTER TABLE devices ADD COLUMN username TEXT")
            if "device_section" not in device_cols:
                conn.execute(
                    "ALTER TABLE devices ADD COLUMN device_section TEXT NOT NULL DEFAULT 'office' "
                    "CHECK (device_section IN ('office', 'external'))"
                )
            if migrate_device_users:
                conn.execute(
                    "INSERT OR IGNORE INTO device_users(device_id, user_id) "
                    "SELECT d.id, u.id FROM devices d JOIN users u ON u.username = d.username"
                )
            user_cols = {row["name"] for row in conn.execute("PRAGMA table_info(users)")}
            if "employee_name" not in user_cols:
                conn.execute("ALTER TABLE users ADD COLUMN employee_name TEXT NOT NULL DEFAULT ''")
            if "phone" not in user_cols:
                conn.execute("ALTER TABLE users ADD COLUMN phone TEXT NOT NULL DEFAULT ''")
            if "maintenance" not in user_cols:
                conn.execute("ALTER TABLE users ADD COLUMN maintenance INTEGER NOT NULL DEFAULT 0")
            if "password_hash" not in user_cols:
                conn.execute("ALTER TABLE users ADD COLUMN password_hash TEXT NOT NULL DEFAULT ''")
            if "migration_completed" not in user_cols:
                conn.execute("ALTER TABLE users ADD COLUMN migration_completed INTEGER NOT NULL DEFAULT 0")
            if "application_role" not in user_cols:
                conn.execute("ALTER TABLE users ADD COLUMN application_role TEXT NOT NULL DEFAULT 'employee'")
                conn.execute(
                    "UPDATE users SET application_role = role WHERE role IN ('sales_head', 'team_lead', 'assistant_team_lead', 'employee')"
                )
            if conn.execute("SELECT COUNT(*) FROM users WHERE role = 'sales_head'").fetchone()[0] > 1:
                print("WARNING: more than one Sale Head exists; fix the roles in the admin panel. Uniqueness is not enforced until then.")
            else:
                conn.execute("CREATE UNIQUE INDEX IF NOT EXISTS idx_single_sales_head ON users(role) WHERE role = 'sales_head'")
            for table in ("sessions", "admin_sessions"):
                columns = {row["name"] for row in conn.execute(f"PRAGMA table_info({table})")}
                if "created_at" not in columns:
                    conn.execute(f"ALTER TABLE {table} ADD COLUMN created_at INTEGER NOT NULL DEFAULT 0")
            moment = now()
            conn.execute("UPDATE sessions SET created_at = ? WHERE created_at = 0", (moment,))
            conn.execute("UPDATE admin_sessions SET created_at = ? WHERE created_at = 0", (moment,))
            # Older builds issued sessions that never expired; bring them inside the current limits.
            conn.execute("UPDATE sessions SET expires_at = ? WHERE expires_at > ?", (moment + SESSION_TTL, moment + SESSION_TTL))
            conn.execute(
                "UPDATE admin_sessions SET expires_at = ? WHERE expires_at > ?",
                (moment + ADMIN_SESSION_TTL, moment + ADMIN_SESSION_TTL),
            )
            for row in conn.execute("SELECT id, token FROM devices WHERE token NOT LIKE 'sha256:%'").fetchall():
                conn.execute("UPDATE devices SET token = ? WHERE id = ?", (device_hash(row["token"]), row["id"]))
            conn.executescript(
                """
                CREATE INDEX IF NOT EXISTS idx_sessions_user ON sessions(user_id);
                CREATE INDEX IF NOT EXISTS idx_sessions_device ON sessions(device_id);
                CREATE INDEX IF NOT EXISTS idx_users_parent ON users(parent_id);
                CREATE INDEX IF NOT EXISTS idx_profile_assignments_user ON profile_assignments(user_id);
                CREATE TABLE IF NOT EXISTS follows (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                    profile_id INTEGER,
                    target TEXT NOT NULL,
                    followed_at INTEGER NOT NULL
                );
                CREATE INDEX IF NOT EXISTS idx_follows_user_time ON follows(user_id, followed_at);
                CREATE INDEX IF NOT EXISTS idx_follows_repeat ON follows(profile_id, target, followed_at);
                -- Notifications of agents' X and Discord IDs, sent by their PCs, so team
                -- leaders see them (Team Leader notification panel). Kept for 7 days.
                CREATE TABLE IF NOT EXISTS team_notices (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    owner_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                    kind TEXT NOT NULL,
                    profile_id INTEGER NOT NULL,
                    title TEXT NOT NULL,
                    body TEXT NOT NULL,
                    at INTEGER NOT NULL,
                    created_at INTEGER NOT NULL
                );
                CREATE INDEX IF NOT EXISTS idx_team_notices_owner ON team_notices(owner_id, id);
                -- Reserve Accounts: the sign-in of an X profile assigned to nobody, encrypted
                -- for every admin PC (owner 0 in the envelope context).
                CREATE TABLE IF NOT EXISTS reserve_bundles (
                    profile_id INTEGER NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
                    device_id TEXT NOT NULL REFERENCES devices(id) ON DELETE CASCADE,
                    envelope TEXT NOT NULL,
                    updated_at INTEGER NOT NULL,
                    PRIMARY KEY (profile_id, device_id)
                );
                -- Accounts: one record per X profile (kept after the profile is deleted).
                -- secret: SecretBox of {"x_password", "discord_password", "totp_secret"}.
                CREATE TABLE IF NOT EXISTS accounts (
                    profile_id INTEGER PRIMARY KEY,
                    name TEXT NOT NULL DEFAULT '',
                    x_username TEXT NOT NULL DEFAULT '',
                    discord_username TEXT NOT NULL DEFAULT '',
                    secret TEXT NOT NULL DEFAULT '',
                    has_x_password INTEGER NOT NULL DEFAULT 0,
                    has_discord_password INTEGER NOT NULL DEFAULT 0,
                    has_2fa INTEGER NOT NULL DEFAULT 0,
                    status TEXT NOT NULL DEFAULT 'Working',
                    deleted INTEGER NOT NULL DEFAULT 0,
                    updated_at INTEGER NOT NULL DEFAULT 0
                );
                CREATE TABLE IF NOT EXISTS account_history (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    profile_id INTEGER NOT NULL,
                    at INTEGER NOT NULL,
                    actor TEXT NOT NULL DEFAULT '',
                    action TEXT NOT NULL,
                    details TEXT NOT NULL DEFAULT ''
                );
                CREATE INDEX IF NOT EXISTS idx_account_history_profile ON account_history(profile_id, at);
                """
            )
            conn.execute(
                """INSERT OR IGNORE INTO workspace_session_bundles
                   (profile_id, user_id, device_id, envelope, updated_at)
                   SELECT profile_id, user_id, device_id, envelope, updated_at FROM session_bundles"""
            )

    def register(self, payload: dict[str, Any]) -> dict[str, Any]:
        token = str(payload.get("token") or "")
        hostname = str(payload.get("hostname") or "unknown")[:128]
        platform = str(payload.get("platform") or "unknown")[:128]
        name = str(payload.get("name") or hostname)[:128]
        version = str(payload.get("version") or "")[:64]
        seen = now()

        with self.connect() as conn:
            if token:
                row = conn.execute("SELECT * FROM devices WHERE token = ?", (device_hash(token),)).fetchone()
                if row:
                    conn.execute(
                        """
                        UPDATE devices
                           SET name = ?, hostname = ?, platform = ?, version = ?, last_seen = ?
                         WHERE id = ?
                        """,
                        (name, hostname, platform, version, seen, row["id"]),
                    )
                    return dict(row) | {
                        "token": token,
                        "name": name,
                        "hostname": hostname,
                        "platform": platform,
                        "version": version,
                        "last_seen": seen,
                    }

            device_id = f"artika-{secrets.token_hex(4)}"
            device_token = secrets.token_urlsafe(32)
            disabled = 1 if self.require_device_approval or payload.get("recovery") is True else 0
            conn.execute(
                """
                INSERT INTO devices
                    (id, name, hostname, platform, token, version, first_seen, last_seen, disabled)
                VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
                """,
                (device_id, name, hostname, platform, device_hash(device_token), version, seen, seen, disabled),
            )
            return {
                "id": device_id,
                "name": name,
                "hostname": hostname,
                "platform": platform,
                "token": device_token,
                "version": version,
                "first_seen": seen,
                "last_seen": seen,
                "disabled": disabled,
            }

    @staticmethod
    def _devices(conn: sqlite3.Connection) -> list[dict[str, Any]]:
        devices = [dict(row) for row in conn.execute(
            "SELECT id, name, hostname, platform, version, first_seen, last_seen, disabled, "
            "CASE WHEN LOWER(platform) LIKE '%android%' THEN 'android' ELSE device_section END AS section "
            "FROM devices ORDER BY last_seen DESC"
        )]
        assignments: dict[str, list[str]] = {}
        for row in conn.execute(
            "SELECT b.device_id, u.username FROM device_users b JOIN users u ON u.id = b.user_id ORDER BY u.username"
        ):
            assignments.setdefault(row["device_id"], []).append(row["username"])
        for device in devices:
            device["usernames"] = assignments.get(device["id"], [])
            device["username"] = device["usernames"][0] if device["usernames"] else None
        return devices

    def list_devices(self) -> list[dict[str, Any]]:
        with self.connect() as conn:
            return self._devices(conn)

    def knows_device_token(self, token: str) -> bool:
        """True for any enrolled device, approved or not (used to skip the enrolment limit)."""
        if not token:
            return False
        with self.connect() as conn:
            return conn.execute("SELECT 1 FROM devices WHERE token = ?", (device_hash(token),)).fetchone() is not None

    def has_device_token(self, token: str) -> bool:
        if not token:
            return False
        with self.connect() as conn:
            row = conn.execute(
                "SELECT id FROM devices WHERE token = ? AND disabled = 0",
                (device_hash(token),),
            ).fetchone()
            return row is not None

    def login(self, device_token: str, username: str, password: str) -> dict[str, Any] | None:
        with self.connect() as conn:
            row = conn.execute(
                """SELECT d.id AS device_id, u.id AS user_id, u.username, u.employee_name, u.password_hash, u.role,
                          u.parent_id, u.maintenance
                     FROM devices d JOIN device_users b ON b.device_id = d.id
                     JOIN users u ON u.id = b.user_id
                    WHERE d.token = ? AND d.disabled = 0 AND u.username = ?""",
                (device_hash(device_token), username),
            ).fetchone()
            if not row or row["maintenance"] or not verify_password(password, row["password_hash"]):
                return None
            token = secrets.token_urlsafe(32)
            token_hash = hashlib.sha256(token.encode("utf-8")).hexdigest()
            conn.execute("DELETE FROM sessions WHERE expires_at <= ?", (now(),))
            conn.execute(
                "INSERT INTO sessions (token_hash, user_id, device_id, expires_at, created_at) VALUES (?, ?, ?, ?, ?)",
                (token_hash, row["user_id"], row["device_id"], now() + SESSION_TTL, now()),
            )
            PRESENCE.touch(row["user_id"])
            audit(conn, row["user_id"], "login", {"device": row["device_id"]})
            return {
                "token": token,
                "username": row["username"],
                "user": {
                    "id": row["user_id"],
                    "username": row["username"],
                    "employee_name": row["employee_name"],
                    "role": row["role"],
                    "parent_id": row["parent_id"],
                },
            }

    def workspace_for_session(
        self,
        token: str,
        device_token: str,
        target_user_id: int | None = None,
    ) -> dict[str, Any] | None:
        token_hash = hashlib.sha256(token.encode("utf-8")).hexdigest()
        with self.connect() as conn:
            row = conn.execute(
                """SELECT u.id AS user_id, u.username, u.role, u.maintenance, s.expires_at, s.created_at
                     FROM sessions s JOIN users u ON u.id = s.user_id
                     JOIN devices d ON d.id = s.device_id AND d.disabled = 0
                     JOIN device_users binding ON binding.device_id = d.id AND binding.user_id = s.user_id
                    WHERE s.token_hash = ? AND d.token = ? AND s.expires_at > ?""",
                (token_hash, device_hash(device_token), now()),
            ).fetchone()
            if not row:
                return None
            moment = now()
            renewed = min(moment + SESSION_TTL, row["created_at"] + SESSION_MAX_LIFETIME)
            if renewed - row["expires_at"] > SESSION_RENEW_SLACK:
                conn.execute("UPDATE sessions SET expires_at = ? WHERE token_hash = ?", (renewed, token_hash))
            if not row["maintenance"]:
                PRESENCE.touch(row["user_id"])
            target_id = int(target_user_id) if target_user_id is not None else row["user_id"]
            if target_id != row["user_id"]:
                if row["role"] in {"admin", "super_admin"}:
                    allowed = True
                else:
                    allowed = conn.execute(
                        """WITH RECURSIVE team(id) AS (
                               SELECT ? UNION SELECT u.id FROM users u JOIN team t ON u.parent_id = t.id
                           ) SELECT 1 FROM team WHERE id = ?""",
                        (row["user_id"], target_id),
                    ).fetchone() is not None
                if not allowed:
                    return None
            target = conn.execute(
                "SELECT id, username, employee_name, maintenance FROM users WHERE id = ?", (target_id,)
            ).fetchone()
            if not target:
                return None
            profiles = conn.execute(
                """SELECT p.id, p.name FROM profiles p
                     JOIN profile_assignments a ON a.profile_id = p.id
                    WHERE a.user_id = ? ORDER BY p.name""",
                (target_id,),
            ).fetchall()
            return {
                "user_id": target["id"],
                "actor_role": row["role"],
                "username": target["username"],
                "employee_name": target["employee_name"],
                "maintenance": bool(target["maintenance"]),
                "profiles": [dict(profile) for profile in profiles],
                "discord_accounts": [dict(account) for account in conn.execute(
                    "SELECT id, user_id, name FROM discord_accounts WHERE user_id = ? ORDER BY name, id",
                    (target_id,),
                )],
            }

    def users_for_session(self, token: str, device_token: str) -> list[dict[str, Any]] | None:
        token_hash = hashlib.sha256(token.encode("utf-8")).hexdigest()
        with self.connect() as conn:
            session = conn.execute(
                """SELECT u.id, u.role FROM sessions s JOIN users u ON u.id = s.user_id AND u.maintenance = 0
                    JOIN devices d ON d.id = s.device_id AND d.disabled = 0
                     JOIN device_users binding ON binding.device_id = d.id AND binding.user_id = s.user_id
                    WHERE s.token_hash = ? AND d.token = ? AND s.expires_at > ?""",
                (token_hash, device_hash(device_token), now()),
            ).fetchone()
            if not session:
                return None
            if session["role"] in {"admin", "super_admin"}:
                visible = conn.execute(
                    "SELECT id FROM users ORDER BY role, username"
                ).fetchall()
            else:
                visible = conn.execute(
                    """WITH RECURSIVE tree(id) AS (
                           SELECT ? UNION SELECT u.id FROM users u JOIN tree t ON u.parent_id = t.id
                       ) SELECT id FROM tree""",
                    (session["id"],),
                ).fetchall()
            marks = ",".join("?" for _ in visible)
            if not marks:
                return []
            online = PRESENCE.online()
            # Phone numbers are for admins (Reserve Accounts assigns by them).
            sees_phone = session["role"] in {"admin", "super_admin"}
            return [dict(row) | {"online": row["id"] in online, "phone": row["phone"] if sees_phone else ""} for row in conn.execute(
                f"SELECT id, username, employee_name, phone, role, application_role, parent_id, maintenance, created_at FROM users WHERE id IN ({marks}) ORDER BY role, username",
                [row["id"] for row in visible],
            )]

    # ---------- following counter (Super ARTIKA reports each follow made in X) ----------

    def _app_actor(self, conn: sqlite3.Connection, token: str, device_token: str) -> sqlite3.Row | None:
        token_hash = hashlib.sha256(token.encode("utf-8")).hexdigest()
        return conn.execute(
            """SELECT u.id, u.role FROM sessions s JOIN users u ON u.id = s.user_id AND u.maintenance = 0
                 JOIN devices d ON d.id = s.device_id AND d.disabled = 0
                 JOIN device_users binding ON binding.device_id = d.id AND binding.user_id = s.user_id
                WHERE s.token_hash = ? AND d.token = ? AND s.expires_at > ?""",
            (token_hash, device_hash(device_token), now()),
        ).fetchone()

    @staticmethod
    def _branch_ids(conn: sqlite3.Connection, user_id: int) -> list[int]:
        return [row[0] for row in conn.execute(
            """WITH RECURSIVE tree(id) AS (
                   SELECT ? UNION SELECT u.id FROM users u JOIN tree t ON u.parent_id = t.id
               ) SELECT id FROM tree""",
            (user_id,),
        )]

    def record_follows_for_session(self, token: str, device_token: str, items: Any) -> dict[str, Any] | None:
        """Records follows made by the signed-in user. Each item: profile_id (an X profile
        assigned to them or to someone in their branch; any profile for admins), target (the
        followed X account's numeric id) and at (seconds). The same profile following the same
        account again within 24 hours is counted once."""
        if not isinstance(items, list) or len(items) > FOLLOWS_PER_REQUEST:
            return {"success": False, "message": f"Send a list of at most {FOLLOWS_PER_REQUEST} follows"}
        moment = now()
        with self.connect() as conn:
            actor = self._app_actor(conn, token, device_token)
            if not actor:
                return None
            admin = actor["role"] in {"admin", "super_admin"}
            if admin:
                allowed = {row[0] for row in conn.execute("SELECT id FROM profiles")}
            else:
                branch = self._branch_ids(conn, actor["id"])
                marks = ",".join("?" for _ in branch)
                allowed = {row[0] for row in conn.execute(
                    f"SELECT DISTINCT profile_id FROM profile_assignments WHERE user_id IN ({marks})", branch
                )}
            recorded = 0
            for item in items:
                if not isinstance(item, dict):
                    continue
                profile_id, target, at = item.get("profile_id"), item.get("target"), item.get("at")
                if not isinstance(profile_id, int) or isinstance(profile_id, bool) or profile_id not in allowed:
                    continue
                if not isinstance(target, str) or not target.isascii() or not target.isdigit() or len(target) > 20:
                    continue
                # A follow kept back while the PC was offline keeps its time, within a week.
                at = at if isinstance(at, int) and not isinstance(at, bool) and moment - FOLLOW_MAX_AGE <= at <= moment + 60 else moment
                at = min(at, moment)
                if conn.execute(
                    "SELECT 1 FROM follows WHERE profile_id = ? AND target = ? AND followed_at > ? AND followed_at < ?",
                    (profile_id, target, at - 86400, at + 86400),
                ).fetchone():
                    continue
                conn.execute(
                    "INSERT INTO follows(user_id, profile_id, target, followed_at) VALUES (?, ?, ?, ?)",
                    (actor["id"], profile_id, target, at),
                )
                recorded += 1
            return {"success": True, "recorded": recorded}

    NOTICES_PER_REQUEST = 50
    NOTICE_MAX_AGE = 7 * 86400
    NOTICE_MANAGERS = {"sales_head", "team_lead", "assistant_team_lead", "admin", "super_admin"}

    def record_notices_for_session(self, token: str, device_token: str, items: Any) -> dict[str, Any] | None:
        """Stores new notifications of the signed-in user's own IDs, sent by their PC, for
        their managers' notification panel. Each item: kind ("x" or "discord"), profile_id
        (an X profile assigned to them, or one of their Discord accounts, 0 = the default
        one), title, body and at (milliseconds). Others' IDs are ignored."""
        if not isinstance(items, list) or len(items) > self.NOTICES_PER_REQUEST:
            return {"success": False, "message": f"Send a list of at most {self.NOTICES_PER_REQUEST} notifications"}
        moment = now()
        with self.connect() as conn:
            actor = self._app_actor(conn, token, device_token)
            if not actor:
                return None
            own_x = {row[0] for row in conn.execute("SELECT profile_id FROM profile_assignments WHERE user_id = ?", (actor["id"],))}
            own_discord = {0} | {row[0] for row in conn.execute("SELECT id FROM discord_accounts WHERE user_id = ?", (actor["id"],))}
            recorded = 0
            for item in items:
                if not isinstance(item, dict):
                    continue
                kind, profile_id = item.get("kind"), item.get("profile_id")
                title, body, at = item.get("title"), item.get("body", ""), item.get("at")
                if not isinstance(profile_id, int) or isinstance(profile_id, bool):
                    continue
                if not ((kind == "x" and profile_id in own_x) or (kind == "discord" and profile_id in own_discord)):
                    continue
                if not isinstance(title, str) or not title.strip() or not isinstance(body, str):
                    continue
                at = at // 1000 if isinstance(at, int) and not isinstance(at, bool) else moment
                at = at if moment - self.NOTICE_MAX_AGE <= at <= moment + 60 else moment
                conn.execute(
                    "INSERT INTO team_notices(owner_id, kind, profile_id, title, body, at, created_at) VALUES (?, ?, ?, ?, ?, ?, ?)",
                    (actor["id"], kind, profile_id, title.strip()[:120], body.strip()[:200], min(at, moment), moment),
                )
                recorded += 1
            conn.execute("DELETE FROM team_notices WHERE created_at < ?", (moment - self.NOTICE_MAX_AGE,))
            return {"success": True, "recorded": recorded}

    def team_notices_for_session(self, token: str, device_token: str, since: int) -> dict[str, Any] | None:
        """Notifications of the IDs of everyone in the caller's branch but the caller (their
        own come from their own PC), newer than notice `since`; everyone's for admins. Only
        for managers. `since` 0 gives the latest 30 (to start from). None if not allowed."""
        with self.connect() as conn:
            actor = self._app_actor(conn, token, device_token)
            if not actor or actor["role"] not in self.NOTICE_MANAGERS:
                return None
            if actor["role"] in {"admin", "super_admin"}:
                scope, params = "n.owner_id != ?", [actor["id"]]
            else:
                branch = [i for i in self._branch_ids(conn, actor["id"]) if i != actor["id"]]
                if not branch:
                    return {"items": [], "last": max(since, 0)}
                scope, params = f"n.owner_id IN ({','.join('?' for _ in branch)})", branch
            sql = f"""SELECT n.id, n.owner_id, n.kind, n.profile_id, n.title, n.body, n.at, u.username, u.employee_name,
                             CASE WHEN n.kind = 'x' THEN p.name ELSE COALESCE(d.name, 'Discord') END AS profile_name
                        FROM team_notices n JOIN users u ON u.id = n.owner_id
                        LEFT JOIN profiles p ON n.kind = 'x' AND p.id = n.profile_id
                        LEFT JOIN discord_accounts d ON n.kind = 'discord' AND d.id = n.profile_id
                       WHERE {scope}"""
            if since > 0:
                rows = conn.execute(f"{sql} AND n.id > ? ORDER BY n.id LIMIT 200", [*params, since]).fetchall()
            else:
                rows = conn.execute(f"{sql} ORDER BY n.id DESC LIMIT 30", params).fetchall()[::-1]
            # Where the next call starts: past every notice so far, or past this page when full.
            last = rows[-1]["id"] if since > 0 and len(rows) == 200 else conn.execute("SELECT COALESCE(MAX(id), 0) FROM team_notices").fetchone()[0]
            # Each agent's team leader (the first team_lead above them), for room / team
            # leader filters in the Sale Head's and admins' panel.
            people = {row[0]: (row[1], row[2], row[3] or row[4]) for row in conn.execute("SELECT id, parent_id, role, employee_name, username FROM users")}

            def lead_of(user_id: int) -> tuple[int | None, str]:
                seen, current = set(), user_id
                while current is not None and current not in seen:
                    seen.add(current)
                    parent, role, name = people.get(current, (None, None, ""))
                    if role == "team_lead":
                        return current, name
                    current = parent
                return None, ""

            items = [{
                "id": r["id"], "owner": r["owner_id"], "owner_username": r["username"], "owner_name": r["employee_name"] or "",
                "room": room_code(r["username"]), "kind": r["kind"], "profile": r["profile_id"],
                "profile_name": r["profile_name"] or "", "title": r["title"], "body": r["body"], "at": r["at"] * 1000,
                "team_lead_id": lead_of(r["owner_id"])[0], "team_lead": lead_of(r["owner_id"])[1],
            } for r in rows]
            return {"items": items, "last": max(last, since)}

    def follow_counts_for_session(self, token: str, device_token: str, offset_minutes: int) -> dict[str, Any] | None:
        """Follows by the signed-in user's branch (everyone, for admins): in all, in the
        current work day ("today"), per person, and per work day for the last 14. A work day
        runs from 11:00 to 11:00 in the caller's local time (offset_minutes east of UTC, as
        the PC reports it) and is named after the date it starts on, so the 7 PM - 11 AM
        shift is one day and the counter starts again at 11 AM. Nothing is deleted."""
        shift = follow_shift(offset_minutes)
        today_start = work_day_start(now(), shift)
        since = today_start - 13 * 86400
        with self.connect() as conn:
            actor = self._app_actor(conn, token, device_token)
            if not actor:
                return None
            if actor["role"] in {"admin", "super_admin"}:
                scope, params = "", []
            else:
                branch = self._branch_ids(conn, actor["id"])
                scope, params = f"WHERE user_id IN ({','.join('?' for _ in branch)})", branch
            members = [
                {"user_id": row[0], "total": row[1], "today": row[2] or 0}
                for row in conn.execute(
                    f"SELECT user_id, COUNT(*), SUM(followed_at >= ?) FROM follows {scope} GROUP BY user_id",
                    [today_start, *params],
                )
            ]
            day_scope = f"{scope} AND" if scope else "WHERE"
            days = [
                {"day": row[0], "count": row[1]}
                for row in conn.execute(
                    f"""SELECT date(followed_at + ?, 'unixepoch') AS day, COUNT(*) FROM follows
                        {day_scope} followed_at >= ? GROUP BY day ORDER BY day""",
                    [shift - WORK_DAY_START, *params, since],
                )
            ]
            # Per person and X ID (the agent panel's ID-wise counter, the team's per-ID view).
            profiles = [
                {"user_id": row[0], "profile_id": row[1], "name": row[2], "total": row[3], "today": row[4] or 0, "last_at": row[5]}
                for row in conn.execute(
                    f"""SELECT f.user_id, f.profile_id, COALESCE(p.name, 'Removed ID'), COUNT(*), SUM(f.followed_at >= ?), MAX(f.followed_at)
                          FROM follows f LEFT JOIN profiles p ON p.id = f.profile_id
                          {scope.replace('user_id', 'f.user_id')} GROUP BY f.user_id, f.profile_id ORDER BY COUNT(*) DESC""",
                    [today_start, *params],
                )
            ]
            return {
                "total": sum(m["total"] for m in members),
                "today": sum(m["today"] for m in members),
                "members": members,
                "days": days,
                "profiles": profiles,
            }

    def follow_report_for_session(self, token: str, device_token: str, day: str, offset_minutes: int) -> dict[str, Any] | None:
        """The following report for one work day (see follow_counts_for_session), for the
        caller's branch (everyone, for admins): each person with their agent code (username),
        room code, team leader, total, and follows per X profile (ID); plus room totals.
        Returns {"error": ...} for a bad date."""
        try:
            date = datetime.date.fromisoformat(day)
        except (TypeError, ValueError):
            return {"error": "Choose a date as YYYY-MM-DD"}
        shift = follow_shift(offset_minutes)
        start = calendar.timegm(date.timetuple()) + WORK_DAY_START - shift
        end = start + 86400
        with self.connect() as conn:
            actor = self._app_actor(conn, token, device_token)
            if not actor:
                return None
            admin = actor["role"] in {"admin", "super_admin"}
            visible = (
                [row[0] for row in conn.execute("SELECT id FROM users")] if admin else self._branch_ids(conn, actor["id"])
            )
            marks = ",".join("?" for _ in visible)
            users = {
                row["id"]: row
                for row in conn.execute(
                    f"SELECT id, username, employee_name, role, parent_id FROM users WHERE id IN ({marks})", visible
                )
            } if visible else {}
            parents = {row[0]: (row[1], row[2]) for row in conn.execute("SELECT id, parent_id, role FROM users")}

            def team_lead(user_id: int) -> int | None:
                seen, current = set(), parents.get(user_id, (None, None))[0]
                while current is not None and current not in seen:
                    seen.add(current)
                    parent, role = parents.get(current, (None, None))
                    if role == "team_lead":
                        return current
                    current = parent
                return None

            per_profile: dict[int, list[dict[str, Any]]] = {}
            if users:
                for row in conn.execute(
                    f"""SELECT f.user_id, f.profile_id, COALESCE(p.name, 'Removed ID'), COUNT(*), MAX(f.followed_at) FROM follows f
                          LEFT JOIN profiles p ON p.id = f.profile_id
                         WHERE f.user_id IN ({marks}) AND f.followed_at >= ? AND f.followed_at < ?
                         GROUP BY f.user_id, f.profile_id ORDER BY COUNT(*) DESC""",
                    [*visible, start, end],
                ):
                    per_profile.setdefault(row[0], []).append({"profile_id": row[1], "name": row[2], "count": row[3], "last_at": row[4]})
            members = []
            for uid, user in users.items():
                profiles = per_profile.get(uid, [])
                if user["role"] in {"admin", "super_admin"} and not profiles:
                    continue
                members.append({
                    "user_id": uid,
                    "username": user["username"],
                    "employee_name": user["employee_name"] or "",
                    "role": user["role"],
                    "room": room_code(user["username"]),
                    "team_lead_id": uid if user["role"] == "team_lead" else team_lead(uid),
                    "total": sum(p["count"] for p in profiles),
                    "profiles": profiles,
                })
            members.sort(key=lambda m: (-m["total"], m["username"].lower()))
            rooms: dict[str, int] = {}
            for m in members:
                rooms[m["room"]] = rooms.get(m["room"], 0) + m["total"]
            return {
                "date": date.isoformat(),
                "start": start,
                "end": end,
                "total": sum(m["total"] for m in members),
                "members": members,
                "rooms": [{"room": r, "total": t} for r, t in sorted(rooms.items())],
                "team_leads": [
                    {"user_id": u["id"], "username": u["username"], "employee_name": u["employee_name"] or ""}
                    for u in conn.execute(
                        f"SELECT id, username, employee_name FROM users WHERE id IN ({','.join('?' for _ in leads)}) ORDER BY username",
                        leads,
                    )
                ] if (leads := sorted({m["team_lead_id"] for m in members if m["team_lead_id"] is not None})) else [],
            }

    def revoke_session(self, token: str) -> None:
        token_hash = hashlib.sha256(token.encode("utf-8")).hexdigest()
        with self.connect() as conn:
            conn.execute("DELETE FROM sessions WHERE token_hash = ?", (token_hash,))

    def admin_data_for_session(self, token: str, device_token: str) -> dict[str, Any] | None:
        token_hash = hashlib.sha256(token.encode("utf-8")).hexdigest()
        with self.connect() as conn:
            admin = conn.execute(
                """SELECT u.role FROM sessions s JOIN users u ON u.id = s.user_id AND u.maintenance = 0
                     JOIN devices d ON d.id = s.device_id AND d.disabled = 0
                     JOIN device_users binding ON binding.device_id = d.id AND binding.user_id = s.user_id
                    WHERE s.token_hash = ? AND d.token = ? AND s.expires_at > ?""",
                (token_hash, device_hash(device_token), now()),
            ).fetchone()
            if not admin or admin["role"] not in {"admin", "super_admin"}:
                return None
            profiles = [dict(row) for row in conn.execute("SELECT id, name FROM profiles ORDER BY name")]
            for profile in profiles:
                profile["user_ids"] = [row[0] for row in conn.execute(
                    "SELECT user_id FROM profile_assignments WHERE profile_id = ? ORDER BY user_id",
                    (profile["id"],),
                )]
            online = PRESENCE.online()
            users = [dict(row) | {"online": row["id"] in online} for row in conn.execute(
                "SELECT id, username, employee_name, phone, role, application_role, parent_id, maintenance, created_at FROM users ORDER BY role, username"
            )]
            return {"profiles": profiles, "users": users, "discord_accounts": [dict(account) for account in conn.execute(
                "SELECT id, user_id, name FROM discord_accounts ORDER BY name, id"
            )]}

    def register_session_key(self, token: str, device_token: str, public_key: str) -> dict[str, Any] | None:
        if not public_key.startswith("-----BEGIN PUBLIC KEY-----") or len(public_key) > 8192:
            return {"success": False, "message": "Invalid device public key"}
        token_hash = hashlib.sha256(token.encode("utf-8")).hexdigest()
        with self.connect() as conn:
            actor = conn.execute(
                """SELECT d.id AS device_id FROM sessions s
                     JOIN users u ON u.id = s.user_id AND u.maintenance = 0
                     JOIN devices d ON d.id = s.device_id AND d.disabled = 0
                     JOIN device_users binding ON binding.device_id = d.id AND binding.user_id = s.user_id
                    WHERE s.token_hash = ? AND d.token = ? AND s.expires_at > ?""",
                (token_hash, device_hash(device_token), now()),
            ).fetchone()
            if not actor:
                return None
            current = conn.execute(
                "SELECT session_public_key FROM devices WHERE id = ?", (actor["device_id"],)
            ).fetchone()["session_public_key"]
            if current and current != public_key:
                conn.execute("DELETE FROM session_bundles WHERE device_id = ?", (actor["device_id"],))
                conn.execute("DELETE FROM workspace_session_bundles WHERE device_id = ?", (actor["device_id"],))
                conn.execute("DELETE FROM discord_session_bundles WHERE device_id = ?", (actor["device_id"],))
                conn.execute("DELETE FROM discord_profile_bundles WHERE device_id = ?", (actor["device_id"],))
                conn.execute("DELETE FROM reserve_bundles WHERE device_id = ?", (actor["device_id"],))
            conn.execute("UPDATE devices SET session_public_key = ? WHERE id = ?", (public_key, actor["device_id"]))
            return {"success": True}

    def session_recipient_keys(
        self, token: str, device_token: str, target_user_id: int, profile_id: int
    ) -> dict[str, Any] | None:
        token_hash = hashlib.sha256(token.encode("utf-8")).hexdigest()
        with self.connect() as conn:
            actor = conn.execute(
                """SELECT u.role FROM sessions s JOIN users u ON u.id = s.user_id AND u.maintenance = 0
                     JOIN devices d ON d.id = s.device_id AND d.disabled = 0
                     JOIN device_users binding ON binding.device_id = d.id AND binding.user_id = s.user_id
                    WHERE s.token_hash = ? AND d.token = ? AND s.expires_at > ?""",
                (token_hash, device_hash(device_token), now()),
            ).fetchone()
            if not actor or actor["role"] not in {"admin", "super_admin"}:
                return None
            if not conn.execute(
                "SELECT 1 FROM profile_assignments WHERE profile_id = ? AND user_id = ?",
                (profile_id, target_user_id),
            ).fetchone():
                return {"success": False, "message": "Profile is not assigned to this user"}
            recipients = conn.execute(
                """WITH RECURSIVE chain(id, parent_id, role) AS (
                       SELECT id, parent_id, role FROM users WHERE id = ?
                       UNION SELECT u.id, u.parent_id, u.role
                         FROM users u JOIN chain c ON u.id = c.parent_id
                   ) SELECT id FROM chain
                      WHERE id = ? OR role IN ('sales_head', 'team_lead', 'assistant_team_lead')
                   UNION SELECT id FROM users WHERE role IN ('admin', 'super_admin')""",
                (target_user_id, target_user_id),
            ).fetchall()
            recipient_ids = [row[0] for row in recipients]
            marks = ",".join("?" for _ in recipient_ids)
            keys = [dict(row) for row in conn.execute(
                f"""SELECT DISTINCT d.id AS device_id, d.session_public_key AS public_key
                      FROM devices d JOIN device_users b ON b.device_id = d.id
                      JOIN users u ON u.id = b.user_id
                     WHERE u.id IN ({marks})
                       AND d.disabled = 0 AND d.session_public_key IS NOT NULL
                     ORDER BY d.id""",
                recipient_ids,
            )]
            return {"success": True, "devices": keys}

    def save_session_bundles(
        self, token: str, device_token: str, target_user_id: int, profile_id: int, bundles: Any
    ) -> dict[str, Any] | None:
        token_hash = hashlib.sha256(token.encode("utf-8")).hexdigest()
        if not isinstance(bundles, list) or not 1 <= len(bundles) <= 100:
            return {"success": False, "message": "Invalid encrypted session bundle list"}
        with self.connect() as conn:
            actor = conn.execute(
                """SELECT s.user_id, u.role FROM sessions s JOIN users u ON u.id = s.user_id AND u.maintenance = 0
                     JOIN devices d ON d.id = s.device_id AND d.disabled = 0
                     JOIN device_users binding ON binding.device_id = d.id AND binding.user_id = s.user_id
                    WHERE s.token_hash = ? AND d.token = ? AND s.expires_at > ?""",
                (token_hash, device_hash(device_token), now()),
            ).fetchone()
            if not actor or actor["role"] not in {"admin", "super_admin"}:
                return None
            if not conn.execute(
                "SELECT 1 FROM profile_assignments WHERE profile_id = ? AND user_id = ?",
                (profile_id, target_user_id),
            ).fetchone():
                return {"success": False, "message": "Profile is not assigned to this user"}
            recipient_ids = [row[0] for row in conn.execute(
                """WITH RECURSIVE chain(id, parent_id, role) AS (
                       SELECT id, parent_id, role FROM users WHERE id = ?
                       UNION SELECT u.id, u.parent_id, u.role
                         FROM users u JOIN chain c ON u.id = c.parent_id
                   ) SELECT id FROM chain
                      WHERE id = ? OR role IN ('sales_head', 'team_lead', 'assistant_team_lead')
                   UNION SELECT id FROM users WHERE role IN ('admin', 'super_admin')""",
                (target_user_id, target_user_id),
            )]
            marks = ",".join("?" for _ in recipient_ids)
            valid_devices = {row[0] for row in conn.execute(
                f"""SELECT DISTINCT d.id FROM devices d JOIN device_users b ON b.device_id = d.id
                     JOIN users u ON u.id = b.user_id
                     WHERE u.id IN ({marks})
                       AND d.disabled = 0 AND d.session_public_key IS NOT NULL""",
                recipient_ids,
            )}
            seen = set()
            rows = []
            version = max(int(time.time() * 1000), conn.execute("SELECT COALESCE(MAX(updated_at),0)+1 FROM workspace_session_bundles").fetchone()[0])
            for bundle in bundles:
                if not isinstance(bundle, dict):
                    return {"success": False, "message": "Invalid encrypted session bundle"}
                device_id = str(bundle.get("device_id") or "")
                envelope = bundle.get("envelope")
                if not isinstance(envelope, dict) or envelope.get("version") != 1 or not all(
                    isinstance(envelope.get(field), str) for field in ("nonce", "tag", "encryptedKey", "ciphertext")
                ):
                    return {"success": False, "message": "Invalid encrypted session envelope"}
                encoded = json_bytes(envelope).decode("utf-8")
                if device_id not in valid_devices or device_id in seen or len(encoded) > 256 * 1024:
                    return {"success": False, "message": "Invalid session recipient or bundle size"}
                seen.add(device_id)
                rows.append((profile_id, target_user_id, device_id, encoded, version))
            with conn:
                conn.executemany(
                    """INSERT INTO workspace_session_bundles(profile_id, user_id, device_id, envelope, updated_at)
                       VALUES (?, ?, ?, ?, ?) ON CONFLICT(profile_id, user_id, device_id) DO UPDATE SET
                       envelope = excluded.envelope, updated_at = excluded.updated_at WHERE workspace_session_bundles.envelope <> excluded.envelope""",
                    rows,
                )
                # Delivered to an agent: the Reserve Accounts copy is no longer needed.
                conn.execute("DELETE FROM reserve_bundles WHERE profile_id = ?", (profile_id,))
            return {"success": True, "devices": len(rows)}

    def get_session_bundle(
        self, token: str, device_token: str, profile_id: int, target_user_id: int | None = None
    ) -> dict[str, Any] | None:
        token_hash = hashlib.sha256(token.encode("utf-8")).hexdigest()
        with self.connect() as conn:
            actor = conn.execute(
                """SELECT s.user_id, u.role, d.id AS device_id FROM sessions s
                     JOIN users u ON u.id = s.user_id AND u.maintenance = 0
                     JOIN devices d ON d.id = s.device_id AND d.disabled = 0
                     JOIN device_users binding ON binding.device_id = d.id AND binding.user_id = s.user_id
                    WHERE s.token_hash = ? AND d.token = ? AND s.expires_at > ?""",
                (token_hash, device_hash(device_token), now()),
            ).fetchone()
            if not actor:
                return None
            target_id = int(target_user_id) if target_user_id is not None else actor["user_id"]
            if target_id != actor["user_id"]:
                if actor["role"] in {"admin", "super_admin"}:
                    allowed = True
                else:
                    allowed = conn.execute(
                        """WITH RECURSIVE team(id) AS (
                               SELECT ? UNION SELECT u.id FROM users u JOIN team t ON u.parent_id = t.id
                           ) SELECT 1 FROM team WHERE id = ?""",
                        (actor["user_id"], target_id),
                    ).fetchone() is not None
                if not allowed:
                    return {"success": False, "message": "Workspace access denied"}
            if not conn.execute(
                "SELECT 1 FROM profile_assignments WHERE profile_id = ? AND user_id = ?",
                (profile_id, target_id),
            ).fetchone():
                return {"success": False, "message": "Profile is not assigned to this workspace"}
            row = conn.execute(
                "SELECT envelope, updated_at FROM workspace_session_bundles WHERE profile_id = ? AND user_id = ? AND device_id = ?",
                (profile_id, target_id, actor["device_id"]),
            ).fetchone()
            if not row:
                return {"success": True, "envelope": None}
            return {
                "success": True,
                "envelope": json.loads(row["envelope"]),
                "updated_at": row["updated_at"],
                "device_id": actor["device_id"],
            }

    # ---------- Accounts: the central record of every X profile ----------

    def _secret_box(self) -> SecretBox:
        if self._box is None:
            self._box = SecretBox(load_secret_key(self.path))
        return self._box

    @staticmethod
    def _assignment_snapshot(conn: sqlite3.Connection) -> dict[int, tuple[str, frozenset[int]]]:
        held: dict[int, set[int]] = {}
        for row in conn.execute("SELECT profile_id, user_id FROM profile_assignments"):
            held.setdefault(row["profile_id"], set()).add(row["user_id"])
        return {row["id"]: (row["name"], frozenset(held.get(row["id"], ()))) for row in conn.execute("SELECT id, name FROM profiles")}

    def account_snapshot(self) -> dict[int, tuple[str, frozenset[int]]]:
        with self.connect() as conn:
            return self._assignment_snapshot(conn)

    def note_account_changes(self, before: dict[int, tuple[str, frozenset[int]]], actor: str) -> None:
        """Writes the account history of what changed since `before` (created, renamed,
        assigned, moved, moved to the reserve, deleted) and refreshes the Google Sheet."""
        try:
            with self.connect() as conn:
                after = self._assignment_snapshot(conn)
                people = {row["id"]: (row["employee_name"] or row["username"], row["username"]) for row in conn.execute(
                    "SELECT id, username, employee_name FROM users"
                )}

                def who(ids: frozenset[int]) -> str:
                    names = [f"{people[i][0]} ({people[i][1]})" if i in people and people[i][0] != people[i][1] else (people[i][1] if i in people else f"user {i}") for i in sorted(ids)]
                    return ", ".join(names)

                moment = now()
                events: list[tuple[int, str, str]] = []
                for profile_id in sorted(set(before) | set(after)):
                    old, new = before.get(profile_id), after.get(profile_id)
                    if old is None and new is not None:
                        events.append((profile_id, "created", f"Created as “{new[0]}”" + (f", given to {who(new[1])}" if new[1] else " in Reserve")))
                        continue
                    if new is None and old is not None:
                        events.append((profile_id, "deleted", f"Deleted “{old[0]}”" + (f" (was with {who(old[1])})" if old[1] else " (was in Reserve)")))
                        continue
                    if old[0] != new[0]:
                        events.append((profile_id, "renamed", f"Renamed from “{old[0]}” to “{new[0]}”"))
                    if old[1] != new[1]:
                        if not new[1]:
                            events.append((profile_id, "reserve", f"Moved to Reserve from {who(old[1])}"))
                        elif not old[1]:
                            events.append((profile_id, "assigned", f"Assigned from Reserve to {who(new[1])}"))
                        else:
                            events.append((profile_id, "transferred", f"Moved from {who(old[1])} to {who(new[1])}"))
                with conn:
                    conn.execute("INSERT OR IGNORE INTO accounts(profile_id, name, updated_at) SELECT id, name, ? FROM profiles", (moment,))
                    for profile_id, (name, _) in after.items():
                        conn.execute("UPDATE accounts SET name = ?, deleted = 0 WHERE profile_id = ? AND (name <> ? OR deleted <> 0)", (name, profile_id, name))
                    for profile_id in set(before) - set(after):
                        conn.execute("UPDATE accounts SET deleted = 1, updated_at = ? WHERE profile_id = ?", (moment, profile_id))
                    conn.executemany(
                        "INSERT INTO account_history(profile_id, at, actor, action, details) VALUES (?, ?, ?, ?, ?)",
                        [(profile_id, moment, actor, action, details) for profile_id, action, details in events],
                    )
        except sqlite3.Error as exc:  # history must never undo the change itself
            print(f"WARNING: could not write account history: {exc}")
        self.sheet.poke()

    def _session_actor(self, conn: sqlite3.Connection, token: str, device_token: str) -> sqlite3.Row | None:
        token_hash = hashlib.sha256(token.encode("utf-8")).hexdigest()
        return conn.execute(
            """SELECT u.id, u.username, u.role FROM sessions s JOIN users u ON u.id = s.user_id AND u.maintenance = 0
                 JOIN devices d ON d.id = s.device_id AND d.disabled = 0
                 JOIN device_users binding ON binding.device_id = d.id AND binding.user_id = s.user_id
                WHERE s.token_hash = ? AND d.token = ? AND s.expires_at > ?""",
            (token_hash, device_hash(device_token), now()),
        ).fetchone()

    def session_username(self, token: str) -> str:
        token_hash = hashlib.sha256(token.encode("utf-8")).hexdigest()
        with self.connect() as conn:
            row = conn.execute(
                "SELECT u.username FROM sessions s JOIN users u ON u.id = s.user_id WHERE s.token_hash = ?", (token_hash,)
            ).fetchone()
        return row["username"] if row else "app"

    def _account_rows(self, conn: sqlite3.Connection) -> list[dict[str, Any]]:
        conn.execute("INSERT OR IGNORE INTO accounts(profile_id, name, updated_at) SELECT id, name, ? FROM profiles", (now(),))
        live = {row["id"] for row in conn.execute("SELECT id FROM profiles")}
        agents: dict[int, list[dict[str, Any]]] = {}
        for row in conn.execute(
            """SELECT a.profile_id, u.id, u.username, u.employee_name FROM profile_assignments a
                 JOIN users u ON u.id = a.user_id ORDER BY u.username"""
        ):
            agents.setdefault(row["profile_id"], []).append({
                "user_id": row["id"], "username": row["username"], "employee_name": row["employee_name"] or "",
                "room": room_code(row["username"]),
            })
        out = []
        for row in conn.execute("SELECT * FROM accounts ORDER BY name COLLATE NOCASE, profile_id"):
            held = agents.get(row["profile_id"], [])
            kind = "Deleted" if row["deleted"] or row["profile_id"] not in live else "Active" if held else "Reserve"
            out.append({
                "profile_id": row["profile_id"], "name": row["name"], "type": kind, "agents": held,
                "x_username": row["x_username"], "discord_username": row["discord_username"],
                "has_x_password": bool(row["has_x_password"]), "has_discord_password": bool(row["has_discord_password"]),
                "has_2fa": bool(row["has_2fa"]), "status": row["status"], "updated_at": row["updated_at"],
            })
        return out

    def accounts_for_session(self, token: str, device_token: str) -> dict[str, Any] | None:
        """Every account record (no secrets). Admins see them; super admins also edit."""
        with self.connect() as conn:
            actor = self._session_actor(conn, token, device_token)
            if not actor or actor["role"] not in {"admin", "super_admin"}:
                return None
            return {
                "accounts": self._account_rows(conn), "statuses": list(ACCOUNT_STATUSES),
                "can_edit": actor["role"] == "super_admin", "sheet": self.sheet.status(),
            }

    def account_history_for_session(self, token: str, device_token: str, profile_id: Any) -> dict[str, Any] | None:
        with self.connect() as conn:
            actor = self._session_actor(conn, token, device_token)
            if not actor or actor["role"] not in {"admin", "super_admin"}:
                return None
            try:
                profile_id = int(profile_id)
            except (TypeError, ValueError):
                return {"success": False, "message": "Invalid profile id"}
            rows = [dict(row) for row in conn.execute(
                "SELECT at, actor, action, details FROM account_history WHERE profile_id = ? ORDER BY at DESC, id DESC LIMIT 300",
                (profile_id,),
            )]
            return {"success": True, "history": rows}

    def account_action(self, token: str, device_token: str, payload: dict[str, Any]) -> dict[str, Any] | None:
        """Super admins: "save" an account's login details (passwords and the 2FA secret
        are encrypted; a field left out is kept, "" clears it) and status, or "reveal"
        them for viewing, sending to an agent or signing in on this PC."""
        with self.connect() as conn:
            actor = self._session_actor(conn, token, device_token)
            if not actor or actor["role"] != "super_admin":
                return None
            action = str(payload.get("action") or "")
            try:
                profile_id = int(payload.get("profile_id"))
            except (TypeError, ValueError):
                return {"success": False, "message": "Invalid profile id"}
            conn.execute("INSERT OR IGNORE INTO accounts(profile_id, name, updated_at) SELECT id, name, ? FROM profiles", (now(),))
            row = conn.execute("SELECT * FROM accounts WHERE profile_id = ?", (profile_id,)).fetchone()
            if not row:
                return {"success": False, "message": "Profile not found"}
            box = self._secret_box()
            try:
                stored = json.loads(box.open(row["secret"])) if row["secret"] else {}
            except ValueError as exc:
                return {"success": False, "message": str(exc)}
            moment = now()
            if action == "reveal":
                purpose = str(payload.get("purpose") or "view")
                label = {"send": "Login sent to an agent's PC", "open": "Login used to sign in on an admin PC"}.get(purpose, "Passwords viewed")
                if purpose != "silent":
                    with conn:
                        conn.execute(
                            "INSERT INTO account_history(profile_id, at, actor, action, details) VALUES (?, ?, ?, 'secrets', ?)",
                            (profile_id, moment, actor["username"], label),
                        )
                return {
                    "success": True, "x_username": row["x_username"], "discord_username": row["discord_username"],
                    "x_password": stored.get("x_password", ""), "discord_password": stored.get("discord_password", ""),
                    "totp_secret": stored.get("totp_secret", ""),
                }
            if action != "save":
                return {"success": False, "message": "Unsupported account action"}
            if row["deleted"]:
                return {"success": False, "message": "This profile was deleted"}
            try:
                x_username = str(payload.get("x_username", row["x_username"]) or "").strip().lstrip("@")
                discord_username = str(payload.get("discord_username", row["discord_username"]) or "").strip()
                status = str(payload.get("status", row["status"]) or "Working")
                if len(x_username) > 100 or len(discord_username) > 100:
                    raise ValueError("Usernames must be at most 100 characters")
                if status not in ACCOUNT_STATUSES:
                    raise ValueError("Unknown account status")
                secret = dict(stored)
                changed = []
                labels = {"x_password": "X password", "discord_password": "Discord password", "totp_secret": "2FA secret"}
                for field, label in labels.items():
                    if field not in payload or payload[field] is None:
                        continue
                    value = payload[field]
                    if not isinstance(value, str) or len(value) > 4096:
                        raise ValueError(f"{label} must be text up to 4096 characters")
                    value = normalize_totp_secret(value) if field == "totp_secret" else value
                    if value != secret.get(field, ""):
                        changed.append(f"{label} {'removed' if not value else 'saved'}")
                    if value:
                        secret[field] = value
                    else:
                        secret.pop(field, None)
            except ValueError as exc:
                return {"success": False, "message": str(exc)}
            if x_username != row["x_username"]:
                changed.insert(0, f"X username {x_username or 'removed'}")
            if discord_username != row["discord_username"]:
                changed.append(f"Discord username {discord_username or 'removed'}")
            if status != row["status"]:
                changed.append(f"Status {row['status']} → {status}")
            if not changed:
                return {"success": True}
            with conn:
                conn.execute(
                    """UPDATE accounts SET x_username = ?, discord_username = ?, secret = ?, has_x_password = ?,
                       has_discord_password = ?, has_2fa = ?, status = ?, updated_at = ? WHERE profile_id = ?""",
                    (x_username, discord_username, box.seal(json_bytes(secret)) if secret else "",
                     int(bool(secret.get("x_password"))), int(bool(secret.get("discord_password"))),
                     int(bool(secret.get("totp_secret"))), status, moment, profile_id),
                )
                conn.execute(
                    "INSERT INTO account_history(profile_id, at, actor, action, details) VALUES (?, ?, ?, 'login', ?)",
                    (profile_id, moment, actor["username"], "; ".join(changed)),
                )
        self.sheet.poke()
        return {"success": True}

    def sheet_rows(self) -> list[list[str]]:
        """The Google Sheet rows: account details and secure references, never secrets."""
        with self.connect() as conn:
            accounts = self._account_rows(conn)
        order = {"Active": 0, "Reserve": 1, "Deleted": 2}
        accounts.sort(key=lambda a: (order[a["type"]], (a["agents"][0]["room"] if a["agents"] else "~"), (a["agents"][0]["username"] if a["agents"] else ""), a["name"].lower()))
        rows = []
        for a in accounts:
            ref = f"Saved in ARTIKA (ref P{a['profile_id']})"
            rows.append([
                ", ".join(dict.fromkeys(g["room"] for g in a["agents"] if g["room"])),
                ", ".join(g["employee_name"] or g["username"] for g in a["agents"]),
                ", ".join(g["username"] for g in a["agents"]),
                a["x_username"],
                ref if a["has_x_password"] else "",
                a["discord_username"],
                ref if a["has_discord_password"] else "",
                "Enabled" if a["has_2fa"] else "Off",
                ref if a["has_2fa"] else "",
                a["status"],
                a["type"],
                a["name"],
            ])
        return rows

    ROOM_SHEET_HEADER = ["Agent Name", "Agent Code", "X Username", "X Password", "2-Factor", "2FA Secret", "Account Status", "ARTIKA ID"]

    def sheet_room_tabs(self) -> dict[str, list[list[str]]]:
        """One Google Sheet tab per room (and one for Reserve): the room's agents one under
        another, each with their IDs, a blank row between agents. Secure references only."""
        with self.connect() as conn:
            accounts = [a for a in self._account_rows(conn) if a["type"] != "Deleted"]
        rooms: dict[str, dict[str, dict[str, Any]]] = {}
        reserve: list[dict[str, Any]] = []
        for a in accounts:
            if not a["agents"]:
                reserve.append(a)
            for g in a["agents"]:
                agent = rooms.setdefault(g["room"] or "No room", {}).setdefault(g["username"], {"agent": g, "ids": []})
                agent["ids"].append(a)

        def line(a: dict[str, Any]) -> list[str]:
            ref = f"Saved in ARTIKA (ref P{a['profile_id']})"
            return [
                f"@{a['x_username']}" if a["x_username"] else "",
                ref if a["has_x_password"] else "",
                "Enabled" if a["has_2fa"] else "Off",
                ref if a["has_2fa"] else "",
                a["status"],
                a["name"],
            ]

        stamp = time.strftime("%Y-%m-%d %H:%M UTC", time.gmtime())
        tabs: dict[str, list[list[str]]] = {}
        for room in sorted(rooms, key=lambda r: (r == "No room", r)):
            rows = [[f"{room}", f"{len(rooms[room])} agents", f"updated {stamp}"], self.ROOM_SHEET_HEADER]
            for username in sorted(rooms[room], key=lambda u: (rooms[room][u]["agent"]["employee_name"] or u).lower()):
                agent = rooms[room][username]
                rows.append([])
                for i, a in enumerate(sorted(agent["ids"], key=lambda a: a["name"].lower())):
                    who = [agent["agent"]["employee_name"] or username, username] if i == 0 else ["", ""]
                    rows.append(who + line(a))
            tabs[room] = rows
        rows = [["Reserve", f"{len(reserve)} IDs", f"updated {stamp}"], self.ROOM_SHEET_HEADER, []]
        rows += [["", ""] + line(a) for a in sorted(reserve, key=lambda a: a["name"].lower())]
        tabs["Reserve"] = rows
        return tabs

    # ---------- Reserve Accounts: X profiles assigned to nobody, sign-in kept for admins ----------

    def reserve_transfer(self, token: str, device_token: str, action: str, profile_id: Any, bundles: Any = None) -> dict[str, Any] | None:
        """keys: the admin devices a reserve sign-in is encrypted for; save: store it (replacing
        the previous copy); receive: this device's copy. Admins only (None otherwise).

        The copy is removed when the profile is deleted or its sign-in is next sent to an agent.
        """
        try:
            profile_id = int(profile_id)
        except (TypeError, ValueError):
            return {"success": False, "message": "Invalid profile id"}
        with self.connect() as conn:
            actor = self._app_actor(conn, token, device_token)
            if not actor or actor["role"] not in {"admin", "super_admin"}:
                return None
            if not conn.execute("SELECT 1 FROM profiles WHERE id = ?", (profile_id,)).fetchone():
                return {"success": False, "message": "Profile not found"}
            device_id = conn.execute("SELECT id FROM devices WHERE token = ?", (device_hash(device_token),)).fetchone()["id"]
            if action == "receive":
                row = conn.execute(
                    "SELECT envelope, updated_at FROM reserve_bundles WHERE profile_id = ? AND device_id = ?",
                    (profile_id, device_id),
                ).fetchone()
                if not row:
                    return {"success": True, "envelope": None}
                return {"success": True, "envelope": json.loads(row["envelope"]), "updated_at": row["updated_at"], "device_id": device_id}
            keys = [dict(row) for row in conn.execute(
                """SELECT DISTINCT d.id AS device_id, d.session_public_key AS public_key
                     FROM devices d JOIN device_users b ON b.device_id = d.id
                     JOIN users u ON u.id = b.user_id AND u.role IN ('admin', 'super_admin')
                    WHERE d.disabled = 0 AND d.session_public_key IS NOT NULL
                    ORDER BY d.id"""
            )]
            if action == "keys":
                return {"success": True, "devices": keys}
            if action != "save":
                return {"success": False, "message": "Unsupported reserve action"}
            if not isinstance(bundles, list) or not 1 <= len(bundles) <= 100:
                return {"success": False, "message": "Invalid encrypted session bundle list"}
            valid_devices = {key["device_id"] for key in keys}
            version = max(int(time.time() * 1000), conn.execute("SELECT COALESCE(MAX(updated_at),0)+1 FROM reserve_bundles").fetchone()[0])
            seen: set[str] = set()
            rows = []
            for bundle in bundles:
                if not isinstance(bundle, dict):
                    return {"success": False, "message": "Invalid encrypted session bundle"}
                target_device = str(bundle.get("device_id") or "")
                envelope = bundle.get("envelope")
                if not isinstance(envelope, dict) or envelope.get("version") != 1 or not all(
                    isinstance(envelope.get(field), str) for field in ("nonce", "tag", "encryptedKey", "ciphertext")
                ):
                    return {"success": False, "message": "Invalid encrypted session envelope"}
                encoded = json_bytes(envelope).decode("utf-8")
                if target_device not in valid_devices or target_device in seen or len(encoded) > 256 * 1024:
                    return {"success": False, "message": "Invalid session recipient or bundle size"}
                seen.add(target_device)
                rows.append((profile_id, target_device, encoded, version))
            with conn:
                conn.executemany(
                    """INSERT INTO reserve_bundles(profile_id, device_id, envelope, updated_at) VALUES (?, ?, ?, ?)
                       ON CONFLICT(profile_id, device_id) DO UPDATE SET envelope = excluded.envelope, updated_at = excluded.updated_at""",
                    rows,
                )
            return {"success": True, "devices": len(rows)}

    def discord_transfer(self, token: str, device_token: str, action: str, bundles: Any = None,
                         target_user_id: int | None = None, profile_id: int | None = None):
        """X-style workspace/profile/device delivery. Legacy global broadcasts are retired.

        Profile 0 is the workspace's existing default partition; positive IDs are
        explicitly assigned Discord profiles. No legacy broadcast is migrated.
        """
        token_hash = hashlib.sha256(token.encode("utf-8")).hexdigest()
        with self.connect() as conn:
            actor = conn.execute(
                """SELECT u.id, u.role, d.id AS device_id FROM sessions s
                   JOIN users u ON u.id = s.user_id AND u.maintenance = 0
                   JOIN devices d ON d.id = s.device_id AND d.disabled = 0
                   JOIN device_users b ON b.device_id = d.id AND b.user_id = u.id
                   WHERE s.token_hash = ? AND d.token = ? AND s.expires_at > ?""",
                (token_hash, device_hash(device_token), now()),
            ).fetchone()
            if not actor or (action != "receive" and actor["role"] not in {"admin", "super_admin"}):
                return None
            if type(target_user_id) is not int or target_user_id <= 0 or type(profile_id) is not int or profile_id < 0:
                return {"success": False, "message": "Update ARTIKA: choose a user and Discord profile. Global Discord broadcasts are retired."}
            target = conn.execute("SELECT id FROM users WHERE id = ? AND maintenance = 0", (target_user_id,)).fetchone()
            if not target or (profile_id != 0 and not conn.execute(
                "SELECT 1 FROM discord_accounts WHERE id = ? AND user_id = ?", (profile_id, target_user_id)
            ).fetchone()):
                return {"success": False, "message": "Discord profile is not assigned to this available workspace"}
            if action == "receive":
                allowed = actor["id"] == target_user_id or actor["role"] in {"admin", "super_admin"}
                if not allowed:
                    allowed = conn.execute(
                        """WITH RECURSIVE team(id) AS (SELECT ? UNION SELECT u.id FROM users u JOIN team t ON u.parent_id = t.id)
                           SELECT 1 FROM team WHERE id = ?""", (actor["id"], target_user_id)
                    ).fetchone() is not None
                if not allowed:
                    return {"success": False, "message": "Workspace access denied"}
                row = conn.execute(
                    "SELECT envelope, updated_at FROM discord_profile_bundles WHERE user_id = ? AND profile_id = ? AND device_id = ?",
                    (target_user_id, profile_id, actor["device_id"]),
                ).fetchone()
                return {"success": True, "envelope": json.loads(row["envelope"]) if row else None,
                        "updated_at": row["updated_at"] if row else None, "user_id": target_user_id,
                        "profile_id": profile_id, "device_id": actor["device_id"]}
            # Exactly the same authorized workspace hierarchy as X, deduplicated
            # by physical device. Android has no Discord profile receiver yet.
            recipients = [row[0] for row in conn.execute(
                """WITH RECURSIVE chain(id, parent_id, role) AS (
                       SELECT id, parent_id, role FROM users WHERE id = ?
                       UNION SELECT u.id, u.parent_id, u.role FROM users u JOIN chain c ON u.id = c.parent_id
                   ) SELECT id FROM chain WHERE id = ? OR role IN ('sales_head','team_lead','assistant_team_lead')
                   UNION SELECT id FROM users WHERE role IN ('admin','super_admin')""", (target_user_id, target_user_id)
            )]
            marks = ",".join("?" for _ in recipients)
            devices = [dict(row) for row in conn.execute(
                f"""SELECT DISTINCT d.id AS device_id, d.session_public_key AS public_key FROM devices d
                    JOIN device_users b ON b.device_id = d.id JOIN users u ON u.id = b.user_id AND u.maintenance = 0
                    WHERE u.id IN ({marks}) AND d.disabled = 0 AND d.session_public_key IS NOT NULL
                    AND lower(d.platform) NOT LIKE '%android%' ORDER BY d.id""", recipients
            )]
            if action == "keys":
                return {"success": True, "devices": devices}
            if action != "save" or not isinstance(bundles, list) or not 1 <= len(bundles) <= 100:
                return {"success": False, "message": "Invalid Discord profile bundle list"}
            valid = {device["device_id"] for device in devices}
            seen, rows = set(), []
            version = max(int(time.time() * 1000), conn.execute(
                "SELECT COALESCE(MAX(updated_at), 0) + 1 FROM discord_profile_bundles"
            ).fetchone()[0])
            for bundle in bundles:
                if not isinstance(bundle, dict):
                    return {"success": False, "message": "Invalid Discord profile bundle"}
                device_id, envelope = bundle.get("device_id"), bundle.get("envelope")
                if not isinstance(device_id, str) or device_id not in valid or device_id in seen or not isinstance(envelope, dict) or envelope.get("version") != 1 or not all(
                    isinstance(envelope.get(field), str) and envelope[field] for field in ("nonce", "tag", "encryptedKey", "ciphertext")
                ):
                    return {"success": False, "message": "Invalid Discord profile recipient or envelope"}
                encoded = json_bytes(envelope).decode("utf-8")
                if len(encoded) > 32 * 1024:
                    return {"success": False, "message": "Discord profile bundle is too large"}
                seen.add(device_id); rows.append((target_user_id, profile_id, device_id, encoded, version))
            conn.executemany(
                """INSERT INTO discord_profile_bundles(user_id, profile_id, device_id, envelope, updated_at)
                   VALUES (?,?,?,?,?) ON CONFLICT(user_id,profile_id,device_id) DO UPDATE SET
                   envelope=excluded.envelope,updated_at=excluded.updated_at WHERE discord_profile_bundles.envelope <> excluded.envelope""", rows
            )
            return {"success": True, "devices": len(rows)}

    @staticmethod
    def _audit_payload(payload: dict[str, Any]) -> dict[str, Any]:
        hidden = {"password", "current_password", "bundles", "token"}
        record = {key: value for key, value in payload.items() if key not in hidden and key != "users"}
        if isinstance(payload.get("users"), list):
            record["users"] = len(payload["users"])
        return record

    def _record(self, actor: Any, action: str, payload: dict[str, Any], result: dict[str, Any] | None) -> None:
        if not result or not result.get("success"):
            return
        try:
            with self.connect() as conn:
                audit(conn, actor, action, self._audit_payload(payload))
        except sqlite3.Error as exc:  # an audit failure must never undo the action itself
            print(f"WARNING: could not write audit log: {exc}")

    def session_user_id(self, token: str) -> int | None:
        token_hash = hashlib.sha256(token.encode("utf-8")).hexdigest()
        with self.connect() as conn:
            row = conn.execute("SELECT user_id FROM sessions WHERE token_hash = ?", (token_hash,)).fetchone()
            return row[0] if row else None

    def app_user_mutate(self, token: str, device_token: str, action: str, payload: dict[str, Any]) -> dict[str, Any] | None:
        before = self.account_snapshot()
        result = self._app_user_mutate(token, device_token, action, payload)
        if result and result.get("success"):
            self.note_account_changes(before, self.session_username(token))
        self._record(self.session_user_id(token) or "app", f"user:{action}", payload, result)
        return result

    def _app_user_mutate(self, token: str, device_token: str, action: str, payload: dict[str, Any]) -> dict[str, Any] | None:
        token_hash = hashlib.sha256(token.encode("utf-8")).hexdigest()
        allowed_roles = APPLICATION_ROLES
        with self.connect() as conn:
            actor = conn.execute(
                """SELECT u.id, u.role FROM sessions s JOIN users u ON u.id = s.user_id AND u.maintenance = 0
                     JOIN devices d ON d.id = s.device_id AND d.disabled = 0
                     JOIN device_users binding ON binding.device_id = d.id AND binding.user_id = s.user_id
                    WHERE s.token_hash = ? AND d.token = ? AND s.expires_at > ?""",
                (token_hash, device_hash(device_token), now()),
            ).fetchone()
            if not actor:
                return None
            if actor["role"] in {"admin", "super_admin"}:
                visible_ids = {row[0] for row in conn.execute("SELECT id FROM users")}
                creator_roles = allowed_roles
            else:
                visible_ids = {row[0] for row in conn.execute(
                """WITH RECURSIVE tree(id) AS (
                           SELECT ? UNION SELECT u.id FROM users u JOIN tree t ON u.parent_id = t.id
                       ) SELECT id FROM tree""",
                    (actor["id"],),
                )}
                creator_roles = (
                    {"team_lead", "assistant_team_lead", "employee"} if actor["role"] == "sales_head"
                    else {"assistant_team_lead", "employee"} if actor["role"] == "team_lead"
                    else {"employee"} if actor["role"] == "assistant_team_lead"
                    else set()
                )
            try:
                if action == "set-hierarchy":
                    if actor["role"] not in {"admin", "super_admin"}:
                        return {"success": False, "message": "Administrator access required to import a hierarchy"}
                    return self.set_user_hierarchy(conn, payload)
                if action == "create-user":
                    username = str(payload.get("username", "")).strip()
                    employee_name = normalize_employee_name(payload.get("employee_name", ""))
                    phone = normalize_phone(payload.get("phone")) if actor["role"] in {"admin", "super_admin"} else ""
                    password = str(payload.get("password", ""))
                    role = str(payload.get("role", "employee"))
                    parent_value = payload.get("parent_id")
                    if len(username) < 3 or len(username) > 128:
                        return {"success": False, "message": "Username must be 3 to 128 characters"}
                    if len(password) < 8:
                        return {"success": False, "message": "Password must be at least 8 characters"}
                    if role not in creator_roles:
                        return {"success": False, "message": "You cannot create this role"}
                    validate_sales_head(username, role)
                    parent_id = int(parent_value) if parent_value not in (None, "") else None
                    parent = conn.execute("SELECT id, role FROM users WHERE id = ?", (parent_id,)).fetchone() if parent_id else None
                    if parent_id and (parent is None or parent_id not in visible_ids):
                        return {"success": False, "message": "Reports-to user is outside your team"}
                    if parent and parent["role"] not in PARENT_ROLES[role]:
                        return {"success": False, "message": "Reports-to role is not valid for this user"}
                    cursor = conn.execute(
                        "INSERT INTO users (username, employee_name, phone, password_hash, role, application_role, parent_id) VALUES (?, ?, ?, ?, ?, ?, ?)",
                        (username, employee_name, phone, hash_password(password), role, role, parent_id),
                    )
                    return {"success": True, "id": cursor.lastrowid}

                user_id = int(payload.get("user_id", 0))
                if user_id not in visible_ids:
                    return {"success": False, "message": "User is outside your team"}
                target = conn.execute(
                    "SELECT id, username, employee_name, phone, role, parent_id, password_hash FROM users WHERE id = ?", (user_id,)
                ).fetchone()
                if not target:
                    return {"success": False, "message": "User not found"}
                if action == "employee-name":
                    if target["role"] not in creator_roles:
                        return {"success": False, "message": "You cannot edit this user's employee name"}
                    employee_name = normalize_employee_name(payload.get("employee_name"))
                    conn.execute(
                        "UPDATE users SET employee_name = ?, updated_at = CURRENT_TIMESTAMP WHERE id = ?",
                        (employee_name, user_id),
                    )
                    return {"success": True}
                if action == "update-user":
                    if user_id == actor["id"]:
                        return {"success": False, "message": "You cannot change your own role or manager"}
                    username = str(payload.get("username", "")).strip()
                    employee_name = normalize_employee_name(payload.get("employee_name", target["employee_name"]))
                    phone = target["phone"]
                    if "phone" in payload and actor["role"] in {"admin", "super_admin"}:
                        phone = normalize_phone(payload.get("phone"))
                    role = str(payload.get("role", "employee"))
                    parent_value = payload.get("parent_id")
                    if len(username) < 3 or len(username) > 128:
                        return {"success": False, "message": "Username must be 3 to 128 characters"}
                    if role not in creator_roles or target["role"] in {"admin", "super_admin"}:
                        return {"success": False, "message": "This user role cannot be changed in the app"}
                    validate_sales_head(target["username"], role)
                    validate_sales_head(username, role)
                    parent_id = int(parent_value) if parent_value not in (None, "") else None
                    parent = conn.execute("SELECT id, role FROM users WHERE id = ?", (parent_id,)).fetchone() if parent_id else None
                    if parent_id and (parent is None or parent_id not in visible_ids):
                        return {"success": False, "message": "Reports-to user is outside your team"}
                    if parent and parent["role"] not in PARENT_ROLES[role]:
                        return {"success": False, "message": "Reports-to role is not valid for this user"}
                    if parent_id and would_cycle(conn, user_id, parent_id):
                        return {"success": False, "message": "Reports-to user already reports to this user"}
                    with conn:
                        conn.execute(
                            "UPDATE users SET username = ?, employee_name = ?, phone = ?, role = ?, application_role = ?, parent_id = ?, updated_at = CURRENT_TIMESTAMP WHERE id = ?",
                            (username, employee_name, phone, role, role, parent_id, user_id),
                        )
                        conn.execute("UPDATE devices SET username = ? WHERE username = ?", (username, target["username"]))
                    return {"success": True}
                if action == "delete-user":
                    if user_id == actor["id"] or target["role"] in {"admin", "super_admin"}:
                        return {"success": False, "message": "This user cannot be deleted from the app"}
                    manager = conn.execute(
                        "SELECT id, role FROM users WHERE id = ?", (target["parent_id"],)
                    ).fetchone() if target["parent_id"] else None
                    with conn:
                        conn.execute("UPDATE devices SET username = NULL WHERE username = ?", (target["username"],))
                        if manager:
                            # Keep the deleted user's reports visible to the next manager up.
                            for child in conn.execute("SELECT id, role FROM users WHERE parent_id = ?", (user_id,)).fetchall():
                                if manager["role"] in PARENT_ROLES.get(child["role"], set()):
                                    conn.execute("UPDATE users SET parent_id = ? WHERE id = ?", (manager["id"], child["id"]))
                        conn.execute("DELETE FROM users WHERE id = ?", (user_id,))
                    PRESENCE.forget(user_id)
                    return {"success": True}
                own_account = user_id == actor["id"]
                outranked = ROLE_RANK.get(target["role"], 99) >= ROLE_RANK.get(actor["role"], -1)
                if action == "maintenance":
                    if own_account or outranked:
                        return {"success": False, "message": "You cannot lock or unlock this account"}
                    locked = 1 if payload.get("locked") else 0
                    conn.execute(
                        "UPDATE users SET maintenance = ?, updated_at = CURRENT_TIMESTAMP WHERE id = ?",
                        (locked, user_id),
                    )
                    if locked:
                        conn.execute("DELETE FROM sessions WHERE user_id = ?", (user_id,))
                        PRESENCE.forget(user_id)
                    return {"success": True}
                if action == "reset-password":
                    password = str(payload.get("password", ""))
                    if len(password) < 8:
                        return {"success": False, "message": "Password must be at least 8 characters"}
                    if own_account:
                        if not verify_password(str(payload.get("current_password") or ""), target["password_hash"]):
                            return {"success": False, "message": "Enter your current password to change it"}
                    elif outranked:
                        return {"success": False, "message": "You cannot reset the password of this account"}
                    conn.execute(
                        "UPDATE users SET password_hash = ?, updated_at = CURRENT_TIMESTAMP WHERE id = ?",
                        (hash_password(password), user_id),
                    )
                    # Every other sign-in for that account ends now; the caller keeps their own.
                    conn.execute("DELETE FROM sessions WHERE user_id = ? AND token_hash <> ?", (user_id, token_hash))
                    return {"success": True}
                return {"success": False, "message": "Unsupported user action"}
            except (KeyError, TypeError, ValueError, sqlite3.IntegrityError) as exc:
                return {"success": False, "message": "Username may already exist" if isinstance(exc, sqlite3.IntegrityError) else str(exc)}

    def set_user_hierarchy(self, conn: sqlite3.Connection, payload: dict[str, Any]) -> dict[str, Any]:
        """Validate the proposed graph before atomically updating names and reporting roles."""
        changes = payload.get("users")
        if not isinstance(changes, list) or not 1 <= len(changes) <= 1000:
            raise ValueError("A hierarchy import requires 1 to 1000 users")
        users = {row["id"]: dict(row) for row in conn.execute(
            "SELECT id, username, employee_name, password_hash, role, application_role, parent_id FROM users"
        )}
        changed_ids = set()
        password_changes = set()
        for change in changes:
            if not isinstance(change, dict):
                raise ValueError("Invalid hierarchy user")
            user_id = int(change["user_id"])
            if user_id in changed_ids or user_id not in users:
                raise ValueError("Duplicate or unknown hierarchy user")
            user = users[user_id]
            role = change.get("role")
            if user["role"] in {"admin", "super_admin"} or role not in APPLICATION_ROLES:
                raise ValueError("Hierarchy imports can only change application users")
            validate_sales_head(user["username"], role)
            parent_value = change.get("parent_id")
            user.update(role=role, application_role=role,
                        parent_id=int(parent_value) if parent_value not in (None, "") else None,
                        employee_name=normalize_employee_name(change.get("employee_name", user["employee_name"])))
            if "password" in change:
                password = change["password"]
                if not isinstance(password, str) or len(password) < 8:
                    raise ValueError("Password must be at least 8 characters")
                if not verify_password(password, user["password_hash"]):
                    user["password_hash"] = hash_password(password)
                    password_changes.add(user_id)
            changed_ids.add(user_id)
        if sum(user["role"] == "sales_head" for user in users.values()) > 1:
            raise ValueError("Only one Sale Head is allowed")
        for user_id in changed_ids:
            user = users[user_id]
            parent_id = user["parent_id"]
            if parent_id is not None:
                parent = users.get(parent_id)
                if parent is None or parent["role"] not in PARENT_ROLES[user["role"]]:
                    raise ValueError("Reports-to user or role is invalid")
        for user_id in users:
            seen = set()
            current = user_id
            while current is not None and current in users:
                if current in seen:
                    raise ValueError("Reporting hierarchy cannot contain cycles")
                seen.add(current)
                current = users[current]["parent_id"]
        with conn:
            conn.executemany(
                "UPDATE users SET employee_name = ?, password_hash = ?, role = ?, application_role = ?, parent_id = ?, updated_at = CURRENT_TIMESTAMP WHERE id = ?",
                [(users[user_id]["employee_name"], users[user_id]["password_hash"], users[user_id]["role"], users[user_id]["application_role"],
                  users[user_id]["parent_id"], user_id) for user_id in changed_ids],
            )
            if password_changes:
                marks = ",".join("?" for _ in password_changes)
                conn.execute(f"DELETE FROM sessions WHERE user_id IN ({marks})", list(password_changes))
        return {"success": True, "updated": len(changed_ids), "passwords_updated": len(password_changes)}

    def app_admin_mutate(self, token: str, device_token: str, action: str, payload: dict[str, Any]) -> dict[str, Any] | None:
        before = self.account_snapshot()
        result = self._app_admin_mutate(token, device_token, action, payload)
        if result and result.get("success"):
            self.note_account_changes(before, self.session_username(token))
        self._record(self.session_user_id(token) or "app", f"app-admin:{action}", payload, result)
        return result

    def _app_admin_mutate(self, token: str, device_token: str, action: str, payload: dict[str, Any]) -> dict[str, Any] | None:
        token_hash = hashlib.sha256(token.encode("utf-8")).hexdigest()
        with self.connect() as conn:
            admin = conn.execute(
                """SELECT u.role FROM sessions s JOIN users u ON u.id = s.user_id AND u.maintenance = 0
                     JOIN devices d ON d.id = s.device_id AND d.disabled = 0
                     JOIN device_users binding ON binding.device_id = d.id AND binding.user_id = s.user_id
                    WHERE s.token_hash = ? AND d.token = ? AND s.expires_at > ?""",
                (token_hash, device_hash(device_token), now()),
            ).fetchone()
            if not admin or admin["role"] not in {"admin", "super_admin"}:
                return None
            try:
                if action in {"discord-account", "delete-discord-account"}:
                    return self.mutate_discord_account(conn, action, payload)
                if action == "profile":
                    name = str(payload.get("name", "")).strip()
                    if not name or len(name) > 200:
                        return {"success": False, "message": "A valid profile name is required"}
                    profile_id = payload.get("id")
                    if profile_id is None:
                        user_ids = list(dict.fromkeys(int(value) for value in payload.get("user_ids", [])))
                        if len(user_ids) > 10_000:
                            return {"success": False, "message": "Too many users"}
                        if user_ids:
                            marks = ",".join("?" for _ in user_ids)
                            found = conn.execute(
                                f"SELECT COUNT(*) FROM users WHERE id IN ({marks})", user_ids
                            ).fetchone()[0]
                            if found != len(user_ids):
                                return {"success": False, "message": "One or more users were not found"}
                        with conn:
                            cursor = conn.execute("INSERT INTO profiles (name) VALUES (?)", (name,))
                            profile_id = cursor.lastrowid
                            conn.executemany(
                                "INSERT INTO profile_assignments (profile_id, user_id) VALUES (?, ?)",
                                [(profile_id, user_id) for user_id in user_ids],
                            )
                        return {"success": True, "id": profile_id}
                    else:
                        cursor = conn.execute(
                            "UPDATE profiles SET name = ?, updated_at = CURRENT_TIMESTAMP WHERE id = ?",
                            (name, int(profile_id)),
                        )
                        if cursor.rowcount != 1:
                            return {"success": False, "message": "Profile not found"}
                    return {"success": True}
                if action == "delete-profile":
                    cursor = conn.execute("DELETE FROM profiles WHERE id = ?", (int(payload["id"]),))
                    return {"success": cursor.rowcount == 1, "message": "Profile not found" if cursor.rowcount != 1 else ""}
                if action == "assign":
                    profile_id = int(payload["profile_id"])
                    user_ids = list(dict.fromkeys(int(value) for value in payload.get("user_ids", [])))
                    if len(user_ids) > 10_000:
                        return {"success": False, "message": "Too many users"}
                    if not conn.execute("SELECT 1 FROM profiles WHERE id = ?", (profile_id,)).fetchone():
                        return {"success": False, "message": "Profile not found"}
                    if user_ids:
                        marks = ",".join("?" for _ in user_ids)
                        found = conn.execute(f"SELECT COUNT(*) FROM users WHERE id IN ({marks})", user_ids).fetchone()[0]
                        if found != len(user_ids):
                            return {"success": False, "message": "One or more users were not found"}
                    previous_users = {row[0] for row in conn.execute(
                        "SELECT user_id FROM profile_assignments WHERE profile_id = ?", (profile_id,)
                    )}
                    with conn:
                        conn.execute("DELETE FROM profile_assignments WHERE profile_id = ?", (profile_id,))
                        conn.executemany(
                            "INSERT INTO profile_assignments (profile_id, user_id) VALUES (?, ?)",
                            [(profile_id, user_id) for user_id in user_ids],
                        )
                        removed_users = previous_users - set(user_ids)
                        if removed_users:
                            removed_marks = ",".join("?" for _ in removed_users)
                            conn.execute(
                                f"DELETE FROM session_bundles WHERE profile_id = ? AND user_id IN ({removed_marks})",
                                [profile_id, *removed_users],
                            )
                            conn.execute(
                                f"DELETE FROM workspace_session_bundles WHERE profile_id = ? AND user_id IN ({removed_marks})",
                                [profile_id, *removed_users],
                            )
                    return {"success": True}
                return {"success": False, "message": "Unsupported app admin action"}
            except (KeyError, TypeError, ValueError, sqlite3.IntegrityError) as exc:
                return {"success": False, "message": str(exc)}

    def migrate_local_profiles(
        self,
        token: str,
        device_token: str,
        profile_names: list[Any],
    ) -> dict[str, Any] | None:
        if not isinstance(profile_names, list) or len(profile_names) > 10_000:
            return {"success": False, "message": "Invalid profile list"}
        # Legacy one-time import. It let any new account attach itself to an existing
        # profile by name, so it now runs only when an operator switches it on.
        legacy_import = os.environ.get("ARTIKA_ALLOW_LOCAL_MIGRATION", "").lower() in {"1", "true", "yes", "on"}
        token_hash = hashlib.sha256(token.encode("utf-8")).hexdigest()
        with self.connect() as conn:
            user = conn.execute(
                """SELECT u.id, u.role, u.migration_completed FROM sessions s
                     JOIN users u ON u.id = s.user_id AND u.maintenance = 0
                     JOIN devices d ON d.id = s.device_id AND d.disabled = 0
                     JOIN device_users binding ON binding.device_id = d.id AND binding.user_id = s.user_id
                    WHERE s.token_hash = ? AND d.token = ? AND s.expires_at > ?""",
                (token_hash, device_hash(device_token), now()),
            ).fetchone()
            if not user:
                return None
            assignments = conn.execute(
                "SELECT 1 FROM profile_assignments WHERE user_id = ? LIMIT 1", (user["id"],)
            ).fetchone()
            if user["migration_completed"] or assignments or not legacy_import:
                return {"success": True, "imported": 0, "skipped": True}

            names = []
            for value in profile_names:
                if isinstance(value, str):
                    name = value.strip()
                    if name and len(name) <= 200:
                        names.append(name)
            names = list(dict.fromkeys(names))
            if not names:
                return {"success": True, "imported": 0, "skipped": False}

            with conn:
                imported = 0
                for name in names:
                    row = conn.execute("SELECT id FROM profiles WHERE name = ? ORDER BY id LIMIT 1", (name,)).fetchone()
                    if row:
                        if user["role"] not in ADMIN_ROLES:
                            continue  # only an administrator may join an existing profile
                        profile_id = row["id"]
                    else:
                        profile_id = conn.execute("INSERT INTO profiles (name) VALUES (?)", (name,)).lastrowid
                    conn.execute(
                        "INSERT OR IGNORE INTO profile_assignments (profile_id, user_id) VALUES (?, ?)",
                        (profile_id, user["id"]),
                    )
                    imported += 1
                conn.execute(
                    "UPDATE users SET migration_completed = 1, updated_at = CURRENT_TIMESTAMP WHERE id = ?",
                    (user["id"],),
                )
            return {"success": True, "imported": imported, "skipped": False}

    def admin_data(self) -> dict[str, Any]:
        with self.connect() as conn:
            devices = self._devices(conn)
            profiles = [dict(r) for r in conn.execute(
                "SELECT id, name FROM profiles ORDER BY name"
            )]
            for profile in profiles:
                profile["user_ids"] = [r[0] for r in conn.execute(
                    "SELECT user_id FROM profile_assignments WHERE profile_id = ? ORDER BY user_id",
                    (profile["id"],),
                )]
            return {
                "users": [dict(r) | {"online": r["id"] in PRESENCE.online()} for r in conn.execute(
                    "SELECT id, username, employee_name, phone, role, application_role, parent_id, maintenance FROM users ORDER BY username"
                ).fetchall()],
                "profiles": profiles,
                "discord_accounts": [dict(account) for account in conn.execute(
                    "SELECT id, user_id, name FROM discord_accounts ORDER BY name, id"
                )],
                "devices": devices,
            }

    def mutate_discord_account(self, conn: sqlite3.Connection, action: str, payload: dict[str, Any]) -> dict[str, Any]:
        user_id = payload.get("user_id")
        if type(user_id) is not int or user_id <= 0:
            return {"success": False, "message": "Choose an existing user"}
        if not conn.execute("SELECT 1 FROM users WHERE id = ?", (user_id,)).fetchone():
            return {"success": False, "message": "User not found"}
        account_id = payload.get("id")
        if account_id is not None and (type(account_id) is not int or account_id <= 0):
            return {"success": False, "message": "Invalid Discord account ID"}
        if action == "delete-discord-account":
            if account_id is None:
                return {"success": False, "message": "Choose an existing Discord account"}
            conn.execute("DELETE FROM discord_profile_bundles WHERE profile_id = ? AND user_id = ?", (account_id, user_id))
            cursor = conn.execute("DELETE FROM discord_accounts WHERE id = ? AND user_id = ?", (account_id, user_id))
            return {"success": True} if cursor.rowcount == 1 else {"success": False, "message": "Discord account not found for this user"}
        name = payload.get("name")
        if not isinstance(name, str) or not name.strip() or len(name.strip()) > 200:
            return {"success": False, "message": "Discord account name must be between 1 and 200 characters"}
        try:
            if account_id is None:
                cursor = conn.execute("INSERT INTO discord_accounts(user_id, name) VALUES (?, ?)", (user_id, name.strip()))
                return {"success": True, "id": cursor.lastrowid}
            cursor = conn.execute(
                "UPDATE discord_accounts SET name = ?, updated_at = CURRENT_TIMESTAMP WHERE id = ? AND user_id = ?",
                (name.strip(), account_id, user_id),
            )
            return {"success": True, "id": account_id} if cursor.rowcount == 1 else {"success": False, "message": "Discord account not found for this user"}
        except sqlite3.IntegrityError:
            return {"success": False, "message": "This user already has a Discord account with that name"}

    def admin_mutate(self, action: str, payload: dict[str, Any], actor: dict[str, Any] | None = None) -> dict[str, Any]:
        """Web admin panel action. `actor` is the signed-in admin account (role decides access)."""
        actor = actor or {"username": "admin-panel", "role": "super_admin"}
        before = self.account_snapshot()
        result = self._admin_mutate(action, payload, str(actor.get("role") or "admin"))
        if result and result.get("success"):
            self.note_account_changes(before, f"admin-panel:{actor.get('username')}")
        self._record(f"admin-panel:{actor.get('username')}", f"panel:{action}", payload, result)
        return result

    def _admin_mutate(self, action: str, payload: dict[str, Any], actor_role: str) -> dict[str, Any]:
        with self.connect() as conn:
            if action in {"discord-account", "delete-discord-account"}:
                return self.mutate_discord_account(conn, action, payload)
            if action == "access-role":
                user_id = int(payload.get("user_id", 0))
                requested = str(payload.get("role", "application"))
                if requested not in {"application", "admin", "super_admin"}:
                    return {"success": False, "message": "Only admin and super admin access can be assigned here"}
                if actor_role != "super_admin":
                    return {"success": False, "message": "Only a super admin account can change access roles"}
                user = conn.execute(
                    "SELECT id, role, application_role FROM users WHERE id = ?", (user_id,)
                ).fetchone()
                if not user:
                    return {"success": False, "message": "User not found"}
                role = user["application_role"] if requested == "application" else requested
                if user["role"] == "super_admin" and role != "super_admin":
                    remaining = conn.execute(
                        "SELECT COUNT(*) FROM users WHERE role = 'super_admin'"
                    ).fetchone()[0]
                    if remaining <= 1:
                        return {"success": False, "message": "At least one super admin must remain"}
                conn.execute(
                    "UPDATE users SET role = ?, updated_at = CURRENT_TIMESTAMP WHERE id = ?",
                    (role, user_id),
                )
                if ROLE_RANK.get(role, 0) < ROLE_RANK.get(user["role"], 0):
                    conn.execute("DELETE FROM sessions WHERE user_id = ?", (user_id,))  # demotion applies at once
                return {"success": True}
            if action == "profile":
                name = payload.get("name")
                if not isinstance(name, str) or not name.strip() or len(name.strip()) > 200:
                    return {"success": False, "message": "A valid profile name is required"}
                name = name.strip()
                profile_id = payload.get("id")
                if profile_id is not None:
                    cursor = conn.execute("UPDATE profiles SET name = ?, updated_at = CURRENT_TIMESTAMP WHERE id = ?", (name, int(profile_id)))
                    if cursor.rowcount != 1:
                        return {"success": False, "message": "Profile not found"}
                else:
                    user_ids = list(dict.fromkeys(int(value) for value in payload.get("user_ids", [])))
                    with conn:
                        cursor = conn.execute("INSERT INTO profiles (name) VALUES (?)", (name,))
                        profile_id = cursor.lastrowid
                        conn.executemany(
                            "INSERT INTO profile_assignments (profile_id, user_id) VALUES (?, ?)",
                            [(profile_id, user_id) for user_id in user_ids],
                        )
                    return {"success": True, "id": profile_id}
                return {"success": True}
            if action == "delete-profile":
                cursor = conn.execute("DELETE FROM profiles WHERE id = ?", (int(payload["id"]),))
                return {"success": True} if cursor.rowcount == 1 else {"success": False, "message": "Profile not found"}
            if action == "assign":
                profile_id = int(payload["profile_id"])
                user_ids = [int(value) for value in payload.get("user_ids", [])]
                previous_users = {row[0] for row in conn.execute(
                    "SELECT user_id FROM profile_assignments WHERE profile_id = ?", (profile_id,)
                )}
                conn.execute("DELETE FROM profile_assignments WHERE profile_id = ?", (profile_id,))
                conn.executemany(
                    "INSERT OR IGNORE INTO profile_assignments (profile_id, user_id) VALUES (?, ?)",
                    [(profile_id, user_id) for user_id in user_ids],
                )
                removed_users = previous_users - set(user_ids)
                if removed_users:
                    marks = ",".join("?" for _ in removed_users)
                    conn.execute(
                        f"DELETE FROM session_bundles WHERE profile_id = ? AND user_id IN ({marks})",
                        [profile_id, *removed_users],
                    )
                return {"success": True}
            if action == "device-section":
                device_id = str(payload.get("device_id", ""))
                section = str(payload.get("section", ""))
                if section not in {"office", "external"}:
                    return {"success": False, "message": "Choose Office or External for a computer"}
                device = conn.execute("SELECT platform FROM devices WHERE id = ?", (device_id,)).fetchone()
                if not device:
                    return {"success": False, "message": "Device not found"}
                if "android" in device["platform"].lower():
                    return {"success": False, "message": "Android devices stay in the Android section"}
                conn.execute("UPDATE devices SET device_section = ? WHERE id = ?", (section, device_id))
                return {"success": True}
            if action in {"bind-device", "unbind-device"}:
                device_id = str(payload.get("device_id", ""))
                username = str(payload.get("username", "")).strip()
                user = conn.execute("SELECT id FROM users WHERE username = ?", (username,)).fetchone()
                if not user or not conn.execute("SELECT 1 FROM devices WHERE id = ?", (device_id,)).fetchone():
                    return {"success": False, "message": "Choose an existing device and user"}
                if action == "bind-device":
                    conn.execute("INSERT OR IGNORE INTO device_users(device_id, user_id) VALUES (?, ?)", (device_id, user["id"]))
                else:
                    conn.execute("DELETE FROM device_users WHERE device_id = ? AND user_id = ?", (device_id, user["id"]))
                    conn.execute("DELETE FROM sessions WHERE device_id = ? AND user_id = ?", (device_id, user["id"]))
                    conn.execute("UPDATE devices SET username = NULL WHERE id = ? AND username = ?", (device_id, username))
                return {"success": True}
            if action in {"device-enable", "device-disable"}:
                device_id = str(payload["device_id"])
                device = conn.execute("SELECT id FROM devices WHERE id = ?", (device_id,)).fetchone()
                if not device:
                    return {"success": False, "message": "Device not found"}
                disabled = 1 if action == "device-disable" else 0
                conn.execute("UPDATE devices SET disabled = ? WHERE id = ?", (disabled, device_id))
                if disabled:
                    conn.execute("DELETE FROM sessions WHERE device_id = ?", (device_id,))
                return {"success": True}
            return {"success": False, "message": "Unknown action"}

    # --- admin panel accounts ---

    def admin_account_count(self) -> int:
        with self.connect() as conn:
            return conn.execute("SELECT COUNT(*) FROM admin_users").fetchone()[0]

    def create_admin_account(self, username: str, password: str, role: str = "admin") -> dict[str, Any]:
        username = str(username).strip()
        if not username or len(username) > 128 or not password:
            return {"success": False, "message": "A username and password are required"}
        if role not in {"admin", "super_admin"}:
            return {"success": False, "message": "Unknown admin role"}
        with self.connect() as conn:
            try:
                conn.execute(
                    "INSERT INTO admin_users (username, password_hash, role) VALUES (?, ?, ?)",
                    (username, hash_password(password), role),
                )
            except sqlite3.IntegrityError:
                return {"success": False, "message": "That admin username already exists"}
        return {"success": True, "username": username, "role": role}

    # --- bootstrap app account ---

    def app_user_count(self) -> int:
        with self.connect() as conn:
            return conn.execute("SELECT COUNT(*) FROM users").fetchone()[0]

    def create_app_user(self, username: str, password: str, role: str = "super_admin") -> dict[str, Any]:
        """Create the first ARTIKA app user so a fresh install can sign in.

        App users are normally created from the signed-in app itself, which is
        impossible before the first account exists; this covers that gap.
        """
        username = str(username).strip()
        if not username or len(username) < 3 or len(username) > 128:
            return {"success": False, "message": "Username must be 3 to 128 characters"}
        if len(password) < 8:
            return {"success": False, "message": "Password must be at least 8 characters"}
        if role not in {"admin", "super_admin"}:
            return {"success": False, "message": "Unknown role"}
        with self.connect() as conn:
            try:
                conn.execute(
                    "INSERT INTO users (username, password_hash, role, application_role, parent_id)"
                    " VALUES (?, ?, ?, ?, NULL)",
                    (username, hash_password(password), role, role),
                )
            except sqlite3.IntegrityError:
                return {"success": False, "message": "That username already exists"}
        return {"success": True, "username": username, "role": role}

    def start_admin_session(self, admin_id: int) -> str:
        token = secrets.token_urlsafe(32)
        token_hash = hashlib.sha256(token.encode("utf-8")).hexdigest()
        with self.connect() as conn:
            conn.execute("DELETE FROM admin_sessions WHERE expires_at <= ?", (now(),))
            conn.execute(
                "INSERT INTO admin_sessions (token_hash, admin_id, expires_at, created_at) VALUES (?, ?, ?, ?)",
                (token_hash, admin_id, now() + ADMIN_SESSION_TTL, now()),
            )
        return token

    def verify_admin_account(self, username: str, password: str) -> dict[str, Any] | None:
        username = str(username).strip()
        if not username or not password:
            return None
        with self.connect() as conn:
            row = conn.execute(
                "SELECT id, username, password_hash, role FROM admin_users WHERE username = ?",
                (username,),
            ).fetchone()
            if not row or not verify_password(password, row["password_hash"]):
                return None
            conn.execute(
                "UPDATE admin_users SET last_login = CURRENT_TIMESTAMP WHERE id = ?",
                (row["id"],),
            )
        token = self.start_admin_session(row["id"])
        return {"token": token, "username": row["username"], "role": row["role"]}

    def admin_session_user(self, token: str) -> dict[str, Any] | None:
        if not token:
            return None
        token_hash = hashlib.sha256(token.encode("utf-8")).hexdigest()
        with self.connect() as conn:
            conn.execute("DELETE FROM admin_sessions WHERE expires_at <= ?", (now(),))
            row = conn.execute(
                """SELECT a.id, a.username, a.role FROM admin_sessions s
                     JOIN admin_users a ON a.id = s.admin_id
                    WHERE s.token_hash = ? AND s.expires_at > ?""",
                (token_hash, now()),
            ).fetchone()
            return dict(row) if row else None

    def revoke_admin_session(self, token: str) -> None:
        if not token:
            return
        token_hash = hashlib.sha256(token.encode("utf-8")).hexdigest()
        with self.connect() as conn:
            conn.execute("DELETE FROM admin_sessions WHERE token_hash = ?", (token_hash,))


class Config:
    def __init__(self, release_path: Path | None = None) -> None:
        self.host = os.environ.get("ARTIKA_HOST", "127.0.0.1")
        self.port = int(os.environ.get("ARTIKA_PORT", "8787"))
        self.db_path = os.environ.get("ARTIKA_DB_PATH", DEFAULT_DB)
        self.admin_token = os.environ.get("ARTIKA_ADMIN_TOKEN", "")
        self.admin_username = os.environ.get("ARTIKA_ADMIN_USER", "")
        self.admin_password = os.environ.get("ARTIKA_ADMIN_PASSWORD", "")
        self.disable_token_admin = os.environ.get("ARTIKA_DISABLE_TOKEN_ADMIN", "").lower() in {"1", "true", "yes", "on"}
        self.require_device_approval = os.environ.get("ARTIKA_REQUIRE_DEVICE_APPROVAL", "").lower() in {"1", "true", "yes", "on"}
        self.base_url = os.environ.get("ARTIKA_BASE_URL", "https://10.10.12.174").rstrip("/")
        self.appimage_path = Path(os.environ.get("ARTIKA_APPIMAGE_PATH", ""))
        self.appimage_url = os.environ.get("ARTIKA_APPIMAGE_URL", "").strip()
        self.appimage_sha256 = os.environ.get("ARTIKA_APPIMAGE_SHA256", "").strip().lower()
        self.windows_url = os.environ.get("ARTIKA_WINDOWS_URL", "").strip()
        self.windows_sha256 = os.environ.get("ARTIKA_WINDOWS_SHA256", "").strip().lower()
        # Optional Ed25519 signatures (base64) made offline with scripts/sign-release.cjs.
        self.appimage_signature = os.environ.get("ARTIKA_APPIMAGE_SIGNATURE", "").strip()
        self.windows_signature = os.environ.get("ARTIKA_WINDOWS_SIGNATURE", "").strip()
        self.app_version = os.environ.get("ARTIKA_APP_VERSION", "0.0.0")
        self.first_user = os.environ.get("ARTIKA_FIRST_USER", "")
        self.first_password = os.environ.get("ARTIKA_FIRST_PASSWORD", "")
        self.download_path = os.environ.get("ARTIKA_DOWNLOAD_PATH", "/download/artika-browser.AppImage")
        self.trusted_proxies = [
            ipaddress.ip_network(cidr.strip())
            for cidr in os.environ.get(
                "ARTIKA_TRUSTED_PROXIES", "127.0.0.1,::1,10.0.0.0/8,172.16.0.0/12,192.168.0.0/16"
            ).split(",")
            if cidr.strip()
        ]
        self.load_bundled_release(release_path or Path(__file__).with_name("client-release.json"))

    def load_bundled_release(self, path: Path) -> None:
        """Ship newer verified clients with code deploys for the managed GitHub release source."""
        if os.environ.get("ARTIKA_USE_BUNDLED_RELEASE", "1").lower() in {"0", "false", "no", "off"} or not path.is_file():
            return
        prefix = "https://github.com/artikampk-ops/artika-releases/releases/download/"
        configured_urls = [url for url in (self.appimage_url, self.windows_url) if url]
        if any(not url.startswith(prefix) for url in configured_urls):
            return  # Preserve custom artifact hosting.
        if self.appimage_path.is_file() and not self.appimage_url:
            return  # Preserve local artifact hosting.
        release = json.loads(path.read_text(encoding="utf-8"))
        version = release.get("version", "")
        parts = version.split(".") if isinstance(version, str) else []
        if len(parts) != 3 or not all(part.isdigit() for part in parts):
            raise ValueError("Invalid bundled client release version")
        current = self.app_version.split(".")
        if len(current) == 3 and all(part.isdigit() for part in current):
            if tuple(map(int, parts)) <= tuple(map(int, current)):
                return  # A newer environment-configured release keeps precedence.
        else:
            return
        for platform, suffix in (("linux", "AppImage"), ("windows", "win.zip")):
            artifact = release.get(platform)
            if not isinstance(artifact, dict):
                raise ValueError("Invalid bundled client release artifact")
            expected_url = f"{prefix}v{version}/artika-browser-{version}{'-' if platform == 'windows' else '.'}{suffix}"
            digest = artifact.get("sha256", "")
            if (artifact.get("url") != expected_url or not isinstance(digest, str) or len(digest) != 64
                    or any(character not in "0123456789abcdef" for character in digest)):
                raise ValueError("Invalid bundled client release URL or digest")
        self.app_version = version
        self.appimage_url = release["linux"]["url"]
        self.appimage_sha256 = release["linux"]["sha256"]
        self.windows_url = release["windows"]["url"]
        self.windows_sha256 = release["windows"]["sha256"]
        linux_signature, windows_signature = release["linux"].get("signature"), release["windows"].get("signature")
        self.appimage_signature = linux_signature if isinstance(linux_signature, str) else ""
        self.windows_signature = windows_signature if isinstance(windows_signature, str) else ""

    def manifest(self, platform: str = "") -> dict[str, Any]:
        if "windows" in platform.lower() and self.windows_url:
            digest = self.windows_sha256
            if not digest:
                return {
                    "available": False,
                    "version": self.app_version,
                    "error": "Windows build digest is not configured on the server.",
                }
            return {
                "available": True,
                "name": "ARTIKA Browser",
                "version": self.app_version,
                "url": self.windows_url,
                "sha256": digest,
                **({"signature": self.windows_signature} if self.windows_signature else {}),
            }
        if self.appimage_url:
            digest = self.appimage_sha256
            if not digest and self.appimage_path and self.appimage_path.is_file():
                digest = cached_sha256(self.appimage_path)
            if not digest:
                return {
                    "available": False,
                    "version": self.app_version,
                    "error": "AppImage digest is not configured on the server.",
                }
            return {
                "available": True,
                "name": "ARTIKA Browser",
                "version": self.app_version,
                "url": self.appimage_url,
                "sha256": digest,
                **({"signature": self.appimage_signature} if self.appimage_signature else {}),
            }
        if not self.appimage_path or not self.appimage_path.is_file():
            return {
                "available": False,
                "version": self.app_version,
                "error": "AppImage is not configured on the server.",
            }
        return {
            "available": True,
            "name": "ARTIKA Browser",
            "version": self.app_version,
            "url": f"{self.base_url}{self.download_path}",
            "sha256": cached_sha256(self.appimage_path),
            "size": self.appimage_path.stat().st_size,
            **({"signature": self.appimage_signature} if self.appimage_signature else {}),
        }


class Handler(BaseHTTPRequestHandler):
    server_version = "ArtikaAdmin/0.1"
    timeout = 30  # seconds of socket inactivity before a stalled connection is dropped
    store: Store
    config: Config

    def log_message(self, fmt: str, *args: Any) -> None:
        print(f"{self.address_string()} - {fmt % args}")

    def send_json(self, status: HTTPStatus, payload: Any) -> None:
        body = json_bytes(payload)
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.send_header("X-Content-Type-Options", "nosniff")
        self.send_header("Referrer-Policy", "no-referrer")
        self.end_headers()
        self.wfile.write(body)

    def send_html(self, status: HTTPStatus, body: str) -> None:
        data = body.encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Cache-Control", "no-store")
        self.send_header("Content-Security-Policy", "default-src 'self'; style-src 'unsafe-inline'; script-src 'self'; frame-ancestors 'none'")
        self.send_header("X-Content-Type-Options", "nosniff")
        self.send_header("X-Frame-Options", "DENY")
        self.send_header("Referrer-Policy", "no-referrer")
        self.end_headers()
        self.wfile.write(data)

    def is_trusted_proxy(self) -> bool:
        try:
            peer = ipaddress.ip_address(self.client_address[0])
        except ValueError:
            return False
        return any(peer in network for network in self.config.trusted_proxies)

    def client_ip(self) -> str:
        """The nearest address that is not one of our own proxies.

        Proxies append to X-Forwarded-For, so the left-most entries are whatever the
        caller chose to send. Walk from the right and stop at the first untrusted hop.
        """
        peer = self.client_address[0]
        if not self.is_trusted_proxy():
            return peer
        hops = [hop.strip() for hop in self.headers.get("X-Forwarded-For", "").split(",") if hop.strip()]
        for hop in reversed(hops):
            try:
                address = ipaddress.ip_address(hop)
            except ValueError:
                break
            if not any(address in network for network in self.config.trusted_proxies):
                return hop
        return peer

    def send_rate_limited(self, retry_after: int) -> None:
        self.send_json(
            HTTPStatus.TOO_MANY_REQUESTS,
            {"error": "Too many attempts. Try again later.", "retry_after": retry_after},
        )

    def rate_limited(self, scope: str) -> bool:
        """Count this request against the per-address budget for `scope`."""
        limit, window = RATE_LIMITS[scope]
        retry_after = RATE_LIMITER.hit(f"{scope}:{self.client_ip()}", limit, window)
        if retry_after:
            self.send_rate_limited(retry_after)
            return True
        return False

    def _sign_in_keys(self, scope: str, username: str) -> list[tuple[str, tuple[int, int]]]:
        keys = [(f"{scope}:{self.client_ip()}", RATE_LIMITS[scope])]
        name = username.strip().lower()[:128]
        if name:
            keys.append((f"{scope}-user:{name}", RATE_LIMITS[f"{scope}-user"]))
        return keys

    def sign_in_blocked(self, scope: str, username: str) -> bool:
        retry_after = max(RATE_LIMITER.check(key, *limits) for key, limits in self._sign_in_keys(scope, username))
        if retry_after:
            self.send_rate_limited(retry_after)
            return True
        return False

    def sign_in_failed(self, scope: str, username: str) -> None:
        for key, limits in self._sign_in_keys(scope, username):
            RATE_LIMITER.hit(key, *limits)

    def sign_in_succeeded(self, scope: str, username: str) -> None:
        name = username.strip().lower()[:128]
        if name:
            RATE_LIMITER.forget(f"{scope}-user:{name}")

    def is_secure_request(self) -> bool:
        forwarded = self.headers.get("X-Forwarded-Proto", "").split(",", 1)[0].strip().lower()
        if forwarded:
            return forwarded == "https" and self.is_trusted_proxy()
        try:
            return ipaddress.ip_address(self.client_address[0]).is_loopback
        except ValueError:
            return False

    def read_json(self) -> dict[str, Any]:
        length = int(self.headers.get("Content-Length", "0"))
        if length < 0 or length > MAX_BODY_BYTES:
            raise ValueError("Request body too large")
        if length == 0:
            return {}
        payload = json.loads(self.rfile.read(length).decode("utf-8"))
        if not isinstance(payload, dict):
            raise ValueError("A JSON object is required")
        return payload

    def admin_session_token(self) -> str:
        for part in self.headers.get("Cookie", "").split(";"):
            name, _, value = part.strip().partition("=")
            if name == ADMIN_SESSION_COOKIE:
                return value
        return ""

    def legacy_admin_token(self) -> str:
        header = self.headers.get("Authorization", "")
        if header:
            return header.partition(" ")[2]
        for part in self.headers.get("Cookie", "").split(";"):
            name, _, value = part.strip().partition("=")
            if name == LEGACY_ADMIN_COOKIE:
                return value
        return ""

    @staticmethod
    def _same_secret(left: str, right: str) -> bool:
        return secrets.compare_digest(left.encode("utf-8"), right.encode("utf-8"))

    def admin_identity(self) -> dict[str, Any] | None:
        session_token = self.admin_session_token()
        if session_token:
            account = self.store.admin_session_user(session_token)
            if account:
                return account
        if self.config.admin_token and not self.config.disable_token_admin:
            token = self.legacy_admin_token()
            if token and self._same_secret(token, self.config.admin_token):
                return {"id": 0, "username": "legacy-token", "role": "super_admin"}
        return None

    def is_admin(self) -> bool:
        return self.admin_identity() is not None

    def send_admin_session(self, session: dict[str, Any] | None) -> None:
        payload: dict[str, Any] = {"success": True}
        if session:
            payload.update({"username": session["username"], "role": session["role"]})
            cookies = [
                f"{ADMIN_SESSION_COOKIE}={session['token']}; HttpOnly; Secure; SameSite=Strict; Path=/"
            ]
        else:
            cookies = [
                f"{LEGACY_ADMIN_COOKIE}={self.config.admin_token}; HttpOnly; Secure; SameSite=Strict; Path=/"
            ]
        body = json_bytes(payload)
        self.send_response(HTTPStatus.OK)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        for cookie in cookies:
            self.send_header("Set-Cookie", cookie)
        self.end_headers()
        self.wfile.write(body)

    def require_admin(self) -> bool:
        if self.is_secure_request() and self.is_admin():
            return True
        self.send_json(HTTPStatus.UNAUTHORIZED, {"error": "Secure admin session required"})
        return False

    def device_token(self) -> str:
        auth = self.headers.get("Authorization", "")
        scheme, _, token = auth.partition(" ")
        if scheme == "Device" and self.store.has_device_token(token):
            return token
        return ""

    def require_device(self) -> bool:
        if self.is_secure_request() and self.device_token():
            return True
        self.send_json(HTTPStatus.UNAUTHORIZED, {"error": "Secure registered device connection required"})
        return False

    def do_GET(self) -> None:
        parsed = urlparse(self.path)
        path = parsed.path
        if path == "/health":
            self.send_json(HTTPStatus.OK, {"ok": True, "time": now(),
                                          "application_roles": sorted(APPLICATION_ROLES),
                                          "revision": os.environ.get("RENDER_GIT_COMMIT", "")})
            return
        if path == "/api/update":
            platform = parse_qs(parsed.query).get("platform", [""])[-1]
            self.send_json(HTTPStatus.OK, self.config.manifest(platform))
            return
        if path == "/api/devices":
            if not self.require_admin():
                return
            self.send_json(HTTPStatus.OK, {"devices": self.store.list_devices()})
            return
        if path == "/api/client/workspace":
            if not self.is_secure_request():
                self.send_json(HTTPStatus.UPGRADE_REQUIRED, {"error": "HTTPS is required"})
                return
            auth = self.headers.get("Authorization", "")
            scheme, _, token = auth.partition(" ")
            if scheme != "Bearer":
                self.send_json(HTTPStatus.UNAUTHORIZED, {"error": "Sign-in required"})
                return
            target_value = parse_qs(parsed.query).get("user_id", [""])[-1]
            try:
                target_id = int(target_value) if target_value else None
            except ValueError:
                self.send_json(HTTPStatus.BAD_REQUEST, {"error": "Invalid user id"})
                return
            device_token = self.headers.get("X-ARTIKA-Device", "")
            workspace = self.store.workspace_for_session(token, device_token, target_id)
            if workspace is None:
                self.send_json(HTTPStatus.FORBIDDEN, {"error": "Workspace access denied"})
                return
            self.send_json(HTTPStatus.OK, workspace)
            return
        if path == "/api/client/session-bundle":
            if not self.is_secure_request():
                self.send_json(HTTPStatus.UPGRADE_REQUIRED, {"error": "HTTPS is required"})
                return
            auth = self.headers.get("Authorization", "")
            scheme, _, token = auth.partition(" ")
            try:
                profile_id = int(parse_qs(parsed.query).get("profile_id", [""])[-1])
                target_value = parse_qs(parsed.query).get("user_id", [""])[-1]
                target_user_id = int(target_value) if target_value else None
            except ValueError:
                self.send_json(HTTPStatus.BAD_REQUEST, {"error": "Invalid profile or user id"})
                return
            result = self.store.get_session_bundle(
                token, self.headers.get("X-ARTIKA-Device", ""), profile_id, target_user_id
            ) if scheme == "Bearer" else None
            if result is None:
                self.send_json(HTTPStatus.UNAUTHORIZED, {"error": "Sign-in required"})
            elif not result.get("success"):
                self.send_json(HTTPStatus.FORBIDDEN, result)
            else:
                self.send_json(HTTPStatus.OK, result)
            return
        if path in {"/api/app/discord-session-keys", "/api/client/discord-session-bundle"}:
            if not self.is_secure_request():
                self.send_json(HTTPStatus.UPGRADE_REQUIRED, {"error": "HTTPS is required"})
                return
            scheme, _, token = self.headers.get("Authorization", "").partition(" ")
            action = "keys" if path == "/api/app/discord-session-keys" else "receive"
            try:
                user_id = int(parse_qs(parsed.query).get("user_id", [""])[-1])
                profile_id = int(parse_qs(parsed.query).get("profile_id", [""])[-1])
            except ValueError:
                self.send_json(HTTPStatus.BAD_REQUEST, {"error": "Choose a user and Discord profile; update ARTIKA if needed"})
                return
            result = self.store.discord_transfer(token, self.headers.get("X-ARTIKA-Device", ""), action,
                target_user_id=user_id, profile_id=profile_id) if scheme == "Bearer" else None
            self.send_json(HTTPStatus.OK if result and result.get("success") else HTTPStatus.FORBIDDEN,
                           result or {"error": "Authorized sign-in required"})
            return
        if path == "/api/app/session-keys":
            if not self.is_secure_request():
                self.send_json(HTTPStatus.UPGRADE_REQUIRED, {"error": "HTTPS is required"})
                return
            auth = self.headers.get("Authorization", "")
            scheme, _, token = auth.partition(" ")
            try:
                user_id = int(parse_qs(parsed.query).get("user_id", [""])[-1])
                profile_id = int(parse_qs(parsed.query).get("profile_id", [""])[-1])
            except ValueError:
                self.send_json(HTTPStatus.BAD_REQUEST, {"error": "Invalid user or profile id"})
                return
            result = self.store.session_recipient_keys(token, self.headers.get("X-ARTIKA-Device", ""), user_id, profile_id) if scheme == "Bearer" else None
            if result is None:
                self.send_json(HTTPStatus.FORBIDDEN, {"error": "Administrator sign-in required"})
            elif not result.get("success"):
                self.send_json(HTTPStatus.FORBIDDEN, result)
            else:
                self.send_json(HTTPStatus.OK, result)
            return
        if path == "/api/app/users":
            if not self.is_secure_request():
                self.send_json(HTTPStatus.UPGRADE_REQUIRED, {"error": "HTTPS is required"})
                return
            auth = self.headers.get("Authorization", "")
            scheme, _, token = auth.partition(" ")
            users = self.store.users_for_session(token, self.headers.get("X-ARTIKA-Device", "")) if scheme == "Bearer" else None
            if users is None:
                self.send_json(HTTPStatus.FORBIDDEN, {"error": "Administrator sign-in required"})
                return
            self.send_json(HTTPStatus.OK, {"users": users})
            return
        if path == "/api/app/team-notices":
            if not self.is_secure_request():
                self.send_json(HTTPStatus.UPGRADE_REQUIRED, {"error": "HTTPS is required"})
                return
            auth = self.headers.get("Authorization", "")
            scheme, _, token = auth.partition(" ")
            try:
                since = max(0, int(parse_qs(parsed.query).get("since", ["0"])[-1]))
            except ValueError:
                since = 0
            notices = self.store.team_notices_for_session(token, self.headers.get("X-ARTIKA-Device", ""), since) if scheme == "Bearer" else None
            if notices is None:
                self.send_json(HTTPStatus.FORBIDDEN, {"error": "Only team leaders and admins see the team's notifications"})
                return
            self.send_json(HTTPStatus.OK, notices)
            return
        if path == "/api/app/follow-counts":
            if not self.is_secure_request():
                self.send_json(HTTPStatus.UPGRADE_REQUIRED, {"error": "HTTPS is required"})
                return
            auth = self.headers.get("Authorization", "")
            scheme, _, token = auth.partition(" ")
            try:
                offset = int(parse_qs(parsed.query).get("tz_offset", ["0"])[-1])
            except ValueError:
                offset = 0
            counts = self.store.follow_counts_for_session(token, self.headers.get("X-ARTIKA-Device", ""), offset) if scheme == "Bearer" else None
            if counts is None:
                self.send_json(HTTPStatus.FORBIDDEN, {"error": "Sign-in required"})
                return
            self.send_json(HTTPStatus.OK, counts)
            return
        if path in {"/api/app/accounts", "/api/app/account-history"}:
            if not self.is_secure_request():
                self.send_json(HTTPStatus.UPGRADE_REQUIRED, {"error": "HTTPS is required"})
                return
            scheme, _, token = self.headers.get("Authorization", "").partition(" ")
            device = self.headers.get("X-ARTIKA-Device", "")
            if scheme != "Bearer":
                result = None
            elif path == "/api/app/accounts":
                result = self.store.accounts_for_session(token, device)
            else:
                result = self.store.account_history_for_session(token, device, parse_qs(parsed.query).get("profile_id", [""])[-1])
            if result is None:
                self.send_json(HTTPStatus.FORBIDDEN, {"error": "Administrator sign-in required"})
            else:
                self.send_json(HTTPStatus.OK if result.get("success", True) else HTTPStatus.BAD_REQUEST, result)
            return
        if path in {"/api/app/reserve-keys", "/api/app/reserve-bundle"}:
            if not self.is_secure_request():
                self.send_json(HTTPStatus.UPGRADE_REQUIRED, {"error": "HTTPS is required"})
                return
            scheme, _, token = self.headers.get("Authorization", "").partition(" ")
            action = "keys" if path == "/api/app/reserve-keys" else "receive"
            result = self.store.reserve_transfer(
                token, self.headers.get("X-ARTIKA-Device", ""), action, parse_qs(parsed.query).get("profile_id", [""])[-1]
            ) if scheme == "Bearer" else None
            if result is None:
                self.send_json(HTTPStatus.FORBIDDEN, {"error": "Administrator sign-in required"})
            else:
                self.send_json(HTTPStatus.OK if result.get("success") else HTTPStatus.BAD_REQUEST, result)
            return
        if path == "/api/app/follow-report":
            if not self.is_secure_request():
                self.send_json(HTTPStatus.UPGRADE_REQUIRED, {"error": "HTTPS is required"})
                return
            auth = self.headers.get("Authorization", "")
            scheme, _, token = auth.partition(" ")
            query = parse_qs(parsed.query)
            try:
                offset = int(query.get("tz_offset", ["0"])[-1])
            except ValueError:
                offset = 0
            report = self.store.follow_report_for_session(
                token, self.headers.get("X-ARTIKA-Device", ""), query.get("date", [""])[-1], offset
            ) if scheme == "Bearer" else None
            if report is None:
                self.send_json(HTTPStatus.FORBIDDEN, {"error": "Sign-in required"})
            elif "error" in report:
                self.send_json(HTTPStatus.BAD_REQUEST, report)
            else:
                self.send_json(HTTPStatus.OK, report)
            return
        if path == "/api/app/admin/data":
            if not self.is_secure_request():
                self.send_json(HTTPStatus.UPGRADE_REQUIRED, {"error": "HTTPS is required"})
                return
            auth = self.headers.get("Authorization", "")
            scheme, _, token = auth.partition(" ")
            data = self.store.admin_data_for_session(token, self.headers.get("X-ARTIKA-Device", "")) if scheme == "Bearer" else None
            if data is None:
                self.send_json(HTTPStatus.FORBIDDEN, {"error": "Administrator sign-in required"})
                return
            self.send_json(HTTPStatus.OK, data)
            return
        if path == "/api/admin/data":
            if not self.require_admin():
                return
            self.send_json(HTTPStatus.OK, self.store.admin_data())
            return
        if path == "/admin-login.js":
            script_path = Path(__file__).with_name("admin-login.js")
            if not script_path.is_file():
                self.send_json(HTTPStatus.NOT_FOUND, {"error": "Admin login script is missing"})
                return
            data = script_path.read_bytes()
            self.send_response(HTTPStatus.OK)
            self.send_header("Content-Type", "text/javascript; charset=utf-8")
            self.send_header("Content-Length", str(len(data)))
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            self.wfile.write(data)
            return
        if path == "/admin.js":
            if not self.require_admin():
                return
            script_path = Path(__file__).with_name("admin.js")
            if not script_path.is_file():
                self.send_json(HTTPStatus.NOT_FOUND, {"error": "Admin interface script is missing"})
                return
            data = script_path.read_bytes()
            self.send_response(HTTPStatus.OK)
            self.send_header("Content-Type", "text/javascript; charset=utf-8")
            self.send_header("Content-Length", str(len(data)))
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            self.wfile.write(data)
            return
        if path == self.config.download_path:
            self.download_appimage()
            return
        if path in {"/", "/admin"}:
            self.admin_page()
            return
        self.send_json(HTTPStatus.NOT_FOUND, {"error": "Not found"})

    def do_POST(self) -> None:
        path = urlparse(self.path).path
        try:
            payload = self.read_json()
        except (ValueError, json.JSONDecodeError) as exc:
            self.send_json(HTTPStatus.BAD_REQUEST, {"error": str(exc)})
            return
        if path == "/api/register":
            if not self.is_secure_request():
                self.send_json(HTTPStatus.UPGRADE_REQUIRED, {"error": "HTTPS is required for device registration"})
                return
            if not self.store.knows_device_token(str(payload.get("token") or "")) and self.rate_limited("register"):
                return
            device = self.store.register(payload)
            self.send_json(
                HTTPStatus.OK,
                {
                    "id": device["id"],
                    "token": device["token"],
                    "update": self.config.manifest(str(device.get("platform", ""))),
                },
            )
            return
        if path == "/api/admin/login":
            if not self.is_secure_request():
                self.send_json(HTTPStatus.UPGRADE_REQUIRED, {"error": "HTTPS is required for admin sign-in"})
                return
            username = str(payload.get("username") or "").strip()
            password = str(payload.get("password") or "")
            if self.sign_in_blocked("admin-login", username):
                return
            if username and password:
                session = self.store.verify_admin_account(username, password)
                if not session:
                    self.sign_in_failed("admin-login", username)
                    self.send_json(HTTPStatus.UNAUTHORIZED, {"error": "Invalid admin username or password"})
                    return
                self.sign_in_succeeded("admin-login", username)
                self.send_admin_session(session)
                return
            token = str(payload.get("token") or "")
            if not self.config.admin_token or self.config.disable_token_admin or not self._same_secret(
                token, self.config.admin_token
            ):
                self.sign_in_failed("admin-login", "")
                self.send_json(HTTPStatus.UNAUTHORIZED, {"error": "Invalid admin credentials"})
                return
            self.send_admin_session(None)
            return
        if path == "/api/admin/logout":
            self.store.revoke_admin_session(self.admin_session_token())
            self.send_response(HTTPStatus.OK)
            body = json_bytes({"success": True})
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Cache-Control", "no-store")
            self.send_header(
                "Set-Cookie",
                f"{ADMIN_SESSION_COOKIE}=; HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age=0",
            )
            self.send_header(
                "Set-Cookie",
                f"{LEGACY_ADMIN_COOKIE}=; HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age=0",
            )
            self.end_headers()
            self.wfile.write(body)
            return
        if path == "/api/auth/login":
            if not self.require_device():
                return
            username = str(payload.get("username") or "")
            if self.sign_in_blocked("login", username):
                return
            result = self.store.login(self.device_token(), username, str(payload.get("password") or ""))
            if result is None:
                self.sign_in_failed("login", username)
                self.send_json(HTTPStatus.UNAUTHORIZED, {"error": "Invalid credentials or device assignment"})
                return
            self.sign_in_succeeded("login", username)
            self.send_json(HTTPStatus.OK, result)
            return
        if path == "/api/client/session-key":
            if not self.is_secure_request():
                self.send_json(HTTPStatus.UPGRADE_REQUIRED, {"error": "HTTPS is required"})
                return
            auth = self.headers.get("Authorization", "")
            scheme, _, token = auth.partition(" ")
            result = self.store.register_session_key(
                token, self.headers.get("X-ARTIKA-Device", ""), str(payload.get("public_key") or "")
            ) if scheme == "Bearer" else None
            if result is None:
                self.send_json(HTTPStatus.UNAUTHORIZED, {"error": "Sign-in required"})
            else:
                self.send_json(HTTPStatus.OK if result.get("success") else HTTPStatus.BAD_REQUEST, result)
            return
        if path == "/api/app/discord-session-bundles":
            if not self.is_secure_request():
                self.send_json(HTTPStatus.UPGRADE_REQUIRED, {"error": "HTTPS is required"})
                return
            scheme, _, token = self.headers.get("Authorization", "").partition(" ")
            user_id, profile_id = payload.get("user_id"), payload.get("profile_id")
            result = self.store.discord_transfer(token, self.headers.get("X-ARTIKA-Device", ""), "save", payload.get("bundles"),
                target_user_id=user_id, profile_id=profile_id) if scheme == "Bearer" else None
            status = HTTPStatus.FORBIDDEN if result is None else HTTPStatus.OK if result.get("success") else HTTPStatus.BAD_REQUEST
            self.send_json(status, result or {"error": "Administrator sign-in required"})
            return
        if path == "/api/app/accounts":
            if not self.is_secure_request():
                self.send_json(HTTPStatus.UPGRADE_REQUIRED, {"error": "HTTPS is required"})
                return
            scheme, _, token = self.headers.get("Authorization", "").partition(" ")
            result = self.store.account_action(token, self.headers.get("X-ARTIKA-Device", ""), payload) if scheme == "Bearer" else None
            if result is None:
                self.send_json(HTTPStatus.FORBIDDEN, {"error": "Super admin sign-in required"})
            else:
                self.send_json(HTTPStatus.OK if result.get("success") else HTTPStatus.BAD_REQUEST, result)
            return
        if path == "/api/app/reserve-bundles":
            if not self.is_secure_request():
                self.send_json(HTTPStatus.UPGRADE_REQUIRED, {"error": "HTTPS is required"})
                return
            scheme, _, token = self.headers.get("Authorization", "").partition(" ")
            result = self.store.reserve_transfer(
                token, self.headers.get("X-ARTIKA-Device", ""), "save", payload.get("profile_id"), payload.get("bundles")
            ) if scheme == "Bearer" else None
            if result is None:
                self.send_json(HTTPStatus.FORBIDDEN, {"error": "Administrator sign-in required"})
            else:
                self.send_json(HTTPStatus.OK if result.get("success") else HTTPStatus.BAD_REQUEST, result)
            return
        if path == "/api/app/session-bundles":
            if not self.is_secure_request():
                self.send_json(HTTPStatus.UPGRADE_REQUIRED, {"error": "HTTPS is required"})
                return
            auth = self.headers.get("Authorization", "")
            scheme, _, token = auth.partition(" ")
            try:
                user_id = int(payload.get("user_id"))
                profile_id = int(payload.get("profile_id"))
            except (TypeError, ValueError):
                self.send_json(HTTPStatus.BAD_REQUEST, {"error": "Invalid user or profile id"})
                return
            result = self.store.save_session_bundles(
                token, self.headers.get("X-ARTIKA-Device", ""), user_id, profile_id, payload.get("bundles")
            ) if scheme == "Bearer" else None
            if result is None:
                self.send_json(HTTPStatus.FORBIDDEN, {"error": "Administrator sign-in required"})
            else:
                self.send_json(HTTPStatus.OK if result.get("success") else HTTPStatus.BAD_REQUEST, result)
            return
        if path == "/api/auth/logout":
            if not self.is_secure_request():
                self.send_json(HTTPStatus.UPGRADE_REQUIRED, {"error": "HTTPS is required"})
                return
            auth = self.headers.get("Authorization", "")
            scheme, _, token = auth.partition(" ")
            if scheme == "Bearer":
                self.store.revoke_session(token)
            self.send_json(HTTPStatus.OK, {"success": True})
            return
        if path == "/api/app/migrate-local":
            if not self.is_secure_request():
                self.send_json(HTTPStatus.UPGRADE_REQUIRED, {"error": "HTTPS is required"})
                return
            auth = self.headers.get("Authorization", "")
            scheme, _, token = auth.partition(" ")
            if scheme != "Bearer":
                self.send_json(HTTPStatus.UNAUTHORIZED, {"error": "Sign-in required"})
                return
            result = self.store.migrate_local_profiles(
                token,
                self.headers.get("X-ARTIKA-Device", ""),
                payload.get("profiles"),
            )
            if result is None:
                self.send_json(HTTPStatus.UNAUTHORIZED, {"error": "Invalid session or device"})
            elif not result.get("success"):
                self.send_json(HTTPStatus.BAD_REQUEST, result)
            else:
                self.send_json(HTTPStatus.OK, result)
            return
        if path == "/api/app/notices":
            if not self.is_secure_request():
                self.send_json(HTTPStatus.UPGRADE_REQUIRED, {"error": "HTTPS is required"})
                return
            auth = self.headers.get("Authorization", "")
            scheme, _, token = auth.partition(" ")
            result = self.store.record_notices_for_session(token, self.headers.get("X-ARTIKA-Device", ""), payload.get("notices")) if scheme == "Bearer" else None
            if result is None:
                self.send_json(HTTPStatus.FORBIDDEN, {"error": "Sign-in required"})
            else:
                self.send_json(HTTPStatus.OK if result.get("success") else HTTPStatus.BAD_REQUEST, result)
            return
        if path == "/api/app/follows":
            if not self.is_secure_request():
                self.send_json(HTTPStatus.UPGRADE_REQUIRED, {"error": "HTTPS is required"})
                return
            auth = self.headers.get("Authorization", "")
            scheme, _, token = auth.partition(" ")
            result = self.store.record_follows_for_session(token, self.headers.get("X-ARTIKA-Device", ""), payload.get("follows")) if scheme == "Bearer" else None
            if result is None:
                self.send_json(HTTPStatus.FORBIDDEN, {"error": "Sign-in required"})
            else:
                self.send_json(HTTPStatus.OK if result.get("success") else HTTPStatus.BAD_REQUEST, result)
            return
        if path == "/api/app/user-action":
            if not self.is_secure_request():
                self.send_json(HTTPStatus.UPGRADE_REQUIRED, {"error": "HTTPS is required"})
                return
            auth = self.headers.get("Authorization", "")
            scheme, _, token = auth.partition(" ")
            if scheme != "Bearer":
                self.send_json(HTTPStatus.UNAUTHORIZED, {"error": "Sign-in required"})
                return
            result = self.store.app_user_mutate(
                token,
                self.headers.get("X-ARTIKA-Device", ""),
                str(payload.get("action", "")),
                payload,
            )
            if result is None:
                self.send_json(HTTPStatus.FORBIDDEN, {"error": "Sign-in required"})
            else:
                self.send_json(HTTPStatus.OK if result.get("success") else HTTPStatus.BAD_REQUEST, result)
            return
        if path == "/api/app/admin/action":
            if not self.is_secure_request():
                self.send_json(HTTPStatus.UPGRADE_REQUIRED, {"error": "HTTPS is required"})
                return
            auth = self.headers.get("Authorization", "")
            scheme, _, token = auth.partition(" ")
            if scheme != "Bearer":
                self.send_json(HTTPStatus.UNAUTHORIZED, {"error": "Sign-in required"})
                return
            result = self.store.app_admin_mutate(
                token,
                self.headers.get("X-ARTIKA-Device", ""),
                str(payload.get("action", "")),
                payload,
            )
            if result is None:
                self.send_json(HTTPStatus.FORBIDDEN, {"error": "Administrator sign-in required"})
            else:
                self.send_json(HTTPStatus.OK if result.get("success") else HTTPStatus.BAD_REQUEST, result)
            return
        if path == "/api/admin/action":
            if not self.require_admin():
                return
            try:
                action = str(payload.get("action", ""))
                if action not in {"access-role", "bind-device", "unbind-device", "device-enable", "device-disable", "device-section", "profile", "delete-profile", "discord-account", "delete-discord-account"}:
                    self.send_json(HTTPStatus.FORBIDDEN, {"error": "Only access roles, devices, profile renaming or deletion, and Discord account management are available here"})
                    return
                if action in {"profile", "delete-profile"} and (type(payload.get("id")) is not int or payload["id"] <= 0):
                    self.send_json(HTTPStatus.BAD_REQUEST, {"error": "An existing profile ID is required"})
                    return
                result = self.store.admin_mutate(action, payload, self.admin_identity())
            except (KeyError, TypeError, ValueError, sqlite3.IntegrityError) as exc:
                self.send_json(HTTPStatus.BAD_REQUEST, {"error": str(exc)})
                return
            status = HTTPStatus.BAD_REQUEST if not result.get("success") else HTTPStatus.OK
            self.send_json(status, result)
            return
        self.send_json(HTTPStatus.NOT_FOUND, {"error": "Not found"})

    def download_appimage(self) -> None:
        if not self.require_device():
            return
        path = self.config.appimage_path
        if not path or not path.is_file():
            self.send_json(HTTPStatus.NOT_FOUND, {"error": "AppImage is not configured"})
            return
        self.send_response(HTTPStatus.OK)
        self.send_header("Content-Type", "application/octet-stream")
        self.send_header("Content-Disposition", 'attachment; filename="artika-browser.AppImage"')
        self.send_header("Content-Length", str(path.stat().st_size))
        self.end_headers()
        with path.open("rb") as handle:
            for chunk in iter(lambda: handle.read(1024 * 1024), b""):
                self.wfile.write(chunk)

    def admin_page(self) -> None:
        if not self.is_secure_request():
            self.send_html(HTTPStatus.UPGRADE_REQUIRED, "<p>HTTPS or a local SSH tunnel is required to use the ARTIKA admin panel.</p>")
            return
        if not self.is_admin():
            self.send_html(HTTPStatus.OK, """<!doctype html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width"><title>ARTIKA Admin Login</title><style>body{font-family:system-ui,sans-serif;margin:32px;color:#151515}main{max-width:420px;margin:0 auto}label{display:block;margin:12px 0}input{display:block;width:100%;padding:8px;margin-top:4px}button{padding:8px 16px}#error{color:#b00020}</style><body><main><h1>ARTIKA Admin</h1><form id="login"><label>Username <input id="username" name="username" required autocomplete="username"></label><label>Password <input id="password" type="password" name="password" required autocomplete="current-password"></label><button>Sign in</button><p id="error" role="alert"></p></form></main><script src="/admin-login.js" defer></script></body></html>""")
            return
        manifest = self.config.manifest()
        device_sections = "".join(
            f"""<section id="{key}" class="device-section" aria-labelledby="heading-{key}">
    <h3 id="heading-{key}">{label} <span id="count-{key}" class="device-count">0</span></h3>
    <p>{description}</p>
    <div class="table-scroll" role="region" aria-label="{label} devices" tabindex="0">
      <table>
        <thead><tr><th scope="col">ID</th><th scope="col">Name</th><th scope="col">Hostname</th><th scope="col">Platform</th><th scope="col">Version</th><th scope="col">Status</th><th scope="col">Last seen</th><th scope="col">Action</th><th scope="col">Assigned user</th><th scope="col">Section</th></tr></thead>
        <tbody id="devices-{key}"><tr><td colspan="10">Loading devices...</td></tr></tbody>
      </table>
    </div>
  </section>"""
            for key, label, description in (
                ("office", "Office", "Office computers. Existing and newly registered computers start here."),
                ("external", "External", "Computers used outside the office. Choose External in a computer's Section menu to move it here."),
                ("android", "Android", "Android phones and tablets appear here automatically when they register."),
            )
        )
        body = f"""<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>ARTIKA Admin</title>
  <style>
    body {{ font-family: system-ui, sans-serif; margin: 32px; color: #662b48; background: #fff7fb; }}
    main {{ max-width: 1400px; margin: 0 auto; }}
    table {{ border-collapse: collapse; width: 100%; }}
    th, td {{ border-bottom: 1px solid #ddd; padding: 10px; text-align: left; }}
    th {{ background: #fff0f7; white-space: nowrap; }}
    code {{ background: #f4f4f4; padding: 2px 5px; border-radius: 4px; }}
    button, select, input {{ font: inherit; padding: 7px 10px; border: 1px solid #ecc3d7; border-radius: 8px; background: white; color: inherit; }}
    button {{ cursor: pointer; }}
    button:disabled, select:disabled {{ opacity: .6; cursor: wait; }}
    :focus-visible {{ outline: 3px solid #ba3577; outline-offset: 3px; }}
    .device-nav {{ display: flex; flex-wrap: wrap; gap: 12px; margin: 16px 0; }}
    .device-nav a {{ color: #9d235d; background: white; border: 1px solid #ecc3d7; border-radius: 12px; padding: 10px 18px; }}
    .device-section {{ background: white; border: 1px solid #f0d2e1; border-radius: 18px; padding: 20px; margin: 18px 0; scroll-margin-top: 20px; box-shadow: 0 8px 24px #ba357709; }}
    .device-section h3 {{ margin: 0; font-size: 22px; }}
    .device-count {{ display: inline-block; font-size: 14px; border-radius: 20px; background: #fff0f7; padding: 4px 10px; vertical-align: middle; }}
    .table-scroll {{ overflow-x: auto; }}
    #device-message {{ min-height: 1.5em; }}
    .device-binding {{ display: flex; flex-wrap: wrap; align-items: end; gap: 12px; }}
    .device-binding label {{ display: grid; gap: 6px; min-width: 0; max-width: 100%; }}
    .device-binding select {{ max-width: 100%; }}
    .profile-actions {{ display: flex; flex-wrap: wrap; gap: 8px; }}
    .danger-button {{ color: #b00020; border-color: #b00020; }}
    #profile-message {{ min-height: 1.5em; }}
    dialog {{ color: inherit; border: 1px solid #ecc3d7; border-radius: 18px; max-width: 420px; width: calc(100% - 64px); padding: 24px; }}
    dialog::backdrop {{ background: #33152580; }}
    dialog label {{ display: grid; gap: 8px; }}
    dialog input {{ width: 100%; box-sizing: border-box; }}
    dialog .profile-actions {{ justify-content: end; margin-top: 20px; }}
    @media (max-width: 600px) {{ body {{ margin: 16px; }} .device-section {{ padding: 14px; }} }}
    .status-active {{ color: #0a7d2c; font-weight: 600; }}
    .status-pending, .status-disabled {{ color: #b00020; font-weight: 600; }}
  </style>
</head>
<body>
<main>
  <h1>ARTIKA Admin</h1>
  <p>Current version: <code>{html.escape(str(manifest.get("version")))}</code></p>
  <p>AppImage available: <code>{html.escape(str(manifest.get("available")))}</code></p>
  <button id="signout" type="button">Sign out</button>
  <h2>Devices</h2>
  <nav class="device-nav" aria-label="Device sections"><a href="#office">Office</a><a href="#external">External</a><a href="#android">Android</a></nav>
  <p>Sections organize devices; approval, user assignment, and workspace access stay the same. Sections are assigned by the admin, not detected from the network.</p>
  <p id="device-message" role="status"></p>
  {device_sections}
  <h2>Users</h2>
  <div class="table-scroll" role="region" aria-label="Users" tabindex="0"><table><thead><tr><th scope="col">Username</th><th scope="col">Employee Name</th><th scope="col">Access</th><th scope="col">Profiles</th></tr></thead><tbody id="users"></tbody></table></div>
  <section id="profile-management" class="device-section" aria-labelledby="heading-profiles">
    <h2 id="heading-profiles">User profiles</h2>
    <p>Rename or delete existing profiles. Changes apply to every assigned user. Create profiles and manage assignments in the ARTIKA app.</p>
    <label for="profile-user-select">Show profiles for</label>
    <select id="profile-user-select"><option value="">All users</option></select>
    <p id="profile-message" role="status"></p>
    <div class="table-scroll" role="region" aria-label="User profiles" tabindex="0">
      <table><thead><tr><th scope="col">Profile name</th><th scope="col">Assigned users</th><th scope="col">Actions</th></tr></thead><tbody id="profiles"><tr><td colspan="3">Loading profiles...</td></tr></tbody></table>
    </div>
  </section>
  <dialog id="profile-dialog" aria-labelledby="profile-dialog-title">
    <form id="profile-form">
      <h2 id="profile-dialog-title">Rename profile</h2>
      <label for="profile-name">Profile name<input id="profile-name" name="name" required maxlength="200" autocomplete="off"></label>
      <p>Renaming keeps the existing assignments and saved sessions.</p>
      <p id="profile-error" role="alert"></p>
      <div class="profile-actions"><button id="profile-cancel" type="button">Cancel</button><button id="profile-save" type="submit">Save name</button></div>
    </form>
  </dialog>
  <section id="discord-management" class="device-section" aria-labelledby="heading-discord">
    <h2 id="heading-discord">Discord accounts</h2>
    <p>Assign multiple named Discord accounts to a user. Each account has a separate login on each device; the existing default Discord session is preserved.</p>
    <label for="discord-user-select">User</label><select id="discord-user-select"><option value="">Choose a user</option></select>
    <button id="discord-add" type="button" disabled>Add Discord account</button>
    <p id="discord-message" role="status"></p>
    <div class="table-scroll" role="region" aria-label="Discord accounts" tabindex="0"><table><thead><tr><th scope="col">Account name</th><th scope="col">Actions</th></tr></thead><tbody id="discord-accounts"></tbody></table></div>
  </section>
  <dialog id="discord-dialog" aria-labelledby="discord-dialog-title">
    <form id="discord-form">
      <h2 id="discord-dialog-title">Add Discord account</h2>
      <label for="discord-name">Discord account name<input id="discord-name" required maxlength="200" autocomplete="off" placeholder="e.g. Sales, Support"></label>
      <p>Open this account in the updated ARTIKA app and sign in to Discord on the device.</p>
      <p id="discord-error" role="alert"></p>
      <div class="profile-actions"><button id="discord-cancel" type="button">Cancel</button><button id="discord-save" type="submit">Save account</button></div>
    </form>
  </dialog>
  <h2>Device assignments</h2>
  <p>Add as many users to a device as needed. Each user can also use multiple approved devices across Office, External, and Android. Removing a binding signs out only that user on that device.</p>
  <div class="device-binding"><label>Device (all sections)<select id="device-select"></select></label><label>User<select id="device-user-select"></select></label><button id="bind-device">Add user to device</button><button id="unbind-device">Remove selected user</button></div>
</main>
<script src="/admin.js" defer></script>
</body>
</html>"""
        self.send_html(HTTPStatus.OK, body)


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--host", default=None)
    parser.add_argument("--port", type=int, default=None)
    args = parser.parse_args()

    config = Config()
    if args.host:
        config.host = args.host
    if args.port:
        config.port = args.port

    Handler.config = config
    Handler.store = Store(config.db_path, require_device_approval=config.require_device_approval)
    Handler.store.sheet.start()
    if Handler.store.sheet.error:
        print(f"WARNING: {Handler.store.sheet.error}")

    if config.admin_password and len(config.admin_password) < 12:
        print("WARNING: ARTIKA_ADMIN_PASSWORD is shorter than 12 characters; use a long unique password.")
    if Handler.store.admin_account_count() == 0 and config.admin_username and config.admin_password:
        Handler.store.create_admin_account(config.admin_username, config.admin_password, "super_admin")
        print(f"Created bootstrap admin account: {config.admin_username}")

    if Handler.store.app_user_count() == 0 and config.first_user and config.first_password:
        result = Handler.store.create_app_user(config.first_user, config.first_password, "super_admin")
        if result.get("success"):
            print(f"Created bootstrap app user: {config.first_user}")
        else:
            print(f"Bootstrap app user skipped: {result.get('message')}")

    httpd = ThreadingHTTPServer((config.host, config.port), Handler)
    print(f"ARTIKA admin listening on http://{config.host}:{config.port}")
    httpd.serve_forever()


if __name__ == "__main__":
    main()

