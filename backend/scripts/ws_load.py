#!/usr/bin/env python3
"""Minimal stdlib WebSocket load generator for OarChat.

Opens concurrent WebSocket connections, sends `message.send` frames and
measures the time until the matching `message.ack`.

The script creates temporary users/channels through the REST API so the
per-user / per-channel rate limits are respected. Clean up afterwards with:

    DELETE FROM users WHERE email LIKE 'loadtest-%@test.local';

Usage:
    python3 backend/scripts/ws_load.py --connections 100 --messages 5
"""

from __future__ import annotations

import argparse
import atexit
import base64
import hashlib
import json
import math
import os
import re
import socket
import ssl
import struct
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid
from pathlib import Path

WS_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"


def http_json(url: str, method: str = "GET", body=None, token: str | None = None):
    data = None if body is None else json.dumps(body).encode()
    headers = {"content-type": "application/json"}
    if token:
        headers["authorization"] = f"Bearer {token}"
    request = urllib.request.Request(url, data=data, headers=headers, method=method)
    with urllib.request.urlopen(request, timeout=30) as response:
        payload = response.read()
        return json.loads(payload) if payload else None


def login(base: str, email: str, password: str):
    return http_json(
        f"{base}/v1/auth/login",
        "POST",
        {"email": email, "password": password},
    )


def database_url() -> str | None:
    value = os.environ.get("DATABASE_URL")
    if value:
        return value
    env_file = Path(__file__).resolve().parent.parent / ".env"
    if env_file.exists():
        for line in env_file.read_text().splitlines():
            if line.startswith("DATABASE_URL="):
                return line.split("=", 1)[1].strip().strip('"')
    return None


def read_server_ack_metrics(base: str) -> str | None:
    try:
        text = urllib.request.urlopen(f"{base}/metrics", timeout=5).read().decode()
    except Exception:  # noqa: BLE001 - metrics are best-effort
        return None
    buckets: list[tuple[str, int]] = []
    count = 0
    slow = 0
    for line in text.splitlines():
        if line.startswith("oarchat_ack_latency_seconds_bucket{"):
            match = re.search(r'le="([^"]+)"\} (\d+)', line)
            if match:
                buckets.append((match.group(1), int(match.group(2))))
        elif line.startswith("oarchat_ack_latency_seconds_count "):
            count = int(line.rsplit(" ", 1)[1])
        elif line.startswith("oarchat_slow_ack_total "):
            slow = int(line.rsplit(" ", 1)[1])
    if count == 0:
        return "server_ack_p50=n/a server_ack_p95=n/a server_ack_p99=n/a count=0"

    def percentile(p: int) -> str:
        target = math.ceil(count * p / 100.0)
        for le, value in buckets:
            if value >= target:
                return le
        return "+Inf"

    return (
        f"server_ack_p50≈{percentile(50)}s server_ack_p95≈{percentile(95)}s "
        f"server_ack_p99≈{percentile(99)}s count={count} slow_ack_total={slow}"
    )


def cleanup_loadtest_data(
    run_id: int,
    channels: list[str],
    user_ids: list[str],
    base: str,
    admin_token: str | None,
    keep_data: bool,
    delete_channels: bool,
    url: str | None,
) -> None:
    if keep_data:
        print("cleanup skipped (--keep-data)", flush=True)
        return
    if admin_token and delete_channels:
        for channel_id in channels:
            try:
                http_json(f"{base}/v1/channels/{channel_id}", "DELETE", token=admin_token)
            except Exception:  # noqa: BLE001 - cleanup is best-effort
                pass
    if not url:
        print(
            "cleanup: DATABASE_URL not found; remove loadtest users manually",
            flush=True,
        )
        return
    # Only delete audit rows for resources created by this run. When the caller
    # passes --channel-id the channel already existed, so its historical audit
    # trail must not be touched.
    audit_targets = list(user_ids)
    if delete_channels:
        audit_targets.extend(channels)
    audit_list = ",".join(f"'{target_id}'" for target_id in audit_targets)
    audit_sql = (
        f"DELETE FROM audit_logs WHERE target_id IN ({audit_list});"
        if audit_list
        else ""
    )
    delete_channel_sql = (
        f"DELETE FROM channels WHERE name LIKE '验证-压测-{run_id}-%';"
        if delete_channels
        else ""
    )
    sql = (
        f"{delete_channel_sql}"
        f"{audit_sql}"
        f"DELETE FROM channel_events "
        f"WHERE event_type = 'message.created' "
        f"AND payload->>'message_id' IN ("
        f"SELECT id::text FROM messages "
        f"WHERE sender_id IN (SELECT id FROM users WHERE email LIKE 'verification-load-{run_id}-%')"
        f");"
        f"DELETE FROM messages WHERE sender_id IN "
        f"(SELECT id FROM users WHERE email LIKE 'verification-load-{run_id}-%');"
        f"DELETE FROM workspaces WHERE created_by IN "
        f"(SELECT id FROM users WHERE email LIKE 'verification-load-{run_id}-%');"
        f"DELETE FROM users WHERE email LIKE 'verification-load-{run_id}-%';"
    )
    result = subprocess.run(
        ["psql", url, "-v", "ON_ERROR_STOP=1", "-c", sql],
        capture_output=True,
        text=True,
        check=False,
    )
    if result.returncode == 0:
        print(f"cleanup: removed users/channels/workspaces for run_id={run_id}", flush=True)
    else:
        print(
            f"cleanup failed: {result.stderr.strip()}",
            flush=True,
        )


