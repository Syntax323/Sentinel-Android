//! A deliberately small Ethereum JSON-RPC client.
use alloy_primitives::{Address, U256};
use serde_json::{json, Value};
use std::{io::ErrorKind, time::Duration};

#[derive(Debug)]
pub enum RpcError {
    /// The node answered and said no.
    Refused(String),
    /// The request never reached a node.
    Unreachable(String),
    /// No usable answer. The node may or may not have acted on the request.
    Unclear(String),
}

impl RpcError {
    pub fn text(&self) -> &str {
        match self {
            Self::Refused(s) | Self::Unreachable(s) | Self::Unclear(s) => s,
        }
    }
}

/// The start of the hash of "latestRoundData()", which is how a contract call names its function.
pub const LATEST_ROUND_DATA: &str = "0xfeaf968c";

type Rpc<T> = Result<T, RpcError>;

#[derive(Clone)]
pub struct Client {
    agent: ureq::Agent,
}

impl Client {
    pub fn new() -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(15)))
            .http_status_as_error(false)
            .max_redirects(0)
            .proxy(None)
            .build()
            .into();
        Self { agent }
    }

    pub fn call(&self, url: &str, method: &str, params: Value) -> Rpc<Value> {
        let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }).to_string();
        let mut res = self.agent.post(url).header("content-type", "application/json").send(body).map_err(|e| {
            let text = e.to_string();
            match e {
                ureq::Error::HostNotFound | ureq::Error::ConnectionFailed => RpcError::Unreachable(text),
                ureq::Error::Io(io) if io.kind() == ErrorKind::ConnectionRefused => RpcError::Unreachable(text),
                _ => RpcError::Unclear(text),
            }
        })?;
        let status = res.status().as_u16();
        let text = res.body_mut().with_config().limit(1 << 20).read_to_string();
        let reply: Option<Value> = text.ok().and_then(|t| serde_json::from_str(&t).ok());
        if let Some(reply) = reply {
            if let Some(err) = reply.get("error").filter(|e| !e.is_null()) {
                let msg = err.get("message").and_then(Value::as_str).unwrap_or("unknown error");
                return Err(RpcError::Refused(msg.chars().take(200).collect()));
            }
            if let (200, Some(result)) = (status, reply.get("result")) {
                return Ok(result.clone());
            }
        }
        Err(match status {
            401 | 403 | 404 | 429 => RpcError::Refused(format!("The node is refusing requests (HTTP {status}).")),
            _ => RpcError::Unclear(format!("The node gave an unreadable answer (HTTP {status}).")),
        })
    }

    pub fn number(&self, url: &str, method: &str, params: Value) -> Rpc<U256> {
        quantity(&self.call(url, method, params)?)
    }

    pub fn balance(&self, url: &str, who: Address) -> Rpc<U256> {
        self.number(url, "eth_getBalance", json!([who, "latest"]))
    }

    /// None while pending, then whether it succeeded.
    pub fn receipt(&self, url: &str, hash: &str) -> Rpc<Option<bool>> {
        let r = self.call(url, "eth_getTransactionReceipt", json!([hash]))?;
        if r.is_null() {
            return Ok(None);
        }
        Ok(Some(quantity(&r["status"])? == U256::from(1)))
    }

    /// (number, transactions, how full from 0 to 1) for the newest block. Mentions no address.
    pub fn latest_block(&self, url: &str) -> Rpc<(u64, u64, f64)> {
        let h = self.call(url, "eth_feeHistory", json!(["0x1", "latest", []]))?;
        let number: u64 = small(quantity(&h["oldestBlock"])?)?;
        let full = h["gasUsedRatio"][0].as_f64().filter(|f| (0.0..=1.0).contains(f));
        let full = full.ok_or_else(|| RpcError::Unclear("The node gave an unreadable block.".into()))?;
        let txs = self.number(url, "eth_getBlockTransactionCountByNumber", json!([format!("{number:#x}")]))?;
        Ok((number, small(txs)?, full))
    }

    /// (dollars per ETH, when it was set in Unix seconds) from a Chainlink price contract.
    /// The contract is read through the same node as everything else, so no other company is contacted.
    pub fn eth_price(&self, url: &str, feed: &str) -> Rpc<(f64, u64)> {
        let bad = || RpcError::Unclear("The node gave an unreadable price.".into());
        let reply = self.call(url, "eth_call", json!([{ "to": feed, "data": LATEST_ROUND_DATA }, "latest"]))?;
        // Five 32-byte numbers: round, price with 8 decimals, started, updated, answered in.
        let hex = reply.as_str().and_then(|s| s.strip_prefix("0x")).filter(|h| h.len() == 320 && h.is_ascii()).ok_or_else(bad)?;
        let word = |i: usize| U256::from_str_radix(&hex[i * 64..(i + 1) * 64], 16).map_err(|_| bad());
        let price = small::<u64>(word(1)?)? as f64 / 1e8;
        if !(1.0..10_000_000.0).contains(&price) {
            return Err(bad());
        }
        Ok((price, small(word(3)?)?))
    }

    /// (max fee, priority fee) per gas. Allows the base fee to double before the send gets stuck.
    /// The tip is capped because it is the one part a dishonest node could make you really pay.
    pub fn fees(&self, url: &str) -> Rpc<(u128, u128)> {
        let block = self.call(url, "eth_getBlockByNumber", json!(["latest", false]))?;
        let base: u128 = small(quantity(&block["baseFeePerGas"])?)?;
        const MAX_TIP: u128 = 10_000_000_000; // 10 gwei
        let tip: u128 = match self.number(url, "eth_maxPriorityFeePerGas", json!([])) {
            Ok(v) => v.try_into().unwrap_or(MAX_TIP),
            Err(_) => 1_000_000_000,
        }
        .min(MAX_TIP);
        let max = base.checked_mul(2).and_then(|b| b.checked_add(tip));
        max.map(|m| (m, tip)).ok_or_else(|| RpcError::Unclear("The node gave an impossible fee.".into()))
    }
}

fn quantity(v: &Value) -> Rpc<U256> {
    v.as_str()
        .and_then(|s| s.strip_prefix("0x"))
        .filter(|s| !s.is_empty())
        .and_then(|s| U256::from_str_radix(s, 16).ok())
        .ok_or_else(|| RpcError::Unclear("The node gave an unreadable number.".into()))
}

pub fn small<T: TryFrom<U256>>(v: U256) -> Rpc<T> {
    T::try_from(v).map_err(|_| RpcError::Unclear("The node gave an impossible number.".into()))
}
