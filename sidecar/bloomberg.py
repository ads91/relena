#!/usr/bin/env python3
"""Loopback BDP sidecar for Bloomberg Desktop API and B-PIPE."""

from __future__ import annotations

import argparse
import json
import os
import socketserver
import threading
import time
from datetime import date, datetime, time as datetime_time
from typing import Any


def json_value(value: Any) -> Any:
    if value is None or isinstance(value, (str, int, float, bool)):
        return value
    if isinstance(value, (date, datetime, datetime_time)):
        return value.isoformat()
    if isinstance(value, (list, tuple)):
        return [json_value(item) for item in value]
    return str(value)


class BloombergSessions:
    def __init__(self, blpapi: Any, args: argparse.Namespace) -> None:
        self.blpapi = blpapi
        self.args = args
        self.sessions: dict[str, Any] = {}
        self.lock = threading.RLock()

    def session(self, source: str) -> Any:
        with self.lock:
            if source in self.sessions:
                return self.sessions[source]
            options = self.blpapi.SessionOptions()
            if source == "desktop":
                options.setClientMode(options.DAPI)
                options.setServerHost(self.args.desktop_host)
                options.setServerPort(self.args.desktop_port)
            elif source == "bpipe":
                if not self.args.bpipe_host:
                    raise RuntimeError("B-PIPE host is not configured")
                options.setClientMode(options.SAPI)
                options.setServerHost(self.args.bpipe_host)
                options.setServerPort(self.args.bpipe_port)
                credentials = self.args.bpipe_tls_client_credentials
                trust_material = self.args.bpipe_tls_trust_material
                if credentials or trust_material:
                    if not credentials or not trust_material:
                        raise RuntimeError("B-PIPE TLS requires both client credentials and trust material")
                    tls = self.blpapi.TlsOptions.createFromFiles(
                        credentials,
                        self.args.bpipe_tls_client_credentials_password,
                        trust_material,
                    )
                    options.setTlsOptions(tls)
                auth = self.args.bpipe_auth_options
                if auth:
                    options.setAuthenticationOptions(auth)
            else:
                raise RuntimeError(f"unsupported Bloomberg source: {source}")

            session = self.blpapi.Session(options)
            if not session.start():
                raise RuntimeError(f"could not start Bloomberg {source} session")
            if not session.openService("//blp/refdata"):
                session.stop()
                raise RuntimeError(f"could not open //blp/refdata for {source}")
            self.sessions[source] = session
            return session

    def bdp(self, request: dict[str, Any]) -> Any:
        source = request.get("source")
        symbol = request.get("symbol")
        field = request.get("field")
        overrides = request.get("overrides", [])
        if source not in ("desktop", "bpipe"):
            raise ValueError("source must be desktop or bpipe")
        if not isinstance(symbol, str) or not symbol.strip():
            raise ValueError("symbol must be non-empty text")
        if not isinstance(field, str) or not field.strip():
            raise ValueError("field must be non-empty text")
        if not isinstance(overrides, list) or len(overrides) % 2:
            raise ValueError("overrides must be name/value pairs")

        with self.lock:
            session = self.session(source)
            service = session.getService("//blp/refdata")
            request_msg = service.createRequest("ReferenceDataRequest")
            request_msg.getElement("securities").appendValue(symbol)
            request_msg.getElement("fields").appendValue(field)
            request_overrides = request_msg.getElement("overrides")
            for index in range(0, len(overrides), 2):
                name, value = overrides[index : index + 2]
                override = request_overrides.appendElement()
                override.setElement("fieldId", str(name))
                override.setElement("value", str(value))

            session.sendRequest(request_msg)
            deadline = time.monotonic() + self.args.request_timeout
            while time.monotonic() < deadline:
                event = session.nextEvent(1000)
                if event.eventType() not in (
                    self.blpapi.Event.PARTIAL_RESPONSE,
                    self.blpapi.Event.RESPONSE,
                ):
                    continue
                for message in event:
                    if message.hasElement("responseError"):
                        error = message.getElement("responseError")
                        raise RuntimeError(error.getElementAsString("message"))
                    if not message.hasElement("securityData"):
                        continue
                    security_data = message.getElement("securityData")
                    for index in range(security_data.numValues()):
                        security = security_data.getValueAsElement(index)
                        if security.hasElement("securityError"):
                            error = security.getElement("securityError")
                            raise RuntimeError(error.getElementAsString("message"))
                        exceptions = security.getElement("fieldExceptions")
                        for item_index in range(exceptions.numValues()):
                            item = exceptions.getValueAsElement(item_index)
                            if item.getElementAsString("fieldId") == field:
                                info = item.getElement("errorInfo")
                                raise RuntimeError(info.getElementAsString("message"))
                        data = security.getElement("fieldData")
                        if not data.hasElement(field):
                            raise RuntimeError(f"Bloomberg response did not contain field {field}")
                        value = data.getElement(field)
                        if value.isNull():
                            return None
                        try:
                            return json_value(value.getValue())
                        except Exception:
                            return value.getValueAsString()
            raise TimeoutError(f"Bloomberg request timed out after {self.args.request_timeout:g}s")

    def close(self) -> None:
        for session in self.sessions.values():
            session.stop()