class WebSocket:
    def __init__(self, url: str, timeout: float = 20.0, token: str | None = None):
        parsed = urllib.parse.urlparse(url)
        if parsed.scheme not in ("ws", "wss"):
            raise ValueError("websocket URL must start with ws:// or wss://")
        host = parsed.hostname or "127.0.0.1"
        port = parsed.port or (443 if parsed.scheme == "wss" else 80)
        path = parsed.path or "/"
        if parsed.query:
            path += "?" + parsed.query
        raw = socket.create_connection((host, port), timeout=timeout)
        if parsed.scheme == "wss":
            context = ssl.create_default_context()
            raw = context.wrap_socket(raw, server_hostname=host)
        self.sock = raw
        self.sock.settimeout(timeout)
        self._rx_buf = b""
        key = base64.b64encode(os.urandom(16)).decode()
        auth_header = f"Authorization: Bearer {token}\r\n" if token else ""
        request = (
            f"GET {path} HTTP/1.1\r\n"
            f"Host: {host}:{port}\r\n"
            f"{auth_header}"
            "Upgrade: websocket\r\n"
            "Connection: Upgrade\r\n"
            f"Sec-WebSocket-Key: {key}\r\n"
            "Sec-WebSocket-Version: 13\r\n\r\n"
        )
        self.sock.sendall(request.encode())
        response = self._read_until(b"\r\n\r\n")
        lines = response.decode("latin1").split("\r\n")
        if "101" not in lines[0]:
            raise RuntimeError(f"websocket handshake failed: {response[:120]!r}")
        expected = base64.b64encode(
            hashlib.sha1((key + WS_GUID).encode()).digest()
        ).decode()
        accept_value = None
        for header_line in lines[1:]:
            if ":" in header_line:
                header_name, header_val = header_line.split(":", 1)
                if header_name.strip().lower() == "sec-websocket-accept":
                    accept_value = header_val.strip()
                    break
        if accept_value is not None and accept_value != expected:
            raise RuntimeError(
                f"invalid Sec-WebSocket-Accept: {accept_value!r} != {expected!r}"
            )

    def _read_until(self, marker: bytes) -> bytes:
        buffer = self._rx_buf
        while marker not in buffer:
            chunk = self.sock.recv(4096)
            if not chunk:
                raise ConnectionError("socket closed during handshake")
            buffer += chunk
        end = buffer.index(marker) + len(marker)
        self._rx_buf = buffer[end:]
        return buffer[:end]

    def send_text(self, text: str) -> None:
        payload = text.encode()
        length = len(payload)
        header = bytearray([0x81])
        if length < 126:
            header.append(0x80 | length)
        elif length <= 0xFFFF:
            header.append(0x80 | 126)
            header += struct.pack("!H", length)
        else:
            header.append(0x80 | 127)
            header += struct.pack("!Q", length)
        mask = os.urandom(4)
        header += mask
        masked = bytes(byte ^ mask[index % 4] for index, byte in enumerate(payload))
        self.sock.sendall(bytes(header) + masked)

    def send_pong(self, payload: bytes) -> None:
        length = len(payload)
        header = bytearray([0x8A])
        if length < 126:
            header.append(0x80 | length)
        else:
            header.append(0x80 | 126)
            header += struct.pack("!H", length)
        mask = os.urandom(4)
        header += mask
        masked = bytes(byte ^ mask[index % 4] for index, byte in enumerate(payload))
        self.sock.sendall(bytes(header) + masked)

    def read_frame(self) -> tuple[int, bytes]:
        first = self._recv_exact(2)
        opcode = first[0] & 0x0F
        masked = bool(first[1] & 0x80)
        length = first[1] & 0x7F
        if length == 126:
            length = struct.unpack("!H", self._recv_exact(2))[0]
        elif length == 127:
            length = struct.unpack("!Q", self._recv_exact(8))[0]
        mask = self._recv_exact(4) if masked else None
        payload = self._recv_exact(length)
        if mask:
            payload = bytes(
                byte ^ mask[index % 4] for index, byte in enumerate(payload)
            )
        return opcode, payload

    def _recv_exact(self, count: int) -> bytes:
        if count <= 0:
            return b""
        if self._rx_buf:
            buffer = self._rx_buf[:count]
            self._rx_buf = self._rx_buf[count:]
        else:
            buffer = b""
        while len(buffer) < count:
            chunk = self.sock.recv(count - len(buffer))
            if not chunk:
                raise ConnectionError("socket closed")
            buffer += chunk
        return buffer

    def close(self) -> None:
        try:
            self.sock.close()
        except OSError:
            pass


