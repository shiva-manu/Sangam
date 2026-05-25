//! Sangam — wireless peer-to-peer distributed compute mesh.
//!
//! This library exposes the core building blocks (discovery, networking,
//! models, tasks, utils) so that the `sangam` binary, integration tests,
//! and external consumers (e.g. the Tauri desktop app) can drive the same
//! runtime without duplicating wiring code.

pub mod cli;
pub mod config;
pub mod discovery;
pub mod logging;
pub mod metrics;
pub mod models;
pub mod networking;
pub mod peers;
pub mod scheduler;
pub mod tasks;
pub mod utils;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use uuid::Uuid;

use crate::config::Config;
use crate::discovery::mdns::start_discovery;
use crate::logging::LogBus;
use crate::networking::client::connect_to_node;
use crate::networking::server::start_tcp_server;
use crate::peers::PeerRegistry;
use crate::scheduler::{Scheduler, SchedulerStrategy};
use crate::tasks::TaskQueue;
use crate::tasks::retry::{RetryManager, RetryPolicy};
use crate::tasks::task::{Task, TaskType};
use crate::tasks::tracker::TaskTracker;

/// Default TCP port the runtime listens on for peer messages.
pub const DEFAULT_PORT: u16 = 8080;

/// Errors that can prevent the runtime from starting up cleanly.
#[derive(Debug, thiserror::Error)]
pub enum RuntimeError {
    #[error("failed to determine local IP address: {0}")]
    NoLocalIp(#[from] local_ip_address::Error),
    #[error("server task failed: {0}")]
    ServerJoin(#[from] tokio::task::JoinError),
}

/// Run the Sangam runtime until `shutdown` is flipped to `true`.
///
/// This is the single entry point used by both the headless `sangam`
/// binary and the Tauri desktop shell. The caller owns the shutdown flag
/// so it can wire it to whatever signal source it prefers (Ctrl-C in the
/// CLI, a "Stop" button in the GUI, etc.).
///
/// The caller also owns the [`PeerRegistry`] so that read-only consumers
/// (Tauri commands, telemetry exporters, future CLI subcommands) can
/// query the live peer list while the runtime drives writes from the
/// discovery loop.
///
/// `logs` is a shared sink for structured runtime events. Pass a fresh
/// `LogBus::with_defaults()` when you don't need to consume the stream
/// (e.g. the headless CLI).
///
/// `tasks` is a shared lifecycle tracker for every task that flows
/// through the runtime — both the ones we send and the ones peers send
/// to us. The dashboard reads from it via `get_tasks`.
pub async fn run(
    config: Config,
    shutdown: Arc<AtomicBool>,
    peers: Arc<PeerRegistry>,
    logs: Arc<LogBus>,
    tasks: Arc<TaskTracker>,
    task_queue: Arc<TaskQueue>,
) -> Result<(), RuntimeError> {
    let node_id = Uuid::new_v4().to_string();
    let local_ip = local_ip_address::local_ip()?;
    let port = config.network.port;

    logs.info(
        "runtime",
        format!(
            "Sangam runtime starting (node {}, listening on {}:{})",
            short_id(&node_id),
            local_ip,
            port
        ),
    )
    .await;

    let server_handle = tokio::spawn(start_tcp_server(port, tasks.clone()));

    let scheduler = Arc::new(Scheduler::new(
        peers.clone(),
        tasks.clone(),
        SchedulerStrategy::MostCapable,
    ));

    let retry_manager = Arc::new(RetryManager::new(RetryPolicy::default()));

    // Queue worker: pops tasks from the priority queue and dispatches
    // them to the target peer. Runs until the runtime shuts down.
    let worker_queue = task_queue.clone();
    let worker_tracker = tasks.clone();
    let worker_retry = retry_manager.clone();
    let worker_shutdown = shutdown.clone();
    let queue_handle = tokio::spawn(async move {
        while !worker_shutdown.load(Ordering::Relaxed) {
            if let Some(qt) = worker_queue.pop().await {
                connect_to_node(
                    qt.target,
                    qt.node_id,
                    qt.task,
                    qt.peer_id,
                    worker_tracker.clone(),
                    Some(worker_retry.clone()),
                )
                .await;
            } else {
                tokio::time::sleep(tokio::time::Duration::from_millis(50)).await;
            }
        }
    });

    let demo_task = Task {
        task_id: "demo-sum-001".to_string(),
        task_type: TaskType::Sum,
        numbers: vec![1.0, 2.0, 3.0, 4.0, 5.0],
        priority: crate::tasks::task::Priority::Normal,
        command: None,
    };

    start_discovery(
        node_id,
        local_ip,
        port,
        shutdown.clone(),
        demo_task,
        peers,
        logs.clone(),
        task_queue,
        scheduler,
    )
    .await;

    logs.info("runtime", "Sangam runtime shutting down").await;

    server_handle.abort();
    queue_handle.abort();
    match server_handle.await {
        Ok(()) => Ok(()),
        Err(e) if e.is_cancelled() => Ok(()),
        Err(e) => Err(RuntimeError::ServerJoin(e)),
    }
}

/// First 8 chars of a node UUID — short enough for log lines, still
/// unique enough at typical mesh sizes.
fn short_id(node_id: &str) -> &str {
    node_id.get(..8).unwrap_or(node_id)
}

/// Convenience helper: spawn a Tokio task that flips `shutdown` on Ctrl-C.
///
/// Used by the binary; GUIs typically wire their own stop button instead.
pub fn install_ctrl_c_handler(shutdown: Arc<AtomicBool>) {
    tokio::spawn(async move {
        if let Err(e) = tokio::signal::ctrl_c().await {
            eprintln!("Failed to install Ctrl-C handler: {}", e);
            return;
        }
        println!("\n[Sangam] Received Ctrl-C, shutting down gracefully...");
        shutdown.store(true, Ordering::Relaxed);
    });
}
