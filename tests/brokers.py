"""Run against an actual single-node local broker. All data is disposable."""

import contextlib
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
import tempfile
import time

from confluent_kafka import Consumer, Producer, TopicPartition
from confluent_kafka.admin import AdminClient, NewTopic

root = Path(__file__).resolve().parents[1]
cli = Path(os.environ.get("TWINFORK_CLI", root / "target/debug/twinfork")).resolve()
kind = sys.argv[1]
if kind not in ("kafka", "redpanda"):
    raise ValueError("broker must be kafka or redpanda")


def port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def tf(*args, code=0):
    p = subprocess.run(
        [cli, "--json", *args], cwd=work, text=True, capture_output=True, timeout=60
    )
    if p.returncode != code:
        raise RuntimeError((args, p.stderr, p.stdout[:500]))
    return json.loads(p.stdout)


@contextlib.contextmanager
def broker(data, first=False):
    config = work.parent / "broker.properties"
    if kind == "kafka":
        home = Path(os.environ["KAFKA_HOME"]).resolve()
        config.write_text(f"""process.roles=broker,controller
node.id=1
controller.quorum.voters=1@127.0.0.1:{controller}
listeners=PLAINTEXT://{endpoint},CONTROLLER://127.0.0.1:{controller}
advertised.listeners=PLAINTEXT://{endpoint}
controller.listener.names=CONTROLLER
listener.security.protocol.map=CONTROLLER:PLAINTEXT,PLAINTEXT:PLAINTEXT
log.dirs={data}
num.partitions=1
log.segment.bytes=1048576
log.index.size.max.bytes=1048576
offsets.topic.num.partitions=1
offsets.topic.replication.factor=1
transaction.state.log.replication.factor=1
transaction.state.log.min.isr=1
group.initial.rebalance.delay.ms=0
""")
        if first:
            subprocess.run(
                [
                    home / "bin/kafka-storage.sh",
                    "format",
                    "-t",
                    "sEVGLHBkRLutVacfA_qsOg",
                    "-c",
                    config,
                ],
                check=True,
                timeout=40,
            )
        args = [home / "bin/kafka-server-start.sh", config]
    else:
        config.write_text(f"""redpanda:
  data_directory: {data}
  node_id: 0
  developer_mode: true
  seed_servers: []
  rpc_server:
    address: 127.0.0.1
    port: {controller}
  kafka_api:
    - address: 127.0.0.1
      port: {port_number}
  admin:
    - address: 127.0.0.1
      port: {admin_port}
""")
        args = [
            os.getenv("REDPANDA_BIN", "redpanda"),
            "--redpanda-cfg",
            config,
            "--smp",
            "1",
            "--memory",
            "1G",
            "--overprovisioned",
            "--unsafe-bypass-fsync",
            "1",
        ]
    with (work.parent / "broker.log").open("w+") as log:
        p = subprocess.Popen(
            args,
            stdout=log,
            stderr=subprocess.STDOUT,
            env={
                **os.environ,
                "KAFKA_HEAP_OPTS": "-Xmx384m -Xms128m -XX:ActiveProcessorCount=2 -Djava.net.preferIPv4Stack=true",
            },
        )
        try:
            for _ in range(160):
                if p.poll() is not None:
                    raise RuntimeError("broker exited")
                try:
                    with socket.create_connection(
                        ("127.0.0.1", port_number), timeout=0.25
                    ):
                        break
                except OSError:
                    time.sleep(0.2)
            else:
                raise TimeoutError("broker did not start")
            yield
        except BaseException:
            log.seek(0)
            print(log.read()[-2600:], file=sys.stderr)
            raise
        finally:
            if p.poll() is None:
                p.terminate()
                try:
                    p.wait(timeout=40)
                except subprocess.TimeoutExpired:
                    p.kill()
                    p.wait()
                    raise


def consume(expected, group="billing", topic="orders"):
    c = Consumer(
        {
            **client,
            "group.id": group,
            "auto.offset.reset": "earliest",
            "enable.auto.commit": False,
        }
    )
    try:
        c.subscribe([topic])
        msg = c.poll(25)
        assert msg is not None and not msg.error(), msg
        assert (msg.offset(), msg.value()) == (expected, str(expected).encode()), (
            msg.offset(),
            msg.value(),
        )
        c.commit(message=msg, asynchronous=False)
        assert (
            c.committed([TopicPartition(topic, 0)], timeout=10)[0].offset
            == expected + 1
        )
    finally:
        c.close()


