//! The recovery phrase on disk, encrypted with the user's password.
//! scrypt turns the password into a key; AES-256-GCM encrypts and detects tampering.
//! Same file format as the earlier Electron version, so those wallets still open.
use crate::Result;
use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde::{Deserialize, Serialize};
use std::{fs, io::Write, path::{Path, PathBuf}};
use unicode_normalization::UnicodeNormalization;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

const TAG_LEN: usize = 16;
/// A real wallet file is under 1 KB. Anything far bigger is not one, so it is not read into memory.
const MAX_FILE: u64 = 64 * 1024;

/// Where the wallet file lives. Before it was called Sentinel, this app was "Eth Wallet", so a wallet
/// saved under that name is moved across once. If the move fails, the old file is used where it is.
pub fn vault_path(data_dir: &Path) -> PathBuf {
    let new = data_dir.join("Sentinel").join("vault.json");
    let old = data_dir.join("Eth Wallet").join("vault.json");
    if new.exists() || !old.exists() {
        return new;
    }
    let moved = fs::create_dir_all(data_dir.join("Sentinel")).and_then(|_| fs::rename(&old, &new));
    if moved.is_ok() { new } else { old }
}

#[derive(Serialize, Deserialize, Zeroize, ZeroizeOnDrop, PartialEq)]
pub struct Secret {
    pub phrase: String,
    pub index: u32,
}

#[derive(Serialize, Deserialize)]
struct VaultFile {
    version: u32,
    salt: String,
    iv: String,
    tag: String,
    data: String,
}

fn cipher(password: &str, salt: &[u8]) -> Result<Aes256Gcm> {
    let password: Zeroizing<String> = Zeroizing::new(password.nfkc().collect());
    let params = scrypt::Params::new(17, 8, 1).map_err(|e| e.to_string())?; // N = 2^17, 128 MB
    let mut key = Zeroizing::new([0u8; 32]);
    scrypt::scrypt(password.as_bytes(), salt, &params, key.as_mut()).map_err(|e| e.to_string())?;
    Aes256Gcm::new_from_slice(key.as_ref()).map_err(|e| e.to_string())
}

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes).map_err(|_| "Windows could not supply secure random numbers.".to_string())?;
    Ok(bytes)
}

fn encrypt(secret: &Secret, password: &str) -> Result<VaultFile> {
    let salt = random::<16>()?;
    let iv = random::<12>()?;
    let plain = Zeroizing::new(serde_json::to_vec(secret).map_err(|e| e.to_string())?);
    let sealed = cipher(password, &salt)?
        .encrypt(&Nonce::from(iv), plain.as_slice())
        .map_err(|_| "Could not encrypt the wallet.".to_string())?;
    let (data, tag) = sealed.split_at(sealed.len() - TAG_LEN);
    Ok(VaultFile { version: 1, salt: B64.encode(salt), iv: B64.encode(iv), tag: B64.encode(tag), data: B64.encode(data) })
}

pub fn load(file: &Path, password: &str) -> Result<Secret> {
    const DAMAGED: &str = "The wallet file is damaged.";
    let size = fs::metadata(file).map_err(|e| format!("Could not read the wallet file. {e}"))?.len();
    if size > MAX_FILE {
        return Err(DAMAGED.into());
    }
    let text = fs::read_to_string(file).map_err(|e| format!("Could not read the wallet file. {e}"))?;
    let v: VaultFile = serde_json::from_str(&text).map_err(|_| DAMAGED)?;
    if v.version != 1 {
        return Err("This wallet file is from an unknown version.".into());
    }
    let decode = |s: &str| B64.decode(s).map_err(|_| DAMAGED.to_string());
    let iv: [u8; 12] = decode(&v.iv)?.try_into().map_err(|_| DAMAGED)?;
    let tag = decode(&v.tag)?;
    if tag.len() != TAG_LEN {
        return Err(DAMAGED.into());
    }
    let mut sealed = decode(&v.data)?;
    sealed.extend(tag);
    let plain = cipher(password, &decode(&v.salt)?)?
        .decrypt(&Nonce::from(iv), sealed.as_slice())
        .map_err(|_| "Wrong password (or the wallet file is damaged).".to_string())?;
    serde_json::from_slice(&Zeroizing::new(plain)).map_err(|_| DAMAGED.into())
}

/// Write to a temp file, prove it decrypts, then swap it in. Never leaves a half-written vault.
pub fn save(file: &Path, secret: &Secret, password: &str) -> Result<()> {
    let io = |e: std::io::Error| format!("Could not save the wallet. {e}");
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir).map_err(io)?;
    }
    let tmp = file.with_extension("json.tmp");
    let body = serde_json::to_vec_pretty(&encrypt(secret, password)?).map_err(|e| e.to_string())?;
    {
        let mut f = fs::File::create(&tmp).map_err(io)?;
        f.write_all(&body).map_err(io)?;
        f.sync_all().map_err(io)?;
    }
    if load(&tmp, password)? != *secret {
        return Err("The saved wallet failed verification.".into());
    }
    fs::rename(&tmp, file).map_err(io)
}

pub fn remove(file: &Path) -> Result<()> {
    let _ = fs::remove_file(file.with_extension("json.tmp"));
    match fs::remove_file(file) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("Could not remove the wallet file. {e}")),
        _ => Ok(()),
    }
}
