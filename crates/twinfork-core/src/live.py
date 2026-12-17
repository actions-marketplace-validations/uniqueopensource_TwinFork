"""Local broker snapshot adapter, run from the compiled CLI with an isolated import path."""

import base64
import json
import signal
import sys
import uuid

from confluent_kafka import Consumer, Producer, TopicPartition
from confluent_kafka.admin import AdminClient, NewTopic

signal.alarm(65)
request = json.load(sys.stdin)
mode = request["action"]
binding = request["binding"]
endpoint = "127.0.0.1:" + str(binding["port"])
config = {
    "bootstrap.servers": endpoint,
    "socket.timeout.ms": 6000,
    "allow.auto.create.topics": False,
    "log_level": 0,
}
admin = AdminClient(config)
metadata = admin.list_topics(timeout=7)
if len(metadata.brokers) != 1 or any(
    b.host != "127.0.0.1" or b.port != binding["port"]
    for b in metadata.brokers.values()
):
    raise ValueError("Only a private, loopback-advertised single node is supported")


def encode(value):
    return None if value is None else base64.b64encode(value).decode("ascii")


def decode(value):
    return None if value is None else base64.b64decode(value, validate=True)


def reader(group):
    return Consumer(
        {
            **config,
            "group.id": group,
            "enable.auto.commit": False,
            "enable.auto.offset.store": False,
            "isolation.level": "read_committed",
        }
    )


def offsets(binding, topics):
    out = {}
    for logical, physical in binding["groups"].items():
        c = reader(physical)
        try:
            rows = [
                TopicPartition(binding["topics"][name], p)
                for name, parts in topics.items()
                for p in range(len(parts))
            ]
            found = c.committed(rows, timeout=8)
            if len(found) != len(rows) or any(it.error for it in found):
                raise ValueError("Incomplete consumer group offsets")
            out[logical] = {
                name: [
                    next(
                        it.offset
                        for it in found
                        if it.topic == binding["topics"][name] and it.partition == p
                    )
                    for p in range(len(parts))
                ]
                for name, parts in topics.items()
            }
        finally:
            c.close()
    return out


def fence(binding):
    meta = admin.list_topics(timeout=7)
    topics = {}
    c = reader("tfreader-" + uuid.uuid4().hex)
    try:
        for name, topic in binding["topics"].items():
            data = meta.topics.get(topic)
            if not data or data.error or not 0 < len(data.partitions) <= 64:
                raise ValueError("Missing topic or unsupported partition count")
            parts = []
            for p in range(len(data.partitions)):
                low, high = c.get_watermark_offsets(TopicPartition(topic, p), timeout=6)
                if low != 0 or high > 100000:
                    raise ValueError("Expected a bounded, non-truncated fixture topic")
                parts.append(high)
            topics[name] = parts
    finally:
        c.close()
    groups = offsets(binding, topics)
    for group in groups.values():
        for name, values in group.items():
            if any(
                value != -1001 and not 0 <= value <= high
                for value, high in zip(values, topics[name])
            ):
                raise ValueError("Out-of-range committed offset")
    return {"topics": topics, "offsets": groups}


def capture():
    mark = fence(binding)
    records = {}
    size = 0
    c = reader("tfreader-" + uuid.uuid4().hex)
    try:
        for name, parts in mark["topics"].items():
            records[name] = []
            for p, high in enumerate(parts):
                c.assign([TopicPartition(binding["topics"][name], p, 0)])
                messages = []
                for off in range(high):
                    msg = c.poll(7)
                    if msg is None or msg.error() or msg.offset() != off:
                        raise ValueError(
                            "Missing or uncommitted record, compacted or transactional log"
                        )
                    row = [
                        encode(msg.key()),
                        encode(msg.value()),
                        [[k, encode(v)] for k, v in msg.headers() or []],
                        msg.timestamp()[1],
                    ]
                    size += len(json.dumps(row))
                    if size > 24000000:
                        raise ValueError("Snapshot exceeds fixture size budget")
                    messages.append(row)
                records[name].append(messages)
    finally:
        c.close()
    if mark != fence(binding):
        raise ValueError("Topic or offset changed during capture, retry checkpoint")
    return {"port": binding["port"], "fence": mark, "records": records}


def restore():
    snap = request["saved"]
    gen = "tf" + uuid.uuid4().hex
    target = {"port": binding["port"], "topics": {}, "groups": {}}
    specs = []
    for index, (name, parts) in enumerate(snap["records"].items()):
        topic = gen + "-t" + str(index)
        target["topics"][name] = topic
        specs.append(NewTopic(topic, len(parts), 1))
    for future in admin.create_topics(specs, request_timeout=12).values():
        future.result(13)
    p = Producer(
        {
            **config,
            "acks": "all",
            "enable.idempotence": True,
            "message.timeout.ms": 12000,
        }
    )
    errors = []

    def delivered(err, msg):
        if err:
            errors.append(str(err))

    for name, parts in snap["records"].items():
        for index, rows in enumerate(parts):
            for key, value, headers, ts in rows:
                p.poll(0)
                p.produce(
                    target["topics"][name],
                    value=decode(value),
                    key=decode(key),
                    partition=index,
                    headers=[(k, decode(v)) for k, v in headers],
                    timestamp=max(ts, 0),
                    on_delivery=delivered,
                )
    if p.flush(15) != 0 or errors:
        raise ValueError("Topic staging failed")
    for index, (logical, topics) in enumerate(snap["fence"]["offsets"].items()):
        group = gen + "-g" + str(index)
        target["groups"][logical] = group
        c = reader(group)
        try:
            rows = [
                TopicPartition(target["topics"][n], part, value)
                for n, values in topics.items()
                for part, value in enumerate(values)
                if value >= 0
            ]
            if rows and any(
                r.error for r in c.commit(offsets=rows, asynchronous=False)
            ):
                raise ValueError("Offset commit failed")
        finally:
            c.close()
    if fence(target) != snap["fence"]:
        raise ValueError("Staged broker state did not verify")
    return target


try:
    if mode == "restore":
        result = restore()
    elif mode == "capture":
        result = capture()
    elif mode == "fence":
        result = fence(binding)
    else:
        raise ValueError("Unknown broker action")
    print(json.dumps(result, separators=(",", ":")))
except Exception as e:
    print(
        "Local broker operation failed:",
        type(e).__name__,
        (
            str(e)
            if isinstance(e, ValueError)
            else "check broker and client configuration"
        ),
        file=sys.stderr,
    )
    sys.exit(1)
