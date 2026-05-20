use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "sangam", about = "Sangam \u{2014} P2P compute mesh", version)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Subcommand)]
pub enum Commands {
    /// Start the Sangam runtime (default behavior)
    Run {
        /// Port to listen on
        #[arg(short, long, default_value_t = 8080)]
        port: u16,
    },
    /// Submit a task to a specific peer
    Submit {
        /// Target peer address (ip:port)
        #[arg(short, long)]
        target: String,
        /// Task type: "sum"
        #[arg(short = 'T', long, default_value = "sum")]
        task_type: String,
        /// Numbers to sum (comma-separated)
        #[arg(short, long)]
        numbers: Option<String>,
    },
    /// Show version and system info
    Info,
    /// Send a file to a peer
    Send {
        /// Target peer address (ip:port)
        #[arg(short, long)]
        target: String,
        /// Path to the file to send
        #[arg(short, long)]
        file: String,
    },
}
