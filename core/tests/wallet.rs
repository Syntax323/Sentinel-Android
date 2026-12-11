//! Runs against a fake Ethereum node. Uses a famous public test phrase: never put money in it.
use alloy_consensus::{Transaction, TxEnvelope};
use alloy_eips::eip2718::Decodable2718;
use alloy_primitives::{hex, keccak256, U256};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use wallet_core::{Network, SendRequest, Wallet};

const PHRASE: &str = "test test test test test test test test test test test junk";
const ADDR: [&str; 2] = ["0xf39Fd6e51aad88F6F4ce6aB8827279cffFb92266", "0x70997970C51812dc3A010C7d01b50e0d17dc79C8"];
const PW: &str = "correct horse battery";

struct Node {
    sent: Vec<String>,
    code: &'static str,
    reject: Option<&'static str>,
    drop_reply: bool,
}

struct Rig {
    w: Wallet,
    node: Arc<Mutex<Node>>,
    file: PathBuf,
    nets: Vec<Network>,
}

impl Rig {
    fn empty() -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!("wallet-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        let file = dir.join("vault.json");
        let node = Arc::new(Mutex::new(Node { sent: vec![], code: "0x", reject: None, drop_reply: false }));
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", server.local_addr().unwrap());
        let shared = node.clone();
        std::thread::spawn(move || {
            for stream in server.incoming() {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let (mut len, mut line) = (0, String::new());
                while reader.read_line(&mut line).unwrap() > 2 {
                    if let Some(v) = line.to_lowercase().strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap();
                    }
                    line.clear();
                }
                let mut body = vec![0; len];
                reader.read_exact(&mut body).unwrap();
                let req: Value = serde_json::from_slice(&body).unwrap();
                let mut n = shared.lock().unwrap();
                let reply = match req["method"].as_str().unwrap() {
                    "eth_chainId" => json!({ "result": "0x1" }),
                    "eth_getBalance" => json!({ "result": "0xde0b6b3a7640000" }),
                    "eth_getTransactionCount" => json!({ "result": "0x7" }),
                    "eth_feeHistory" => json!({ "result": { "oldestBlock": "0x10", "gasUsedRatio": [0.525] } }),
                    "eth_getBlockTransactionCountByNumber" => {
                        assert_eq!(req["params"], json!(["0x10"]));
                        json!({ "result": "0xa4" })
                    }
                    "eth_call" => {
                        assert_eq!(req["params"][0]["to"], "0x5f4eC3Df9cbd43714FE2740f5E3616155c5b8419");
                        assert_eq!(req["params"][0]["data"], hex::encode_prefixed(&keccak256("latestRoundData()")[..4]));
                        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
                        json!({ "result": format!("0x{:064x}{:064x}{:064x}{:064x}{:064x}", 9, 341_177_000_000u64, 0, now - 725, 9) })
                    }
                    "eth_getCode" => json!({ "result": n.code }),
                    "eth_estimateGas" => json!({ "result": "0x7530" }),
                    "eth_maxPriorityFeePerGas" => json!({ "result": "0x3b9aca00" }),
                    "eth_getBlockByNumber" => json!({ "result": { "baseFeePerGas": "0x3b9aca00" } }),
                    "eth_getTransactionReceipt" => json!({ "result": null }),
                    "eth_sendRawTransaction" => match n.reject {
                        Some(m) => json!({ "error": { "code": -32000, "message": m } }),
                        None => {
                            n.sent.push(req["params"][0].as_str().unwrap().into());
                            if n.drop_reply {
                                continue;
                            }
                            json!({ "result": "0x" })
                        }
                    },
                    m => panic!("unexpected {m}"),
                }
                .to_string();
                let _ = write!(stream, "HTTP/1.1 200 OK\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{reply}", reply.len());
            }
        });
        let nets = vec![Network { id: "mainnet", name: "Test", chain_id: 1, symbol: "ETH", rpc: vec![url], explorer: "https://etherscan.io", price_feed: Some("0x5f4eC3Df9cbd43714FE2740f5E3616155c5b8419") }];
        Rig { w: Wallet::new(file.clone(), nets.clone()), node, file, nets }
    }

    fn ready() -> Self {
        let r = Self::empty();
        r.w.begin_import(PHRASE).unwrap();
        r.w.finish_setup(0, PW).unwrap();
        r
    }

    fn reopen(&self) -> Wallet {
        Wallet::new(self.file.clone(), self.nets.clone())
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.file.parent().unwrap());
    }
}

