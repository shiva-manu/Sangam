use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::Mutex;

use super::task::Task;

/// Wrapper that pairs a [`Task`] with its dispatch metadata so the
/// priority queue can order by priority while preserving the target
/// peer and sender identity needed by `connect_to_node`.
#[derive(Debug, Clone)]
pub struct QueuedTask {
    pub task: Task,
    pub target: String,
    pub node_id: String,
    pub peer_id: Option<String>,
}

/// Heap entry — carries the task plus the wall-clock time it was
/// enqueued so same-priority tasks dequeue in FIFO order.
#[derive(Debug, Clone)]
struct QueueEntry {
    queued_task: QueuedTask,
    enqueued_at_ms: u64,
}

impl Eq for QueueEntry {}

impl PartialEq for QueueEntry {
    fn eq(&self, other: &Self) -> bool {
        self.queued_task.task.priority == other.queued_task.task.priority
            && self.enqueued_at_ms == other.enqueued_at_ms
    }
}

impl Ord for QueueEntry {
    fn cmp(&self, other: &Self) -> Ordering {
        // Higher priority first (Critical=3 > Low=0), then FIFO
        // (earlier enqueue time first).
        self.queued_task
            .task
            .priority
            .cmp(&other.queued_task.task.priority)
            .then_with(|| other.enqueued_at_ms.cmp(&self.enqueued_at_ms))
    }
}

impl PartialOrd for QueueEntry {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Priority queue of [`QueuedTask`]s backed by a `BinaryHeap`.
///
/// Higher-priority tasks (Critical > High > Normal > Low) are popped
/// first. Within the same priority, tasks are returned in FIFO order.
pub struct TaskQueue {
    heap: Mutex<BinaryHeap<QueueEntry>>,
}

impl TaskQueue {
    pub fn new() -> Self {
        Self {
            heap: Mutex::new(BinaryHeap::new()),
        }
    }

    /// Enqueue a task. The priority is read from `task.priority`.
    pub async fn push(&self, queued_task: QueuedTask) {
        let enqueued_at_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        self.heap
            .lock()
            .await
            .push(QueueEntry { queued_task, enqueued_at_ms });
    }

    /// Dequeue the highest-priority task, or `None` if the queue is empty.
    pub async fn pop(&self) -> Option<QueuedTask> {
        self.heap.lock().await.pop().map(|e| e.queued_task)
    }

    pub async fn len(&self) -> usize {
        self.heap.lock().await.len()
    }

    pub async fn is_empty(&self) -> bool {
        self.heap.lock().await.is_empty()
    }
}

impl Default for TaskQueue {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::task::{Priority, TaskType};

    fn make_queued(id: &str, priority: Priority) -> QueuedTask {
        QueuedTask {
            task: Task {
                task_id: id.to_string(),
                task_type: TaskType::Sum,
                numbers: vec![1.0],
                priority,
                command: None,
            },
            target: "127.0.0.1:8080".to_string(),
            node_id: "test-node".to_string(),
            peer_id: None,
        }
    }

    #[tokio::test]
    async fn critical_pops_before_normal() {
        let q = TaskQueue::new();
        q.push(make_queued("normal", Priority::Normal)).await;
        q.push(make_queued("critical", Priority::Critical)).await;
        assert_eq!(q.pop().await.unwrap().task.task_id, "critical");
        assert_eq!(q.pop().await.unwrap().task.task_id, "normal");
    }

    #[tokio::test]
    async fn same_priority_is_fifo() {
        let q = TaskQueue::new();
        q.push(make_queued("first", Priority::Normal)).await;
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        q.push(make_queued("second", Priority::Normal)).await;
        assert_eq!(q.pop().await.unwrap().task.task_id, "first");
        assert_eq!(q.pop().await.unwrap().task.task_id, "second");
    }

    #[tokio::test]
    async fn pop_empty_returns_none() {
        let q = TaskQueue::new();
        assert!(q.pop().await.is_none());
    }

    #[tokio::test]
    async fn preserves_target_and_peer_id() {
        let q = TaskQueue::new();
        let qt = QueuedTask {
            task: Task {
                task_id: "t1".to_string(),
                task_type: TaskType::Sum,
                numbers: vec![],
                priority: Priority::Normal,
                command: None,
            },
            target: "192.168.1.5:8080".to_string(),
            node_id: "node-abc".to_string(),
            peer_id: Some("peer-xyz".to_string()),
        };
        q.push(qt).await;
        let popped = q.pop().await.unwrap();
        assert_eq!(popped.target, "192.168.1.5:8080");
        assert_eq!(popped.node_id, "node-abc");
        assert_eq!(popped.peer_id, Some("peer-xyz".to_string()));
    }
}