def online():
    import http.client

    project = work.parent / "online-case"
    shutil.copytree(root / "examples/shop", project)

    def twin(*args):
        return tf("-C", str(project), *args)

    twin("init")
    try:
        base = twin("up", "base", "--native", "--small")

        def db(info, query):
            pg = info["postgres"]
            pw = json.loads(Path(pg["connection_file"]).read_text())["password"]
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
                    query,
                ],
                env={**os.environ, "PGPASSWORD": pw},
                text=True,
                timeout=10,
            ).strip()

        def cache(info, *args):
            r = info["redis"]
            pw = json.loads(Path(r["connection_file"]).read_text())["password"]
            return subprocess.check_output(
                ["redis-cli", "--raw", "-p", str(r["port"]), *args],
                env={**os.environ, "REDISCLI_AUTH": pw},
                text=True,
                timeout=8,
            ).strip()

        def api(method):
            conn = http.client.HTTPConnection("127.0.0.1", base["port"], timeout=10)
            try:
                conn.request(method, "/api.stripe.com/v1/customers", "{}")
                r = conn.getresponse()
                assert r.status == 200
                return json.loads(r.read())
            finally:
                conn.close()

        api("POST")
        native = base["native"]
        db(native, "CREATE TABLE live(n int);INSERT INTO live VALUES (1)")
        cache(native, "SET", "k", "before")
        consume(0, "live-billing")
        twin(
            "live-broker",
            "base",
            kind,
            "--port",
            str(port_number),
            "--topic",
            "orders",
            "--group",
            "live-billing",
        )
        # The source DB remains connected throughout the checkpoint.
        pg = native["postgres"]
        pw = json.loads(Path(pg["connection_file"]).read_text())["password"]
        with subprocess.Popen(
            [
                "psql",
                "-XAtq",
                "-U",
                "twinfork",
                "-h",
                "127.0.0.1",
                "-p",
                str(pg["port"]),
                "-d",
                pg["database"],
            ],
            env={**os.environ, "PGPASSWORD": pw},
            text=True,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
        ) as conn:
            conn.stdin.write("SELECT n FROM live;\n")
            conn.stdin.flush()
            assert conn.stdout.readline().strip() == "1"
            twin("checkpoint", "base", "before")
            assert conn.poll() is None
            conn.stdin.close()
            assert conn.wait(timeout=6) == 0
        consume(1, "live-billing")
        producer = Producer(client)
        producer.produce("orders", b"3")
        assert producer.flush(10) == 0
        del producer
        db(native, "UPDATE live SET n=2")
        cache(native, "SET", "k", "after")
        api("POST")
        assert len(api("GET")["data"]) == 2
        restored = twin("reset", "base", "--checkpoint", "before")
        assert restored["port"] == base["port"]
        assert db(restored["native"]["endpoints"], "SELECT n FROM live") == "1"
        assert cache(restored["native"]["endpoints"], "GET", "k") == "before"
        assert len(api("GET")["data"]) == 1
        mapping = restored["live_brokers"][kind]
        newtopic = mapping["topics"]["orders"]
        newgroup = mapping["groups"]["live-billing"]
        assert newtopic != "orders" and newgroup != "live-billing"
        consume(1, newgroup, newtopic)
        consume(2, "live-billing")
        verify = Consumer({**client, "group.id": "verify", "enable.auto.commit": False})
        try:
            assert verify.get_watermark_offsets(
                TopicPartition(newtopic, 0), timeout=8
            ) == (0, 3)
            assert verify.get_watermark_offsets(
                TopicPartition("orders", 0), timeout=8
            ) == (0, 4)
        finally:
            verify.close()
        print(
            kind,
            "online rollback verified with PostgreSQL, Redis, HTTP fixture state, records and offsets",
            flush=True,
        )
    finally:
        twin("down", "base", "--native")


with tempfile.TemporaryDirectory(dir=os.environ.get("TWINFORK_BROKER_TMP")) as tmp:
    work = Path(tmp) / "case"
    shutil.copytree(root / "examples/shop", work)
    tf("init")
    tf("up", "--offline")
    data = tf("broker", "base", kind)[kind]
    port_number, controller, admin_port = port(), port(), port()
    endpoint = f"127.0.0.1:{port_number}"
    client = {"bootstrap.servers": endpoint, "socket.timeout.ms": 10000}
    with broker(data, True):
        admin = AdminClient(client)
        admin.create_topics([NewTopic("orders", 1, 1)], request_timeout=20)[
            "orders"
        ].result(25)
        producer = Producer(client)
        for i in range(3):
            producer.produce("orders", str(i))
        assert producer.flush(20) == 0
        del producer, admin
        consume(0)
        print(
            "Volume metadata",
            sorted(p.name for p in Path(data).iterdir())[:12],
            flush=True,
        )
        tf("checkpoint", "base", "busy", code=2)
        online()
    # A stopped API must leave the last complete set of endpoints published.
    prefix = ["-C", str(work.parent / "online-case")]
    original = tf(*prefix, "status", "base")
    failure = tf(*prefix, "reset", "base", "--checkpoint", "before", code=2)
    assert "Broker operation failed" in failure["error"], failure
    assert tf(*prefix, "status", "base") == original
    print(kind, "retained the active manifest after interrupted rollback", flush=True)
    tf("checkpoint", "base", "good")
    with broker(data):
        consume(1)
    tf("gc")
    tf("reset", "base", "--checkpoint", "good")
    restored = tf("broker", "base", kind)[kind]
    assert restored != data
    with broker(restored):
        consume(1)
    print(f"{kind} restored partition data and the committed consumer offset")
