use crate::rpc::{small, Client, RpcError};
use crate::password;
use crate::signer::Signer;
use crate::units::{format_eth, parse_eth};
use crate::vault::{self, Secret};
use crate::{Network, Result};
use alloy_consensus::{SignableTransaction, TxEip1559};
use alloy_eips::eip2718::Encodable2718;
use alloy_primitives::{hex, keccak256, Address, TxKind, B256, U256};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use unicode_normalization::UnicodeNormalization;
use zeroize::Zeroizing;

/// Paying someone should never cost this much. A node asking for more is broken or lying.
const MAX_FEE_WEI: u64 = 50_000_000_000_000_000; // 0.05 ETH
const MAX_GAS: u64 = 300_000;
const MAX_PRICE_AGE: u64 = 3 * 60 * 60;
const QUOTE_LIFETIME: Duration = Duration::from_secs(120);
const NOT_ENOUGH: &str = "Not enough ETH to cover the amount plus the network fee.";
const EXISTS: &str = "A wallet already exists in this app.";
const STALE: &str = "Review the transaction again before sending.";

#[derive(Serialize, Debug, Clone)]
pub struct Account {
    pub index: u32,
    pub address: String,
}

#[derive(Serialize)]
pub struct NetworkInfo {
    id: &'static str,
    name: &'static str,
    symbol: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
    pub version: &'static str,
    pub has_wallet: bool,
    pub unlocked: bool,
    pub address: Option<String>,
    pub networks: Vec<NetworkInfo>,
}

/// A new phrase, and which word positions (from 0) the user will be asked for.
#[derive(Serialize)]
pub struct NewWords {
    pub words: Vec<&'static str>,
    pub check: Vec<usize>,
}

/// What one ETH is worth, and how long ago that price was set.
#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Price {
    pub usd: f64,
    pub minutes_old: u64,
}

/// Public facts about the newest block, for the moving squares on the menu.
#[derive(Serialize, Debug, PartialEq)]
pub struct Block {
    pub number: u64,
    pub transactions: u64,
    pub fullness: f64,
}

#[derive(Deserialize, Clone)]
pub struct SendRequest {
    pub network: String,
    pub to: String,
    #[serde(default)]
    pub amount: String,
    #[serde(default)]
    pub max: bool,
}

#[derive(Debug)]
pub struct Quote {
    pub id: u64,
    pub network: &'static str,
    pub symbol: &'static str,
    pub to: String,
    pub amount: String,
    pub max_fee: String,
    pub max_total: String,
    pub warnings: Vec<String>,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct SendResult {
    pub status: &'static str,
    pub hash: Option<String>,
}

struct Pending {
    id: u64,
    made: Instant,
    network: String,
    from: Address,
    tx: TxEip1559,
}

/// A wallet being set up, not saved yet. `check` is set until a new wallet's backup is confirmed.
struct Draft {
    phrase: Zeroizing<String>,
    check: Option<Vec<usize>>,
}

#[derive(Default)]
struct Inner {
    signer: Option<Signer>, // only while unlocked; wiped from memory on drop
    locks: u64, // goes up on every lock, so a slow unlock can tell it is out of date
    draft: Option<Draft>,
    quote: Option<Pending>,
    next_quote: u64,
    in_flight: HashMap<(String, Address), B256>,
}

pub struct Wallet {
    file: PathBuf,
    networks: Vec<Network>,
    client: Client,
    inner: Mutex<Inner>,
}

fn clean_phrase(input: &str) -> Result<Zeroizing<String>> {
    let text: Zeroizing<String> = Zeroizing::new(input.nfkd().flat_map(char::to_lowercase).collect());
    let words: Vec<&str> = text.split_whitespace().collect();
    if ![12, 15, 18, 21, 24].contains(&words.len()) {
        return Err(format!("A recovery phrase has 12 to 24 words. You entered {}.", words.len()));
    }
    if let Some(i) = words.iter().position(|w| bip39::Language::English.find_word(w).is_none()) {
        return Err(format!("Word {} is not a valid recovery word. Check the spelling.", i + 1));
    }
    let phrase = Zeroizing::new(words.join(" "));
    bip39::Mnemonic::parse_in_normalized(bip39::Language::English, &phrase)
        .map_err(|_| "All the words are valid, but the phrase is not. Check their order.")?;
    Ok(phrase)
}

fn parse_address(input: &str) -> Result<Address> {
    let input = input.trim();
    let hex = input.strip_prefix("0x").filter(|h| h.len() == 40 && h.bytes().all(|b| b.is_ascii_hexdigit()));
    let hex = hex.ok_or("Enter a full address starting with 0x.")?;
    let mixed = hex.bytes().any(|b| b.is_ascii_lowercase()) && hex.bytes().any(|b| b.is_ascii_uppercase());
    let addr = if mixed { Address::parse_checksummed(input, None).ok() } else { input.parse().ok() };
    let addr = addr.ok_or("That address has a typo (its checksum does not match).")?;
    if addr == Address::ZERO {
        return Err("That is the burn address. ETH sent there is lost forever.".into());
    }
    Ok(addr)
}

fn random_below(n: u32) -> Result<usize> {
    let limit = u32::MAX - u32::MAX % n; // avoid bias
    loop {
        let v = getrandom::u32().map_err(|_| "Windows could not supply secure random numbers.")?;
        if v < limit {
            return Ok((v % n) as usize);
        }
    }
}

impl Wallet {
    pub fn new(file: PathBuf, networks: Vec<Network>) -> Self {
        Self { file, networks, client: Client::new(), inner: Mutex::default() }
    }

