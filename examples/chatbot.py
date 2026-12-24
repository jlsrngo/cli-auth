#!/usr/bin/env python3
"""Contoh chatbot CLI (Python, stdlib saja) untuk menguji Local-CLI Bridge + login.

Bridge diuji lewat HTTP OpenAI-compatible (core/auth/src/bridge, default :20188):
  GET  {base_url}/models
  POST {base_url}/chat/completions   (stream=true -> SSE)
  GET  {health_url}

Login diuji lewat Engine API seperti tombol login di UI Arunika (default :4096):
  GET    /api/providers/local-cli/status
  POST   /api/providers/local-cli/signin        (harvest kredensial CLI lokal)
  POST   /api/providers/local-cli/oauth/start   (mulai OAuth browser/device)
  POST   /api/providers/local-cli/oauth/status  (poll sampai success/error)
  POST   /api/providers/local-cli/connect       (aktifkan provider + model)
  DELETE /api/providers/local-cli/{target}      (logout)

Engine API memakai Basic auth dari env ARUNIKA_SERVER_USERNAME / ARUNIKA_SERVER_PASSWORD
atau file ~/.arunika/dev-server-password.

Contoh pemakaian:
  python examples/chatbot.py --status
  python examples/chatbot.py --login claude
  python examples/chatbot.py --login opencode --no-browser
  python examples/chatbot.py --model kiro/claude-haiku-4.5
  python examples/chatbot.py --stream --system "Jawab singkat dalam Bahasa Indonesia."
  python examples/chatbot.py --list-models
  python examples/chatbot.py --health
  python examples/chatbot.py --once "Berapa 17 * 23?"

Perintah saat chat interaktif:
  /status              tampilkan status login local-cli dari engine
  /login <target>      login seperti tombol login (harvest -> OAuth -> connect)
  /logout <target>     hapus kredensial target
  /models              tampilkan model dari GET /models
  /model [id]          lihat / ganti model aktif
  /health              cek GET /health bridge
  /stream [on|off]     toggle streaming SSE
  /clear               reset riwayat percakapan
  /help                bantuan
  /exit                keluar
"""

from __future__ import annotations

import argparse
import base64
import json
import os
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
import webbrowser
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Iterable

DEFAULT_BASE_URL = "http://127.0.0.1:20188/v1"
DEFAULT_ENGINE_URL = "http://127.0.0.1:4096"
DEFAULT_MODEL = "gpt-5.4"
DEFAULT_TIMEOUT = 120.0
LOGIN_TARGETS = ("antigravity", "claude", "codex", "kiro", "opencode")
LOGIN_POLL_INTERVAL = 1.0
LOGIN_POLL_MAX_SECONDS = 120.0


class BridgeError(RuntimeError):
    pass


def normalize_base_url(url: str) -> str:
    url = url.strip().rstrip("/")
    if not url.endswith("/v1"):
        url += "/v1"
    return url


def discover_base_url(explicit: str | None) -> str:
    if explicit:
        return normalize_base_url(explicit)
    for key in ("CLI_AUTH_BRIDGE_URL", "ARUNIKA_BRIDGE_URL"):
        value = os.environ.get(key)
        if value:
            return normalize_base_url(value)
    info = Path.home() / ".arunika" / "bridge-info.json"
    try:
        data = json.loads(info.read_text(encoding="utf-8"))
        url = data.get("url")
        if isinstance(url, str) and url.strip():
            return normalize_base_url(url)
    except (OSError, ValueError):
        pass
    return DEFAULT_BASE_URL


def health_url(base_url: str) -> str:
    root = base_url[:-3] if base_url.endswith("/v1") else base_url
    return root.rstrip("/") + "/health"


def discover_engine_url(explicit: str | None) -> str:
    if explicit:
        return explicit.strip().rstrip("/")
    for key in ("CLI_AUTH_ENGINE_URL", "ARUNIKA_ENGINE_URL"):
        value = os.environ.get(key)
        if value:
            return value.strip().rstrip("/")
    info = Path.home() / ".arunika" / "engine-info.json"
    try:
        data = json.loads(info.read_text(encoding="utf-8"))
        url = data.get("url")
        if isinstance(url, str) and url.strip():
            return url.strip().rstrip("/")
    except (OSError, ValueError):
        pass
    return DEFAULT_ENGINE_URL


