"""Loopback-only browser transport for the personal workspace."""

import argparse
import hmac
import json
import os
import secrets
import threading
import time
from http.cookies import CookieError, SimpleCookie
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

import graph_store
import identity
import readiness
import workspace_api
from life import Personal


class WorkspaceServer(ThreadingHTTPServer):
    def __init__(self, port, app, config=None, cli=None):
        super().__init__(("127.0.0.1", port), WorkspaceHandler)
        self.app = app
        self.secret = secrets.token_urlsafe(32)
        self.config = config
        self.cli = cli
        if config and not cli:
            self.secret = None
        self.flows = {}
        self.sessions = {}
        self.lock = threading.Lock()

    @property
    def origin(self):
        return f"http://127.0.0.1:{self.server_port}"


class WorkspaceHandler(BaseHTTPRequestHandler):
    def log_message(self, format, *args):
        pass

    def respond(self, status, data, content_type="application/json", cookie=None):
        if not isinstance(data, bytes):
            data = json.dumps(data).encode()
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Cache-Control", "no-store")
        self.send_header("X-Content-Type-Options", "nosniff")
        self.send_header(
            "Content-Security-Policy",
            "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; connect-src 'self'; img-src 'self' data:; base-uri 'none'; frame-ancestors 'none'; form-action 'self'",
        )
        if cookie:
            self.send_header("Set-Cookie", cookie)
        self.end_headers()
        self.wfile.write(data)

    def valid_host(self):
        return self.headers.get("Host") == f"127.0.0.1:{self.server.server_port}"

    def cookie(self, name):
        jar = SimpleCookie()
        try:
            jar.load(self.headers.get("Cookie", ""))
            return jar[name].value
        except (KeyError, ValueError, CookieError):
            return ""

    def session(self, principal, redirect=False):
        session = secrets.token_urlsafe(32)
        with self.server.lock:
            now = time.monotonic()
            self.server.sessions = {
                k: v for k, v in self.server.sessions.items() if v[1] > now
            }
            self.server.sessions[session] = (principal, now + 28800)
        cookie = f"workspace={session}; HttpOnly; SameSite=Strict; Path=/"
        if redirect:
            return self.redirect("/", cookie)
        return self.respond(200, {"ok": True}, cookie=cookie)

    def redirect(self, url, cookie):
        self.send_response(303)
        self.send_header("Location", url)
        self.send_header("Cache-Control", "no-store")
        self.send_header("Referrer-Policy", "no-referrer")
        self.send_header("Set-Cookie", cookie)
        self.end_headers()

    def callback(self):
        try:
            url = urlsplit(self.path)
            args = parse_qs(url.query)
            with self.server.lock:
                flow = self.server.flows.pop(self.cookie("orbit_login"))
            user = identity.finish(
                self.server.config,
                flow,
                url.path.split("/")[-1],
                args["state"][0],
                args["code"][0],
            )
            identity.account(self.server.config, user)
        except Exception:  # noqa: BLE001
            return self.redirect("/#failed", "orbit_login=; Max-Age=0; Path=/")
        return self.session(user, True)

    def do_GET(self):
        files = {
            "/": ("index.html", "text/html; charset=utf-8"),
            "/index.html": ("index.html", "text/html; charset=utf-8"),
            "/conversation.js": ("conversation.js", "text/javascript; charset=utf-8"),
            "/autonomy.js": ("autonomy.js", "text/javascript; charset=utf-8"),
            "/personal_insights.js": (
                "personal_insights.js",
                "text/javascript; charset=utf-8",
            ),
            "/team_insights.js": ("team_insights.js", "text/javascript; charset=utf-8"),
            "/app.js": ("app.js", "text/javascript; charset=utf-8"),
            "/style.css": ("style.css", "text/css; charset=utf-8"),
        }
        if not self.valid_host():
            return self.respond(403, {"error": "forbidden"})
        if self.path.startswith("/callback/") and self.server.config:
            return self.callback()
        if self.path == "/providers":
            config = self.server.config or {}
            return self.respond(
                200,
                {
                    "providers": [
                        p
                        for p in ("entra", "google")
                        if config.get(p, {}).get("client_id")
                    ],
                    "authenticated": self.server.sessions.get(
                        self.cookie("workspace"), (None, 0)
                    )[1]
                    > time.monotonic(),
                },
            )
        if self.path not in files:
            return self.respond(404, {"error": "not_found"})
        name, mime = files[self.path]
        try:
            data = (Path(__file__).parent / "workspace" / name).read_bytes()
        except OSError:
            return self.respond(404, {"error": "not_found"})
        self.respond(200, data, mime)

    def do_POST(self):
        device_request = self.path == "/native"
        if not self.valid_host() or (
            self.headers.get("Origin") is not None
            if device_request
            else self.headers.get("Origin") != self.server.origin
        ):
            return self.respond(403, {"error": "forbidden"})
        if self.path not in {"/session", "/api", "/logout", "/login", "/native"}:
            return self.respond(404, {"error": "not_found"})
        if self.headers.get_content_type() != "application/json":
            return self.respond(400, {"error": "invalid_request"})
        try:
            length = int(self.headers.get("Content-Length", ""))
            if length < 0 or length > 1024 * 1024:
                raise ValueError
            body = json.loads(self.rfile.read(length))
            if not isinstance(body, dict):
                raise TypeError
        except (ValueError, TypeError, UnicodeDecodeError):
            return self.respond(400, {"error": "invalid_request"})
        if device_request:
            import native

            try:
                if (
                    self.headers.get("Cookie")
                    or len(self.headers.get_all("Authorization", [])) > 1
                ):
                    raise PermissionError
                payload = native.dispatch(
                    self.server, self.headers.get("Authorization"), body
                )
                return self.respond(200, payload)
            except PermissionError:
                return self.respond(403, {"error": "forbidden"})
            except FileExistsError:
                return self.respond(409, {"error": "stale"})
            except (KeyError, ValueError, TypeError):
                return self.respond(400, {"error": "invalid_request"})
            except Exception:  # noqa: BLE001 - redact server and tenant details
                return self.respond(500, {"error": "internal_error"})
        if self.path == "/login":
            try:
                url, flow = identity.begin(
                    self.server.config, body["provider"], self.server.origin
                )
            except (ValueError, KeyError, TypeError):
                return self.respond(400, {"error": "invalid_request"})
            key = secrets.token_urlsafe(32)
            with self.server.lock:
                self.server.flows = {
                    k: v
                    for k, v in self.server.flows.items()
                    if v[-1] > time.monotonic()
                }
                self.server.flows[key] = flow
            return self.respond(
                200,
                {"url": url},
                cookie=f"orbit_login={key}; HttpOnly; SameSite=Lax; Max-Age=300; Path=/",
            )
        if self.path == "/session":
            secret = body.get("secret")
            with self.server.lock:
                if (
                    not isinstance(secret, str)
                    or not self.server.secret
                    or not hmac.compare_digest(secret, self.server.secret)
                ):
                    return self.respond(403, {"error": "forbidden"})
                self.server.secret = None
            return self.session(self.server.cli)
        session = self.cookie("workspace")
        with self.server.lock:
            principal, deadline = self.server.sessions.get(session, (None, 0))
            authenticated = deadline > time.monotonic()
            if authenticated and self.path == "/logout":
                del self.server.sessions[session]
                if not self.server.config or self.server.cli:
                    self.server.secret = secrets.token_urlsafe(32)
                    print(f"{self.server.origin}/#{self.server.secret}", flush=True)
        if not authenticated:
            return self.respond(403, {"error": "forbidden"})
        if self.path == "/logout":
            return self.respond(
                200,
                {"ok": True},
                cookie="workspace=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0",
            )
        try:
            app = (
                identity.account(self.server.config, principal)
                if self.server.config
                else self.server.app
            )
            if body.get("action") == "export":
                return self.export(app, body, session)
            result = workspace_api.dispatch(app, body)
            return self.respond(200, result)
        except PermissionError:
            return self.respond(403, {"error": "forbidden"})
        except FileExistsError:
            return self.respond(409, {"error": "stale"})
        except (ValueError, KeyError):
            return self.respond(400, {"error": "invalid_request"})
        except Exception:  # noqa: BLE001 - never expose internal details to the browser
            return self.respond(500, {"error": "internal_error"})

    def export(self, app, body, session):
        import advanced

        team = body["team"]
        workspace_api._scope(app, team)
        rows = iter(advanced.ndjson(app, body.get("kind", "index"), team=team))
        # Resolve initial policy errors before sending any headers.
        first = next(rows)
        self.send_response(200)
        self.send_header("Content-Type", "application/x-ndjson; charset=utf-8")
        self.send_header("Content-Disposition", 'attachment; filename="orbit.ndjson"')
        self.send_header("Cache-Control", "no-store")
        self.send_header("X-Content-Type-Options", "nosniff")
        self.send_header("Connection", "close")
        self.end_headers()
        self.close_connection = True
        try:
            row = first
            while row is not None:
                with self.server.lock:
                    if (
                        self.server.sessions.get(session, (None, 0))[1]
                        <= time.monotonic()
                    ):
                        return
                self.wfile.write(row)
                row = next(rows, None)
        except Exception:  # noqa: BLE001 - omit the end record on any interrupted stream
            return


