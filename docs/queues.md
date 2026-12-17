# Database and queue recovery

Use disposable single-node services on loopback. Choose online topic recovery for running brokers or volume recovery for an exact stopped-node copy. Each mode publishes one fork manifest after all stores have been staged. Independent producers and clients must coordinate when they switch to the new endpoints.

## Online recovery

Install Python 3.11 or newer and the Kafka client into its normal environment. Start a private single-node Kafka or Redpanda broker advertising 127.0.0.1, create an orders topic and commit an offset with group billing. Run the following commands from an initialized workspace.

```bash
python3 -m pip install confluent-kafka==2.16.2
twinfork up --native
twinfork live-broker base kafka --port 9092 --topic orders --group billing
twinfork checkpoint base paid
twinfork reset base --checkpoint paid --json
twinfork status base --json
```

Use `redpanda` with its own port for a second broker. Register each kind once with up to 32 topics and 32 groups. Both options accept comma-separated lists. Each topic can have up to 64 partitions. The adapter reads committed records, binary keys and values, ordered headers, timestamps, high watermarks and named group offsets. It rejects truncated partitions, offset gaps, inaccessible clusters and changing boundaries. Use ordinary uncompacted topics starting at offset zero. Transactional log gaps and more than 100,000 offsets per partition are unsupported. Each encoded broker snapshot has a 24 MB record budget. The complete fork snapshot must fit in 32 MiB.

During capture, pause writes at application transaction boundaries. TwinFork holds its project lock, checks broker boundaries before and after capture, briefly queues Redis writes, takes a PostgreSQL MVCC dump and captures Redis with BGSAVE. It restores the dump to a sealed database template. Existing PostgreSQL readers may remain connected. A changed boundary or expired Redis pause aborts publication. The checks cannot fence every independent client or detect a write followed by an identical offset reset.

A reset writes new physical topics and groups while the broker stays online. After validation, new connections should use `live_brokers.kafka.topics.orders` and `live_brokers.kafka.groups.billing` from the status result. Read the replacement database and cache addresses from `native.endpoints`. Use the redpanda section for that broker. The local HTTP address stays stable. Renew any HTTPS leases. Old broker generations, database templates and abandoned staging data are retained for inspection. The operator is responsible for cleanup. An already connected client retains its old destination until it reconnects. External webhook deliveries cannot be undone.

## Offline volume recovery

Stop publishers, consumers and the broker before a volume checkpoint. Keep the managed databases running. A volume cannot be attached as a live topic binding of the same kind on that fork.

### Kafka and Redpanda volumes

```bash
twinfork up --native
twinfork broker base kafka --json
twinfork broker base redpanda --json
```

Run only the broker commands for the engines you need. Each returns its private directory. For a single-node combined KRaft server, put both topic logs and controller metadata inside that directory by setting log.dirs and keeping the default metadata location. For single-node Redpanda, use the returned directory as data_directory. Use unique local ports for each independent broker. Keep broker version and identity stable across restores. Do not point a production broker at these directories.

After a clean stop, save a checkpoint.

```bash
twinfork checkpoint base paid
twinfork status base --json
```

The filesystem store splits regular broker files into 4 MiB SHA-256 blocks. It includes internal offsets and metadata. It rejects held process locks, symlinks and directory changes during the scan. A fork shares stored blocks and reconstructs a private writable directory. Broker data lives on the local host and stays outside exported trace bundles.

After a second clean stop, restore the checkpoint.

```bash
twinfork reset base --checkpoint paid
twinfork status base --json
```

Read the new broker_directories and native endpoints. Restart each broker on the replacement directory and reconnect clients. Old working directories and native templates remain available locally. The gc command reclaims unreferenced content blocks. The engine does not start a multi-node cluster or freeze concurrent external writers.

## SQS and BullMQ

For the AWS SDK, use the local HTTP fork URL as the SQS endpoint with synthetic credentials. Keep the SDK region fixed. The JSON protocol accepts CreateQueue, GetQueueUrl, SendMessage, ReceiveMessage, DeleteMessage, ChangeMessageVisibility, GetQueueAttributes, PurgeQueue and DeleteQueue. Visibility and delivery delay follow the scenario clock. The `advance` step moves time by the number of milliseconds in its body. Queue names follow the CLI identifier rules. Cloud SQS queues are never contacted.

For BullMQ, use the private Redis port and connection file returned by `--native`. Close Queue and Worker instances before a checkpoint and reconnect after reset. The complete Redis image carries the queue's keys, waiting list and job state. Redis wall-clock expiration continues across restores. See tests/clients.mjs for the real SDK calls, tests/acceptance.py for the joint restore, and tests/brokers.py for broker process lifecycles.
