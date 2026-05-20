//! Task result module.
//!
//! This module defines the [`TaskResult`] struct that encapsulates the outcome
//! of executing a task in the P2P compute mesh.

use serde::{Deserialize, Serialize};

/// The result of executing a task on a peer node.
///
/// Contains the computed result value and a status indicator for
/// monitoring task completion across the mesh network.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TaskResult {
    /// Unique identifier of the task this result belongs to.
    pub task_id: String,
    /// The numerical result of the computation
    pub result: f64,
    /// The execution status (e.g., "completed", "error")
    pub status: String,
    /// The stdout/stderr output from a shell command execution
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    /// The exit code from a shell command execution
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
}

impl Eq for TaskResult {}

#[cfg(test)]
mod tests {
    use super::*;

    /// Verifies that TaskResult maintains data integrity through
    /// JSON serialization/deserialization cycles.
    #[test]
    fn result_roundtrips_through_json() {
        let result = TaskResult {
            task_id: "abc-123".to_string(),
            result: 42.0,
            status: "completed".to_string(),
            output: None,
            exit_code: None,
        };

        let json = serde_json::to_string(&result).unwrap();
        let deserialized: TaskResult = serde_json::from_str(&json).unwrap();

        assert_eq!(result, deserialized);
    }

    /// Verifies that TaskResult with shell output fields roundtrips correctly.
    #[test]
    fn result_with_output_roundtrips_through_json() {
        let result = TaskResult {
            task_id: "abc-123".to_string(),
            result: 0.0,
            status: "completed".to_string(),
            output: Some("hello world\n".to_string()),
            exit_code: Some(0),
        };

        let json = serde_json::to_string(&result).unwrap();
        let deserialized: TaskResult = serde_json::from_str(&json).unwrap();

        assert_eq!(result, deserialized);
    }
}
