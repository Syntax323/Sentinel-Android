/// Nodes see your address and IP, never your keys. They are tried in order.
/// To use your own (Alchemy, Infura, a local node), put its URL first.
#[derive(Clone)]
pub struct Network {
    pub id: &'static str,
    pub name: &'static str,
    pub chain_id: u64,
    pub symbol: &'static str,
    pub rpc: Vec<String>,
    pub explorer: &'static str,
    /// Chainlink's public ETH/USD contract, or None where ETH has no real value.
    pub price_feed: Option<&'static str>,
}

pub fn default_networks() -> Vec<Network> {
    let urls = |list: &[&str]| list.iter().map(|s| s.to_string()).collect();
    vec![
        Network {
            id: "mainnet",
            name: "Ethereum Mainnet",
            chain_id: 1,
            symbol: "ETH",
            rpc: urls(&["https://ethereum-rpc.publicnode.com", "https://eth.drpc.org"]),
            explorer: "https://etherscan.io",
            price_feed: Some("0x5f4eC3Df9cbd43714FE2740f5E3616155c5b8419"),
        },
        Network {
            id: "sepolia",
            name: "Sepolia (test network)",
            chain_id: 11155111,
            symbol: "SepoliaETH",
            rpc: urls(&["https://ethereum-sepolia-rpc.publicnode.com", "https://sepolia.drpc.org"]),
            explorer: "https://sepolia.etherscan.io",
            price_feed: None,
        },
    ]
}