def discover_engine_headers() -> dict[str, str]:
    password = os.environ.get("ARUNIKA_SERVER_PASSWORD") or os.environ.get("Arunika_SERVER_PASSWORD") or ""
    user = os.environ.get("ARUNIKA_SERVER_USERNAME") or os.environ.get("Arunika_SERVER_USERNAME") or "arunika"
    if not password:
        pw_file = Path.home() / ".arunika" / "dev-server-password"
        try:
            raw = pw_file.read_text(encoding="utf-8").strip()
        except OSError:
            raw = ""
        if ":" in raw:
            file_user, _, file_pass = raw.partition(":")
            if file_pass:
                user, password = file_user, file_pass
    if not password:
        return {}
    token = base64.b64encode(f"{user}:{password}".encode("utf-8")).decode("ascii")
    return {"Authorization": f"Basic {token}"}


def _error_message(body: bytes) -> str:
    text = body.decode("utf-8", errors="replace")
    try:
        data = json.loads(text)
    except ValueError:
        return text.strip()[:400] or "(body kosong)"
    if isinstance(data, dict):
        err = data.get("error")
        if isinstance(err, dict) and err.get("message"):
            return str(err["message"])
        if isinstance(err, str) and err:
            return err
        msg = data.get("message")
        if msg:
            return str(msg)
        inner = data.get("data")
        if isinstance(inner, dict) and inner.get("message"):
            return str(inner["message"])
    return json.dumps(data)[:400]


def request_json(
    method: str,
    url: str,
    payload: dict[str, Any] | None = None,
    timeout: float = DEFAULT_TIMEOUT,
    headers: dict[str, str] | None = None,
) -> dict[str, Any]:
    data = None
    req_headers = {"Accept": "application/json"}
    if headers:
        req_headers.update(headers)
    if payload is not None:
        data = json.dumps(payload).encode("utf-8")
        req_headers["Content-Type"] = "application/json"
    req = urllib.request.Request(url, data=data, headers=req_headers, method=method)
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            raw = resp.read()
    except urllib.error.HTTPError as exc:
        raise BridgeError(f"HTTP {exc.code} dari {url}: {_error_message(exc.read())}") from exc
    except urllib.error.URLError as exc:
        raise BridgeError(f"Tidak bisa menghubungi {url}: {exc.reason}") from exc
    except TimeoutError as exc:
        raise BridgeError(f"Timeout menunggu {url}") from exc
    if not raw:
        return {}
    try:
        return json.loads(raw.decode("utf-8"))
    except ValueError as exc:
        raise BridgeError(f"Respons bukan JSON dari {url}: {raw[:200]!r}") from exc


def fetch_health(base_url: str, timeout: float = 10.0) -> dict[str, Any]:
    return request_json("GET", health_url(base_url), timeout=timeout)


def fetch_models(base_url: str, timeout: float = DEFAULT_TIMEOUT) -> list[tuple[str, str]]:
    data = request_json("GET", base_url + "/models", timeout=timeout)
    models: list[tuple[str, str]] = []
    for item in data.get("data") or []:
        if isinstance(item, dict) and item.get("id"):
            models.append((str(item["id"]), str(item.get("owned_by") or "")))
    return models


def fetch_cli_status(engine_url: str, headers: dict[str, str], timeout: float = DEFAULT_TIMEOUT) -> dict[str, Any]:
    return request_json(
        "GET",
        engine_url + "/api/providers/local-cli/status",
        timeout=timeout,
        headers=headers,
    )


