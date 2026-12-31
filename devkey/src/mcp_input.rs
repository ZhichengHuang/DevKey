//! Watch the host's input during approval waits and recovery checks. The daemon sees only one
//! outstanding call. A cancellation interrupts a read, never a phone decision.
use super::*;
use std::collections::VecDeque;

const MAX_PENDING: usize = 16;

pub(super) struct Input<R> {
    source: R,
    partial: Vec<u8>,
    queued: VecDeque<Value>,
    closed: bool,
}

// read_until may have already consumed a fragment when select! drops its
// future. Preserve those bytes AND count them towards the original limit.
pub(super) async fn frame<R: AsyncBufRead + Unpin>(
    source: &mut R,
    buf: &mut Vec<u8>,
    limit: u64,
) -> Result<Option<Value>> {
    let remaining = limit.saturating_sub(buf.len() as u64);
    if source.take(remaining).read_until(b'\n', buf).await? == 0 && buf.is_empty() {
        return Ok(None);
    }
    ensure!(buf.last() == Some(&b'\n'), "invalid frame");
    let value = serde_json::from_slice(buf)?;
    buf.clear();
    Ok(Some(value))
}

fn cancellation(message: &Value) -> Option<&Value> {
    if message["jsonrpc"] != "2.0"
        || message["method"] != "notifications/cancelled"
        || message.get("id").is_some()
    {
        return None;
    }
    let id = &message["params"]["requestId"];
    (id.is_string() || id.is_i64() || id.is_u64()).then_some(id)
}

impl<R: AsyncBufRead + Unpin> Input<R> {
    pub(super) fn new(source: R) -> Self {
        Self {
            source,
            partial: vec![],
            queued: VecDeque::new(),
            closed: false,
        }
    }

    pub(super) async fn next(&mut self) -> Result<Option<Value>> {
        if self.closed {
            return Ok(None);
        }
        if let Some(message) = self.queued.pop_front() {
            return Ok(Some(message));
        }
        frame(&mut self.source, &mut self.partial, MAX).await
    }

    // Keep complete unrelated calls in order and preserve partially read frames.
    // Only approval waits have a corresponding daemon-side cancellation RPC.
    pub(super) async fn interruption(&mut self, id: &Value) -> Result<()> {
        loop {
            let Some(message) = frame(&mut self.source, &mut self.partial, MAX).await? else {
                self.closed = true;
                return Ok(());
            };
            if let Some(cancelled) = cancellation(&message) {
                if cancelled == id {
                    return Ok(());
                }
                self.queued.retain(|m| &m["id"] != cancelled);
            } else if let Some(next_id) = message.get("id") {
                ensure!(self.queued.len() < MAX_PENDING, "too many queued requests");
                ensure!(
                    next_id != id && !self.queued.iter().any(|q| q["id"] == *next_id),
                    "duplicate in-flight request ID"
                );
                self.queued.push_back(message);
            }
        }
    }