fn req(to: &str, amount: &str) -> SendRequest {
    SendRequest { network: "mainnet".into(), to: to.into(), amount: amount.into(), max: false }
}

#[track_caller]
fn fails<T>(r: Result<T, String>, with: &str) {
    let e = r.err().expect("should have failed");
    assert!(e.contains(with), "{e:?} should contain {with:?}");
}

#[test]
fn derives_the_same_addresses_as_other_wallets() {
    let r = Rig::empty();
    let got = r.w.begin_import(&format!("  {} \n", PHRASE.to_uppercase())).unwrap();
    assert_eq!([&got[0].address, &got[1].address], ADDR);
}

#[test]
fn rejects_bad_phrases_and_weak_passwords() {
    let r = Rig::empty();
    fails(r.w.begin_import(""), "You entered 0");
    fails(r.w.begin_import(&PHRASE.replace("junk", "junkk")), "Word 12");
    fails(r.w.begin_import(&PHRASE.replace("junk", "test")), "order");
    r.w.begin_import(PHRASE).unwrap();
    fails(r.w.finish_setup(0, "short"), "at least 10");
}

#[test]
fn vault_is_encrypted_reopens_and_detects_tampering() {
    let r = Rig::empty();
    r.w.begin_import(PHRASE).unwrap();
    r.w.finish_setup(1, PW).unwrap();
    let text = std::fs::read_to_string(&r.file).unwrap();
    assert!(!text.contains("junk"));
    let w = r.reopen();
    fails(w.unlock("wrong password"), "Wrong password");
    assert_eq!(w.unlock(PW).unwrap().address.unwrap(), ADDR[1]);
    w.lock();
    fails(w.balance("mainnet"), "locked");
    let mut v: Value = serde_json::from_str(&text).unwrap();
    let data = v["data"].as_str().unwrap().to_string();
    v["data"] = format!("{}{}", if data.starts_with('A') { "B" } else { "A" }, &data[1..]).into();
    std::fs::write(&r.file, v.to_string()).unwrap();
    fails(w.unlock(PW), "Wrong password");
    std::fs::write(&r.file, "{}").unwrap();
    fails(w.unlock(PW), "damaged");
}

#[test]
fn opens_a_vault_made_by_the_electron_version() {
    let r = Rig::empty();
    std::fs::create_dir_all(r.file.parent().unwrap()).unwrap();
    std::fs::write(&r.file, include_str!("electron-vault.json")).unwrap();
    assert_eq!(r.w.unlock("pässword ﬁne 123").unwrap().address.unwrap(), ADDR[1]);
}

#[test]
fn checks_a_password_without_unlocking() {
    let r = Rig::ready();
    r.w.lock();
    fails(r.w.check_password("wrong password"), "Wrong password");
    r.w.check_password(PW).unwrap();
    assert!(!r.w.state().unlocked);
}

#[test]
fn will_not_overwrite_an_existing_wallet() {
    let r = Rig::ready();
    fails(r.w.begin_import(PHRASE), "already exists");
    fails(r.w.begin_create(), "already exists");
}