def print_cli_status(engine_url: str, headers: dict[str, str], timeout: float = DEFAULT_TIMEOUT) -> None:
    data = fetch_cli_status(engine_url, headers, timeout)
    sources = data.get("sources") or {}
    print(f"engine: {engine_url}")
    print(f"bridge: {data.get('bridgeUrl') or '-'} (running={data.get('bridgeRunning')})")
    print(f"activeCli: {data.get('activeCli') or '-'}")
    for name in ("antigravity", "claude", "codex", "kiro", "opencode", "groq"):
        info = sources.get(name) or {}
        connected = "yes" if info.get("connected") else "no"
        expired = "yes" if info.get("expired") else "no"
        email = info.get("accountEmail") or info.get("accountInfo") or ""
        models = info.get("models") or []
        line = f"  {name:<12} connected={connected:<3} expired={expired:<3}"
        if email:
            line += f" account={email}"
        if models:
            line += f" models={len(models)}"
        print(line)


def connect_cli_target(
    engine_url: str,
    headers: dict[str, str],
    target: str,
    model: str,
    timeout: float,
) -> str:
    payload = {"target": target, "model": model}
    data = request_json(
        "POST",
        engine_url + "/api/providers/local-cli/connect",
        payload,
        timeout=timeout,
        headers=headers,
    )
    inner = data.get("data") if isinstance(data.get("data"), dict) else data
    print(str(inner.get("message") or f"Activated {target}"))
    return str(inner.get("model") or "")


def login_cli_target(
    engine_url: str,
    headers: dict[str, str],
    target: str,
    open_browser: bool = True,
    timeout: float = DEFAULT_TIMEOUT,
) -> str:
    target = target.strip().lower()
    if target not in LOGIN_TARGETS:
        raise BridgeError(f"target tidak dikenal: {target} (pilihan: {', '.join(LOGIN_TARGETS)})")

    try:
        status = fetch_cli_status(engine_url, headers, timeout)
    except BridgeError as exc:
        raise BridgeError(f"gagal membaca status engine: {exc}") from exc
    sources = status.get("sources") or {}
    connected = bool((sources.get(target) or {}).get("connected"))

    if not connected:
        try:
            request_json(
                "POST",
                engine_url + "/api/providers/local-cli/signin",
                {"source": target},
                timeout=timeout,
                headers=headers,
            )
            connected = True
            print(f"kredensial lokal {target} ditemukan (harvest), lanjut connect...")
        except BridgeError:
            connected = False

    if not connected:
        try:
            start = request_json(
                "POST",
                engine_url + "/api/providers/local-cli/oauth/start",
                {"target": target, "openBrowser": False},
                timeout=timeout,
                headers=headers,
            )
        except BridgeError as exc:
            raise BridgeError(f"gagal memulai OAuth {target}: {exc}") from exc
        inner = start.get("data") if isinstance(start.get("data"), dict) else start
        request_id = str(inner.get("requestId") or "")
        auth_url = str(inner.get("authUrl") or "")
        if not request_id:
            raise BridgeError(f"engine tidak mengembalikan requestId: {json.dumps(start)[:300]}")
        if auth_url:
            print(f"buka URL ini untuk login {target}:")
            print(f"  {auth_url}")
            if open_browser:
                try:
                    webbrowser.open(auth_url)
                except Exception:
                    pass
        print(f"menunggu konfirmasi login {target} (poll tiap 1 detik, maks 120 detik)...")
        deadline = time.monotonic() + LOGIN_POLL_MAX_SECONDS
        last_msg = ""
        while True:
            if time.monotonic() > deadline:
                raise BridgeError(f"OAuth {target} timeout setelah {LOGIN_POLL_MAX_SECONDS:g} detik")
            time.sleep(LOGIN_POLL_INTERVAL)
            try:
                poll = request_json(
                    "POST",
                    engine_url + "/api/providers/local-cli/oauth/status",
                    {"requestId": request_id},
                    timeout=timeout,
                    headers=headers,
                )
            except BridgeError as exc:
                raise BridgeError(f"gagal poll status OAuth: {exc}") from exc
            inner = poll.get("data") if isinstance(poll.get("data"), dict) else poll
            state = str(inner.get("status") or "pending")
            msg = str(inner.get("message") or "")
            if msg and msg != last_msg:
                print(f"  status: {state} - {msg}")
                last_msg = msg
            if state == "success":
                break
            if state == "error":
                raise BridgeError(f"OAuth {target} gagal: {msg or 'unknown error'}")

    return connect_cli_target(engine_url, headers, target, "", timeout)