    pub(super) async fn call(
        &mut self,
        peer: &mut BufReader<UnixStream>,
        id: &Value,
        mut body: Value,
    ) -> Result<Option<Value>> {
        if !(body["name"] == "wait_for_approval"
            || (body["kind"] == "tool" && body["name"] == "mac_wait_for_approval"))
        {
            return exchange(peer, body).await.map(Some);
        }
        body["interruptible"] = json!(true);
        send(peer.get_mut(), &body).await?;
        let mut reply = vec![];
        tokio::select! {
                result = frame(peer, &mut reply, 256*1024) => {
                    return Ok(Some(result?.context("connection lost")?));
                }
                stop = self.interruption(id) => {
                    stop?;
                    if self.closed {return Ok(None);}
                }
        }

        // The decision might have won the race. Always drain the original
        // response and require the separate acknowledgement before reuse.
        // A timeout or an older incompatible peer drops the connection.
        timeout(Duration::from_secs(5), async {
            send(
                peer.get_mut(),
                &json!({"kind":body["kind"],"cancelWait":true}),
            )
            .await?;
            frame(peer, &mut reply, 256 * 1024)
                .await?
                .context("missing wait result")?;
            ensure!(
                line(peer, MAX).await? == Some(json!({"waitInterrupted":true})),
                "missing wait acknowledgement"
            );
            Ok::<_, anyhow::Error>(())
        })
        .await??;
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body() -> Value {
        json!({"kind":"tool","name":"wait_for_approval","args":{"ticket":"test","seconds":50}})
    }

    #[tokio::test]
    async fn cancelled_wait_drains_racing_decision_and_requires_separate_ack() {
        for valid in [true, false] {
            let (mut host, stdio) = tokio::io::duplex(4096);
            let mut input = Input::new(BufReader::new(stdio));
            let (client, daemon) = UnixStream::pair().unwrap();
            let mut peer = BufReader::new(client);
            let mut service = BufReader::new(daemon);
            let simulate = async {
                assert_eq!(
                    line(&mut service, MAX).await.unwrap().unwrap()["interruptible"],
                    true
                );
                // The decision started arriving before the cancellation.
                service
                    .get_mut()
                    .write_all(br#"{"result":{"state":"appr"#)
                    .await
                    .unwrap();
                tokio::time::sleep(Duration::from_millis(10)).await;
                send(&mut host,&json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":7}})).await.unwrap();
                assert_eq!(
                    line(&mut service, MAX).await.unwrap().unwrap(),
                    json!({"kind":"tool","cancelWait":true})
                );
                service.get_mut().write_all(b"oved\"}}\n").await.unwrap();
                send(service.get_mut(), &json!({"waitInterrupted":valid}))
                    .await
                    .unwrap();
                send(service.get_mut(), &json!({"next":true}))
                    .await
                    .unwrap();
            };
            let id = json!(7);
            let (reply, _) = timeout(Duration::from_secs(3), async {
                tokio::join!(input.call(&mut peer, &id, body()), simulate)
            })
            .await
            .unwrap();
            if valid {
                assert!(reply.unwrap().is_none());
                assert_eq!(
                    line(&mut peer, MAX).await.unwrap().unwrap(),
                    json!({"next":true})
                );
            } else {
                assert!(reply.is_err());
            }
        }
    }

    #[tokio::test]
    async fn wait_keeps_partial_host_frames_bounded_across_decisions() {
        for overflow in [false, true] {
            let (mut host, stdio) = tokio::io::duplex(4096);
            let mut input = Input::new(BufReader::new(stdio));
            let (client, daemon) = UnixStream::pair().unwrap();
            let mut peer = BufReader::new(client);
            let mut service = BufReader::new(daemon);
            let prefix = br#"{"id":9,"method":"pi"#;
            host.write_all(prefix).await.unwrap();
            let simulate = async {
                line(&mut service, MAX).await.unwrap().unwrap();
                tokio::time::sleep(Duration::from_millis(10)).await;
                send(service.get_mut(), &json!({"result":{"state":"rejected"}}))
                    .await
                    .unwrap();
            };
            let id = json!(7);
            let (reply, _) = tokio::join!(input.call(&mut peer, &id, body()), simulate);
            assert_eq!(reply.unwrap().unwrap()["result"]["state"], "rejected");
            let mut rest = b"ng\"}".to_vec();
            rest.resize(
                MAX as usize - prefix.len() - 1 + usize::from(overflow),
                b' ',
            );
            rest.push(b'\n');
            let (result, _) = tokio::join!(input.next(), host.write_all(&rest));
            if overflow {
                assert!(result.is_err());
            } else {
                assert_eq!(result.unwrap().unwrap(), json!({"id":9,"method":"ping"}));
            }
        }
    }

    #[tokio::test]
    async fn wait_rejects_ambiguous_ids_and_excess_backlog() {
        for count in [1, MAX_PENDING + 1] {
            let mut data = Vec::new();
            for id in 0..count {
                send(&mut data, &json!({"id":id,"method":"ping"}))
                    .await
                    .unwrap();
            }
            let mut input = Input::new(data.as_slice());
            let (client, _service) = UnixStream::pair().unwrap();
            let mut peer = BufReader::new(client);
            let active = if count == 1 { 0 } else { 1000 };
            assert!(input.call(&mut peer, &json!(active), body()).await.is_err());
            assert!(input.queued.len() <= MAX_PENDING);
        }
    }
}
