use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::time::timeout;

use crate::models::message::{FileMetadata, MessageType, NodeMessage};
use crate::networking::framing::{MAX_LINE_BYTES, read_line_bounded};
use crate::networking::transfer::write_file_payload;
use crate::tasks::retry::RetryManager;
use crate::tasks::result::TaskResult;
use crate::tasks::task::Task;
use crate::tasks::tracker::TaskTracker;

/// How long to wait for a peer's response before giving up.
pub const RESPONSE_TIMEOUT: Duration = Duration::from_secs(10);

/// Connect to a peer and send the provided task, then process the response.
///
/// The tracker is updated through the full lifecycle:
///   * `record_outbound` (Queued) before the connection attempt
///   * `mark_running`             once the request is on the wire
///   * `mark_completed` / `mark_failed` once a response (or error) arrives
///
/// When a `RetryManager` is provided, failed attempts are automatically
/// re-dispatched with exponential backoff (up to the manager's limit).
/// Each retry spawns a new Tokio task so the caller is not blocked.
pub async fn connect_to_node(
    target: String,
    node_id: String,
    task: Task,
    peer_id: Option<String>,
    tracker: Arc<TaskTracker>,
    retry_manager: Option<Arc<RetryManager>>,
) {
    let task_id = task.task_id.clone();
    let task_type_label = format!("{:?}", task.task_type);

    tracker
        .record_outbound(&task_id, &task_type_label, peer_id.clone())
        .await;

    println!("Connecting to {}\n", target);

    let stream = match TcpStream::connect(&target).await {
        Ok(s) => s,
        Err(e) => {
            let reason = format!("connect failed: {}", e);
            println!("Connection failed: {}\n", e);
            tracker.mark_failed(&task_id, reason.clone()).await;
            tokio::spawn(schedule_retry(
                task_id.clone(),
                target.clone(),
                node_id.clone(),
                task,
                peer_id.clone(),
                tracker.clone(),
                retry_manager.clone(),
                Some(reason),
            ));
            return;
        }
    };

    println!("Connected to {}\n", target);

    let message = NodeMessage {
        node_id: node_id.clone(),
        message_type: MessageType::Task(task.clone()),
    };

    // Once we hand the request off to send_message, the request is in
    // flight on the wire — mark the lifecycle accordingly.
    tracker.mark_running(&task_id).await;

    match send_message(stream, &message).await {
        Ok(response) => {
            println!("Received Response:");
            match serde_json::to_string_pretty(&response) {
                Ok(j) => println!("{}\n", j),
                Err(e) => {
                    eprintln!("Failed to serialize response for display: {}\n", e);
                    println!("{:?}\n", response);
                }
            }
            // Update the tracker based on what the peer sent back.
            match response.message_type {
                MessageType::Result(result) => {
                    if result.status == "completed" {
                        // Success — clear any retry state for this task.
                        if let Some(ref mgr) = retry_manager {
                            mgr.clear(&task_id).await;
                        }
                        tracker.mark_completed(&task_id, result.result).await;
                    } else {
                        let reason = format!("worker status: {}", result.status);
                        tracker.mark_failed(&task_id, reason.clone()).await;
                        tokio::spawn(schedule_retry(
                            task_id.clone(),
                            target.clone(),
                            node_id.clone(),
                            task,
                            peer_id.clone(),
                            tracker.clone(),
                            retry_manager.clone(),
                            Some(reason),
                        ));
                    }
                }
                other => {
                    let reason = format!("unexpected response variant: {:?}", other);
                    tracker.mark_failed(&task_id, reason.clone()).await;
                    tokio::spawn(schedule_retry(
                        task_id.clone(),
                        target.clone(),
                        node_id.clone(),
                        task,
                        peer_id.clone(),
                        tracker.clone(),
                        retry_manager.clone(),
                        Some(reason),
                    ));
                }
            }
        }
        Err(e) => {
            println!("Failed to communicate with peer: {}\n", e);
            let reason = e.to_string();
            tracker.mark_failed(&task_id, reason.clone()).await;
            tokio::spawn(schedule_retry(
                task_id.clone(),
                target.clone(),
                node_id.clone(),
                task,
                peer_id.clone(),
                tracker.clone(),
                retry_manager.clone(),
                Some(reason),
            ));
        }
    }
}