def logout_cli_target(engine_url: str, headers: dict[str, str], target: str, timeout: float = DEFAULT_TIMEOUT) -> bool:
    target = target.strip().lower()
    if target not in LOGIN_TARGETS:
        raise BridgeError(f"target tidak dikenal: {target} (pilihan: {', '.join(LOGIN_TARGETS)})")
    url = f"{engine_url}/api/providers/local-cli/{urllib.parse.quote(target)}"
    data = request_json("DELETE", url, timeout=timeout, headers=headers)
    return bool(data.get("ok"))


def iter_stream_text(resp: Any) -> Iterable[str]:
    for raw_line in resp:
        line = raw_line.decode("utf-8", errors="replace").strip()
        if not line or line.startswith(":"):
            continue
        if not line.startswith("data:"):
            continue
        data = line[5:].strip()
        if data == "[DONE]":
            break
        try:
            chunk = json.loads(data)
        except ValueError:
            continue
        for choice in chunk.get("choices") or []:
            delta = choice.get("delta") or {}
            text = delta.get("content")
            if text:
                yield str(text)


def format_tool_calls(calls: list[Any]) -> str:
    lines = []
    for call in calls:
        if not isinstance(call, dict):
            continue
        fn = call.get("function") or {}
        name = fn.get("name") or "?"
        args = fn.get("arguments") or ""
        lines.append(f"  [tool_call] {name}({args})")
    return "\n".join(lines)


def chat_completion(
    base_url: str,
    model: str,
    messages: list[dict[str, str]],
    timeout: float = DEFAULT_TIMEOUT,
) -> tuple[str, list[Any]]:
    payload = {"model": model, "messages": messages, "stream": False}
    data = request_json("POST", base_url + "/chat/completions", payload, timeout=timeout)
    choices = data.get("choices") or []
    if not choices:
        raise BridgeError(f"Respons tanpa choices: {json.dumps(data)[:300]}")
    message = choices[0].get("message") or {}
    content = str(message.get("content") or "")
    calls = message.get("tool_calls") or []
    return content, list(calls)


def chat_stream(
    base_url: str,
    model: str,
    messages: list[dict[str, str]],
    timeout: float = DEFAULT_TIMEOUT,
) -> tuple[str, list[Any]]:
    payload = {"model": model, "messages": messages, "stream": True}
    req = urllib.request.Request(
        base_url + "/chat/completions",
        data=json.dumps(payload).encode("utf-8"),
        headers={"Content-Type": "application/json", "Accept": "text/event-stream"},
        method="POST",
    )
    parts: list[str] = []
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            print("asisten: ", end="", flush=True)
            for piece in iter_stream_text(resp):
                parts.append(piece)
                print(piece, end="", flush=True)
    except urllib.error.HTTPError as exc:
        raise BridgeError(f"HTTP {exc.code} dari {base_url}/chat/completions: {_error_message(exc.read())}") from exc
    except urllib.error.URLError as exc:
        raise BridgeError(f"Tidak bisa menghubungi {base_url}/chat/completions: {exc.reason}") from exc
    except TimeoutError as exc:
        raise BridgeError("Timeout menunggu stream jawaban") from exc
    print()
    return "".join(parts), []


def send_message(
    base_url: str,
    model: str,
    messages: list[dict[str, str]],
    stream: bool,
    timeout: float,
) -> tuple[str, list[Any]]:
    if stream:
        return chat_stream(base_url, model, messages, timeout)
    content, calls = chat_completion(base_url, model, messages, timeout)
    print(f"asisten: {content}")
    if calls:
        print(format_tool_calls(calls))
    return content, calls