    // A panic elsewhere must not leave the wallet impossible to lock.
    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn exists(&self) -> bool {
        self.file.exists()
    }

    pub fn state(&self) -> State {
        let address = self.inner().signer.as_ref().map(|s| s.address.to_string());
        State {
            version: env!("CARGO_PKG_VERSION"),
            has_wallet: self.exists(),
            unlocked: address.is_some(),
            address,
            networks: self.networks.iter().map(|n| NetworkInfo { id: n.id, name: n.name, symbol: n.symbol }).collect(),
        }
    }

    fn address(&self) -> Result<Address> {
        self.inner().signer.as_ref().map(|s| s.address).ok_or_else(|| "The wallet is locked.".into())
    }

    fn net(&self, id: &str) -> Result<&Network> {
        self.networks.iter().find(|n| n.id == id).ok_or_else(|| "Unknown network.".into())
    }

    // ---- set up: import ----

    pub fn begin_import(&self, input: &str) -> Result<Vec<Account>> {
        if self.exists() {
            return Err(EXISTS.into());
        }
        let phrase = clean_phrase(input)?;
        self.inner().draft = Some(Draft { phrase, check: None });
        self.draft_accounts(0)
    }

    pub fn draft_accounts(&self, start: u32) -> Result<Vec<Account>> {
        let inner = self.inner();
        let draft = inner.draft.as_ref().ok_or("Enter your recovery phrase first.")?;
        (start..start.saturating_add(5))
            .map(|index| Ok(Account { index, address: Signer::derive(&draft.phrase, index)?.address.to_string() }))
            .collect()
    }

    /// True while a phrase is being imported or created.
    pub fn setting_up(&self) -> bool {
        self.inner().draft.is_some()
    }

    pub fn cancel_setup(&self) {
        self.inner().draft = None;
    }

    // ---- set up: create ----

    /// 128 random bits from the operating system's secure generator become 12 words. Works offline.
    pub fn begin_create(&self) -> Result<NewWords> {
        if self.exists() {
            return Err(EXISTS.into());
        }
        let mut entropy = Zeroizing::new([0u8; 16]);
        getrandom::fill(entropy.as_mut()).map_err(|_| "Windows could not supply secure random numbers.")?;
        let phrase = bip39::Mnemonic::from_entropy(entropy.as_ref()).map_err(|e| e.to_string())?.to_string();
        let mut check = Vec::new();
        while check.len() < 3 {
            let i = random_below(12)?;
            if !check.contains(&i) {
                check.push(i);
            }
        }
        check.sort();
        self.inner().draft = Some(Draft { phrase: Zeroizing::new(phrase), check: Some(check) });
        self.created_words()
    }

