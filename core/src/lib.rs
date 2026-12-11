//! Everything that touches keys or money. The interface only ever calls into this crate.
mod networks;
mod password;
mod rpc;
mod signer;
mod units;
mod vault;
mod wallet;

pub use vault::vault_path;
pub use networks::{default_networks, Network};
pub use wallet::{Account, Block, NewWords, Price, Quote, SendRequest, SendResult, State, Wallet};

/// Errors are plain sentences, ready to show to the user.
pub type Result<T> = std::result::Result<T, String>;
