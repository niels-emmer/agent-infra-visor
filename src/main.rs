use anyhow::{anyhow, Result};
use clap::{Parser, Subcommand};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use visor::app::{build_router, build_state};
use visor::config::Config;
use visor::store::Store;

#[derive(Parser)]
#[command(
    name = "visor",
    version,
    about = "Durable approval broker for agents — human-in-the-loop consent for risky or irreversible actions"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Run the HTTP + MCP server (default).
    Serve,
    /// Probe the local health endpoint (container healthcheck).
    Healthcheck,
    /// Print the version.
    Version,
    /// Request approval via the HTTP API.
    Request {
        action: String,
        #[arg(long)]
        owner: String,
        #[arg(long)]
        reason: Option<String>,
        #[arg(long)]
        detail: Option<String>,
        #[arg(long)]
        ttl: Option<i64>,
        #[arg(long)]
        base_url: Option<String>,
    },
    /// Show one approval.
    Show {
        id: String,
        #[arg(long)]
        base_url: Option<String>,
    },
    /// List approvals.
    List {
        #[arg(long)]
        status: Option<String>,
        #[arg(long)]
        owner: Option<String>,
        #[arg(long)]
        limit: Option<u64>,
        #[arg(long)]
        base_url: Option<String>,
    },
    /// Record a decision.
    Decide {
        id: String,
        decision: String,
        #[arg(long)]
        by: String,
        #[arg(long)]
        note: Option<String>,
        #[arg(long)]
        base_url: Option<String>,
    },
    /// Cancel a pending approval.
    Cancel {
        id: String,
        #[arg(long)]
        owner: String,
        #[arg(long)]
        base_url: Option<String>,
    },
    /// Wait for a decision (polls the HTTP API).
    Await {
        id: String,
        #[arg(long)]
        timeout: Option<u64>,
        #[arg(long)]
        base_url: Option<String>,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    agent_infra_kit::cli::init_logging("visor=info,tower_http=warn");
    let cli = Cli::parse();
    match cli.command.unwrap_or(Command::Serve) {
        Command::Serve => serve(Config::from_env()?).await,
        Command::Healthcheck => {
            let port = agent_infra_kit::cli::port(8796);
            agent_infra_kit::cli::healthcheck(port)
        }
        Command::Version => {
            println!("{}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Command::Request {
            action,
            owner,
            reason,
            detail,
            ttl,
            base_url,
        } => {
            let mut body = json!({"action": action, "owner": owner});
            if let Some(r) = reason {
                body["reason"] = Value::String(r);
            }
            if let Some(d) = detail {
                body["detail"] = Value::String(d);
            }
            if let Some(ttl) = ttl {
                body["ttl_seconds"] = json!(ttl);
            }
            api_call(
                "POST",
                &format!("{}/v1/approvals", base(base_url)),
                Some(&body),
            )
        }
        Command::Show { id, base_url } => api_call(
            "GET",
            &format!("{}/v1/approvals/{}", base(base_url), percent_encode(&id)),
            None,
        ),
        Command::List {
            status,
            owner,
            limit,
            base_url,
        } => {
            let mut query: Vec<String> = Vec::new();
            if let Some(status) = status {
                query.push(format!("status={}", percent_encode(&status)));
            }
            if let Some(owner) = owner {
                query.push(format!("owner={}", percent_encode(&owner)));
            }
            if let Some(limit) = limit {
                query.push(format!("limit={limit}"));
            }
            let suffix = if query.is_empty() {
                String::new()
            } else {
                format!("?{}", query.join("&"))
            };
            api_call(
                "GET",
                &format!("{}/v1/approvals{suffix}", base(base_url)),
                None,
            )
        }
        Command::Decide {
            id,
            decision,
            by,
            note,
            base_url,
        } => {
            let mut body = json!({"decision": decision, "by": by});
            if let Some(note) = note {
                body["note"] = Value::String(note);
            }
            api_call(
                "POST",
                &format!(
                    "{}/v1/approvals/{}/decide",
                    base(base_url),
                    percent_encode(&id)
                ),
                Some(&body),
            )
        }
        Command::Cancel {
            id,
            owner,
            base_url,
        } => api_call(
            "POST",
            &format!(
                "{}/v1/approvals/{}/cancel",
                base(base_url),
                percent_encode(&id)
            ),
            Some(&json!({"owner": owner})),
        ),
        Command::Await {
            id,
            timeout,
            base_url,
        } => await_approval(&id, timeout.unwrap_or(25).clamp(1, 25), base_url),
    }
}

fn base(flag: Option<String>) -> String {
    flag.or_else(|| std::env::var("VISOR_BASE_URL").ok())
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("http://127.0.0.1:{}", agent_infra_kit::cli::port(8796)))
}

fn api_call(method: &str, url: &str, body: Option<&Value>) -> Result<()> {
    let token = agent_infra_kit::token::load_token()?;
    let resp = agent_infra_kit::simple_http::request(method, url, Some(&token), body)
        .map_err(|e| anyhow!("request failed: {e}"))?;
    println!(
        "{}",
        serde_json::to_string_pretty(&resp.body).unwrap_or(resp.text.clone())
    );
    if !(200..300).contains(&resp.status) {
        anyhow::bail!("HTTP {}", resp.status);
    }
    Ok(())
}

fn await_approval(id: &str, timeout_seconds: u64, base_url: Option<String>) -> Result<()> {
    let token = agent_infra_kit::token::load_token()?;
    let url = format!("{}/v1/approvals/{}", base(base_url), percent_encode(id));
    let deadline = std::time::Instant::now() + Duration::from_secs(timeout_seconds);
    loop {
        let resp = agent_infra_kit::simple_http::request("GET", &url, Some(&token), None)
            .map_err(|e| anyhow!("request failed: {e}"))?;
        if !(200..300).contains(&resp.status) {
            println!(
                "{}",
                serde_json::to_string_pretty(&resp.body).unwrap_or(resp.text.clone())
            );
            anyhow::bail!("HTTP {}", resp.status);
        }
        let status = resp.body["status"].as_str().unwrap_or("pending");
        if status != "pending" {
            println!(
                "{}",
                serde_json::to_string_pretty(&resp.body).unwrap_or(resp.text.clone())
            );
            return Ok(());
        }
        if std::time::Instant::now() >= deadline {
            println!(
                "{}",
                serde_json::to_string_pretty(
                    &json!({"id": id, "status": "pending", "timed_out": true})
                )
                .unwrap_or_default()
            );
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

async fn serve(cfg: Config) -> Result<()> {
    let db = agent_infra_kit::sqlite::Db::open(&cfg.db_path)?;
    let store = Arc::new(Store::with_max_pending(db, cfg.max_pending)?);
    let sweep_store = store.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(10));
        loop {
            interval.tick().await;
            match sweep_store.sweep() {
                Ok(expired) if expired > 0 => {
                    tracing::info!(expired, "expired stale approvals");
                }
                Ok(_) => {}
                Err(err) => tracing::warn!(%err, "approval sweep failed"),
            }
        }
    });

    let state = build_state(
        store,
        cfg.token.clone(),
        &cfg.public_base_url,
        cfg.ntfy_url.clone(),
        cfg.ntfy_topic.clone(),
    );
    let app = build_router(state);
    let listener = tokio::net::TcpListener::bind(&cfg.bind).await?;
    tracing::info!(bind = %cfg.bind, db = %cfg.db_path, "visor listening");
    axum::serve(listener, app)
        .with_graceful_shutdown(agent_infra_kit::http::shutdown_signal())
        .await?;
    Ok(())
}
