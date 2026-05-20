//! Task definition module.
//!
//! This module defines the core [`Task`] struct and [`TaskType`] enum used throughout
//! the Sangam P2P compute mesh. Tasks represent units of work that can be distributed
//! across peer nodes in the network.

use serde::{Deserialize, Serialize};

/// Represents the priority of a task.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Priority {
    Low = 0,
    Normal = 1,
    High = 2,
    Critical = 3,
}

impl Default for Priority {
    fn default() -> Self {
        Self::Normal
    }
}

/// Represents the type of computation a task should perform.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum TaskType {
    /// Compute the sum of a list of numbers
    Sum,
    /// Compute the average of a list of numbers
    Average,
    /// Find the maximum value in a list of numbers
    Max,
    /// Find the minimum value in a list of numbers
    Min,
    /// Execute a shell command
    Shell,
}

/// A task that can be distributed and executed across the P2P compute mesh.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Task {
    /// Globally unique identifier for this task instance.
    pub task_id: String,
    /// The type of computation to perform
    pub task_type: TaskType,
    /// The input numbers for mathematical operations
    #[serde(default)]
    pub numbers: Vec<f64>,
    /// The priority of the task
    #[serde(default)]
    pub priority: Priority,
    /// The shell command to execute (only used with TaskType::Shell)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
}

impl Eq for Task {}

#[cfg(test)]
mod tests {
    use super::*;

    /// Verifies that a Task can be serialized to JSON and deserialized back
    /// without data loss, ensuring network transmission reliability.
    #[test]
    fn task_roundtrips_through_json() {
        let task = Task {
            task_id: "abc-123".to_string(),
            task_type: TaskType::Sum,
            numbers: vec![1.0, 2.0, 3.0],
            priority: Priority::Normal,
            command: None,
        };

        let json = serde_json::to_string(&task).unwrap();
        let deserialized: Task = serde_json::from_str(&json).unwrap();

        assert_eq!(task, deserialized);
    }

    /// Verifies that a Shell task can be serialized and deserialized correctly.
    #[test]
    fn shell_task_roundtrips_through_json() {
        let task = Task {
            task_id: "abc-123".to_string(),
            task_type: TaskType::Shell,
            numbers: vec![],
            priority: Priority::High,
            command: Some("echo hello".to_string()),
        };

        let json = serde_json::to_string(&task).unwrap();
        let deserialized: Task = serde_json::from_str(&json).unwrap();

        assert_eq!(task, deserialized);
    }

    /// Verifies that a Shell task without a command field deserializes with defaults.
    #[test]
    fn shell_task_without_command_deserializes() {
        let json = r#"{"task_id":"abc-123","task_type":"Shell"}"#;
        let task: Task = serde_json::from_str(json).unwrap();

        assert_eq!(task.task_id, "abc-123");
        assert_eq!(task.task_type, TaskType::Shell);
        assert_eq!(task.numbers, vec![] as Vec<f64>);
        assert_eq!(task.priority, Priority::Normal);
        assert_eq!(task.command, None);
    }
}
