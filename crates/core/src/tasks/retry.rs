use std::collections::HashMap;
use std::time::Duration;
use tokio::sync::RwLock;

/// Policy controlling retry behavior.
#[derive(Debug, Clone)]
pub struct RetryPolicy {
    pub max_retries: u32,
    pub backoff_base_ms: u64,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_retries: 3,
            backoff_base_ms: 1000,
        }
    }
}

/// Per-task retry state.
#[derive(Debug, Clone)]
pub struct RetryState {
    pub task_id: String,
    pub attempts: u32,
    pub tried_peers: Vec<String>,
    pub last_error: Option<String>,
}

/// Manages retry state for all tasks.
pub struct RetryManager {
    policy: RetryPolicy,
    states: RwLock<HashMap<String, RetryState>>,
}

impl RetryManager {
    pub fn new(policy: RetryPolicy) -> Self {
        Self {
            policy,
            states: RwLock::new(HashMap::new()),
        }
    }

    /// Returns true if this task has retries remaining.
    ///
    /// Semantics: `attempts < max_retries`. A task with no recorded
    /// state is treated as `attempts == 0`, so `should_retry` returns
    /// `true` only when the policy allows at least one retry.
    pub async fn should_retry(&self, task_id: &str) -> bool {
        let states = self.states.read().await;
        let attempts = states.get(task_id).map(|s| s.attempts).unwrap_or(0);
        attempts < self.policy.max_retries
    }

    /// Record an attempt for the given task on the given peer.
    pub async fn record_attempt(&self, task_id: &str, peer_id: &str, error: Option<String>) {
        let mut states = self.states.write().await;
        let state = states
            .entry(task_id.to_string())
            .or_insert_with(|| RetryState {
                task_id: task_id.to_string(),
                attempts: 0,
                tried_peers: Vec::new(),
                last_error: None,
            });
        state.attempts += 1;
        if !state.tried_peers.contains(&peer_id.to_string()) {
            state.tried_peers.push(peer_id.to_string());
        }
        state.last_error = error;
    }

    /// Get peers that have already been tried for this task.
    pub async fn get_excluded_peers(&self, task_id: &str) -> Vec<String> {
        let states = self.states.read().await;
        states
            .get(task_id)
            .map(|s| s.tried_peers.clone())
            .unwrap_or_default()
    }

    /// Number of attempts recorded for this task. Returns 0 if no
    /// attempts have been recorded.
    pub async fn attempts(&self, task_id: &str) -> u32 {
        let states = self.states.read().await;
        states.get(task_id).map(|s| s.attempts).unwrap_or(0)
    }

    /// Compute backoff duration: backoff_base_ms * 2^attempts.
    pub async fn backoff_duration(&self, task_id: &str) -> Duration {
        let states = self.states.read().await;
        let attempts = states.get(task_id).map(|s| s.attempts).unwrap_or(0);
        Duration::from_millis(self.policy.backoff_base_ms * 2u64.saturating_pow(attempts))
    }