#[test]
fn creates_a_wallet_that_must_be_backed_up_before_saving() {
    let r = Rig::empty();
    let first = r.w.begin_create().unwrap().words;
    let new = r.w.begin_create().unwrap();
    assert_ne!(first, new.words);
    assert_eq!((new.words.len(), new.check.len()), (12, 3));
    fails(r.w.finish_setup(0, PW), "backup first");
    fails(r.w.confirm_backup(&[]), "does not match");
    fails(r.w.confirm_backup(&["x".into(), "y".into(), "z".into()]), "does not match");
    let answers: Vec<String> = new.check.iter().map(|&i| new.words[i].to_uppercase()).collect();
    let address = r.w.confirm_backup(&answers).unwrap()[0].address.clone();
    r.w.finish_setup(0, PW).unwrap();
    fails(r.w.created_words(), "no new wallet");
    assert_eq!(r.reopen().unlock(PW).unwrap().address.unwrap(), address);
    // The written words alone must restore the same wallet.
    r.w.forget().unwrap();
    assert!(!r.file.exists());
    assert_eq!(r.w.begin_import(&new.words.join(" ")).unwrap()[0].address, address);
}

#[test]
fn signs_exactly_what_was_reviewed_once() {
    let r = Rig::ready();
    let q = r.w.prepare_send(&req(ADDR[1], "0.25")).unwrap();
    assert!(r.node.lock().unwrap().sent.is_empty());
    let res = r.w.confirm_send(q.id).unwrap();
    assert_eq!(res.status, "sent");
    let raw = hex::decode(&r.node.lock().unwrap().sent[0]).unwrap();
    let tx = TxEnvelope::decode_2718(&mut raw.as_slice()).unwrap();
    // Signatures are deterministic, so ethers.js must produce exactly the same bytes.
    assert_eq!(hex::encode_prefixed(&raw), include_str!("ethers-signed-tx.txt").trim());
    assert_eq!(tx.to().unwrap().to_string(), ADDR[1]);
    assert_eq!(tx.value(), U256::from(250_000_000_000_000_000u64));
    assert_eq!((tx.chain_id(), tx.nonce(), tx.gas_limit()), (Some(1), 7, 21_000));
    assert_eq!(q.max_fee, "0.000063");
    assert_eq!(res.hash.unwrap(), keccak256(&raw).to_string());
    fails(r.w.confirm_send(q.id), "Review");
    fails(r.w.prepare_send(&req(ADDR[1], "0.25")), "still pending");
    assert_eq!(r.node.lock().unwrap().sent.len(), 1);
}

#[test]
fn reads_the_eth_price_where_eth_has_one() {
    let mut r = Rig::ready();
    assert_eq!(r.w.eth_price("mainnet").unwrap(), Some(wallet_core::Price { usd: 3411.77, minutes_old: 12 }));
    r.w.lock();
    fails(r.w.eth_price("mainnet"), "locked");
    r.nets[0].price_feed = None;
    let w = r.reopen();
    w.unlock(PW).unwrap();
    assert_eq!(w.eth_price("mainnet").unwrap(), None);
}

#[test]
fn reads_the_latest_block_only_while_unlocked() {
    let r = Rig::ready();
    assert_eq!(r.w.latest_block("mainnet").unwrap(), wallet_core::Block { number: 16, transactions: 164, fullness: 0.525 });
    r.w.lock();
    fails(r.w.latest_block("mainnet"), "locked");
}

#[test]
fn send_everything_leaves_exactly_the_fee() {
    let r = Rig::ready();
    let q = r.w.prepare_send(&SendRequest { max: true, ..req(ADDR[1], "") }).unwrap();
    assert_eq!((q.max_total.as_str(), q.amount.as_str()), ("1.0", "0.999937"));
}

#[test]
fn refuses_bad_addresses_amounts_and_overspending() {
    let r = Rig::ready();
    for (to, amount, why) in [
        ("vitalik.eth", "1", "0x"),
        ("0x70997970c51812dc3A010C7d01b50e0d17dc79C8", "0.1", "typo"),
        ("0x0000000000000000000000000000000000000000", "0.1", "burn"),
        (ADDR[1], "0", "more than zero"),
        (ADDR[1], "-1", "number"),
        (ADDR[1], "1e3", "number"),
        (ADDR[1], "1", "Not enough"),
        (ADDR[1], "5", "Not enough"),
    ] {
        fails(r.w.prepare_send(&req(to, amount)), why);
    }
    fails(r.w.prepare_send(&SendRequest { network: "nope".into(), ..req(ADDR[1], "0.1") }), "Unknown network");
    r.w.prepare_send(&req(&ADDR[1].to_lowercase(), "0.1")).unwrap();
}

