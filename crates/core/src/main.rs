use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use clap::Parser;

use std::path::Path;

use sangam_core::cli::{Cli, Commands};
use sangam_core::config;
use sangam_core::logging::LogBus;
use sangam_core::models::message::{MessageType, NodeMessage};
use sangam_core::networking::client::{send_file_to_peer, send_message};
use sangam_core::peers::PeerRegistry;
use sangam_core::tasks::TaskQueue;
use sangam_core::tasks::task::{Task, TaskType};
use sangam_core::tasks::tracker::TaskTracker;
use sangam_core::utils::banner::show_banner;
use sangam_core::utils::sysinfo::NodeSpecs;
use sangam_core::{install_ctrl_c_handler, run};

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();

    match cli.command {
        Some(Commands::Submit {
            target,
            task_type,
            numbers,
        }) => run_submit(target, task_type, numbers).await,
        Some(Commands::Info) => {
            run_info();
            ExitCode::SUCCESS
        }
        Some(Commands::Send { target, file }) => run_send(target, file).await,
        Some(Commands::Run { port }) => run_runtime(Some(port)).await,
        None => run_runtime(None).await,
    }
}

async fn run_runtime(port_override: Option<u16>) -> ExitCode {
    show_banner();

    let mut cfg = config::load(&config::default_path()).unwrap_or_else(|e| {
        eprintln!(
            "[Sangam] Warning: failed to load config: {}; using defaults",
            e
        );
        config::Config::default()
    });
    if let Some(port) = port_override {
        cfg.network.port = port;
    }

    let shutdown = Arc::new(AtomicBool::new(false));
    let peers = Arc::new(PeerRegistry::new());
    let logs = Arc::new(LogBus::with_defaults());
    let tasks = Arc::new(TaskTracker::new());
    let task_queue = Arc::new(TaskQueue::new());
    install_ctrl_c_handler(shutdown.clone());

    match run(cfg, shutdown, peers, logs, tasks, task_queue).await {
        Ok(()) => {
            println!("[Sangam] Bye.");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("[Sangam] Fatal: {}", e);
            ExitCode::FAILURE
        }
    }
}

async fn run_submit(target: String, task_type: String, numbers: Option<String>) -> ExitCode {
    let task_type_enum = match task_type.to_lowercase().as_str() {
        "sum" => TaskType::Sum,
        other => {
            eprintln!("Unknown task type: {}", other);
            return ExitCode::FAILURE;
        }
    };

    let nums: Vec<i32> = numbers
        .unwrap_or_else(|| "1,2,3,4,5".to_string())
        .split(',')
        .filter_map(|s| s.trim().parse().ok())
        .collect();

    let task_id = uuid::Uuid::new_v4().to_string();
    let task = Task {
        task_id: task_id.clone(),
        task_type: task_type_enum,
        numbers: nums.into_iter().map(|n| n as f64).collect(),
        priority: Default::default(),
        command: None,
    };

    let node_id = uuid::Uuid::new_v4().to_string();
    let message = NodeMessage {
        node_id,
        message_type: MessageType::Task(task),
    };

    println!("Submitting task {} to {}...", task_id, target);

    let stream = match tokio::net::TcpStream::connect(&target).await {
        Ok(s) => s,
        Err(e) => {
            eprintln!("Failed to connect to {}: {}", target, e);
            return ExitCode::FAILURE;
        }
    };

    match send_message(stream, &message).await {
        Ok(response) => {
            match serde_json::to_string_pretty(&response) {
                Ok(json) => println!("{}", json),
                Err(_) => println!("{:?}", response),
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("Communication error: {}", e);
            ExitCode::FAILURE
        }
    }
}

fn run_info() {
    show_banner();
    let specs = NodeSpecs::detect();
    println!("CPU threads : {}", specs.cpu_threads);
    println!("RAM (GiB)   : {}", specs.ram_gib);
    let ip = local_ip_address::local_ip()
        .map(|ip| ip.to_string())
        .unwrap_or_else(|_| "unavailable".to_string());
    println!("Local IP    : {}", ip);
}

async fn run_send(target: String, file: String) -> ExitCode {
    let path = Path::new(&file);
    if !path.exists() {
        eprintln!("File not found: {}", file);
        return ExitCode::FAILURE;
    }

    let node_id = uuid::Uuid::new_v4().to_string();

    println!("Sending {} to {}...", file, target);

    match send_file_to_peer(&target, &node_id, path).await {
        Ok(result) => {
            println!("Transfer result: {}", result.status);
            if let Some(output) = &result.output {
                println!("Details: {}", output);
            }
            if result.status == "completed" {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(e) => {
            eprintln!("File transfer failed: {}", e);
            ExitCode::FAILURE
        }
    }
}
