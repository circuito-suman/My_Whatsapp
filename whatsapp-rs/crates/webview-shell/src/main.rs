//! Native Linux `WhatsApp` Desktop client entry point (`whatsapp-desktop`).

#![deny(unsafe_op_in_unsafe_fn)]
#![warn(clippy::pedantic)]

mod app;
mod dialogs;
mod popout;
mod scheme;
mod scripts;

use anyhow::Result;
use app::{AppEvent, run_desktop_shell};
use clap::Parser;
use std::path::PathBuf;
use std::sync::Arc;
use tao::event_loop::EventLoopBuilder;
use tokio::sync::mpsc;
use whatsapp_core::settings::SettingsStore;
use whatsapp_core::system::SystemEnvInfo;
use whatsapp_ipc::{SingleInstanceServer, default_socket_path, try_notify_existing_instance};
use whatsapp_mpris::MprisController;
use whatsapp_portal_share::watch_system_theme;

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[derive(Debug, Parser)]
#[command(
    name = "whatsapp-desktop",
    version = env!("CARGO_PKG_VERSION"),
    about = "Fast, native Linux WhatsApp Desktop client (Rust + WebKitGTK)"
)]
struct Cli {
    /// Start minimized to the system tray.
    #[arg(long)]
    minimized: bool,

    /// Override the single-instance Unix socket path (used for isolated testing).
    #[arg(long)]
    socket_path: Option<PathBuf>,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let env_info = SystemEnvInfo::detect();

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;

    let socket_path = cli.socket_path.unwrap_or_else(default_socket_path);
    if rt.block_on(try_notify_existing_instance(&socket_path))? {
        return Ok(());
    }

    let (_ipc_handle, mut ipc_rx) = {
        let _guard = rt.enter();
        let server = SingleInstanceServer::bind(socket_path)?;
        let (tx, rx) = mpsc::unbounded_channel();
        let handle = server.spawn_loop(tx);
        (handle, rx)
    };

    let (mpris_tx, mut mpris_rx) = mpsc::unbounded_channel();
    let mpris = Arc::new(rt.block_on(MprisController::connect_or_offline(mpris_tx)));

    let settings_store = SettingsStore::default_store();
    let settings = settings_store.load().unwrap_or_default();

    let event_loop = EventLoopBuilder::<AppEvent>::with_user_event().build();

    // Forward IPC commands into event loop
    let proxy_ipc = event_loop.create_proxy();
    rt.spawn(async move {
        while let Some(cmd) = ipc_rx.recv().await {
            if proxy_ipc.send_event(AppEvent::Ipc(cmd)).is_err() {
                break;
            }
        }
    });

    // Forward MPRIS commands into event loop
    let proxy_mpris = event_loop.create_proxy();
    rt.spawn(async move {
        while let Some(cmd) = mpris_rx.recv().await {
            if proxy_mpris.send_event(AppEvent::Mpris(cmd)).is_err() {
                break;
            }
        }
    });

    // Subscribe to desktop portal dark/light theme changes
    let (theme_tx, mut theme_rx) = mpsc::unbounded_channel();
    rt.spawn(async move {
        let _ = watch_system_theme(theme_tx).await;
    });
    let proxy_theme = event_loop.create_proxy();
    rt.spawn(async move {
        while let Some(dark) = theme_rx.recv().await {
            if proxy_theme
                .send_event(AppEvent::SystemThemeChanged(dark))
                .is_err()
            {
                break;
            }
        }
    });

    let rt_handle = rt.handle().clone();
    std::thread::Builder::new()
        .name("tokio-runtime".into())
        .spawn(move || {
            rt.block_on(std::future::pending::<()>());
        })?;

    let _ = env_info;
    run_desktop_shell(
        event_loop,
        rt_handle,
        settings_store,
        &settings,
        cli.minimized,
        mpris,
    )
}
