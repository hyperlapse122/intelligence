"""Verify delegated policy and RMS access for the current CLI identity, in memory."""

import argparse
import json
import re
import subprocess
import time
from http.server import BaseHTTPRequestHandler, HTTPServer
from urllib.parse import parse_qsl, urlsplit
from uuid import UUID

import msal

ORIGIN = "http://127.0.0.1:8765"
SCOPES = (
    "https://syncservice.o365syncservice.com/UnifiedPolicy.User.Read",
    "https://aadrm.com/user_impersonation",
)


def az(*args):
    return subprocess.check_output(
        ["az", *args, "-o", "tsv"], text=True, timeout=25
    ).strip()


class Handler(BaseHTTPRequestHandler):
    def log_message(self, format, *args):
        pass

    def do_GET(self):
        url = urlsplit(self.path)
        if self.headers.get("Host") != urlsplit(
            self.server.origin
        ).netloc or url.path not in (
            "/",
            "/callback/mip",
        ):
            self.send_error(404)
            return
        if url.path == "/":
            self.send_response(302)
            self.send_header("Location", self.server.flow["auth_uri"])
        else:
            params = dict(parse_qsl(url.query))
            if params.get("state") != self.server.flow["state"]:
                self.send_error(400)
                return
            self.server.result = params
            if self.server.first and "code" in params:
                self.send_response(303)
                self.send_header("Location", "/")
            else:
                self.send_response(200)
        self.send_header("Cache-Control", "no-store")
        self.send_header("Referrer-Policy", "no-referrer")
        self.send_header("Content-Type", "text/plain; charset=utf-8")
        self.end_headers()
        self.wfile.write(
            "Intelligence Orbit · 인증 응답을 받았습니다. 터미널에서 결과를 확인하세요.".encode()
        )


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("client_id", type=UUID)
    parser.add_argument("--probe", help="Path to the local SDK probe executable")
    parser.add_argument("--origin", default=ORIGIN)
    args = parser.parse_args()
    if args.origin != ORIGIN and not re.fullmatch(
        r"https://[a-z0-9.-]+\.ts\.net(:[0-9]+)?", args.origin
    ):
        parser.error("Expected a Tailscale HTTPS origin")
    tenant = UUID(az("account", "show", "--query", "tenantId"))
    oid = UUID(
        az(
            "rest",
            "--url",
            "https://graph.microsoft.com/v1.0/me?$select=id",
            "--query",
            "id",
        )
    )
    client = msal.PublicClientApplication(
        str(args.client_id),
        authority=f"https://login.microsoftonline.com/{tenant}",
        exclude_scopes=["offline_access"],
        timeout=15,
    )
    tokens = []
    with HTTPServer(("127.0.0.1", 8765), Handler) as server:
        server.timeout = 1
        server.origin = args.origin
        for scope in SCOPES:
            server.first = not tokens
            server.result = None
            server.flow = client.initiate_auth_code_flow(
                [scope], redirect_uri=args.origin + "/callback/mip"
            )
            print("Sign in at", args.origin, scope, flush=True)
            deadline = time.monotonic() + 600
            while not server.result and time.monotonic() < deadline:
                server.handle_request()
            if not server.result:
                raise SystemExit("Sign-in timed out")
            result = client.acquire_token_by_auth_code_flow(server.flow, server.result)
            if "access_token" not in result:
                raise SystemExit(
                    "Consent or sign-in failed "
                    + str(
                        re.findall(
                            r"AADSTS[0-9]+", result.get("error_description", "")
                        )[:1]
                    )
                )
            claims = result["id_token_claims"]
            if UUID(claims["oid"]) != oid or UUID(claims["tid"]) != tenant:
                raise SystemExit("Unexpected identity")
            tokens.append(result["access_token"])
            print("Delegated authorization succeeded", flush=True)
    if args.probe:
        subprocess.run(
            [args.probe],
            input=json.dumps(
                [str(args.client_id), claims["preferred_username"], *tokens]
            ),
            text=True,
            check=True,
            timeout=120,
        )


if __name__ == "__main__":
    main()
