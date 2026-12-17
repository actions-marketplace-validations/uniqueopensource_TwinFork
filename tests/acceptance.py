"""Black-box tests use synthetic local fixtures only. Run from the repo root."""

import concurrent.futures
import contextlib
import gzip
import hashlib
import ssl
import base64
import hmac
import http.server
import threading
from urllib.parse import urlsplit
import http.client
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import statistics
import subprocess
import tempfile
import time
import tomllib
import unittest
import jsonschema

ROOT = Path(__file__).resolve().parents[1]
CLI = Path(os.environ.get("TWINFORK_CLI", ROOT / "target/debug/twinfork")).resolve()
VER = "2026-07-28"
META = {
    "io.modelcontextprotocol/protocolVersion": VER,
    "io.modelcontextprotocol/clientInfo": {"name": "fixture", "version": "1"},
    "io.modelcontextprotocol/clientCapabilities": {},
}


def message(method, id=1, **params):
    return {
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": {"_meta": META, **params},
    }


def validate(kind, value):
    schema = json.loads((ROOT / "schemas" / (kind + ".schema.json")).read_text())
    jsonschema.Draft202012Validator.check_schema(schema)
    jsonschema.Draft202012Validator(schema).validate(value)


@contextlib.contextmanager
def server(args, cwd, env=None):
    p = subprocess.Popen(
        [CLI, "mcp", *args],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        cwd=cwd,
        env=env,
    )
    try:
        yield p
    finally:
        p.terminate()
        p.communicate(timeout=8)