    /// Only answers for a new wallet that has not been backed up and saved yet.
    pub fn created_words(&self) -> Result<NewWords> {
        let inner = self.inner();
        let found = inner.draft.as_ref().and_then(|d| Some((&d.phrase, d.check.clone()?)));
        let (phrase, check) = found.ok_or("There is no new wallet to show.")?;
        let m = bip39::Mnemonic::parse_in_normalized(bip39::Language::English, phrase).map_err(|e| e.to_string())?;
        Ok(NewWords { words: m.words().collect(), check })
    }

    pub fn confirm_backup(&self, answers: &[String]) -> Result<Vec<Account>> {
        let NewWords { words, check } = self.created_words()?;
        for (i, &pos) in check.iter().enumerate() {
            if answers.get(i).map(|a| a.trim().to_lowercase()).as_deref() != Some(words[pos]) {
                return Err(format!("Word {} does not match. Check what you wrote down.", pos + 1));
            }
        }
        if let Some(d) = self.inner().draft.as_mut() {
            d.check = None;
        }
        Ok(self.draft_accounts(0)?.into_iter().take(1).collect())
    }

    pub fn finish_setup(&self, index: u32, password: &str) -> Result<State> {
        {
            let mut inner = self.inner();
            if self.exists() {
                return Err(EXISTS.into());
            }
            let draft = inner.draft.as_ref().ok_or("Enter your recovery phrase first.")?;
            if draft.check.is_some() {
                return Err("Confirm your written backup first.".into());
            }
            password::check(password)?;
            let signer = Signer::derive(&draft.phrase, index)?;
            vault::save(&self.file, &Secret { phrase: draft.phrase.to_string(), index }, password)?;
            inner.signer = Some(signer);
            inner.draft = None;
        }
        Ok(self.state())
    }

    // ---- lock and unlock ----

    pub fn unlock(&self, password: &str) -> Result<State> {
        let locks = self.inner().locks;
        let secret = vault::load(&self.file, password)?;
        let signer = Signer::derive(&secret.phrase, secret.index)?;
        {
            let mut inner = self.inner();
            if inner.locks != locks {
                return Err("The wallet was locked while it was opening. Try again.".into());
            }
            inner.signer = Some(signer);
        }
        Ok(self.state())
    }

    /// Proves the password is right without changing anything. Used before fingerprint unlock is turned on.
    pub fn check_password(&self, password: &str) -> Result<()> {
        vault::load(&self.file, password).map(drop)
    }

    pub fn lock(&self) {
        let mut inner = self.inner();
        inner.locks += 1;
        inner.signer = None;
        inner.draft = None;
        inner.quote = None;
    }

    pub fn forget(&self) -> Result<()> {
        self.lock();
        vault::remove(&self.file)
    }

    // ---- network ----

    /// Ask each node in turn until one answers.
    fn read<T>(&self, net: &Network, f: impl Fn(&Client, &str) -> std::result::Result<T, RpcError>) -> Result<T> {
        let mut last = String::new();
        for url in &net.rpc {
            match f(&self.client, url) {
                Ok(v) => return Ok(v),
                Err(e) => last = e.text().to_string(),
            }
        }
        Err(format!("Could not get an answer from the Ethereum network. {last}"))
    }

    pub fn balance(&self, network: &str) -> Result<String> {
        let who = self.address()?;
        self.read(self.net(network)?, |c, url| c.balance(url, who)).map(format_eth)
    }

