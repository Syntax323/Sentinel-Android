//! Attacks on the wallet: dishonest Ethereum nodes, tampered files, junk input, bad timing.
//! Uses a famous public test phrase: never put money in it.
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};
use wallet_core::{Network, SendRequest, Wallet};

const PHRASE: &str = "test test test test test test test test test test test junk";
const TO: &str = "0x70997970C51812dc3A010C7d01b50e0d17dc79C8";
const PW: &str = "correct horse battery";

fn path() -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    std::env::temp_dir().join(format!("hostile-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed))).join("vault.json")
}

/// A node that answers normally unless `lie` returns a raw HTTP body to use instead.
fn node(lie: impl Fn(&str) -> Option<String> + Send + 'static) -> String {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", server.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in server.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let (mut len, mut line) = (0, String::new());
            while reader.read_line(&mut line).unwrap_or(0) > 2 {
                if let Some(v) = line.to_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap();
                }
                line.clear();
            }
            let mut body = vec![0; len];
            reader.read_exact(&mut body).unwrap();
            let req: Value = serde_json::from_slice(&body).unwrap();
            let method = req["method"].as_str().unwrap();
            let reply = lie(method).unwrap_or_else(|| {
                let result = match method {
                    "eth_chainId" => json!("0x1"),
                    "eth_getBalance" => json!("0x8ac7230489e80000"), // 10 ETH
                    "eth_getCode" => json!("0x"),
                    "eth_getBlockByNumber" => json!({ "baseFeePerGas": "0x3b9aca00" }),
                    "eth_maxPriorityFeePerGas" => json!("0x3b9aca00"),
                    "eth_getTransactionReceipt" => Value::Null,
                    _ => json!("0x5208"),
                };
                json!({ "result": result }).to_string()
            });
            let _ = write!(stream, "HTTP/1.1 200 OK\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{reply}", reply.len());
        }
    });
    url
}

fn wallet(url: String) -> Wallet {
    let net = Network { id: "mainnet", name: "Test", chain_id: 1, symbol: "ETH", rpc: vec![url], explorer: "https://etherscan.io", price_feed: Some("0x5f4eC3Df9cbd43714FE2740f5E3616155c5b8419") };
    Wallet::new(path(), vec![net])
}

fn ready(url: String) -> Wallet {
    let w = wallet(url);
    w.begin_import(PHRASE).unwrap();
    w.finish_setup(0, PW).unwrap();
    w
}

fn req() -> SendRequest {
    SendRequest { network: "mainnet".into(), to: TO.into(), amount: "5".into(), max: false }
}

fn answer(method: &'static str, result: Value) -> impl Fn(&str) -> Option<String> {
    move |m| (m == method).then(|| json!({ "result": result }).to_string())
}

#[test]
fn node_cannot_inflate_the_fee() {
    // 100,000 gwei tip: 2.1 ETH in fees on a 5 ETH payment.
    let q = ready(node(answer("eth_maxPriorityFeePerGas", json!("0x5af3107a4000")))).prepare_send(&req()).unwrap();
    assert_eq!(q.max_fee, "0.000252"); // the tip is capped at 10 gwei
    let r = ready(node(answer("eth_getBlockByNumber", json!({ "baseFeePerGas": "0x5af3107a4000" })))).prepare_send(&req());
    assert!(r.is_err(), "accepted: {r:?}");
    let code = |m: &str| match m {
        "eth_getCode" => Some(json!({ "result": "0x60" }).to_string()),
        "eth_estimateGas" => Some(json!({ "result": "0x2540be400" }).to_string()),
        _ => None,
    };
    let r = ready(node(code)).prepare_send(&req());
    assert!(r.is_err(), "accepted: {r:?}");
}

#[test]
fn a_node_on_another_network_is_refused() {
    let w = ready(node(answer("eth_chainId", json!("0xaa36a7")))); // Sepolia's ID, on mainnet
    let e = w.prepare_send(&req()).unwrap_err();
    assert!(e.contains("different network"), "{e}");
}

#[test]
fn oversized_wallet_file_is_not_read() {
    let file = path();
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, vec![b' '; 10_000_000]).unwrap();
    let e = Wallet::new(file, vec![]).unlock(PW).err().expect("should refuse");
    assert!(e.contains("damaged"), "{e}");
}

#[test]
fn garbage_from_a_node_is_an_error_not_a_crash() {
    let deep = format!("{}{}", "[".repeat(200_000), "]".repeat(200_000));
    for body in ["", "null", "[]", "{", "{\"result\":{}}", "{\"result\":\"0x\"}", "{\"result\":\"0xzz\"}", "{\"result\":-1}", "{\"error\":{}}", "{\"error\":\"x\"}", &deep, &"9".repeat(5_000_000)] {
        let b = body.to_string();
        let w = ready(node(move |_| Some(b.clone())));
        assert!(w.balance("mainnet").is_err(), "{}", &body[..body.len().min(30)]);
        assert!(w.prepare_send(&req()).is_err());
        assert!(w.latest_block("mainnet").is_err());
        assert!(w.eth_price("mainnet").is_err());
    }
    for ratio in ["7", "-1", "1e999", "\"x\"", "null"] {
        let body = format!("{{\"result\":{{\"oldestBlock\":\"0x1\",\"gasUsedRatio\":[{ratio}]}}}}");
        let w = ready(node(move |m| (m == "eth_feeHistory").then(|| body.clone())));
        assert!(w.latest_block("mainnet").is_err(), "{ratio}");
    }
    let huge = format!("0x{}", "f".repeat(64));
    assert!(ready(node(answer("eth_getTransactionCount", json!(huge)))).prepare_send(&req()).is_err());
    // A balance of 2^256-1 must not overflow anything.
    let _ = ready(node(answer("eth_getBalance", json!(huge)))).prepare_send(&SendRequest { max: true, ..req() });
}

