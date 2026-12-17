"""Exercise an isolated OAuth authorization code flow and live MCP extension messages."""

from acceptance import CLI, ROOT, META, VER, server, message
import base64, hashlib, http.client, json, os, re, secrets, shutil, ssl, subprocess, tempfile, time
from pathlib import Path
from urllib.parse import urlsplit, parse_qs, urlencode
import jsonschema
import http.server, threading, functools


def schema(repo, env, hash):
    url = f"https://raw.githubusercontent.com/modelcontextprotocol/{repo}/main/schema/{VER}/schema.json"
    raw = (
        Path(os.environ[env]).read_bytes()
        if env in os.environ
        else subprocess.check_output(
            ["curl", "-fsSL", "--max-time", "25", "--retry", "3", url]
        )
    )
    assert hashlib.sha256(raw).hexdigest() == hash
    return json.loads(raw)["$defs"]


def check(defs, kind, payload):
    jsonschema.Draft202012Validator(
        {"$defs": defs, "$ref": "#/$defs/" + kind}
    ).validate(payload)


def validate_redirect(location, expected, state):
    fields = parse_qs(urlsplit(location).query)
    if fields.get("iss") != [expected] or fields.get("state") != [state]:
        raise ValueError("Issuer or state mismatch")
    return fields


def exercise(cwd, client, document, metadata_cert):
    tasks = schema(
        "ext-tasks",
        "MCP_TASKS_SCHEMA_FILE",
        "bf30afb7ac251e3e22c037b7a685f60ef6603031b5484c0d08b1fa0bbe86d460",
    )
    core = schema(
        "modelcontextprotocol",
        "MCP_SCHEMA_FILE",
        "2e3a8972df2154523045cd33e388f8856b3505cbcd7d38d048f3cd3cf6c5d937",
    )
    ca = cwd.parent / "test.crt"
    config = cwd.parent / "auth.json"
    redirect = json.loads(document)["redirect_uris"][0]
    pin = {
        "sha256": hashlib.sha256(document).hexdigest(),
        "ca_file": str(metadata_cert),
    }
    config.write_text(
        json.dumps(
            {"test_authority": True, "test_ca_file": str(ca), "clients": {client: pin}}
        )
    )
    approval = secrets.token_hex(32)
    env = dict(
        os.environ,
        TWINFORK_MCP_OAUTH_CONFIG=str(config),
        TWINFORK_MCP_TEST_APPROVAL=approval,
    )
    original = config.read_text()
    config.write_text(original.replace(pin["sha256"], "0" * 64))
    failed = subprocess.run(
        [CLI, "mcp", "--http", "0"], cwd=cwd, env=env, capture_output=True, timeout=10
    )
    assert (
        failed.returncode == 2
        and b"integrity check failed" in failed.stderr + failed.stdout
    ), failed
    config.write_text(original)
    with server(["--http", "0"], cwd, env) as p:
        url = p.stderr.readline().strip().split(" ")[-1]
        port = urlsplit(url).port

        def request(path="/mcp", body=None, headers=None, status=200, tls=False):
            if tls:
                c = http.client.HTTPSConnection(
                    "127.0.0.1",
                    urlsplit(issuer).port,
                    context=ssl.create_default_context(cafile=ca),
                    timeout=6,
                )
            else:
                c = http.client.HTTPConnection("127.0.0.1", port, timeout=6)
            try:
                c.request(
                    "POST" if body is not None else "GET", path, body, headers or {}
                )
                r = c.getresponse()
                raw = r.read()
                assert r.status == status, (
                    path.split("?")[0],
                    r.status,
                    status,
                    raw[:140],
                )
                return r.headers, raw
            finally:
                c.close()

        metadata = json.loads(request("/.well-known/oauth-protected-resource/mcp")[1])
        assert metadata["resource"] == url
        issuer = metadata["authorization_servers"][0]
        doc = json.loads(
            request("/.well-known/oauth-authorization-server", tls=True)[1]
        )
        assert (
            doc["issuer"] == issuer
            and doc["client_id_metadata_document_supported"]
            and doc["authorization_response_iss_parameter_supported"]
        )
        assert json.loads(request("/jwks", tls=True)[1])["keys"][0]["alg"] == "RS256"
        challenge = secrets.token_urlsafe(48)
        common = {"client_id": client, "redirect_uri": redirect, "resource": url}
        state = secrets.token_urlsafe(20)
        params = dict(
            common,
            state=state,
            response_type="code",
            scope="twinfork",
            code_challenge_method="S256",
            code_challenge=base64.urlsafe_b64encode(
                hashlib.sha256(challenge.encode()).digest()
            )
            .decode()
            .strip("="),
        )
        form = {"Content-Type": "application/x-www-form-urlencoded", "Origin": issuer}
        for extra in [
            dict(redirect_uri=redirect + "2"),
            dict(client_id=client + ".alt"),
            dict(code_challenge_method="plain"),
        ]:
            request(
                "/authorize?" + urlencode({**params, **extra}), status=400, tls=True
            )

        def grant(consent):
            page = request("/authorize?" + urlencode(params), tls=True)[1]
            txn = re.search(rb'name="txn" value="(\w+)"', page)[1].decode()
            result = request(
                "/approve",
                urlencode(dict(txn=txn, approval=approval, decision=consent)),
                form,
                303,
                True,
            )[0]["Location"]
            assert result.startswith(redirect + "?")
            for wrong in [result + "&iss=invalid", result.replace("iss=", "bad=")]:
                try:
                    validate_redirect(wrong, issuer, state)
                except ValueError:
                    pass
                else:
                    raise AssertionError("Unverified issuer")
            return validate_redirect(result, issuer, state)

        assert grant("deny")["error"] == ["access_denied"]

        def redeem(code, verifier=challenge, status=200):
            data = dict(
                common,
                code=code,
                grant_type="authorization_code",
                code_verifier=verifier,
            )
            return json.loads(request("/token", urlencode(data), form, status, True)[1])

        redeem(grant("allow")["code"][0], "Z" * 48, 400)
        code = grant("allow")["code"][0]
        token = redeem(code)["access_token"]
        redeem(code, status=400)
        print(
            "TLS metadata, pinned CIMD, approval, PKCE, iss, token and replay protection passed"
        )

        def rpc(method, code=200, extra=None, **params):
            h = {
                "Content-Type": "application/json",
                "Authorization": "Bearer " + token,
                "Accept": "application/json, text/event-stream",
                "MCP-Protocol-Version": VER,
                "Mcp-Method": method,
            }
            if method == "tools/call":
                h["Mcp-Name"] = params["name"]
            v = message(method, **params)
            kind = {
                "tasks/get": "GetTask",
                "tasks/cancel": "CancelTask",
                "tasks/update": "UpdateTask",
            }.get(method)
            if kind:
                check(tasks, kind + "Request", v)
            reply = json.loads(
                request(
                    body=json.dumps(v), headers={**h, **(extra or {})}, status=code
                )[1]
            )
            if kind and "result" in reply:
                check(tasks, kind + "Result", reply["result"])
            return reply

        assert rpc("wrong", 404)["error"]["code"] == -32601
        assert rpc("server/discover")["result"]["supportedVersions"][0] == VER
        assert (
            rpc(
                "server/discover",
                400,
                {"MCP-Protocol-Version": "next"},
                _meta={**META, "io.modelcontextprotocol/protocolVersion": "next"},
            )["error"]["code"]
            == -32022
        )
        name = "verify_invariants"
        alias = "=?base64?" + base64.b64encode(name.encode()).decode() + "?="

        def run_form(task):
            caps = {"elicitation": {"form": {}}}
            if task:
                caps["extensions"] = {"io.modelcontextprotocol/tasks": {}}
            return dict(
                name=name,
                arguments={},
                _meta={**META, "io.modelcontextprotocol/clientCapabilities": caps},
            )

        answer = {"fork": {"action": "accept", "content": {"fork": "base"}}}
        call = run_form(False)
        result = rpc("tools/call", extra={"Mcp-Name": alias}, **call)["result"]
        assert result["resultType"] == "input_required"
        check(core, "InputRequiredResult", result)
        call.update(requestState=result["requestState"], inputResponses=answer)
        assert rpc("tools/call", **call)["result"]["resultType"] == "complete"
        assert "error" in rpc("tools/call", **call)
        for action in ("update", "cancel"):
            created = rpc("tools/call", **run_form(True))["result"]
            check(tasks, "CreateTaskResult", created)
            tid = created["taskId"]
            job = rpc("tasks/get", taskId=tid)["result"]
            check(core, "ElicitRequest", job["inputRequests"]["fork"])
            if action == "cancel":
                events = http.client.HTTPConnection("127.0.0.1", port, timeout=6)
                listen = message(
                    "subscriptions/listen",
                    id=100,
                    notifications={
                        "taskIds": [tid],
                        "resourceSubscriptions": ["twin://forks/base/state"],
                    },
                    _meta=run_form(True)["_meta"],
                )
                check(core, "SubscriptionsListenRequest", listen)
                events.request(
                    "POST",
                    "/mcp",
                    json.dumps(listen),
                    {
                        "Authorization": "Bearer " + token,
                        "Content-Type": "application/json",
                        "Accept": "application/json, text/event-stream",
                        "Mcp-Method": "subscriptions/listen",
                        "MCP-Protocol-Version": VER,
                    },
                )
                stream = events.getresponse()

                def event():
                    line = stream.readline()
                    assert line.startswith(b"data: ")
                    assert stream.readline() == b"\n"
                    return json.loads(line[6:])

                ack = event()
                check(core, "SubscriptionsAcknowledgedNotification", ack)
                assert ack["params"]["notifications"]["taskIds"] == [tid]
                rpc("tasks/cancel", taskId=tid)
                notice = event()
                check(tasks, "TaskStatusNotification", notice)
                assert (
                    notice["params"]["status"] == "cancelled"
                    and notice["params"]["taskId"] == tid
                )
                subprocess.run(
                    [CLI, "taint", "base"], cwd=cwd, check=True, capture_output=True
                )
                change = event()
                check(core, "ResourceUpdatedNotification", change)
                assert (
                    change["params"]["_meta"]["io.modelcontextprotocol/subscriptionId"]
                    == 100
                )
                stream.close()
                events.close()
            else:
                rpc("tasks/update", taskId=tid, inputResponses=answer)
            for _ in range(50):
                job = rpc("tasks/get", taskId=tid)["result"]
                if job["status"] != "working":
                    break
                time.sleep(0.05)
            assert job["status"] == (
                "cancelled" if action == "cancel" else "completed"
            ), job
        print("HTTP, task schemas, direct and background form round trips passed")


