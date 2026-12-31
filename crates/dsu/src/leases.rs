use crate::{Filter, Mac};
use std::net::SocketAddr;
use std::time::{Duration, Instant};

pub const MAX_CLIENTS: usize = 16;
pub const TTL: Duration = Duration::from_secs(5);

struct Lease {
    addr: SocketAddr,
    id: u32,
    renewed: Instant,
}

/// One fixed identity in slot 0 means all matching filters have the same
/// destination. Collapsing them to the newest renewal prevents duplicate sends.
#[derive(Default)]
pub struct Leases(Vec<Lease>);

impl Leases {
    fn expire(&mut self, now: Instant) {
        self.0
            .retain(|l| now.saturating_duration_since(l.renewed) < TTL);
    }

    pub fn register(&mut self, now: Instant, addr: SocketAddr, id: u32, filter: Filter, mac: Mac) {
        self.expire(now);
        self.0.retain(|l| l.addr != addr || l.id == id);
        if !filter.matches(0, mac) {
            return;
        }
        if let Some(l) = self.0.iter_mut().find(|l| l.addr == addr) {
            l.renewed = now;
        } else if self.0.len() < MAX_CLIENTS {
            self.0.push(Lease {
                addr,
                id,
                renewed: now,
            });
        }
    }

    /// Reuse the caller's allocation and release any lock before sending.
    pub fn destinations(&mut self, now: Instant, out: &mut Vec<SocketAddr>) {
        self.expire(now);
        out.clear();
        out.extend(self.0.iter().map(|l| l.addr));
    }
}