#[test]
fn warns_about_risky_sends() {
    let r = Rig::ready();
    let warn = |to, amount| r.w.prepare_send(&req(to, amount)).unwrap().warnings.join(" ");
    assert_eq!(warn(ADDR[1], "0.1"), "");
    assert!(warn(ADDR[0], "0.1").contains("own address"));
    assert!(warn(ADDR[1], "0.00001").contains("fee could cost more"));
    r.node.lock().unwrap().code = "0x6001";
    assert!(warn(ADDR[1], "0.1").contains("smart contract"));
    r.node.lock().unwrap().code = "0xef01001111111111111111111111111111111111111111";
    assert_eq!(warn(ADDR[1], "0.1"), "");
}

#[test]
fn locking_or_cancelling_drops_a_reviewed_transaction() {
    let r = Rig::ready();
    let q = r.w.prepare_send(&req(ADDR[1], "0.1")).unwrap();
    r.w.cancel_send();
    fails(r.w.confirm_send(q.id), "Review");
    let q = r.w.prepare_send(&req(ADDR[1], "0.1")).unwrap();
    r.w.lock();
    r.w.unlock(PW).unwrap();
    fails(r.w.confirm_send(q.id), "Review");
    assert!(r.node.lock().unwrap().sent.is_empty());
}

#[test]
fn clear_rejection_says_not_sent_and_a_lost_reply_says_unknown() {
    let r = Rig::ready();
    r.node.lock().unwrap().reject = Some("fee too low");
    let q = r.w.prepare_send(&req(ADDR[1], "0.1")).unwrap();
    fails(r.w.confirm_send(q.id), "Not sent. fee too low");
    {
        let mut n = r.node.lock().unwrap();
        n.reject = None;
        n.drop_reply = true;
    }
    let q = r.w.prepare_send(&req(ADDR[1], "0.1")).unwrap();
    assert_eq!(r.w.confirm_send(q.id).unwrap().status, "unknown");
    fails(r.w.prepare_send(&req(ADDR[1], "0.1")), "still pending");
}

#[test]
fn explorer_links_cannot_be_abused() {
    let r = Rig::ready();
    assert_eq!(r.w.explorer_url("mainnet", "address", ADDR[0]).unwrap(), format!("https://etherscan.io/address/{}", ADDR[0]));
    fails(r.w.explorer_url("mainnet", "tx", "../../evil"), "Bad");
    fails(r.w.explorer_url("mainnet", "evil", ADDR[0]), "Bad");
}

#[test]
fn a_wallet_saved_under_the_old_name_moves_across_once() {
    let r = Rig::empty();
    let dir = r.file.parent().unwrap();
    let (old, new) = (dir.join("Eth Wallet/vault.json"), dir.join("Sentinel/vault.json"));
    let put = |p: &PathBuf, text: &str| {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    };
    assert_eq!(wallet_core::vault_path(dir), new); // nothing saved yet
    put(&old, include_str!("electron-vault.json"));
    assert_eq!(wallet_core::vault_path(dir), new);
    assert!(new.exists() && !old.exists());
    let w = Wallet::new(new.clone(), r.nets.clone());
    assert_eq!(w.unlock("pässword ﬁne 123").unwrap().address.unwrap(), ADDR[1]);
    // An existing Sentinel wallet is never replaced by an old one.
    put(&old, "old");
    assert_eq!(wallet_core::vault_path(dir), new);
    assert_ne!(std::fs::read_to_string(&new).unwrap(), "old");
    // If the move is impossible, keep using the old file.
    std::fs::remove_dir_all(dir.join("Sentinel")).unwrap();
    std::fs::write(dir.join("Sentinel"), "in the way").unwrap();
    assert_eq!(wallet_core::vault_path(dir), old);
}