def print_models(base_url: str, timeout: float) -> None:
    models = fetch_models(base_url, timeout)
    if not models:
        print("(tidak ada model - belum ada kredensial CLI yang ter-harvest?)")
        return
    for model_id, owner in models:
        suffix = f"  [{owner}]" if owner else ""
        print(f"  {model_id}{suffix}")


def print_health(base_url: str) -> None:
    print(json.dumps(fetch_health(base_url), indent=2, ensure_ascii=False))


@dataclass
class ChatState:
    base_url: str
    engine_url: str
    engine_headers: dict[str, str]
    model: str
    stream: bool
    timeout: float
    system_prompt: str
    open_browser: bool
    messages: list[dict[str, str]] = field(default_factory=list)

    def reset_messages(self) -> None:
        self.messages = []
        if self.system_prompt:
            self.messages.append({"role": "system", "content": self.system_prompt})


def handle_command(line: str, state: ChatState) -> bool:
    parts = line.split(maxsplit=1)
    cmd = parts[0].lower()
    arg = parts[1].strip() if len(parts) > 1 else ""

    if cmd in ("/exit", "/quit"):
        return False
    if cmd == "/help":
        print(__doc__)
    elif cmd == "/status":
        try:
            print_cli_status(state.engine_url, state.engine_headers, state.timeout)
        except BridgeError as exc:
            print(f"error: {exc}")
    elif cmd == "/login":
        if not arg:
            print(f"pakai: /login <target> (pilihan: {', '.join(LOGIN_TARGETS)})")
        else:
            try:
                new_model = login_cli_target(
                    state.engine_url,
                    state.engine_headers,
                    arg,
                    open_browser=state.open_browser,
                    timeout=state.timeout,
                )
            except BridgeError as exc:
                print(f"error: {exc}")
            else:
                if new_model:
                    state.model = new_model
                print(f"model aktif: {state.model}")
    elif cmd == "/logout":
        if not arg:
            print(f"pakai: /logout <target> (pilihan: {', '.join(LOGIN_TARGETS)})")
        else:
            try:
                removed = logout_cli_target(state.engine_url, state.engine_headers, arg, state.timeout)
            except BridgeError as exc:
                print(f"error: {exc}")
            else:
                print(f"logout {arg}: {'ok' if removed else 'tidak ada kredensial'}")
    elif cmd == "/models":
        try:
            print_models(state.base_url, state.timeout)
        except BridgeError as exc:
            print(f"error: {exc}")
    elif cmd == "/model":
        if arg:
            state.model = arg
        print(f"model aktif: {state.model}")
    elif cmd == "/health":
        try:
            print_health(state.base_url)
        except BridgeError as exc:
            print(f"error: {exc}")
    elif cmd == "/stream":
        if arg in ("on", "off"):
            state.stream = arg == "on"
        elif arg:
            print("pakai: /stream on|off")
            return True
        else:
            state.stream = not state.stream
        print(f"streaming: {'on' if state.stream else 'off'}")
    elif cmd == "/clear":
        state.reset_messages()
        print("riwayat percakapan dihapus.")
    else:
        print(f"perintah tidak dikenal: {cmd} (ketik /help)")
    return True


def run_interactive(state: ChatState) -> int:
    state.reset_messages()
    print(f"chatbot cli-auth - bridge={state.base_url} model={state.model} stream={'on' if state.stream else 'off'}")
    print("ketik /help untuk bantuan, /exit untuk keluar.")
    while True:
        try:
            line = input("\nkamu: ").strip()
        except (EOFError, KeyboardInterrupt):
            print()
            return 0
        if not line:
            continue
        if line.startswith("/"):
            if not handle_command(line, state):
                return 0
            continue
        state.messages.append({"role": "user", "content": line})
        try:
            content, _ = send_message(state.base_url, state.model, state.messages, state.stream, state.timeout)
        except BridgeError as exc:
            state.messages.pop()
            print(f"error: {exc}")
            continue
        if not content.strip():
            state.messages.pop()
            print("error: jawaban kosong dari bridge")
            continue
        state.messages.append({"role": "assistant", "content": content})


