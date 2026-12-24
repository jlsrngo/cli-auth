#!/usr/bin/env python3
"""Contoh chatbot CLI (Python, stdlib saja) untuk menguji Local-CLI Bridge.

Bridge yang diuji adalah server lokal dari repo cli-auth (core/auth/src/bridge):
  GET  {base_url}/models
  POST {base_url}/chat/completions   (stream=true -> SSE)
  GET  {health_url}

Contoh pemakaian:
  python examples/chatbot.py
  python examples/chatbot.py --model kiro/claude-haiku-4.5
  python examples/chatbot.py --stream --system "Jawab singkat dalam Bahasa Indonesia."
  python examples/chatbot.py --list-models
  python examples/chatbot.py --health
  python examples/chatbot.py --once "Berapa 17 * 23?"

Perintah saat chat interaktif:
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
import json
import os
import sys
import urllib.error
import urllib.request
from pathlib import Path
from typing import Any, Iterable

DEFAULT_BASE_URL = "http://127.0.0.1:20188/v1"
DEFAULT_MODEL = "gpt-5.4"
DEFAULT_TIMEOUT = 120.0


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
        if isinstance(err, str):
            return err
        msg = data.get("message")
        if msg:
            return str(msg)
    return json.dumps(data)[:400]


def request_json(
    method: str,
    url: str,
    payload: dict[str, Any] | None = None,
    timeout: float = DEFAULT_TIMEOUT,
) -> dict[str, Any]:
    data = None
    headers = {"Accept": "application/json"}
    if payload is not None:
        data = json.dumps(payload).encode("utf-8")
        headers["Content-Type"] = "application/json"
    req = urllib.request.Request(url, data=data, headers=headers, method=method)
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


def handle_command(
    line: str,
    base_url: str,
    model: str,
    stream: bool,
    timeout: float,
    messages: list[dict[str, str]],
    system_prompt: str,
) -> tuple[bool, str, bool, list[dict[str, str]]]:
    parts = line.split(maxsplit=1)
    cmd = parts[0].lower()
    arg = parts[1].strip() if len(parts) > 1 else ""

    if cmd in ("/exit", "/quit"):
        return False, model, stream, messages
    if cmd == "/help":
        print(__doc__)
    elif cmd == "/models":
        print_models(base_url, timeout)
    elif cmd == "/model":
        if arg:
            model = arg
            print(f"model aktif: {model}")
        else:
            print(f"model aktif: {model}")
    elif cmd == "/health":
        print_health(base_url)
    elif cmd == "/stream":
        if arg in ("on", "off"):
            stream = arg == "on"
        elif arg:
            print("pakai: /stream on|off")
            return True, model, stream, messages
        else:
            stream = not stream
        print(f"streaming: {'on' if stream else 'off'}")
    elif cmd == "/clear":
        messages = [{"role": "system", "content": system_prompt}] if system_prompt else []
        print("riwayat percakapan dihapus.")
    else:
        print(f"perintah tidak dikenal: {cmd} (ketik /help)")
    return True, model, stream, messages


def run_interactive(
    base_url: str,
    model: str,
    stream: bool,
    timeout: float,
    system_prompt: str,
) -> int:
    messages: list[dict[str, str]] = []
    if system_prompt:
        messages.append({"role": "system", "content": system_prompt})
    print(f"chatbot cli-auth - bridge={base_url} model={model} stream={'on' if stream else 'off'}")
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
            keep, model, stream, messages = handle_command(
                line, base_url, model, stream, timeout, messages, system_prompt
            )
            if not keep:
                return 0
            continue
        messages.append({"role": "user", "content": line})
        try:
            content, _ = send_message(base_url, model, messages, stream, timeout)
        except BridgeError as exc:
            messages.pop()
            print(f"error: {exc}")
            continue
        if not content.strip():
            messages.pop()
            print("error: jawaban kosong dari bridge")
            continue
        messages.append({"role": "assistant", "content": content})


def run_once(
    base_url: str,
    model: str,
    stream: bool,
    timeout: float,
    system_prompt: str,
    prompt: str,
) -> int:
    messages: list[dict[str, str]] = []
    if system_prompt:
        messages.append({"role": "system", "content": system_prompt})
    messages.append({"role": "user", "content": prompt})
    try:
        content, _ = send_message(base_url, model, messages, stream, timeout)
    except BridgeError as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1
    if not content.strip():
        print("error: jawaban kosong dari bridge", file=sys.stderr)
        return 1
    return 0


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="Contoh chatbot Python untuk menguji Local-CLI Bridge (OpenAI-compatible).",
    )
    parser.add_argument(
        "--base-url",
        default=None,
        help=(
            "URL bridge, mis. http://127.0.0.1:20188/v1. Default: env CLI_AUTH_BRIDGE_URL / "
            "ARUNIKA_BRIDGE_URL, lalu ~/.arunika/bridge-info.json, lalu http://127.0.0.1:20188/v1"
        ),
    )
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

    try:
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

    if args.once is not None:
        return run_once(base_url, model, args.stream, args.timeout, args.system, args.once)
    return run_interactive(base_url, model, args.stream, args.timeout, args.system)


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except BridgeError as exc:
        print(f"error: {exc}", file=sys.stderr)
        raise SystemExit(1)
