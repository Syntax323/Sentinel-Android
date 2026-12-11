//! Refuses passwords that guessing tools try early. Someone who copies the wallet file can guess
//! as often as they like, so the password is what stands between them and the money.
//!
//! Strength is estimated by zxcvbn, which knows common passwords, names, words, dates, keyboard
//! patterns and substitutions like "p@ssw0rd".
use crate::Result;
use unicode_normalization::UnicodeNormalization;
use zeroize::Zeroizing;

const MIN_LENGTH: usize = 10;
/// At least 10^12 guesses. With the slow password hashing in vault.rs, that is years of work.
const MIN_GUESSES_LOG10: f64 = 12.0;
/// Words an attacker would try first against this particular app.
const APP_WORDS: &[&str] = &["sentinel", "ethereum", "wallet", "metamask", "bitcoin", "crypto", "blockchain", "hold", "sign", "send"];

pub fn check(password: &str) -> Result<()> {
    let password: Zeroizing<String> = Zeroizing::new(password.nfkc().collect());
    if password.chars().count() < MIN_LENGTH {
        return Err(format!("Use a password of at least {MIN_LENGTH} characters."));
    }
    if zxcvbn::zxcvbn(&password, APP_WORDS).guesses_log10() < MIN_GUESSES_LOG10 {
        return Err("That password is too easy to guess. Try four or more unrelated words.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::check;

    #[test]
    fn passwords() {
        for bad in [
            "short", "1234567890", "aaaaaaaaaaaa", "password123", "Password1234!", "qwertyuiop", "ethereum2026",
            "abcabcabcabc", "          ", "Jessica2026!", "Michael1990!", "Nathan2008!!", "Matrix1999!!",
            "Ashley19891!", "Summer2026!!", "Charlie12345", "correct horse", "P@ssw0rd2026!",
        ] {
            assert!(check(bad).is_err(), "{bad}");
        }
        for good in ["correct horse battery", "zebra-quartz-9917-lamp", "tractor lemon basin violet", "Gx9#mQ2v!Lp7", "pässword ﬁne 123 tree"] {
            assert!(check(good).is_ok(), "{good}");
        }
    }
}
