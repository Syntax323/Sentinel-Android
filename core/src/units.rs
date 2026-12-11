use alloy_primitives::U256;

const DECIMALS: usize = 18;

/// Strict on purpose: digits with an optional decimal part. No signs, commas or exponents.
pub fn parse_eth(input: &str) -> Option<U256> {
    let (whole, frac) = match input.split_once('.') {
        Some((w, f)) if !f.is_empty() => (w, f),
        Some(_) => return None,
        None => (input, ""),
    };
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if whole.is_empty() || whole.len() > 30 || frac.len() > DECIMALS || !digits(whole) || !digits(frac) {
        return None;
    }
    U256::from_str_radix(&format!("{whole}{frac:0<DECIMALS$}"), 10).ok()
}

pub fn format_eth(wei: U256) -> String {
    let s = format!("{:0>width$}", wei.to_string(), width = DECIMALS + 1);
    let (whole, frac) = s.split_at(s.len() - DECIMALS);
    let frac = frac.trim_end_matches('0');
    format!("{whole}.{}", if frac.is_empty() { "0" } else { frac })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amounts() {
        assert_eq!(parse_eth("1"), Some(U256::from(10u64.pow(18))));
        assert_eq!(parse_eth("0.000000000000000001"), Some(U256::from(1)));
        assert_eq!(parse_eth("12.05").map(format_eth).as_deref(), Some("12.05"));
        for bad in ["", ".", "1.", ".5", "-1", "+1", "1e3", "1,5", "0x1", " 1", "1.2.3", "0.0000000000000000001", "1_0"] {
            assert_eq!(parse_eth(bad), None, "{bad}");
        }
        assert_eq!(format_eth(U256::ZERO), "0.0");
        assert_eq!(format_eth(U256::from(1)), "0.000000000000000001");
    }
}