class RequestHandler(socketserver.StreamRequestHandler):
    def handle(self) -> None:
        try:
            line = self.rfile.readline(1_048_577)
            if not line or len(line) > 1_048_576:
                raise ValueError("request must be a JSON line no larger than 1 MiB")
            request = json.loads(line)
            if not isinstance(request, dict):
                raise ValueError("request must be a JSON object")
            result = self.server.sessions.bdp(request)
            response = {"ok": True, "value": result}
        except Exception as error:
            response = {"ok": False, "error": str(error)}
        self.wfile.write(json.dumps(response, ensure_ascii=True, allow_nan=False).encode("utf-8") + b"\n")


class SidecarServer(socketserver.ThreadingTCPServer):
    allow_reuse_address = True
    daemon_threads = True

    def __init__(self, address: tuple[str, int], sessions: BloombergSessions) -> None:
        super().__init__(address, RequestHandler)
        self.sessions = sessions


def arguments() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--listen-host", default="127.0.0.1")
    parser.add_argument("--listen-port", type=int, default=19841)
    parser.add_argument("--desktop-host", default="127.0.0.1")
    parser.add_argument("--desktop-port", type=int, default=8194)
    parser.add_argument("--bpipe-host", default=os.environ.get("RELENA_BPIPE_HOST"))
    parser.add_argument("--bpipe-port", type=int, default=int(os.environ.get("RELENA_BPIPE_PORT", "8194")))
    parser.add_argument(
        "--bpipe-auth-options",
        default=os.environ.get("RELENA_BPIPE_AUTH_OPTIONS", ""),
        help="BLPAPI authentication options; prefer RELENA_BPIPE_AUTH_OPTIONS to avoid shell history",
    )
    parser.add_argument(
        "--bpipe-tls-client-credentials",
        default=os.environ.get("RELENA_BPIPE_TLS_CLIENT_CREDENTIALS"),
    )
    parser.add_argument(
        "--bpipe-tls-client-credentials-password",
        default=os.environ.get("RELENA_BPIPE_TLS_CLIENT_CREDENTIALS_PASSWORD", ""),
    )
    parser.add_argument(
        "--bpipe-tls-trust-material",
        default=os.environ.get("RELENA_BPIPE_TLS_TRUST_MATERIAL"),
    )
    parser.add_argument("--request-timeout", type=float, default=30.0)
    return parser.parse_args()


def main() -> int:
    args = arguments()
    if args.listen_host != "127.0.0.1":
        raise SystemExit("The sidecar listener must bind to loopback.")
    if args.request_timeout <= 0:
        raise SystemExit("--request-timeout must be positive")

    try:
        import blpapi
    except ImportError as error:
        raise SystemExit(
            "Bloomberg's blpapi Python package is required. Install it using Bloomberg's "
            "supported distribution for this machine; this project does not redistribute it."
        ) from error

    sessions = BloombergSessions(blpapi, args)
    server = SidecarServer((args.listen_host, args.listen_port), sessions)
    print(f"Relena Bloomberg sidecar listening on {args.listen_host}:{args.listen_port}")
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        server.server_close()
        sessions.close()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
