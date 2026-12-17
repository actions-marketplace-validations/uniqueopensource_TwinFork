import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { Queue } from "bullmq";
import { SQS } from "@aws-sdk/client-sqs";
const [service, action, target] = process.argv.slice(2);
if (service === "bull") {
  const connection = JSON.parse(readFileSync(target, "utf8"));
  const q = new Queue("purchases", {
    connection: {
      host: "127.0.0.1",
      port: connection.port,
      password: connection.password,
      maxRetriesPerRequest: 1,
    },
  });
  try {
    if (action === "add")
      await q.add("order", { amount: 30 }, { jobId: "invoice" });
    const job = await q.getJob("invoice");
    assert.equal(job.data.amount, 30);
    if (action === "remove") await job.remove();
    assert.equal(await q.getWaitingCount(), action === "remove" ? 0 : 1);
  } finally {
    await q.close();
  }
} else if (service === "sqs") {
  const q = new SQS({
    region: "us-east-1",
    endpoint: target,
    maxAttempts: 1,
    credentials: { accessKeyId: "local", secretAccessKey: "local" },
  });
  try {
    const { QueueUrl } =
      action === "add"
        ? await q.createQueue({ QueueName: "orders" })
        : await q.getQueueUrl({ QueueName: "orders" });
    assert.equal(new URL(QueueUrl).origin, target);
    if (action === "add")
      await q.sendMessage({ QueueUrl, MessageBody: "invoice-42" });
    else {
      const { Messages } = await q.receiveMessage({ QueueUrl });
      assert.equal(Messages[0].Body, "invoice-42");
      await q.deleteMessage({
        QueueUrl,
        ReceiptHandle: Messages[0].ReceiptHandle,
      });
      assert.equal(
        (await q.receiveMessage({ QueueUrl })).Messages?.length ?? 0,
        0,
      );
    }
  } finally {
    q.destroy();
  }
} else throw Error("No such test client");