/// Check whether a failed task should be retried and, if so, spawn a
/// Tokio task that waits for the backoff duration before re-dispatching.
///
/// Returns a boxed `Send` future so it can be passed to `tokio::spawn`
/// even though `connect_to_node` (which it calls recursively) has an
/// opaque future type.
#[allow(clippy::too_many_arguments)]
fn schedule_retry(
    task_id: String,
    target: String,
    node_id: String,
    task: Task,
    peer_id: Option<String>,
    tracker: Arc<TaskTracker>,
    retry_manager: Option<Arc<RetryManager>>,
    error: Option<String>,
) -> Pin<Box<dyn Future<Output = ()> + Send>> {
    Box::pin(async move {
        let retry_manager = match retry_manager {
            Some(mgr) => mgr,
            None => return,
        };

        // Check budget BEFORE recording so `max_retries = N` permits N
        // retries. If we recorded first, the very last record_attempt
        // would push the count to the limit and bail without ever
        // trying again — N retries become N-1.
        if !retry_manager.should_retry(&task_id).await {
            println!(
                "[retry] task {} exhausted all retries, giving up\n",
                task_id
            );
            return;
        }

        retry_manager
            .record_attempt(&task_id, peer_id.as_deref().unwrap_or("unknown"), error)
            .await;

        let attempt_number = retry_manager.attempts(&task_id).await;
        let backoff = retry_manager.backoff_duration(&task_id).await;
        println!(
            "[retry] task {} failed, retrying in {:?} (attempt {})\n",
            task_id, backoff, attempt_number
        );

        tokio::time::sleep(backoff).await;
        connect_to_node(
            target,
            node_id,
            task,
            peer_id,
            tracker,
            Some(retry_manager),
        )
        .await;
    })
}

/// Send a single newline-delimited `NodeMessage` over `stream` and wait up
/// to [`RESPONSE_TIMEOUT`] for one newline-delimited `NodeMessage` response.
///
/// Returns an error if the write fails, the response can't be parsed, the
/// peer hangs up before responding, or the timeout elapses. Extracted from
/// [`connect_to_node`] so it can be unit-tested directly.
pub async fn send_message(
    stream: TcpStream,
    message: &NodeMessage,
) -> std::io::Result<NodeMessage> {
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);

    let json = serde_json::to_string(message)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    write_half.write_all(json.as_bytes()).await?;
    write_half.write_all(b"\n").await?;
    write_half.flush().await?;

    let line = match timeout(
        RESPONSE_TIMEOUT,
        read_line_bounded(&mut reader, MAX_LINE_BYTES),
    )
    .await
    {
        Ok(res) => res?,
        Err(_) => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "timed out waiting for peer response",
            ));
        }
    };

    let line = line.ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "peer closed connection without responding",
        )
    })?;

    let response: NodeMessage = serde_json::from_str(&line)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    Ok(response)
}

/// Connect to a peer and send a file.
///
/// Opens a TCP connection, sends a [`FileTransfer`](MessageType::FileTransfer)
/// header, writes the raw file bytes, and waits for the peer's result
/// response.
///
/// # Arguments
///
/// * `target` — `ip:port` of the receiving peer
/// * `node_id` — this node's identifier (included in the message envelope)
/// * `path` — path to the file on disk
///
/// # Returns
///
/// The [`TaskResult`] sent back by the peer, describing whether the
/// transfer succeeded.
pub async fn send_file_to_peer(
    target: &str,
    node_id: &str,
    path: &Path,
) -> std::io::Result<TaskResult> {
    println!("Connecting to {} for file transfer\n", target);

    let stream = TcpStream::connect(target).await.map_err(|e| {
        eprintln!("Connection failed: {}", e);
        e
    })?;

    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);

    // Write the file payload to a buffer first so we get the metadata
    // (size, checksum) before sending anything on the wire.
    let mut file_buf: Vec<u8> = Vec::new();
    let metadata = write_file_payload(&mut file_buf, path).await?;

    // Send the FileTransfer header as a NodeMessage.
    let header = NodeMessage {
        node_id: node_id.to_string(),
        message_type: MessageType::FileTransfer(FileMetadata {
            filename: metadata.filename.clone(),
            size: metadata.size,
            checksum: metadata.checksum.clone(),
        }),
    };

    let json = serde_json::to_string(&header)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    write_half.write_all(json.as_bytes()).await?;
    write_half.write_all(b"\n").await?;
    write_half.flush().await?;

    // Write the raw file bytes.
    write_half.write_all(&file_buf).await?;
    write_half.flush().await?;

    println!("File sent ({} bytes), waiting for response\n", metadata.size);

    // Read the peer's response.
    let line = match timeout(
        RESPONSE_TIMEOUT,
        read_line_bounded(&mut reader, MAX_LINE_BYTES),
    )
    .await
    {
        Ok(res) => res?,
        Err(_) => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "timed out waiting for file transfer response",
            ));
        }
    };

    let line = line.ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "peer closed connection without responding",
        )
    })?;

    let response: NodeMessage = serde_json::from_str(&line)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;

    match response.message_type {
        MessageType::Result(result) => {
            if result.status == "completed" {
                println!(
                    "File transfer complete: saved to {}\n",
                    result.output.as_deref().unwrap_or("unknown")
                );
            } else {
                eprintln!(
                    "File transfer failed: {}\n",
                    result.output.as_deref().unwrap_or("unknown error")
                );
            }
            Ok(result)
        }
        other => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("unexpected response variant: {:?}", other),
        )),
    }
}