    /// Clear retry state for a task (e.g. after success).
    pub async fn clear(&self, task_id: &str) {
        self.states.write().await.remove(task_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_manager(max_retries: u32, backoff_base_ms: u64) -> RetryManager {
        RetryManager::new(RetryPolicy {
            max_retries,
            backoff_base_ms,
        })
    }

    #[tokio::test]
    async fn should_retry_true_when_under_limit() {
        let mgr = make_manager(3, 100);
        // No attempts yet — should retry.
        assert!(mgr.should_retry("task-1").await);

        // Record fewer attempts than the limit.
        mgr.record_attempt("task-1", "peer-a", Some("timeout".into()))
            .await;
        assert!(mgr.should_retry("task-1").await); // 1 < 3

        mgr.record_attempt("task-1", "peer-b", Some("timeout".into()))
            .await;
        assert!(mgr.should_retry("task-1").await); // 2 < 3
    }

    #[tokio::test]
    async fn should_retry_false_after_max_attempts() {
        let mgr = make_manager(2, 100);

        mgr.record_attempt("task-1", "peer-a", Some("err".into()))
            .await;
        mgr.record_attempt("task-1", "peer-b", Some("err".into()))
            .await;

        // 2 attempts == max_retries(2), so no more retries.
        assert!(!mgr.should_retry("task-1").await);
    }

    #[tokio::test]
    async fn backoff_increases_exponentially() {
        let mgr = make_manager(5, 100);

        // 0 attempts => 100 * 2^0 = 100ms
        assert_eq!(
            mgr.backoff_duration("task-1").await,
            Duration::from_millis(100)
        );

        mgr.record_attempt("task-1", "peer-a", None).await;
        // 1 attempt => 100 * 2^1 = 200ms
        assert_eq!(
            mgr.backoff_duration("task-1").await,
            Duration::from_millis(200)
        );

        mgr.record_attempt("task-1", "peer-b", None).await;
        // 2 attempts => 100 * 2^2 = 400ms
        assert_eq!(
            mgr.backoff_duration("task-1").await,
            Duration::from_millis(400)
        );

        mgr.record_attempt("task-1", "peer-c", None).await;
        // 3 attempts => 100 * 2^3 = 800ms
        assert_eq!(
            mgr.backoff_duration("task-1").await,
            Duration::from_millis(800)
        );
    }

    #[tokio::test]
    async fn excluded_peers_accumulate() {
        let mgr = make_manager(5, 100);

        // No state yet — empty list.
        assert!(mgr.get_excluded_peers("task-1").await.is_empty());

        mgr.record_attempt("task-1", "peer-a", None).await;
        assert_eq!(
            mgr.get_excluded_peers("task-1").await,
            vec!["peer-a".to_string()]
        );

        mgr.record_attempt("task-1", "peer-b", None).await;
        let excluded = mgr.get_excluded_peers("task-1").await;
        assert_eq!(excluded.len(), 2);
        assert!(excluded.contains(&"peer-a".to_string()));
        assert!(excluded.contains(&"peer-b".to_string()));

        // Recording the same peer again should not duplicate it.
        mgr.record_attempt("task-1", "peer-a", None).await;
        assert_eq!(mgr.get_excluded_peers("task-1").await.len(), 2);
    }

    #[tokio::test]
    async fn clear_removes_state() {
        let mgr = make_manager(3, 100);

        mgr.record_attempt("task-1", "peer-a", Some("fail".into()))
            .await;
        assert!(!mgr.get_excluded_peers("task-1").await.is_empty());

        mgr.clear("task-1").await;

        // After clearing, state is gone — should_retry returns true, excluded peers empty.
        assert!(mgr.should_retry("task-1").await);
        assert!(mgr.get_excluded_peers("task-1").await.is_empty());
        // Backoff resets to base (2^0).
        assert_eq!(
            mgr.backoff_duration("task-1").await,
            Duration::from_millis(100)
        );
    }

    /// `should_retry` queries the budget without mutating state, so the
    /// caller (schedule_retry) can decide *before* recording an attempt.
    #[tokio::test]
    async fn should_retry_does_not_mutate_state() {
        let mgr = make_manager(3, 100);
        assert_eq!(mgr.attempts("t").await, 0);
        assert!(mgr.should_retry("t").await);
        assert!(mgr.should_retry("t").await);
        assert!(mgr.should_retry("t").await);
        assert_eq!(
            mgr.attempts("t").await,
            0,
            "should_retry must be a pure read"
        );
    }

    /// Regression: with max_retries = 0 the policy is "never retry";
    /// the previous `match` arm returned true for unknown tasks, which
    /// silently flipped a strict policy into "retry once".
    #[tokio::test]
    async fn should_retry_false_when_policy_is_zero() {
        let mgr = make_manager(0, 100);
        assert!(!mgr.should_retry("never-tried").await);
    }

    /// End-to-end of the schedule_retry pattern: caller checks the
    /// budget, then records the attempt. With `max_retries = 3` we get
    /// exactly 3 retries — not 2 (the prior off-by-one).
    #[tokio::test]
    async fn check_then_record_yields_exactly_max_retries_attempts() {
        let mgr = make_manager(3, 100);
        let mut allowed = 0;
        for i in 0..10 {
            if !mgr.should_retry("t").await {
                break;
            }
            mgr.record_attempt("t", &format!("peer-{}", i), None).await;
            allowed += 1;
        }
        assert_eq!(allowed, 3, "max_retries = 3 should permit 3 retries");
        assert_eq!(mgr.attempts("t").await, 3);
        assert!(!mgr.should_retry("t").await);
    }
}
