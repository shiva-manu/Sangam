//! Task execution module.
//!
//! This module contains the logic for executing tasks on peer nodes.
//! It handles different [`TaskType`] variants and produces [`TaskResult`]s.

use std::time::Duration;

use super::result::TaskResult;
use super::task::{Task, TaskType};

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
                    let mut stdout = String::from_utf8_lossy(&output.stdout).to_string();
                    let stderr = String::from_utf8_lossy(&output.stderr).to_string();

                    // Truncate stdout to 64KB
                    const MAX_OUTPUT: usize = 64 * 1024;
                    if stdout.len() > MAX_OUTPUT {
                        stdout.truncate(MAX_OUTPUT);
                        stdout.push_str("\n... [truncated]");
                    }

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
}