def percentile(values: list[float], p: float) -> float:
    if not values:
        return 0.0
    ordered = sorted(values)
    index = max(0, math.ceil(p / 100.0 * len(ordered)) - 1)
    return ordered[index]


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--base-url", default="http://127.0.0.1:8091")
    parser.add_argument("--email", default="demo@oarchat.com")
    parser.add_argument("--password", default="oarchat-demo")
    parser.add_argument("--connections", type=int, default=100)
    parser.add_argument("--messages", type=int, default=5)
    parser.add_argument("--token", help="reuse one token (small runs only)")
    parser.add_argument("--channel-id", help="reuse an existing channel")
    parser.add_argument("--timeout", type=float, default=20.0)
    parser.add_argument(
        "--keep-data",
        action="store_true",
        help="keep temporary users/channels (default: automatic cleanup)",
    )
    parser.add_argument(
        "--interval",
        type=float,
        default=0.0,
        help="seconds to sleep between each message per connection",
    )
    parser.add_argument(
        "--stagger",
        type=float,
        default=0.0,
        help="seconds between starting connections (skips the start barrier)",
    )
    args = parser.parse_args()

    base = args.base_url.rstrip("/")
    run_id = int(time.time())
    admin = login(base, args.email, args.password)
    workspace_id = admin["workspaces"][0]["id"]
    admin_token = admin["token"]

    total_messages = args.connections * args.messages
    user_ids: list[str] = []
    if args.token:
        user_tokens = [args.token]
        channels = [args.channel_id] if args.channel_id else [
            channel["id"]
            for channel in http_json(
                f"{base}/v1/workspaces/{workspace_id}/channels",
                token=admin_token,
            )
        ][:1]
    else:
        # 30 messages/user/min and 100 messages/channel/min.
        max_connections_per_user = max(1, 30 // max(args.messages, 1))
        channel_count = (
            1
            if args.channel_id
            else max(1, math.ceil(total_messages / 80))
        )
        connections_per_channel = math.ceil(args.connections / channel_count)
        users_per_channel = max(
            1, math.ceil(connections_per_channel / max_connections_per_user)
        )
        user_count = channel_count * users_per_channel
        messages_per_channel = max(
            1, math.ceil(total_messages / channel_count)
        )

        channels = []
        if args.channel_id:
            channels = [args.channel_id]
        else:
            for index in range(channel_count):
                channel = http_json(
                    f"{base}/v1/workspaces/{workspace_id}/channels",
                    "POST",
                    {
                        "name": f"验证-压测-{run_id}-{index}",
                        "topic": "ws load",
                        "kind": "private",
                    },
                    admin_token,
                )
                channels.append(channel["id"])

        user_tokens = []
        user_channels = []
        for index in range(user_count):
            email = f"verification-load-{run_id}-{index}@test.local"
            session = http_json(
                f"{base}/v1/auth/register",
                "POST",
                {
                    "email": email,
                    "password": "loadtest-pass",
                    "display_name": f"Load {index:03d}",
                },
            )
            user_tokens.append(session["token"])
            user_ids.append(session["user"]["id"])
            user_channels.append(channels[index // users_per_channel])
        for user_id, channel_id in zip(user_ids, user_channels):
            http_json(
                f"{base}/v1/workspaces/{workspace_id}/members/{user_id}",
                "POST",
                token=admin_token,
            )
            http_json(
                f"{base}/v1/channels/{channel_id}/members/{user_id}",
                "POST",
                token=admin_token,
            )
        print(
            f"prepared users={len(user_tokens)} channels={len(channels)} "
            f"messages_per_channel≈{messages_per_channel} run_id={run_id}",
            flush=True,
        )

    if not args.token:
        atexit.register(
            cleanup_loadtest_data,
            run_id,
            channels,
            user_ids,
            base,
            admin_token,
            args.keep_data,
            args.channel_id is None,
            database_url(),
        )
    ws_base = base.replace("http://", "ws://").replace("https://", "wss://")
    latencies: list[float] = []
    errors: list[str] = []
    lock = threading.Lock()
    barrier = threading.Barrier(args.connections, timeout=args.timeout)
    ready = threading.Event()

    def worker(index: int) -> None:
        if args.token:
            user_index = 0
            channel_index = 0
        else:
            channel_index = index % len(channels)
            slot = (index // len(channels)) % users_per_channel
            user_index = channel_index * users_per_channel + slot
        token = user_tokens[user_index]
        channel_id = channels[channel_index]
        url = f"{ws_base}/v1/ws"
        sent_at: dict[str, float] = {}
        try:
            ws = WebSocket(url, timeout=args.timeout, token=token)
        except Exception as error:  # noqa: BLE001 - report and continue
            with lock:
                errors.append(f"connect[{index}]: {error}")
            if args.stagger <= 0:
                try:
                    barrier.wait()
                except threading.BrokenBarrierError:
                    pass
            return
        try:
            if args.stagger <= 0:
                barrier.wait()
            for message_index in range(args.messages):
                if args.interval and message_index:
                    time.sleep(args.interval)
                client_id = str(uuid.uuid4())
                frame = {
                    "type": "message.send",
                    "client_msg_id": client_id,
                    "channel_id": channel_id,
                    "body": {"text": f"load {index}-{message_index}"},
                }
                sent_at[client_id] = time.perf_counter()
                ws.send_text(json.dumps(frame))
            acked = 0
            deadline = time.monotonic() + args.timeout
            while acked < args.messages and time.monotonic() < deadline:
                opcode, payload = ws.read_frame()
                if opcode == 0x8:
                    break
                if opcode == 0x9:
                    ws.send_pong(payload)
                    continue
                if opcode != 0x1:
                    continue
                try:
                    event = json.loads(payload)
                except json.JSONDecodeError:
                    continue
                event_type = event.get("type")
                if event_type == "message.ack":
                    client_id = event.get("client_msg_id")
                    started = sent_at.pop(client_id, None)
                    if started is not None:
                        with lock:
                            latencies.append((time.perf_counter() - started) * 1000)
                        acked += 1
                elif event_type == "error":
                    with lock:
                        errors.append(
                            f"server[{index}]: {event.get('code')} {event.get('message')}"
                        )
        except Exception as error:  # noqa: BLE001 - report and continue
            with lock:
                errors.append(f"socket[{index}]: {error}")
        finally:
            ws.close()
            if index == 0:
                ready.set()

    threads = [
        threading.Thread(target=worker, args=(index,), daemon=True)
        for index in range(args.connections)
    ]
    started_at = time.perf_counter()
    for thread in threads:
        thread.start()
        if args.stagger > 0:
            time.sleep(args.stagger)
    for thread in threads:
        thread.join()
    elapsed = time.perf_counter() - started_at

    acked = len(latencies)
    print(
        f"connections={args.connections} messages={args.messages} "
        f"sent={total_messages} acked={acked} errors={len(errors)} "
        f"elapsed={elapsed:.2f}s throughput={acked / elapsed:.1f} msg/s"
    )
    if latencies:
        print(
            f"p50={percentile(latencies, 50):.1f}ms "
            f"p95={percentile(latencies, 95):.1f}ms "
            f"p99={percentile(latencies, 99):.1f}ms "
            f"mean={sum(latencies) / len(latencies):.1f}ms "
            f"min={min(latencies):.1f}ms max={max(latencies):.1f}ms"
        )
    for error in errors[:10]:
        print("error:", error)
    server_metrics = read_server_ack_metrics(base)
    if server_metrics:
        print(server_metrics)
    print("cleanup runs automatically on exit (users, workspaces, channels, audit rows)")
    return 0 if acked == total_messages and not errors else 1


if __name__ == "__main__":
    sys.exit(main())
