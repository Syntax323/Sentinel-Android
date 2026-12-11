//! The account key: derived from the recovery phrase, used only to sign, wiped from memory on drop.
use crate::Result;
use alloy_primitives::{Address, Signature, B256, U256};
use k256::ecdsa::{SigningKey, VerifyingKey};
use zeroize::Zeroizing;

pub const MAX_ACCOUNT: u32 = 1000;

pub struct Signer {
    key: SigningKey,
    pub address: Address,
}

fn address_of(key: &VerifyingKey) -> Address {
    Address::from_raw_public_key(&key.to_sec1_point(false).as_bytes()[1..])
}

impl Signer {
    /// The standard path used by MetaMask, Trust, Rabby, Coinbase Wallet and most others.
    pub fn derive(phrase: &str, index: u32) -> Result<Self> {
        if index > MAX_ACCOUNT {
            return Err("Bad account number.".into());
        }
        let bad = "Could not open that recovery phrase.";
        let m = bip39::Mnemonic::parse_in_normalized(bip39::Language::English, phrase).map_err(|_| bad)?;
        let seed = Zeroizing::new(m.to_seed_normalized(""));
        let path = format!("m/44'/60'/0'/0/{index}").parse().map_err(|_| bad)?;
        let key = bip32::XPrv::derive_from_path(seed.as_slice(), &path).map_err(|_| bad)?.private_key().clone();
        let address = address_of(key.verifying_key());
        Ok(Self { key, address })
    }

    /// Signs, then proves the result recovers to this account before anyone can use it.
    pub fn sign(&self, hash: B256) -> Result<Signature> {
        let (sig, id) = self.key.sign_prehash_recoverable(hash.as_slice());
        let who = VerifyingKey::recover_from_prehash(hash.as_slice(), &sig, id).ok().map(|k| address_of(&k));
        if who != Some(self.address) || sig.normalize_s() != sig {
            return Err("The signature failed its self-check. Nothing was sent.".into());
        }
        let (r, s) = sig.split_bytes();
        Ok(Signature::new(U256::from_be_slice(&r), U256::from_be_slice(&s), id.is_y_odd()))
    }
}