class Project(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name) / "shop"
        shutil.copytree(ROOT / "examples/shop", self.root)
        (self.root / ".env.test").write_text("TEST_ONLY=ignored\n")
        self.call("init")
        self.call("up", "--offline")
        self.addCleanup(self.stop)

    def stop(self):
        self.call("down")

    def call(self, *args, status=0):
        p = subprocess.run(
            [CLI, "--json", *args],
            capture_output=True,
            text=True,
            cwd=self.root,
            timeout=45,
        )
        self.assertEqual(p.returncode, status, p.stderr + p.stdout[:1800])
        return json.loads(p.stdout)

    def test_schema_and_portability(self):
        validate(
            "config", tomllib.loads((self.root / ".twinfork/config.toml").read_text())
        )
        validate(
            "scenario", json.loads((self.root / "twinfork.scenario.json").read_text())
        )
        self.call("fork", "test", "--offline")
        r = self.call("diff", "base", "test")
        validate("diff", r)
        p = Path(r["bundle"])
        validate("bundle", json.loads(gzip.decompress(p.read_bytes())))
        with tempfile.TemporaryDirectory() as cwd:
            out = json.loads(
                subprocess.check_output([CLI, "replay", p, "--json"], cwd=cwd)
            )
            self.assertTrue(out["matched"])
        self.assertTrue(self.call("verify", "test")["compatibility_checks"] >= 4)
        self.call("fork", "../bad", status=2)
        self.call("discard", "base", status=2)

    def test_parallel_listeners(self):
        def create(i):
            start = time.monotonic()
            data = self.call("fork", "f" + str(i), "--ephemeral")
            client = http.client.HTTPConnection("127.0.0.1", data["port"], timeout=8)
            client.request("GET", "/health")
            assert json.load(client.getresponse())["fork"] == data["name"]
            client.close()
            return data["port"], round((time.monotonic() - start) * 1000, 1)

        with concurrent.futures.ThreadPoolExecutor(20) as pool:
            pairs = list(pool.map(create, range(20)))
        self.assertEqual(len(set(p for p, _ in pairs)), 20)
        times = [ms for _, ms in pairs]
        print(
            f"20 embedded forks with HTTP health probes. Median {statistics.median(times)} ms, slowest {max(times)} ms."
        )
        self.assertEqual(len(self.call("gc", "--ephemeral")["discarded"]), 20)

    def test_proxy_reset(self):
        base = self.call("up")

        def req(path, method="GET", data=None):
            c = http.client.HTTPConnection("127.0.0.1", base["port"], timeout=5)
            c.request(
                method,
                "/api.stripe.com/v1/customers" + path,
                None if data is None else json.dumps(data),
                {"Content-Type": "application/json", "Idempotency-Key": "id-1"},
            )
            response = c.getresponse()
            result = (response.status, json.load(response))
            c.close()
            return result

        customer = {"email": "placeholder@test.invalid", "name": "Fixture"}
        created = req("", "POST", customer)
        self.assertEqual(created, req("", "POST", customer))
        self.assertEqual(created[1]["email"], "[redacted]")
        path = "/" + created[1]["id"]
        self.assertEqual(req(path)[0], 200)
        self.assertEqual(self.call("status", "base")["pending_webhooks"], 1)
        self.call("reset", "base")
        self.assertEqual(req(path)[0], 404)

    def test_kernel_guard(self):
        self.assertTrue(self.call("doctor")["sandbox"]["available"])
        self.call("fork", "box", "--offline")
        out = self.call(
            "exec",
            "box",
            "--",
            "/bin/sh",
            "-c",
            "test ! -e .env.test && echo result > changed.txt",
        )
        self.assertTrue(out["committed"])
        self.assertFalse((self.root / "changed.txt").exists())
        self.call("exec", "box", "--", "/bin/sh", "-c", "echo x > sample.pth", status=2)
        self.assertFalse(
            self.call(
                "exec",
                "box",
                "--",
                "/usr/bin/python3",
                "-c",
                "import socket;socket.socket()",
                status=1,
            )["committed"]
        )
        if os.uname().sysname == "Linux":
            cmd = [
                "exec",
                "box",
                "--deterministic",
                "--",
                "/usr/bin/python3",
                "-c",
                "import ctypes,time;b=ctypes.create_string_buffer(8);ctypes.CDLL(None).getrandom(b,8,0);print(int(time.time()),b.raw.hex())",
            ]
            v = self.call(*cmd)["stdout"]
            self.assertTrue(v.startswith("1700000000 "))
            self.assertEqual(self.call(*cmd)["stdout"], v)

    def test_guard_and_revocation(self):
        self.call("fork", "locked", "--offline")
        start = self.call("status", "locked")["current"]
        for restricted in [
            "lib/install.pth",
            ".vscode/tasks.json",
            ".claude/settings.json",
            ".aws/config",
            ".ssh/config",
        ]:
            with self.subTest(path=restricted):
                self.call(
                    "exec",
                    "locked",
                    "--",
                    "/bin/sh",
                    "-c",
                    'mkdir -p "$(dirname "$1")" && echo test > "$1"',
                    "sh",
                    restricted,
                    status=2,
                )
                self.assertEqual(self.call("status", "locked")["current"], start)
        for folder in [".aws", ".ssh"]:
            self.call(
                "exec",
                "locked",
                "--",
                "/bin/sh",
                "-c",
                'mkdir "$HOME/$1"',
                "sh",
                folder,
                status=1,
            )
        self.assertFalse(self.call("taint", "locked")["network_out"])
        self.call("reset", "locked")
        self.assertTrue(self.call("status", "locked")["tainted"])
        self.call("fork", "inherited", "--from", "locked", "--offline")
        self.assertTrue(self.call("status", "inherited")["tainted"])
        secret = secrets.token_hex(24)
        env = {**os.environ, "TF_SECRET_CANARY": secret}
        p = subprocess.run(
            [
                CLI,
                "--json",
                "exec",
                "inherited",
                "--",
                "/bin/sh",
                "-c",
                'test ! -e .env.test && test "$TWINFORK_NETWORK_OUT" = 0 && env',
            ],
            env=env,
            cwd=self.root,
            text=True,
            capture_output=True,
            check=True,
        )
        self.assertNotIn(secret, p.stdout + p.stderr)
        self.assertIn("TWINFORK_TOKEN=[expired]", json.loads(p.stdout)["stdout"])
        registry = self.root / "registry.json"
        registry.write_text(
            json.dumps(
                {
                    "requests": {"age_days": 90, "approved": True},
                    "recent": {"age_days": 1, "approved": True},
                }
            )
        )
        self.call("guard", registry, "requests")
        result = self.call("guard", registry, "requestss", "recent", status=1)
        self.assertIn("requests", result["findings"][0]["similar"])
        self.assertEqual(len(result["findings"]), 2)

    def test_static_c_and_go(self):
        (self.root / "probe.c").write_text(r"""
#include <stdio.h>
#include <unistd.h>
#include <time.h>
#include <sys/socket.h>
#include <sys/syscall.h>
#include <sys/random.h>
#include <sys/time.h>
int main(void){
    unsigned long raw,normal;
    struct timespec wall,kernel;
    struct timeval tv;
    if(clock_gettime(CLOCK_REALTIME,&wall)||gettimeofday(&tv,NULL)||
       syscall(SYS_clock_gettime,CLOCK_REALTIME,&kernel)||
       syscall(SYS_getrandom,&raw,sizeof(raw),0)!=sizeof(raw)||
       getrandom(&normal,sizeof(normal),0)!=sizeof(normal))return 1;
    if(socket(AF_INET,SOCK_STREAM,0)>=0)return 2;
    printf("%lld %lld %lld %016lx %016lx\\n",(long long)wall.tv_sec,(long long)tv.tv_sec,(long long)kernel.tv_sec,raw,normal);
}""".replace(r"\\n", r"\n"))
        (self.root / "probe.go").write_text(r"""
package main
import ("fmt"; "time"; "crypto/rand")
func main(){
    buf:=make([]byte,16)
    if _,err:=rand.Read(buf);err!=nil{panic(err)}
    fmt.Println(time.Now().Unix(),fmt.Sprintf("%x",buf))
}""")
        subprocess.run(
            ["cc", "-static", "-O2", "probe.c", "-o", "cprobe"],
            cwd=self.root,
            check=True,
            timeout=45,
        )
        subprocess.run(
            ["go", "build", "-o", "goprobe", "probe.go"],
            env={**os.environ, "CGO_ENABLED": "0", "GOTOOLCHAIN": "local"},
            cwd=self.root,
            check=True,
            timeout=90,
        )
        self.call("fork", "statics", "--worktree", "--offline")
        for program, pattern in [
            ("./cprobe", r"^(1700000000 ){3}[0-9a-f]{16} [0-9a-f]{16}$"),
            ("./goprobe", r"^1700000000 [0-9a-f]{32}$"),
        ]:
            cmd = ["exec", "statics", "--deterministic", "--", program]
            first = self.call(*cmd)["stdout"].strip()
            self.assertRegex(first, pattern)
            self.assertEqual(first, self.call(*cmd)["stdout"].strip())
        self.call("inject", "statics", "--clock-skew", "7s")
        self.assertTrue(self.call(*cmd)["stdout"].startswith("1700000007 "))

    def test_entropy_and_seed(self):
        self.call("fork", "repeat", "--offline")
        cmd = [
            "exec",
            "repeat",
            "--deterministic",
            "--",
            "/usr/bin/python3",
            "-c",
            "print(open('/dev/urandom','rb').read(24).hex(),hash('TwinFork'))",
        ]
        value = self.call(*cmd)["stdout"]
        self.assertRegex(value, r"^[a-f0-9]{48} -?[0-9]+")
        self.assertEqual(value, self.call(*cmd)["stdout"])

    def test_stdio_and_tasks(self):
        with server([], self.root) as p:

            def rpc(v):
                p.stdin.write(json.dumps(v) + "\n")
                p.stdin.flush()
                return json.loads(p.stdout.readline())

            self.assertIn(
                VER, rpc(message("server/discover"))["result"]["supportedVersions"]
            )
            self.assertIn("serverInfo", rpc(message("initialize"))["result"])
            self.assertEqual(
                rpc(
                    message(
                        "server/discover",
                        _meta={"io.modelcontextprotocol/protocolVersion": "0000"},
                    )
                )["error"]["code"],
                -32022,
            )
            tools = rpc(message("tools/list"))["result"]["tools"]
            self.assertEqual(len(tools), 10)
            for t in tools:
                jsonschema.Draft202012Validator.check_schema(t["inputSchema"])
                jsonschema.Draft202012Validator.check_schema(t["outputSchema"])
            for name, args in [
                ("fork_stack", {"name": "test"}),
                ("run_in_twin", {"name": "test"}),
                ("behavioral_diff", {"head": "test", "base": "base"}),
                ("verify_invariants", {"name": "test"}),
                ("check_schema_compat", {"name": "test", "base": "base"}),
                ("rewind_and_replay", {"name": "test"}),
                ("inject_fault", {"name": "test", "faults": {"latency_ms": 3}}),
                ("inspect_twin_state", {"name": "test"}),
            ]:
                validate("mcp", {"name": name, "arguments": args})
                r = rpc(message("tools/call", name=name, arguments=args))["result"]
                self.assertFalse(r["isError"], r)
                spec = next(t for t in tools if t["name"] == name)
                jsonschema.Draft202012Validator(spec["outputSchema"]).validate(
                    r["structuredContent"]
                )
            for uri in [
                "twin://forks/test/state",
                "twin://diffs/test",
                "twin://bundles/test/trace",
            ]:
                self.assertIn(
                    "contents", rpc(message("resources/read", uri=uri))["result"]
                )
            self.assertTrue(
                rpc(
                    message(
                        "tools/call",
                        name="run_in_twin",
                        arguments={"name": "test", "argv": ["/bin/true"]},
                    )
                )["result"]["isError"]
            )
            meta = {
                **META,
                "io.modelcontextprotocol/clientCapabilities": {
                    "extensions": {"io.modelcontextprotocol/tasks": {}},
                    "elicitation": {"form": {}},
                },
            }

            def task():
                return rpc(
                    message(
                        "tools/call", name="verify_invariants", arguments={}, _meta=meta
                    )
                )["result"]

            t = task()
            self.assertEqual(t["status"], "input_required")
            self.assertIn(
                "inputRequests", rpc(message("tasks/get", taskId=t["taskId"]))["result"]
            )
            self.assertEqual(
                rpc(message("tasks/cancel", taskId=t["taskId"]))["result"][
                    "resultType"
                ],
                "complete",
            )
            t = task()
            r = rpc(
                message(
                    "tasks/update",
                    taskId=t["taskId"],
                    inputResponses={
                        "fork": {"action": "accept", "content": {"fork": "test"}}
                    },
                )
            )
            self.assertEqual(r["result"]["resultType"], "complete")
            for _ in range(100):
                r = rpc(message("tasks/get", taskId=t["taskId"]))["result"]
                if r["status"] != "working":
                    break
                time.sleep(0.02)
            self.assertEqual(r["status"], "completed", r)
            notice = rpc(
                message(
                    "subscriptions/listen",
                    id=90,
                    notifications={
                        "resourceSubscriptions": ["twin://forks/test/state"]
                    },
                )
            )
            self.assertEqual(
                notice["method"], "notifications/subscriptions/acknowledged"
            )
            self.call("taint", "test")
            changed = json.loads(p.stdout.readline())
            self.assertEqual(changed["method"], "notifications/resources/updated")
            self.assertEqual(
                changed["params"]["_meta"]["io.modelcontextprotocol/subscriptionId"], 90
            )

    def test_streamable_http(self):
        token = secrets.token_hex(32)
        with server(
            ["--http", "0"], self.root, {**os.environ, "TWINFORK_MCP_TOKEN": token}
        ) as p:
            url = p.stderr.readline()
            port = int(re.search(r":([0-9]+)/mcp", url).group(1))

            def post(v, **overrides):
                c = http.client.HTTPConnection("127.0.0.1", port, timeout=4)
                headers = {
                    "Content-Type": "application/json",
                    "Authorization": "Bearer " + token,
                    "Accept": "application/json, text/event-stream",
                    "MCP-Protocol-Version": VER,
                    "Mcp-Method": v["method"],
                    **overrides,
                }
                c.request("POST", "/mcp", json.dumps(v), headers)
                result = c.getresponse()
                self.addCleanup(c.close)
                self.addCleanup(result.close)
                return result

            d = message("server/discover")
            self.assertEqual(post(d, Origin="https://invalid.example").status, 403)
            self.assertEqual(post(d, Authorization="").status, 401)
            self.assertEqual(post(d, **{"Mcp-Method": "wrong"}).status, 400)
            ok = post(d)
            self.assertEqual(ok.status, 200)
            self.assertEqual(ok.getheader("MCP-Protocol-Version"), VER)
            self.assertIn("capabilities", json.load(ok)["result"])
            m = message("tools/call", name="inspect_twin_state", arguments={})
            self.assertEqual(post(m).status, 400)
            self.assertEqual(post(m, **{"Mcp-Name": "inspect_twin_state"}).status, 200)
            stream = post(
                message(
                    "subscriptions/listen", notifications={"resourcesListChanged": True}
                )
            )
            self.assertEqual(stream.getheader("Content-Type"), "text/event-stream")
            self.assertIn(b"acknowledged", stream.readline())
            stream.readline()
            self.call("fork", "new", "--offline")
            self.assertIn(b"resources/list_changed", stream.readline())

    def test_mcp_oauth_and_url(self):
        key = self.root.parent / "test-key"
        subprocess.run(
            [
                "openssl",
                "genpkey",
                "-algorithm",
                "RSA",
                "-pkeyopt",
                "rsa_keygen_bits:2048",
                "-out",
                key,
            ],
            stderr=subprocess.PIPE,
            check=True,
        )
        pem = subprocess.check_output(
            ["openssl", "pkey", "-in", key, "-pubout"], text=True
        )
        issuer = "https://issuer.example.invalid"
        client = "https://client.example.invalid/metadata.json"
        config = self.root.parent / "oauth.json"
        config.write_text(
            json.dumps(
                {
                    "issuer": issuer,
                    "public_key_pem": pem,
                    "clients": {
                        client: {
                            "client_id": client,
                            "client_name": "Test client",
                            "redirect_uris": ["http://127.0.0.1:39333/done"],
                        }
                    },
                }
            )
        )
        self.call("inject", "base", "--fail-http", "api.stripe.com:500")
        self.call("verify", "base", status=1)
        with server(
            ["--http", "0"],
            self.root,
            {
                **os.environ,
                "TWINFORK_MCP_OAUTH_CONFIG": str(config),
                "TWINFORK_MCP_REVIEW": "1",
            },
        ) as p:
            endpoint = p.stderr.readline().strip().split()[-1]
            port = urlsplit(endpoint).port

            def encode(raw):
                return base64.urlsafe_b64encode(raw).rstrip(b"=")

            def sign(**overrides):
                claims = {
                    "iss": issuer,
                    "aud": endpoint,
                    "sub": "user-one",
                    "client_id": client,
                    "iat": int(time.time()),
                    "exp": int(time.time()) + 120,
                    "scope": "twinfork",
                    **overrides,
                }
                raw = (
                    encode(
                        json.dumps(
                            {"typed": 1, "typ": "at+jwt", "alg": "RS256"}
                        ).encode()
                    )
                    + b"."
                    + encode(json.dumps(claims).encode())
                )
                signature = subprocess.check_output(
                    ["openssl", "dgst", "-sha256", "-sign", key], input=raw
                )
                return "Bearer " + (raw + b"." + encode(signature)).decode()

            def send(method, path, body=None, headers=None):
                c = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
                try:
                    c.request(method, path, body, headers or {})
                    r = c.getresponse()
                    return r.status, r.headers, r.read()
                finally:
                    c.close()

            meta = {
                **META,
                "io.modelcontextprotocol/clientCapabilities": {
                    "extensions": {"io.modelcontextprotocol/tasks": {}},
                    "elicitation": {"url": {}},
                },
            }
            token = sign()

            def rpc(method, auth=token, code=200, **params):
                headers = {
                    "Content-Type": "application/json",
                    "Accept": "application/json, text/event-stream",
                    "Authorization": auth,
                    "Mcp-Protocol-Version": VER,
                    "Mcp-Method": method,
                }
                if "name" in params:
                    headers["Mcp-Name"] = params["name"]
                status, h, body = send(
                    "POST",
                    "/mcp",
                    json.dumps(message(method, _meta=meta, **params)),
                    headers,
                )
                self.assertEqual(status, code, body)
                if status == 401:
                    self.assertIn("resource_metadata", h["WWW-Authenticate"])
                return json.loads(body) if body else None

            self.assertEqual(
                json.loads(send("GET", "/.well-known/oauth-protected-resource/mcp")[2])[
                    "resource"
                ],
                endpoint,
            )
            for claims in [
                {"iss": issuer + "/"},
                {"exp": 1},
                {"aud": "unrelated"},
                {"client_id": "https://other.invalid/cimd"},
                {"scope": "different"},
            ]:
                rpc("server/discover", sign(**claims), 401)
            self.assertIn(VER, rpc("server/discover")["result"]["supportedVersions"])
            task = rpc("tools/call", name="shrink", arguments={"name": "base"})[
                "result"
            ]
            self.assertEqual(task["status"], "input_required")
            tid = task["taskId"]
            self.assertIn("error", rpc("tasks/get", sign(sub="user-two"), taskId=tid))
            prompt = rpc("tasks/get", taskId=tid)["result"]["inputRequests"]["review"][
                "params"
            ]
            self.assertEqual(prompt["mode"], "url")
            path = urlsplit(prompt["url"]).path
            self.assertIn(b"Approve", send("GET", path)[2])
            params = {"taskId": tid, "inputResponses": {"review": {"action": "accept"}}}
            self.assertIn("error", rpc("tasks/update", **params))
            self.assertEqual(
                send("POST", path, headers={"Origin": "https://another.invalid"})[0],
                403,
            )
            self.assertEqual(
                send("POST", path, headers={"Origin": endpoint.removesuffix("/mcp")})[
                    0
                ],
                200,
            )
            self.assertEqual(
                rpc("tasks/update", **params)["result"]["resultType"], "complete"
            )
            for _ in range(50):
                current = rpc("tasks/get", taskId=tid)["result"]["status"]
                if current != "working":
                    break
                time.sleep(0.05)
            self.assertEqual(current, "completed")

    def test_signed_delivery_and_providers(self):
        delivered = []

        class Receive(http.server.BaseHTTPRequestHandler):
            def do_POST(self):
                payload = self.rfile.read(int(self.headers["Content-Length"]))
                delivered.append(
                    (self.path, self.headers["X-TwinFork-Signature"], payload)
                )
                self.send_response(503 if len(delivered) == 1 else 204)
                self.end_headers()

            def log_message(self, *args):
                pass

        receiver = http.server.HTTPServer(("127.0.0.1", 0), Receive)
        self.addCleanup(receiver.server_close)
        self.addCleanup(receiver.shutdown)
        threading.Thread(target=receiver.serve_forever, daemon=True).start()
        port = self.call("up", "--webhook-port", str(receiver.server_port))["port"]

        def call(path, data=None, verb="POST", status=200):
            c = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
            try:
                c.request(verb, "/" + path, json.dumps(data))
                r = c.getresponse()
                resp = r.read()
                self.assertEqual(r.status, status, resp)
                return json.loads(resp) if resp else None
            finally:
                c.close()

        repo = "api.github.com/repos/unique/test/issues"
        issue = call(repo, {"title": "Test"}, status=201)
        path = repo + "/" + str(issue["number"])
        call(path, {"state": "closed"}, "PATCH")
        self.assertEqual(call(repo, verb="GET")[0]["state"], "closed")
        for _ in range(50):
            if len(delivered) >= 2:
                break
            time.sleep(0.04)
        self.assertGreaterEqual(len(delivered), 2)
        self.assertEqual(delivered[0], delivered[1])
        route, sig, body = delivered[0]
        self.assertEqual(route, "/webhook")
        self.assertEqual(
            sig, "sha256=" + hmac.new(b"fixture-42", body, hashlib.sha256).hexdigest()
        )
        channel = {"channel": "dev"}
        msg = call("slack.com/api/chat.postMessage", {**channel, "text": "hi"})
        self.assertEqual(
            call("slack.com/api/conversations.history", channel)["messages"][0]["text"],
            "hi",
        )
        call("slack.com/api/chat.delete", {**channel, "ts": msg["ts"]})
        self.assertFalse(
            call("slack.com/api/conversations.history", channel)["messages"]
        )
        path = "s3.amazonaws.com/test/object"
        etag = call(path, {"v": 3}, "PUT")["ETag"]
        self.assertEqual(call(path, verb="GET")["ETag"], etag)
        call(path, verb="DELETE", status=204)
        call(path, verb="GET", status=404)
        call("auth0.local/api/v2/users/u1", {"sub": "u1"}, "PUT")
        session = call("auth0.local/oauth/token", {"sub": "u1", "client_id": "demo"})
        self.assertEqual(len(session["id_token"].split(".")), 3)
        sid = {"session": session["session"]}
        self.assertEqual(call("auth0.local/userinfo", sid)["sub"], "u1")
        call("auth0.local/oauth/revoke", sid)
        call("auth0.local/userinfo", sid, status=401)
        for host, api in [
            ("api.openai.com", "/v1/chat/completions"),
            ("api.anthropic.com", "/v1/messages"),
        ]:
            call(
                host + "/responses/" + hashlib.sha256(b"small:hi").hexdigest(),
                {"text": "hello"},
                "PUT",
            )
            reply = call(
                host + api,
                {"model": "small", "messages": [{"role": "user", "content": "hi"}]},
            )
            self.assertIn("hello", str(reply))
            self.assertEqual(call(host + api + "/" + reply["id"], verb="GET"), reply)

    def test_reserved_connect(self):
        self.call("up", "--https")
        self.call("record", "base")
        program = r"""
import http.client,json,os,ssl,socket
from urllib.parse import urlsplit
target=urlsplit(os.environ["HTTPS_PROXY"])
assert os.environ["SSL_CERT_FILE"]==os.environ["NODE_EXTRA_CA_CERTS"]
ctx=ssl.create_default_context()
def tunnel(host,sni):
    sock=socket.create_connection((target.hostname,target.port),timeout=5)
    sock.sendall(("CONNECT "+host+":443 HTTP/1.1\r\nHost: "+host+":443\r\n\r\n").encode())
    data=b""
    while b"\r\n\r\n" not in data:
        b=sock.recv(1024)
        assert b
        data+=b
    if not sni:
        assert b"403 " in data
        sock.close()
        return
    assert b"200 " in data
    return ctx.wrap_socket(sock,server_hostname=sni)
alias="stripe.twinfork.test"
tunnel("outside.example.invalid",None)
try:tunnel(alias,"slack.twinfork.test")
except ssl.SSLError:pass
else:raise AssertionError("Mismatched SNI accepted")
for i in range(2):
    with tunnel(alias,alias) as secured:
        data=b"name=DemoUser&email=alice%40example.invalid&secret=secret-value"
        secured.sendall(("POST /v1/customers?token=canary123 HTTP/1.1\r\nHost: "+alias+"\r\nX-TwinFork-Lease: "+os.environ["TWINFORK_TOKEN"]+"\r\nContent-Type: application/x-www-form-urlencoded\r\nIdempotency-Key: retry-1\r\nContent-Length: "+str(len(data))+"\r\n\r\n").encode()+data)
        response=http.client.HTTPResponse(secured)
        response.begin()
        assert response.status==200,response.status
        obj=json.loads(response.read())
        assert obj["email"]==obj["name"]==obj["secret"]=="[redacted]"
        if i:assert first==obj
        first=obj
print("TLS OK")
"""
        result = self.call(
            "client", "base", "--", shutil.which("python3"), "-c", program
        )
        self.assertIn("TLS OK", result["stdout"])
        recorded = self.call("record", "base", "--finish")
        self.assertEqual(recorded["count"], 2)
        data = gzip.decompress(Path(recorded["bundle"]).read_bytes())
        for sample in [
            b"DemoUser",
            b"alice",
            b"canary123",
            b"secret-value",
            b"retry-1",
        ]:
            self.assertNotIn(sample, data)
        self.assertTrue(self.call("replay", recorded["bundle"])["matched"])

    def test_https_record_and_replay(self):
        endpoint = self.call("up", "--https")
        self.assertTrue(endpoint["services"]["http"].startswith("https://"))
        conn = http.client.HTTPSConnection(
            "127.0.0.1",
            endpoint["port"],
            context=ssl.create_default_context(cafile=endpoint["services"]["ca"]),
            timeout=5,
        )
        try:
            conn.request("GET", "/api.stripe.com/v1/customers")
            self.assertEqual(conn.getresponse().status, 403)
        finally:
            conn.close()
        self.call("record", "base")
        client = """const assert=require('node:assert/strict');
        assert.equal(process.env.SSL_CERT_FILE,process.env.NODE_EXTRA_CA_CERTS);
        fetch(process.env.TWINFORK_URL+'/api.stripe.com/v1/customers',{method:'POST',
        headers:{'content-type':'application/json','X-TwinFork-Lease':process.env.TWINFORK_TOKEN},body:JSON.stringify({email:'fixture@example.invalid',token:'canary-value',full_name:'Test Canary'})})
        .then(async r=>{assert.equal(r.status,200);let data=await r.json();assert.equal(data.email,'[redacted]');console.log(data.id)});"""
        self.assertIn(
            "cus_",
            self.call("client", "base", "--", shutil.which("node"), "-e", client)[
                "stdout"
            ],
        )
        path = Path(self.call("record", "base", "--finish")["bundle"])
        raw = gzip.decompress(path.read_bytes())
        self.assertNotIn(b"canary-value", raw)
        self.assertNotIn(b"Test Canary", raw)
        self.assertNotIn(b"fixture@example", raw)
        self.assertTrue(self.call("replay", path)["matched"])
        self.call("taint", "base")
        self.call("client", "base", "--", "/bin/true", status=2)

    def test_git_orm_break(self):
        def git(*args):
            subprocess.check_call(
                ["git", *args], cwd=self.root, stdout=subprocess.DEVNULL
            )

        git("init", "-q", "-b", "main")
        git("config", "user.name", "TwinFork")
        git("config", "user.email", "local@example.invalid")
        models = {
            "app.prisma": 'model Account {\n amount Int @map("balance")\n @@map("accounts")\n}',
            "drizzle.ts": "const model = pgTable('accounts', {amount:integer('balance')});",
            "orm.ts": "@Entity('accounts') export class A { @Column({ name:'balance' }) amount!:number; }",
            "db.py": "class A(Base):\n    __tablename__ = 'accounts'\n    amount = Column('balance', Integer)\n",
            "queries/sqlc.sql": "-- name: Read :one\nSELECT balance FROM accounts WHERE id=$1;",
        }
        for p, body in models.items():
            (self.root / p).write_text(body)
        git("add", *models, "migrations")
        git("commit", "-qm", "old application")
        for p in models:
            (self.root / p).unlink()
        (self.root / "migrations/002.sql").write_text(
            "ALTER TABLE accounts RENAME COLUMN balance TO funds;"
        )
        git("add", "-u")
        git("add", "migrations")
        git("commit", "-qm", "new migration")
        self.call("fork", "old", "--ref", "HEAD~1", "--offline")
        self.call("fork", "new", "--ref", "HEAD", "--offline")
        report = self.call("verify", "new", "--base", "old", status=1)
        failures = {
            f["file"] for f in report["findings"] if f["code"] == "schema_break"
        }
        self.assertTrue(set(models) <= failures, report["findings"])

    def test_chaos(self):
        r = self.call(
            "verify",
            "base",
            "--clock-skew",
            "-1h",
            "--inject-latency",
            "42",
            "--drop-webhook",
        )
        self.assertEqual(r["events"][0]["at_ms"], 1700000000000 - 3600000 + 1)
        http = next(e for e in r["events"] if e["input"]["kind"] == "http")
        self.assertEqual(http["at_ms"] - r["events"][http["index"] - 1]["at_ms"], 43)
        self.assertIsNone(
            next(e for e in r["events"] if e["input"]["kind"] == "webhook")["output"]
        )
        for flag, expected in [
            (["--fail-http", "api.stripe.com:503"], "503"),
            (["--db-deadlock"], "deadlock"),
        ]:
            self.assertIn(
                expected, str(self.call("verify", "base", *flag, status=1)["findings"])
            )

    def test_native(self):
        self.addCleanup(lambda: self.call("down", "--native"))
        base = self.call("up", "--native", "--offline")["native"]

        def db(which, cmd):
            pg = which["postgres"]
            pwd = json.loads(Path(pg["connection_file"]).read_text())["password"]
            return subprocess.check_output(
                [
                    "psql",
                    "-XAtq",
                    "-h",
                    "127.0.0.1",
                    "-U",
                    "twinfork",
                    "-p",
                    str(pg["port"]),
                    "-d",
                    pg["database"],
                    "-c",
                    cmd,
                ],
                env={**os.environ, "PGPASSWORD": pwd},
                text=True,
            ).strip()

        def cache(which, *args):
            r = which["redis"]
            pwd = json.loads(Path(r["connection_file"]).read_text())["password"]
            return subprocess.check_output(
                ["redis-cli", "--raw", "-p", str(r["port"]), *args],
                env={**os.environ, "REDISCLI_AUTH": pwd},
                text=True,
            ).strip()

        def client(which, action, where):
            subprocess.run(
                ["node", ROOT / "tests/clients.mjs", which, action, where],
                cwd=self.root,
                timeout=15,
                check=True,
            )

        db(base, "CREATE TABLE items(id INT); INSERT INTO items VALUES(4)")
        self.assertEqual(cache(base, "SET", "test", "ok"), "OK")
        for name, extra in [("fork1", []), ("fork2", ["--small"])]:
            child = self.call("fork", name, "--native", "--offline", *extra)["native"]
            self.assertEqual(db(child, "SELECT id FROM items"), "4")
            self.assertEqual(cache(child, "GET", "test"), "ok")
            url = self.call("up", name)["services"]["http"]
            client("bull", "add", child["redis"]["connection_file"])
            client("sqs", "add", url)
            self.call("checkpoint", name, "saved")
            client("bull", "remove", child["redis"]["connection_file"])
            client("sqs", "consume", url)
            self.assertEqual(
                self.call("status", name)["queue_offsets"]["sqs:orders"], 1
            )
            db(child, "UPDATE items SET id=7")
            cache(child, "SET", "test", "changed")
            self.assertEqual(db(base, "SELECT id FROM items"), "4")
            self.assertEqual(cache(base, "GET", "test"), "ok")
            restored = self.call("reset", name, "--checkpoint", "saved")["native"][
                "endpoints"
            ]
            client("bull", "check", restored["redis"]["connection_file"])
            self.assertNotIn("sqs:orders", self.call("status", name)["queue_offsets"])
            client("sqs", "consume", url)
            self.assertEqual(db(restored, "SELECT id FROM items"), "4")
            self.assertEqual(cache(restored, "GET", "test"), "ok")

    def test_action(self):
        self.assertTrue((ROOT / "packages/github-action/dist/index.js").is_file())

        def git(*cmd):
            subprocess.check_call(
                ["git", *cmd], cwd=self.root, stdout=subprocess.DEVNULL
            )

        git("init", "-q", "-b", "main")
        git("config", "user.name", "Local Fixture")
        git("config", "user.email", "fixture@example.invalid")
        git("add", "migrations", "queries", "twinfork.scenario.json")
        git("commit", "-qm", "first")
        git("commit", "-q", "--allow-empty", "-m", "second")

        def action(code):
            env = {
                "PATH": os.environ["PATH"],
                "HOME": str(self.root.parent),
                "INPUT_BINARY": str(CLI),
                "INPUT_FAIL-ON-SCHEMA-BREAK": "true",
                "INPUT_FAIL-ON-N-PLUS-ONE": "true",
                "INPUT_FAIL-ON-NEW-EGRESS": "true",
                "INPUT_UPLOAD-REPLAY-BUNDLE": "false",
            }
            p = subprocess.run(
                ["node", ROOT / "packages/github-action/dist/index.js"],
                env=env,
                cwd=self.root,
                capture_output=True,
                text=True,
                timeout=40,
            )
            self.assertEqual(p.returncode, code, (p.stdout + p.stderr)[-2000:])
            self.assertIn("Behavioral Diff", p.stdout)
            return p.stdout

        action(0)
        (self.root / "migrations/002.sql").write_text(
            "ALTER TABLE accounts RENAME COLUMN balance TO amount;\n"
        )
        git("add", "migrations")
        git("commit", "-qm", "rename column")
        self.assertIn("schema_break", action(1))


if __name__ == "__main__":
    unittest.main(verbosity=2)
