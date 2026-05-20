use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use crate::peers::Peer;
use crate::peers::registry::{PeerRegistry, PeerStatus};
use crate::tasks::tracker::{TaskStatus, TaskTracker};

/// Strategy used by the scheduler to pick the next peer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchedulerStrategy {
    /// Cycle through online peers in order.
    RoundRobin,
    /// Pick the peer with the fewest currently-running tasks.
    LeastLoaded,
    /// Pick the peer with the highest capability score
    /// (cpu_threads * ram_gib).
    MostCapable,
}

/// Resource-aware scheduler that picks the best peer for task dispatch.
pub struct Scheduler {
    peers: Arc<PeerRegistry>,
    tasks: Arc<TaskTracker>,
    strategy: SchedulerStrategy,
    round_robin_idx: AtomicUsize,
}

impl Scheduler {
    /// Create a new scheduler with the given peer registry, task tracker, and
    /// scheduling strategy.
    pub fn new(
        peers: Arc<PeerRegistry>,
        tasks: Arc<TaskTracker>,
        strategy: SchedulerStrategy,
    ) -> Self {
        Self {
            peers,
            tasks,
            strategy,
            round_robin_idx: AtomicUsize::new(0),
        }
    }

    /// Pick the best online peer according to the configured strategy.
    pub async fn pick_peer(&self) -> Option<Peer> {
        let online_peers = self.online_peers().await;
        self.select_peer(&online_peers).await
    }

    /// Pick the best online peer, excluding the given peer IDs.
    pub async fn pick_peer_excluding(&self, exclude: &[String]) -> Option<Peer> {
        let online_peers: Vec<Peer> = self
            .online_peers()
            .await
            .into_iter()
            .filter(|p| !exclude.contains(&p.id))
            .collect();
        self.select_peer(&online_peers).await
    }

    /// Return all online peers from the registry.
    async fn online_peers(&self) -> Vec<Peer> {
        self.peers
            .list()
            .await
            .into_iter()
            .filter(|p| p.status == PeerStatus::Online)
            .collect()
    }

    /// Apply the scheduling strategy over the given candidate list.
    async fn select_peer(&self, candidates: &[Peer]) -> Option<Peer> {
        if candidates.is_empty() {
            return None;
        }

        match self.strategy {
            SchedulerStrategy::RoundRobin => {
                let idx = self.round_robin_idx.fetch_add(1, Ordering::Relaxed);
                let pick = idx % candidates.len();
                Some(candidates[pick].clone())
            }
            SchedulerStrategy::LeastLoaded => {
                let all_tasks = self.tasks.list().await;
                // Count running tasks per peer
                let mut load: std::collections::HashMap<String, usize> =
                    std::collections::HashMap::new();
                for task in &all_tasks {
                    if task.status == TaskStatus::Running {
                        if let Some(ref peer_id) = task.peer_id {
                            *load.entry(peer_id.clone()).or_insert(0) += 1;
                        }
                    }
                }
                candidates
                    .iter()
                    .min_by_key(|p| load.get(&p.id).copied().unwrap_or(0))
                    .cloned()
            }
            SchedulerStrategy::MostCapable => candidates
                .iter()
                .max_by_key(|p| {
                    let cpu = p.cpu_threads.unwrap_or(1) as u64;
                    let ram = p.ram_gib.unwrap_or(1) as u64;
                    cpu * ram
                })
                .cloned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::peers::{OFFLINE_AFTER, PeerRegistry};
    use crate::tasks::tracker::TaskTracker;

    async fn add_peer(registry: &PeerRegistry, id: &str, cpu: Option<u32>, ram: Option<u64>) {
        registry.upsert(
            id,
            id,
            "127.0.0.1:8000".parse().unwrap(),
            cpu,
            ram,
        ).await;
    }

    #[tokio::test]
    async fn most_capable_picks_highest_score() {
        let registry = Arc::new(PeerRegistry::new());
        let tracker = Arc::new(TaskTracker::new());

        // Peer A: 2 * 4 = 8
        add_peer(&registry, "a", Some(2), Some(4)).await;
        // Peer B: 8 * 16 = 128  <-- highest
        add_peer(&registry, "b", Some(8), Some(16)).await;
        // Peer C: 4 * 8 = 32
        add_peer(&registry, "c", Some(4), Some(8)).await;

        let scheduler = Scheduler::new(
            registry,
            tracker,
            SchedulerStrategy::MostCapable,
        );

        let picked = scheduler.pick_peer().await.expect("should pick a peer");
        assert_eq!(picked.id, "b");
    }

    #[tokio::test]
    async fn pick_peer_returns_none_when_no_online_peers() {
        let registry = Arc::new(PeerRegistry::new());
        let tracker = Arc::new(TaskTracker::new());

        // Insert a peer and force it offline
        add_peer(&registry, "x", Some(4), Some(8)).await;
        registry.set_last_seen_for_testing("x", std::time::Instant::now() - OFFLINE_AFTER - std::time::Duration::from_secs(1)).await;

        let scheduler = Scheduler::new(
            registry,
            tracker,
            SchedulerStrategy::RoundRobin,
        );

        assert!(scheduler.pick_peer().await.is_none());
    }

    #[tokio::test]
    async fn pick_peer_excluding_skips_excluded() {
        let registry = Arc::new(PeerRegistry::new());
        let tracker = Arc::new(TaskTracker::new());

        // Peer A: highest score 128
        add_peer(&registry, "a", Some(8), Some(16)).await;
        // Peer B: score 32
        add_peer(&registry, "b", Some(4), Some(8)).await;
        // Peer C: score 8
        add_peer(&registry, "c", Some(2), Some(4)).await;

        let scheduler = Scheduler::new(
            registry,
            tracker,
            SchedulerStrategy::MostCapable,
        );

        // Exclude the most capable peer
        let picked = scheduler
            .pick_peer_excluding(&["a".to_string()])
            .await
            .expect("should pick a peer");
        assert_eq!(picked.id, "b");
    }
}