#[test]
fn false_or_stale_prices_are_not_shown() {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let ask = |price: String, set: u64| {
        let word = "0".repeat(64);
        ready(node(answer("eth_call", json!(format!("0x{word}{price}{word}{set:064x}{word}"))))).eth_price("mainnet")
    };
    let dollars = |d: u64| format!("{:064x}", d * 100_000_000);
    assert!(ask(dollars(3000), now - 60).is_ok());
    for (price, set) in [(dollars(0), now), (dollars(50_000_000), now), ("f".repeat(64), now), ("é".repeat(32), now), (dollars(3000), now - 4 * 3600), (dollars(3000), now + 86400), (dollars(3000), 0)] {
        assert!(ask(price.clone(), set).is_err(), "{price} {set}");
    }
}

#[test]
fn every_kind_of_vault_damage_is_refused() {
    let file = path();
    let w = Wallet::new(file.clone(), vec![]);
    w.begin_import(PHRASE).unwrap();
    w.finish_setup(0, PW).unwrap();
    let good = std::fs::read(&file).unwrap();
    let text = String::from_utf8(good.clone()).unwrap();
    for (i, _) in good.iter().enumerate().step_by(7) {
        let mut bad = good.clone();
        bad[i] ^= 1;
        std::fs::write(&file, &bad).unwrap();
        // Whitespace changes are harmless. Anything that still opens must be the same wallet.
        if let Ok(s) = w.unlock(PW) {
            assert_eq!(s.address.unwrap(), "0xf39Fd6e51aad88F6F4ce6aB8827279cffFb92266");
            assert!(good[i].is_ascii_whitespace(), "opened with byte {i} changed");
        }
    }
    for cut in [0, 1, good.len() / 2, good.len() - 2] {
        std::fs::write(&file, &good[..cut]).unwrap();
        assert!(w.unlock(PW).is_err());
    }
    std::fs::write(&file, text.replace("\"version\": 1", "\"version\": 2")).unwrap();
    assert!(w.unlock(PW).is_err());
}

#[test]
fn junk_input_never_crashes() {
    let w = wallet("http://127.0.0.1:1".into());
    let mut seed = 0x9e3779b97f4a7c15u64;
    let alphabet: Vec<char> = "0x19afAF.,-+e \n\t\0é🦀ﬁİß\u{202e}\u{200b}testjunk".chars().collect();
    let mut junk = |n: usize| -> String {
        (0..n)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                alphabet[(seed % alphabet.len() as u64) as usize]
            })
            .collect()
    };
    for n in 0..4000 {
        let _ = w.begin_import(&junk(n % 120));
    }
    let w = ready("http://127.0.0.1:1".into());
    for n in 0..4000 {
        assert!(w.prepare_send(&SendRequest { to: junk(n % 50), ..req() }).is_err());
        assert!(w.explorer_url("mainnet", "tx", &junk(n % 80)).is_err());
        assert!(w.confirm_send(n as u64).is_err());
    }
    // Right-to-left tricks and hidden characters in an otherwise good address.
    for bad in [format!("{TO}\u{200b}"), format!("\u{202e}{TO}"), TO.replace('0', "О")] {
        assert!(w.prepare_send(&SendRequest { to: bad, ..req() }).is_err());
    }
}

#[test]
fn locking_wins_over_an_unlock_already_in_progress() {
    let w = ready("http://127.0.0.1:1".into());
    w.lock();
    std::thread::scope(|s| {
        s.spawn(|| w.unlock(PW));
        std::thread::sleep(Duration::from_millis(30));
        w.lock();
    });
    assert!(!w.state().unlocked, "unlocked after being locked");
}

#[test]
fn easy_passwords_are_refused() {
    let w = wallet("http://127.0.0.1:1".into());
    w.begin_import(PHRASE).unwrap();
    for pw in ["1234567890", "aaaaaaaaaaaa", "password123", "Password1234", "qwertyuiop", "ethereum2026", "          ", "Jessica2026!", "Nathan2008!!"] {
        assert!(w.finish_setup(0, pw).is_err(), "accepted {pw:?}");
    }
}

#[test]
fn guessing_passwords_is_slow() {
    let w = ready("http://127.0.0.1:1".into());
    let t = Instant::now();
    assert!(w.unlock("wrong password").is_err());
    println!("one guess: {:?}", t.elapsed());
    assert!(t.elapsed() > Duration::from_millis(50));
}
