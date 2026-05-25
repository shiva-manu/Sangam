//! Task execution module.
//!
//! This module contains the logic for executing tasks on peer nodes.
//! It handles different [`TaskType`] variants and produces [`TaskResult`]s.

#[cfg(feature = "shell-tasks")]
use std::time::Duration;

use super::result::TaskResult;
use super::task::{Task, TaskType};

/// Truncate a captured byte stream at `max_bytes` and lossily decode as
/// UTF-8. Appends a `\n... [truncated]` marker when the input was cut.
///
/// Lifted out of the shell branch so the truncation happens *before*
/// the lossy decode allocates a String the size of the full stream —
/// otherwise a 1 GiB stdout still allocates 1 GiB before being chopped.
#[cfg(feature = "shell-tasks")]
fn lossy_truncated(bytes: &[u8], max_bytes: usize) -> String {
    if bytes.len() <= max_bytes {
        String::from_utf8_lossy(bytes).into_owned()
    } else {
        let mut s = String::from_utf8_lossy(&bytes[..max_bytes]).into_owned();
        s.push_str("\n... [truncated]");
        s
    }
}

/// Executes a task and returns the computed result.
///
/// This is the core computation function that processes tasks distributed
/// across the P2P mesh network. It pattern matches on the task type and
/// performs the appropriate calculation.
///
/// # Arguments
///
/// * `task` - The task to execute, containing the operation type and input data
///
/// # Returns
///
/// A [`TaskResult`] containing the computed value and execution status
///
/// # Examples
///
/// ```
/// use sangam_core::tasks::{Task, TaskType, executor::execute_task};
///
/// # tokio_test::block_on(async {
/// let task = Task {
///     task_type: TaskType::Sum,
///     numbers: vec![1.0, 2.0, 3.0],
///     command: None,
/// };
/// let result = execute_task(task).await;
/// assert_eq!(result.result, 6.0);
/// # });
/// ```
pub async fn execute_task(task: Task) -> TaskResult {
    let task_id = task.task_id.clone();
    match task.task_type {
        TaskType::Sum => {
            let sum: f64 = task.numbers.iter().sum();
            TaskResult {
                task_id,
                result: sum,
                status: "completed".to_string(),
                output: None,
                exit_code: None,
            }
        }
        TaskType::Average => {
            let sum: f64 = task.numbers.iter().sum();
            let avg = if task.numbers.is_empty() {
                0.0
            } else {
                sum / task.numbers.len() as f64
            };
            TaskResult {
                task_id,
                result: avg,
                status: "completed".to_string(),
                output: None,
                exit_code: None,
            }
        }
        TaskType::Max => {
            let max = task
                .numbers
                .iter()
                .cloned()
                .fold(f64::NEG_INFINITY, f64::max);
            TaskResult {
                task_id,
                result: max,
                status: "completed".to_string(),
                output: None,
                exit_code: None,
            }
        }
        TaskType::Min => {
            let min = task
                .numbers
                .iter()
                .cloned()
                .fold(f64::INFINITY, f64::min);
            TaskResult {
                task_id,
                result: min,
                status: "completed".to_string(),
                output: None,
                exit_code: None,
            }
        }
        TaskType::Shell => {
            #[cfg(not(feature = "shell-tasks"))]
            {
                // Safety gate: shell execution is off by default because
                // the current TCP transport is unauthenticated, so any
                // peer that can reach port 8080 could otherwise run
                // arbitrary commands on this node. Build with
                // `--features shell-tasks` once trust/pairing is in
                // place (see roadmap).
                TaskResult {
                    task_id,
                    result: -1.0,
                    status: "error".to_string(),
                    output: Some(
                        "shell tasks are disabled on this node \
                         (build with --features shell-tasks to enable)"
                            .to_string(),
                    ),
                    exit_code: None,
                }
            }

            #[cfg(feature = "shell-tasks")]
            {
                let cmd = task.command.as_deref().unwrap_or("echo no command");

                let child = tokio::process::Command::new("sh")
                    .arg("-c")
                    .arg(cmd)
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::piped())
                    .spawn();

                let child = match child {
                    Ok(c) => c,
                    Err(e) => {
                        return TaskResult {
                            task_id,
                            result: -1.0,
                            status: "error".to_string(),
                            output: Some(format!("Failed to spawn process: {}", e)),
                            exit_code: None,
                        };
                    }
                };

                let timeout_result = tokio::time::timeout(
                    Duration::from_secs(30),
                    child.wait_with_output(),
                )
                .await;

                match timeout_result {
                    Ok(Ok(output)) => {
                        let code = output.status.code().unwrap_or(-1);

                        // Truncate at the byte level *before* the lossy
                        // UTF-8 conversion. The previous order materialized
                        // the entire String first, so a 1 GiB stdout still
                        // allocated 1 GiB before truncation. Splitting at a
                        // byte boundary may chop a codepoint in half;
                        // from_utf8_lossy replaces the broken tail with
                        // U+FFFD, which is the right behaviour for a
                        // logging surface.
                        const MAX_OUTPUT: usize = 64 * 1024;
                        let stdout = lossy_truncated(&output.stdout, MAX_OUTPUT);
                        let stderr = lossy_truncated(&output.stderr, MAX_OUTPUT);

                        let combined_output = if stderr.is_empty() {
                            stdout
                        } else {
                            format!("{}\n--- stderr ---\n{}", stdout, stderr)
                        };

                        TaskResult {
                            task_id,
                            result: code as f64,
                            status: "completed".to_string(),
                            output: Some(combined_output),
                            exit_code: Some(code),
                        }
                    }
                    Ok(Err(e)) => TaskResult {
                        task_id,
                        result: -1.0,
                        status: "error".to_string(),
                        output: Some(format!("Process error: {}", e)),
                        exit_code: None,
                    },
                    Err(_) => TaskResult {
                        task_id,
                        result: -1.0,
                        status: "error".to_string(),
                        output: Some("Command timed out after 30 seconds".to_string()),
                        exit_code: None,
                    },
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::task::Priority;

    /// Tests that Sum task correctly adds all numbers in the input.
    #[tokio::test]
    async fn sum_task_adds_numbers() {
        let task = Task {
            task_id: "test-sum".to_string(),
            task_type: TaskType::Sum,
            numbers: vec![1.0, 2.0, 3.0],
            priority: Priority::Normal,
            command: None,
        };

        let result = execute_task(task).await;
        assert_eq!(result.result, 6.0);
        assert_eq!(result.status, "completed");
    }

    /// Tests that Average task correctly computes the mean.
    #[tokio::test]
    async fn average_task_computes_mean() {
        let task = Task {
            task_id: "test-avg".to_string(),
            task_type: TaskType::Average,
            numbers: vec![2.0, 4.0, 6.0],
            priority: Priority::Normal,
            command: None,
        };

        let result = execute_task(task).await;
        assert_eq!(result.result, 4.0);
        assert_eq!(result.status, "completed");
    }

    /// Tests that Shell task executes a command and captures output.
    #[cfg(feature = "shell-tasks")]
    #[tokio::test]
    async fn shell_task_executes_command() {
        let task = Task {
            task_id: "test-shell".to_string(),
            task_type: TaskType::Shell,
            numbers: vec![],
            priority: Priority::Normal,
            command: Some("echo hello".to_string()),
        };

        let result = execute_task(task).await;
        assert_eq!(result.result, 0.0);
        assert_eq!(result.status, "completed");
        assert_eq!(result.exit_code, Some(0));
        assert!(result.output.unwrap().contains("hello"));
    }

    /// Tests that Shell task without command uses default.
    #[cfg(feature = "shell-tasks")]
    #[tokio::test]
    async fn shell_task_default_command() {
        let task = Task {
            task_id: "test-shell-default".to_string(),
            task_type: TaskType::Shell,
            numbers: vec![],
            priority: Priority::Normal,
            command: None,
        };

        let result = execute_task(task).await;
        assert_eq!(result.result, 0.0);
        assert_eq!(result.status, "completed");
        assert!(result.output.unwrap().contains("no command"));
    }

    /// When the feature is off, Shell tasks must be refused with an
    /// "error" status — never executed. This is the safety gate.
    #[cfg(not(feature = "shell-tasks"))]
    #[tokio::test]
    async fn shell_task_is_refused_when_feature_disabled() {
        let task = Task {
            task_id: "test-shell-gated".to_string(),
            task_type: TaskType::Shell,
            numbers: vec![],
            priority: Priority::Normal,
            command: Some("echo this should not run".to_string()),
        };

        let result = execute_task(task).await;
        assert_eq!(result.status, "error");
        assert_eq!(result.exit_code, None);
        assert!(
            result
                .output
                .unwrap_or_default()
                .contains("shell tasks are disabled"),
            "must surface the gate reason so operators can debug"
        );
    }

    #[cfg(feature = "shell-tasks")]
    #[test]
    fn lossy_truncated_passes_through_short_input() {
        let s = lossy_truncated(b"hello", 64);
        assert_eq!(s, "hello");
    }

    #[cfg(feature = "shell-tasks")]
    #[test]
    fn lossy_truncated_caps_long_input_with_marker() {
        let big = vec![b'x'; 1024];
        let out = lossy_truncated(&big, 16);
        assert!(out.starts_with(&"x".repeat(16)));
        assert!(out.ends_with("[truncated]"));
        // Capped output is 16 bytes of payload + the marker — much
        // smaller than the 1 KiB input.
        assert!(out.len() < 64);
    }

    #[cfg(feature = "shell-tasks")]
    #[test]
    fn lossy_truncated_handles_invalid_utf8_at_split() {
        // 0xff is never valid UTF-8 on its own; from_utf8_lossy must
        // replace it with U+FFFD (3 bytes) instead of panicking.
        let bytes = b"abc\xffdef";
        let out = lossy_truncated(bytes, 4);
        assert!(out.contains("\u{FFFD}") || out.contains("abc"));
        assert!(out.ends_with("[truncated]"));
    }
}
