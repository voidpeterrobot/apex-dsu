//! Single-pad Cemuhook v1001 wire format and leases. No I/O or global clock.
#![forbid(unsafe_code)]

mod leases;
mod wire;
pub use leases::{Leases, MAX_CLIENTS, TTL};
pub use wire::*;
