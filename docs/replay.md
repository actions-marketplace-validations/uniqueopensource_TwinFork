# When Postgres rolls back, which Kafka message comes next?

The billing consumer had already read message 1. We reset the test database to the point where it had only processed message 0. If we restarted the same consumer, it would ask Kafka for message 2. A checkout would disappear from the test.

That was the case we wanted to reproduce with [TwinFork](https://github.com/uniqueopensource/TwinFork), a Rust tool we built at UniqueOSS. The easiest place to see the problem is a local broker with one partition, one consumer and a table with one row.

![A 30 second walkthrough of a real Kafka and PostgreSQL rollback test](https://raw.githubusercontent.com/uniqueopensource/TwinFork/main/assets/TwinFork.gif)

## Two consumers and one extra record

In [the integration test](https://github.com/uniqueopensource/TwinFork/blob/v0.1.0/tests/brokers.py), we wrote three records to the orders topic. Billing processed offset 0, then committed 1. That committed number means “read this one next”.

We saved a checkpoint while a PostgreSQL connection stayed open. Then we consumed the second record, appended a fourth, updated the database and cache, and created another customer in a local Stripe fixture. Here is what we measured.

| Value | Checkpoint | After more work | Restored branch |
| --- | ---: | ---: | ---: |
| Postgres row value | 1 | 2 | 1 |
| Redis value | before | after | before |
| Stripe fixture customers | 1 | 2 | 1 |
| Kafka records | 3 | 4 | 3 |
| Next offset | 1 | 2 | 1 |

After reset, a consumer using the restored mapping read message 1. The original consumer read message 2. The fourth record still existed on the original topic.

## What the branch shares

An ordinary fork starts with a reference to the same immutable snapshot as its parent. Each branch has its own pointer. When the branch needs a writable checkout, TwinFork materializes files from stored objects. It asks Linux for a reflink or calls clonefile for each regular file on APFS. Directories are created separately. Unsupported cloning can fall back to copying. Running out of disk space stops the operation.

External services have their own consistency rules. Copying a live broker directory would risk mixing log segments and offsets from different moments. For the online test we captured bounded records and committed group positions, then restored them into new physical topics and groups. We staged the database, Redis state and HTTP fixtures alongside the broker mapping.

The final step publishes one local manifest with the new endpoints. Readers that reopen it see the restored set. Existing connections keep their previous targets. Clients must reconnect, and writers need to coordinate at the checkpoint boundary. This design works for our private single node test. It does not establish a distributed transaction across production clusters.

## Why static Go needed another path

With a dynamically linked program, a preload library can supply a repeatable wall clock and random byte stream. A statically linked Go executable can read the clock through the vDSO and ask the kernel directly for entropy. In that case, a libc hook can miss both operations.

For the Linux fixture we launched a Go executable built with CGO_ENABLED=0 through a dynamically linked QEMU user mode emulator. The emulator exposes wall clock reads to the fixture shim. A seccomp notification listener supplies deterministic bytes for the emulator's own random reads. We compared two launches and then requested a seven second clock change. [The tests](https://github.com/uniqueopensource/TwinFork/blob/v0.1.0/tests/acceptance.py) check the actual output of both Go and static C programs.

This mode leaves timeout clocks live. It cannot guarantee thread order. Only use deterministic entropy for synthetic tests. Never use it to create credentials or keys.

## Reproduce a smaller failure in a few commands

Start with the embedded example on a development machine with Rust, Git, a C compiler and OpenSSL development libraries.

```bash
git clone https://github.com/uniqueopensource/TwinFork
cd TwinFork
cargo build --release --locked
bash scripts/demo.sh
```

The first check passes. The demo injects a 502 response at the payment fixture, shrinks six inputs to one failing request, replays it and resets the branch. The last check passes. This example needs no Kafka installation or paid API account.

For the broker experiment, follow the [test setup](https://github.com/uniqueopensource/TwinFork/blob/main/CONTRIBUTING.md) and run `python3 tests/brokers.py kafka` with disposable services. The test also stops the broker during a restore attempt and checks that the active manifest still points to the last complete state.

The check I would keep even in a much smaller test harness is the final read. After a restore, read the next message and check its content. A healthy database and a running consumer can still disagree about which checkout comes next.