with tempfile.TemporaryDirectory() as temp:
    cwd = Path(temp) / "example"
    shutil.copytree(ROOT / "examples/shop", cwd)
    for args in [["init"], ["up", "--offline"]]:
        subprocess.run([CLI, *args], cwd=cwd, check=True, capture_output=True)
    directory = cwd.parent / "metadata"
    directory.mkdir()
    cert = cwd.parent / "tls.crt"
    key = cwd.parent / "tls.key"
    subprocess.run(
        [
            "openssl",
            "req",
            "-x509",
            "-nodes",
            "-newkey",
            "rsa:2048",
            "-keyout",
            key,
            "-out",
            cert,
            "-days",
            "1",
            "-subj",
            "/CN=127.0.0.1",
            "-addext",
            "subjectAltName=IP:127.0.0.1",
        ],
        check=True,
        capture_output=True,
    )
    serve = functools.partial(
        http.server.SimpleHTTPRequestHandler, directory=str(directory)
    )
    with http.server.HTTPServer(("127.0.0.1", 0), serve) as metadata:
        client = f"https://127.0.0.1:{metadata.server_port}/client.json"
        doc = json.dumps(
            {
                "client_id": client,
                "client_name": "Local test",
                "redirect_uris": ["http://127.0.0.1:39002/done"],
                "token_endpoint_auth_method": "none",
            }
        ).encode()
        (directory / "client.json").write_bytes(doc)
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.load_cert_chain(cert, key)
        metadata.socket = ctx.wrap_socket(metadata.socket, server_side=True)
        worker = threading.Thread(target=metadata.serve_forever, daemon=True)
        worker.start()
        try:
            exercise(cwd, client, doc, cert)
        finally:
            metadata.shutdown()
            worker.join(4)
