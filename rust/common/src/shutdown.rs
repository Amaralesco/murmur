//! SIGINT/SIGTERM handling shared by both binaries.

use tokio::signal::unix::{signal, Signal, SignalKind};

/// Listens for a request to stop. Create it once, at boot: a signal that
/// arrives while the program is busy elsewhere is held until the next `recv`.
pub struct Shutdown {
    interrupt: Signal,
    terminate: Signal,
}

impl Shutdown {
    pub fn new() -> std::io::Result<Self> {
        Ok(Self {
            interrupt: signal(SignalKind::interrupt())?,
            terminate: signal(SignalKind::terminate())?,
        })
    }

    /// Resolves once SIGINT (Ctrl-C) or SIGTERM arrives.
    pub async fn recv(&mut self) {
        tokio::select! {
            _ = self.interrupt.recv() => {}
            _ = self.terminate.recv() => {}
        }
    }
}