    /// None on test networks, where ETH is worth nothing. For display only: nothing is ever sent based on it.
    pub fn eth_price(&self, network: &str) -> Result<Option<Price>> {
        self.address()?; // stay silent while locked
        let net = self.net(network)?;
        let Some(feed) = net.price_feed else { return Ok(None) };
        let (usd, set) = self.read(net, |c, url| c.eth_price(url, feed))?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        // The contract is updated at least hourly, so an older price means something is wrong.
        if set > now + 600 || now.saturating_sub(set) > MAX_PRICE_AGE {
            return Err("The latest ETH price is out of date.".into());
        }
        Ok(Some(Price { usd, minutes_old: now.saturating_sub(set) / 60 }))
    }

    pub fn latest_block(&self, network: &str) -> Result<Block> {
        self.address()?; // stay silent while locked
        let (number, transactions, fullness) = self.read(self.net(network)?, |c, url| c.latest_block(url))?;
        Ok(Block { number, transactions, fullness })
    }

    pub fn tx_status(&self, network: &str, hash: &str) -> Result<&'static str> {
        check_hash(hash)?;
        Ok(match self.read(self.net(network)?, |c, url| c.receipt(url, hash))? {
            None => "pending",
            Some(true) => "confirmed",
            Some(false) => "failed",
        })
    }

    /// Step 1 of sending: work out exactly what would be signed. Nothing is sent.
    pub fn prepare_send(&self, req: &SendRequest) -> Result<Quote> {
        self.inner().quote = None;
        let net = self.net(&req.network)?;
        let from = self.address()?;
        let to = parse_address(&req.to)?;
        let mut value = U256::from(1);
        if !req.max {
            value = parse_eth(req.amount.trim()).ok_or("Enter the amount as a number, like 0.05.")?;
            if value.is_zero() {
                return Err("The amount must be more than zero.".into());
            }
        }

        let key = (req.network.clone(), from);
        let last = self.inner().in_flight.get(&key).copied();
        if let Some(hash) = last {
            if self.read(net, |c, url| c.receipt(url, &hash.to_string()))?.is_none() {
                return Err("Your last transaction is still pending. Wait for it to confirm before sending another.".into());
            }
            self.inner().in_flight.remove(&key);
        }

        let (balance, nonce, (max_fee_per_gas, tip), code) = self.read(net, |c, url| {
            // A node for a different network would give the wrong balance and nonce.
            let chain: u64 = small(c.number(url, "eth_chainId", json!([]))?)?;
            if chain != net.chain_id {
                return Err(RpcError::Refused(format!("The node is on a different network (chain {chain}).")));
            }
            let nonce = c.number(url, "eth_getTransactionCount", json!([from, "pending"]))?;
            let code = c.call(url, "eth_getCode", json!([to, "latest"]))?;
            let code = code.as_str().map(str::to_string).ok_or(RpcError::Unclear("The node gave an unreadable answer.".into()))?;
            Ok((c.balance(url, from)?, small::<u64>(nonce)?, c.fees(url)?, code))
        })?;
        if balance < value {
            return Err(NOT_ENOUGH.into());
        }

        // 0xef0100 marks a normal account with a smart-account upgrade, not a contract.
        let contract = code != "0x" && !code.starts_with("0xef0100");
        let gas_limit = if code == "0x" {
            21_000 // the fixed cost of paying a plain account
        } else {
            let call: Value = json!([{ "from": from, "to": to, "value": format!("{value:#x}") }]);
            let gas: u64 = self
                .read(net, |c, url| small(c.number(url, "eth_estimateGas", call.clone())?))
                .map_err(|e| format!("The recipient may reject this payment. {e}"))?;
            if gas > MAX_GAS {
                return Err("The recipient is a contract that needs an unusual amount of gas. Nothing was sent.".into());
            }
            gas * 12 / 10
        };
        let fee = U256::from(gas_limit) * U256::from(max_fee_per_gas);
        if fee > U256::from(MAX_FEE_WEI) {
            return Err(format!("The network is asking for a fee of up to {} ETH, which is far above normal. Nothing was sent. Try again later.", format_eth(fee)));
        }
        if req.max {
            value = balance.saturating_sub(fee);
        }
        let total = value.checked_add(fee).filter(|t| *t <= balance && !value.is_zero()).ok_or(NOT_ENOUGH)?;

        let mut warnings = Vec::new();
        if to == from {
            warnings.push("You are sending to your own address.".to_string());
        }
        if contract {
            warnings.push("The recipient is a smart contract, not a personal wallet. ETH sent to the wrong contract can be lost.".into());
        }
        if fee > value {
            warnings.push("The network fee could cost more than the amount you are sending.".into());
        }

        let mut inner = self.inner();
        if inner.signer.as_ref().map(|s| s.address) != Some(from) {
            return Err("The wallet is locked.".into());
        }
        inner.next_quote += 1;
        let id = inner.next_quote;
        inner.quote = Some(Pending {
            id,
            made: Instant::now(),
            network: req.network.clone(),
            from,
            tx: TxEip1559 {
                chain_id: net.chain_id,
                nonce,
                gas_limit,
                max_fee_per_gas,
                max_priority_fee_per_gas: tip,
                to: TxKind::Call(to),
                value,
                ..Default::default()
            },
        });
        Ok(Quote {
            id,
            network: net.name,
            symbol: net.symbol,
            to: to.to_string(),
            amount: format_eth(value),
            max_fee: format_eth(fee),
            max_total: format_eth(total),
            warnings,
        })
    }