def main():
    parser = argparse.ArgumentParser(
        description="Run Intelligence Orbit on this computer."
    )
    parser.add_argument("config", help="Personal or organization configuration file")
    parser.add_argument(
        "--azure-cli",
        action="store_true",
        help="Bind one local sign-in to the current Azure CLI user",
    )
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument(
        "--check",
        action="store_true",
        help="Check organization configuration offline and print redacted JSON",
    )
    mode.add_argument(
        "--rebuild-graph",
        action="store_true",
        help="Rebuild the current account's graph from permitted sources, using configured AI if enabled",
    )
    parser.add_argument("--team", help="Team to reindex instead of personal data")
    args = parser.parse_args()
    if args.team is not None and not args.rebuild_graph:
        parser.error("--team requires --rebuild-graph")
    try:
        config = json.loads(Path(args.config).read_text())
    except (ValueError, OSError):
        parser.error("Cannot read configuration. Check the file and JSON syntax.")
    if args.check:
        findings = readiness.inspect_config(config)
        print(json.dumps({"findings": findings}))
        raise SystemExit(int(any(item["level"] == "error" for item in findings)))
    if args.rebuild_graph:
        if "accounts" in config:
            if not args.azure_cli:
                parser.error("Choose your signed-in account with --azure-cli")
            app = identity.account(config, identity.cli_identity(config))
        elif args.azure_cli:
            parser.error("Azure CLI sign-in requires an organization configuration")
        else:
            app = Personal(config, "Bearer " + os.environ[config["token_env"]])
        result = app.advanced(
            {"action": "neighborhood", "refresh": True}, team=args.team
        )
        print(
            json.dumps(
                {
                    **graph_store.stats(app.config, app.scope(args.team)),
                    "truncated": result["truncated"],
                }
            )
        )
        return
    port = config.get("workspace_port", 8765)
    if "accounts" in config:
        user = identity.cli_identity(config) if args.azure_cli else None
        if user:
            identity.account(config, user)
        server = WorkspaceServer(port, None, config, user)
    else:
        if args.azure_cli:
            parser.error("Azure CLI sign-in requires an organization configuration")
        app = Personal(config, "Bearer " + os.environ[config["token_env"]])
        server = WorkspaceServer(port, app)
    print(server.origin + ("/#" + server.secret if server.secret else "/"), flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        server.server_close()


if __name__ == "__main__":
    main()
