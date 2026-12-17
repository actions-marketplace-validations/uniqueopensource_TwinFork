use super::*;
use openssl::hash::{hash, MessageDigest};
fn md5(s: &str) -> Result<String> {
    Ok(hash(MessageDigest::md5(), s.as_bytes())?
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}
pub fn apply(st: &mut State, s: &Step) -> Result<Value> {
    let b = &s.body;
    let action = s.path.trim_start_matches('/');
    let name = b["QueueName"]
        .as_str()
        .or_else(|| b["QueueUrl"].as_str()?.rsplit('/').next())
        .context("Missing QueueUrl or QueueName")?;
    valid(name)?;
    let key = format!("sqs:{name}");
    let url = format!("/000000000000/{name}");
    let now = st.tick;
    if action == "CreateQueue" {
        st.queues.entry(key).or_default();
        return Ok(json!({"QueueUrl":url}));
    }
    let q = st.queues.get_mut(&key).context("QueueDoesNotExist")?;
    let secs = |field: &str, default: u64, limit: u64| -> Result<u64> {
        let v = b
            .get(field)
            .map(|v| v.as_u64().context("Invalid duration"))
            .transpose()?
            .unwrap_or(default);
        ensure!(v <= limit, "Invalid {field}");
        Ok(v * 1000)
    };
    match action {
        "GetQueueUrl" => Ok(json!({"QueueUrl":url})),
        "GetQueueAttributes" => {
            let ready = q
                .iter()
                .filter(|m| m["visible"].as_u64().unwrap_or(0) <= now)
                .count();
            Ok(
                json!({"Attributes":{"ApproximateNumberOfMessages":ready.to_string(),"ApproximateNumberOfMessagesNotVisible":(q.len()-ready).to_string(),"QueueArn":format!("arn:aws:sqs:us-east-1:000000000000:{name}")}}),
            )
        }
        "SendMessage" => {
            let text = b["MessageBody"].as_str().context("Expected MessageBody")?;
            let checksum = md5(text)?;
            let due = now.saturating_add(secs("DelaySeconds", 0, 900)?);
            st.serial += 1;
            let id = format!("tf-{:016}", st.serial);
            q.push(json!({"id":id,"body":text,"md5":checksum,"visible":due,"attributes":b["MessageAttributes"],"received":0}));
            Ok(json!({"MessageId":id,"MD5OfMessageBody":checksum}))
        }
        "ReceiveMessage" => {
            let count = b["MaxNumberOfMessages"].as_u64().unwrap_or(1);
            ensure!((1..=10).contains(&count), "Expected 1 to 10 messages");
            let visible = now.saturating_add(secs("VisibilityTimeout", 30, 43200)?);
            let mut messages = vec![];
            for m in q
                .iter_mut()
                .filter(|x| x["visible"].as_u64().unwrap_or(0) <= now)
                .take(count as usize)
            {
                st.serial += 1;
                m["receipt"] = json!(digest(format!("{}:{}", m["id"], st.serial)));
                m["received"] = json!(m["received"].as_u64().unwrap_or(0) + 1);
                m["visible"] = json!(visible);
                messages.push(json!({"MessageId":m["id"],"MD5OfBody":m["md5"],"Body":m["body"],"ReceiptHandle":m["receipt"],"Attributes":{"ApproximateReceiveCount":m["received"].to_string()},"MessageAttributes":m["attributes"]}));
            }
            Ok(json!({"Messages":messages}))
        }
        "ChangeMessageVisibility" | "DeleteMessage" => {
            let receipt = b["ReceiptHandle"]
                .as_str()
                .context("Expected ReceiptHandle")?;
            let pos = q
                .iter()
                .position(|m| m["receipt"] == receipt && m["visible"].as_u64().unwrap_or(0) > now)
                .context("ReceiptHandleIsInvalid")?;
            if action == "DeleteMessage" {
                q.remove(pos);
                *st.offsets.entry(key).or_default() += 1;
            } else {
                q[pos]["visible"] = json!(now.saturating_add(secs("VisibilityTimeout", 0, 43200)?));
            }
            Ok(json!({}))
        }
        "PurgeQueue" => {
            q.clear();
            Ok(json!({}))
        }
        "DeleteQueue" => {
            st.queues.remove(&key);
            st.offsets.remove(&key);
            Ok(json!({}))
        }
        _ => bail!("Unsupported SQS action {action}"),
    }
}