    pub fn cancel_send(&self) {
        self.inner().quote = None;
    }

    /// Step 2: sign and broadcast exactly what was quoted. Each quote works once.
    pub fn confirm_send(&self, id: u64) -> Result<SendResult> {
        let (raw, hash, key) = {
            let mut inner = self.inner();
            let q = inner.quote.take().filter(|q| q.id == id).ok_or(STALE)?;
            if q.made.elapsed() > QUOTE_LIFETIME {
                return Err("That review expired because fees change. Review it again.".into());
            }
            let signer = inner.signer.as_ref().filter(|s| s.address == q.from).ok_or(STALE)?;
            let sig = signer.sign(q.tx.signature_hash())?;
            let raw = q.tx.into_signed(sig).encoded_2718();
            let hash = keccak256(&raw);
            let key = (q.network, q.from);
            inner.in_flight.insert(key.clone(), hash);
            (hex::encode_prefixed(raw), hash, key)
        };

        // The same signed bytes go to each node, so a retry can never pay twice.
        let mut unclear = false;
        let mut last = String::new();
        for url in &self.net(&key.0)?.rpc {
            match self.client.call(url, "eth_sendRawTransaction", json!([raw])) {
                Ok(_) => return Ok(SendResult { status: "sent", hash: Some(hash.to_string()) }),
                Err(e) => {
                    let text = e.text().to_lowercase();
                    if ["already known", "known transaction", "already imported"].iter().any(|s| text.contains(s)) {
                        return Ok(SendResult { status: "sent", hash: Some(hash.to_string()) });
                    }
                    unclear |= matches!(e, RpcError::Unclear(_));
                    last = e.text().to_string();
                }
            }
        }
        if unclear {
            return Ok(SendResult { status: "unknown", hash: Some(hash.to_string()) });
        }
        self.inner().in_flight.remove(&key);
        Err(format!("Not sent. {last}"))
    }

    pub fn explorer_url(&self, network: &str, kind: &str, id: &str) -> Result<String> {
        match kind {
            "tx" => check_hash(id)?,
            "address" => drop(parse_address(id)?),
            _ => return Err("Bad explorer link.".into()),
        }
        Ok(format!("{}/{kind}/{id}", self.net(network)?.explorer))
    }
}

fn check_hash(hash: &str) -> Result<()> {
    let ok = hash.strip_prefix("0x").is_some_and(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()));
    ok.then_some(()).ok_or_else(|| "Bad transaction hash.".into())
}