def run_once(state: ChatState, prompt: str) -> int:
    state.reset_messages()
    state.messages.append({"role": "user", "content": prompt})
    try:
        content, _ = send_message(state.base_url, state.model, state.messages, state.stream, state.timeout)
    except BridgeError as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1
    if not content.strip():
        print("error: jawaban kosong dari bridge", file=sys.stderr)
        return 1
    return 0


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="Contoh chatbot Python untuk menguji Local-CLI Bridge + login (OpenAI-compatible).",
    )
    parser.add_argument(
        "--base-url",
        default=None,
        help=(
            "URL bridge, mis. http://127.0.0.1:20188/v1. Default: env CLI_AUTH_BRIDGE_URL / "
            "ARUNIKA_BRIDGE_URL, lalu ~/.arunika/bridge-info.json, lalu http://127.0.0.1:20188/v1"
        ),
    )
    parser.add_argument(
        "--engine-url",
        default=None,
        help=(
            "URL engine untuk login, mis. http://127.0.0.1:4096. Default: env CLI_AUTH_ENGINE_URL / "
            "ARUNIKA_ENGINE_URL, lalu ~/.arunika/engine-info.json, lalu http://127.0.0.1:4096"
        ),
    )
    parser.add_argument("--status", action="store_true", help="tampilkan status login local-cli lalu keluar")
    parser.add_argument("--login", metavar="TARGET", default=None, help=f"login ke target ({', '.join(LOGIN_TARGETS)}) lalu keluar")
    parser.add_argument("--no-browser", action="store_true", help="jangan buka browser otomatis saat login")
    parser.add_argument("--model", "-m", default=None, help="ID model, mis. kiro/claude-haiku-4.5")
    parser.add_argument("--system", "-s", default="", help="system prompt")
    parser.add_argument("--stream", dest="stream", action="store_true", default=True, help="pakai streaming SSE (default)")
    parser.add_argument("--no-stream", dest="stream", action="store_false", help="tanpa streaming")
    parser.add_argument("--timeout", type=float, default=DEFAULT_TIMEOUT, help=f"timeout detik (default {DEFAULT_TIMEOUT:g})")
    parser.add_argument("--once", default=None, metavar="PROMPT", help="kirim satu prompt lalu keluar")
    parser.add_argument("--list-models", action="store_true", help="tampilkan GET /models lalu keluar")
    parser.add_argument("--health", action="store_true", help="cek GET /health lalu keluar")
    return parser


def main(argv: list[str] | None = None) -> int:
    args = build_parser().parse_args(argv)
    base_url = discover_base_url(args.base_url)
    engine_url = discover_engine_url(args.engine_url)
    engine_headers = discover_engine_headers()

    try:
        if args.status:
            print_cli_status(engine_url, engine_headers, args.timeout)
            return 0
        if args.login:
            model = login_cli_target(
                engine_url,
                engine_headers,
                args.login,
                open_browser=not args.no_browser,
                timeout=args.timeout,
            )
            if model:
                print(f"model aktif: {model}")
            return 0
        if args.health:
            print_health(base_url)
            return 0
        if args.list_models:
            print_models(base_url, args.timeout)
            return 0
    except BridgeError as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1

    model = args.model
    if not model:
        try:
            models = fetch_models(base_url, args.timeout)
        except BridgeError as exc:
            print(f"error: {exc}", file=sys.stderr)
            return 1
        if models:
            model = models[0][0]
            print(f"(model tidak ditentukan, memakai model pertama dari /models: {model})")
        else:
            model = DEFAULT_MODEL
            print(f"(tidak ada model dari /models, memakai default: {model})")

    state = ChatState(
        base_url=base_url,
        engine_url=engine_url,
        engine_headers=engine_headers,
        model=model,
        stream=args.stream,
        timeout=args.timeout,
        system_prompt=args.system,
        open_browser=not args.no_browser,
    )
    if args.once is not None:
        return run_once(state, args.once)
    return run_interactive(state)


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except BridgeError as exc:
        print(f"error: {exc}", file=sys.stderr)
        raise SystemExit(1)
