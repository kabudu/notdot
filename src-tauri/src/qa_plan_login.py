"""Session-only OpenAI OAuth for Mac QA. Standard output is a private pipe to the host."""

import base64, hashlib, hmac, json, os, re, secrets, time, uuid
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
from urllib.parse import urlencode, parse_qs, urlsplit
import httpx, jwt

import sys

D = Path(sys.argv[1])
AUTH = "https://auth.openai.com"
API = "https://api.openai.com/v1"
SCOPE = "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct"
client = httpx.Client(trust_env=False, follow_redirects=False, timeout=45)


def require(ok):
    if not ok:
        raise ValueError("validation")


def check(value):
    return bool(re.fullmatch("[a-zA-Z0-9._:-]{1,250}", value))


def validate(tokens, reg, nonce, keys):
    claims = jwt.decode(
        tokens["id_token"],
        keys.get_signing_key_from_jwt(tokens["id_token"]).key,
        algorithms=["RS256"],
        issuer=AUTH,
        audience=reg,
        options={"require": ["sub", "iat", "exp", "nonce", "iss", "aud"]},
    )
    require(hmac.compare_digest(claims["nonce"], nonce))
    require(claims.get("azp", reg) == reg)
    require(
        set(["resource.invoke", "chatgpt.tokens.use.direct"])
        <= set(tokens.get("scope", "").split())
    )
    require(tokens["token_type"].lower() == "bearer" and tokens["access_token"])
    return hashlib.sha256(claims["sub"].encode()).hexdigest()


def exchange(q, a):
    reg = q.get("client_id", [a["reg"]])[0]
    require(
        check(reg)
        and reg != "dynamic_agent_client"
        and a["reg"] in ("dynamic_agent_client", reg)
    )
    r = client.post(
        AUTH + "/api/accounts/oauth/token",
        data=dict(
            grant_type="authorization_code",
            client_id=reg,
            code=q["code"][0],
            code_verifier=a["verifier"],
            redirect_uri=a["uri"],
            resource=API,
        ),
    )
    require(r.status_code == 200)
    tokens = r.json()
    sub = validate(
        tokens, reg, a["nonce"], jwt.PyJWKClient(AUTH + "/.well-known/jwks.json")
    )
    saved = D / "registration.json"
    if saved.exists():
        require(json.loads(saved.read_text()) == [reg, sub])
    else:
        with saved.open("x") as f:
            json.dump([reg, sub], f)
    return tokens["access_token"]


class Handler(BaseHTTPRequestHandler):
    def setup(self):
        super().setup()
        self.connection.settimeout(4)

    def log_message(self, *args):
        pass

    def page(self, body, status=200, location=None):
        self.send_response(status)
        self.send_header("Cache-Control", "no-store")
        self.send_header(
            "Content-Security-Policy",
            "default-src 'none'; frame-ancestors 'none'; style-src 'unsafe-inline'",
        )
        self.send_header("Referrer-Policy", "no-referrer")
        self.send_header("Content-Type", "text/html; charset=utf-8")
        if location:
            self.send_header("Location", location)
        self.end_headers()
        self.wfile.write(
            (
                '<meta name="viewport" content="width=device-width"><title>notdot · ChatGPT test</title><main style="max-width:32em;margin:10vh auto;font:18px/1.6 system-ui;padding:24px"><h2>notdot · ChatGPT test</h2>'
                + body
                + "</main>"
            ).encode()
        )

    def do_GET(self):
        if self.headers.get("Host") != self.server.addr:
            return self.page("Invalid host.", 400)
        url = urlsplit(self.path)
        if url.path == "/":
            return self.page(
                '<p>Use your ChatGPT plan for answers in notdot. Whisper hears you on this Mac. ChatGPT receives your words and any relevant memories. ElevenLabs reads the answer aloud. Signing in lasts for this session.</p><p><a href="/start" style="background:#111;color:white;border-radius:24px;padding:12px 22px;text-decoration:none">Continue with ChatGPT</a></p>'
            )
        if url.path == "/start":
            if self.headers.get("Sec-Fetch-Site") not in ("same-origin", "none"):
                return self.page("Open the test page first.", 403)
            reg = D / "registration.json"
            a = dict(
                state=secrets.token_urlsafe(32),
                nonce=secrets.token_urlsafe(32),
                verifier=secrets.token_urlsafe(64),
                uri="http://" + self.server.addr + "/auth/callback",
                reg=json.loads(reg.read_text())[0]
                if reg.exists()
                else "dynamic_agent_client",
                at=time.monotonic(),
            )
            self.server.pending = a
            params = dict(
                client_id=a["reg"],
                ext_agent_host_id=self.server.hostid,
                response_type="code",
                redirect_uri=a["uri"],
                scope=SCOPE,
                resource=API,
                state=a["state"],
                nonce=a["nonce"],
                code_challenge_method="S256",
                code_challenge=base64.urlsafe_b64encode(
                    hashlib.sha256(a["verifier"].encode()).digest()
                )
                .decode()
                .rstrip("="),
            )
            if not reg.exists():
                params["agent_name_hint"] = "notdot"
            return self.page(
                "", 302, AUTH + "/api/accounts/authorize?" + urlencode(params)
            )
        if url.path != "/auth/callback":
            return self.page("", 404)
        q = parse_qs(url.query)
        a = self.server.pending
        if (
            not a
            or time.monotonic() - a["at"] > 600
            or any(len(v) != 1 for v in q.values())
            or not hmac.compare_digest(
                q.get("state", [""])[0].encode(), a["state"].encode()
            )
        ):
            return self.page(
                'Invalid or expired attempt. <a href="/">Start again</a>', 400
            )
        self.server.pending = None
        if "error" in q or "code" not in q:
            self.server.done = True
            return self.page("Access was not granted. No test requests sent.")
        try:
            self.server.token = exchange(q, a)
        except Exception:
            self.server.done = True
            return self.page(
                "Could not verify ChatGPT plan access. Return to notdot and try again.",
                400,
            )
        self.server.done = True
        self.page(
            "ChatGPT plan permission verified. Return to notdot. This tab can be closed."
        )


def main():
    os.umask(0o077)
    host = D / "host"
    if not host.exists():
        with host.open("x") as f:
            f.write(uuid.uuid4().urn)
    with HTTPServer(("127.0.0.1", 0), Handler) as server:
        server.hostid = host.read_text()
        server.addr = "127.0.0.1:" + str(server.server_port)
        server.timeout = 5
        server.pending = server.token = None
        server.done = False
        print("http://" + server.addr + "/", flush=True)
        end = time.monotonic() + 600
        while not server.done and time.monotonic() < end:
            server.handle_request()
    if server.token:
        print(server.token, flush=True)


if __name__ == "__main__":
    main()
