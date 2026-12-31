mod pairing;
mod web;

pub use pairing::PairingRequest;
pub use web::{Lan, Network, start_https};

pub type Error = Box<dyn std::error::Error + Send + Sync>;
