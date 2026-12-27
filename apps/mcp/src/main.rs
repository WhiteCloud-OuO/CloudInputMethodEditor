//! `cloudime-mcp-server`：通过 stdio 给外部 AI 客户端查询词库，并管理输入法配置与数据。
//!
//! stdout 只允许 MCP JSON-RPC；所有日志和启动错误走 stderr。

mod admin;
mod data;
mod server;
mod tools;
mod workspace;

use std::error::Error;
use std::path::PathBuf;

use clap::Parser;
use data::LoadOptions;
use rmcp::ServiceExt;
use server::CloudimeServer;
use tracing_subscriber::EnvFilter;
use workspace::Workspace;

/// 云朵输入法 MCP Server。
#[derive(Debug, Parser)]
#[command(
    version,
    about = "云朵输入法的 stdio MCP Server：查询词库与拼音，管理配置、词库、短语、词典与输入方案"
)]
struct Args {
    /// 覆盖主词库路径；没同时给 --word-bank 时不加载第三方词库。
    #[arg(long)]
    dict: Option<PathBuf>,

    /// 覆盖 WordBank 目录，目录下的第三方词库会一起加载。
    #[arg(long)]
    word_bank: Option<PathBuf>,

    /// 覆盖安装目录（WordBank、InputSchemes、Phrases 等所在的随包根）。
    #[arg(long)]
    root: Option<PathBuf>,

    /// 覆盖用户数据目录（缺省 %APPDATA%\CloudIME，配置文件在这里）。
    #[arg(long)]
    user_dir: Option<PathBuf>,

    /// 覆盖用户本地词典目录（缺省 %LOCALAPPDATA%\CloudIME\LocalDictionary）。
    #[arg(long)]
    local_dictionary_dir: Option<PathBuf>,

    /// 与正在运行的输入法服务交互的命名管道名（缺省 \\.\pipe\cloudime）。
    #[arg(long)]
    pipe_name: Option<String>,

    /// 加载主词库的生僻字 / 生僻词组。
    #[arg(long)]
    include_rare: bool,

    /// 只查主词库，不加载第三方词库。
    #[arg(long)]
    no_extras: bool,
}

#[tokio::main]
async fn main() {
    init_logging();
    let args = Args::parse();
    if let Err(error) = run(args).await {
        eprintln!("cloudime-mcp-server: {error}");
        std::process::exit(1);
    }
}

async fn run(args: Args) -> Result<(), Box<dyn Error>> {
    let workspace = Workspace::resolve(
        args.root.clone(),
        args.user_dir,
        args.local_dictionary_dir,
        args.word_bank.clone(),
        args.pipe_name,
    );
    let load_options = LoadOptions {
        dict: args.dict,
        word_bank: args.word_bank,
        root: args.root,
        include_rare: args.include_rare,
        no_extras: args.no_extras,
    };
    let loaded = data::load(&load_options)?;
    let server = CloudimeServer::new(loaded.engine, loaded.info, workspace, load_options);
    let service = server.serve(rmcp::transport::stdio()).await?;
    service.waiting().await?;
    Ok(())
}

fn init_logging() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(false)
        .with_writer(std::io::stderr)
        .try_init();
}
