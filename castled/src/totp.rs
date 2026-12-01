//! One-time codes for saved logins (the six digits an authenticator app shows), written
//! in-house: SHA-1 (RFC 3174), HMAC (RFC 2104), base32 (RFC 4648) and TOTP (RFC 6238, over
//! HOTP, RFC 4226). SHA-1 is weak for signatures; here it is only what every site's codes are
//! made with, so the codes match the site's.
//!
//! The wallet keeps the secret (the text under a site's QR code, or the whole otpauth://
//! link) with the login, and the box works the code out when it is asked (`/wallet/code`),
//! so the secret itself never needs to leave the box.

/// Seconds each code lasts, and its length, unless the otpauth link says otherwise.
pub const PERIOD: u64 = 30;
pub const DIGITS: u32 = 6;

/// SHA-1 of `data` (RFC 3174).
pub fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x6745_2301, 0xEFCD_AB89, 0x98BA_DCFE, 0x1032_5476, 0xC3D2_E1F0];
    let mut msg = data.to_vec();
    let bits = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bits.to_be_bytes());
    for block in msg.chunks_exact(64) {
        let mut w = [0u32; 80];
        for (i, word) in block.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5A82_7999),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let t = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(*wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = t;
        }
        for (x, y) in h.iter_mut().zip([a, b, c, d, e]) {
            *x = x.wrapping_add(y);
        }
    }
    let mut out = [0u8; 20];
    for (i, x) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&x.to_be_bytes());
    }
    out
}

/// HMAC-SHA1 of `msg` under `key` (RFC 2104).
pub fn hmac_sha1(key: &[u8], msg: &[u8]) -> [u8; 20] {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..20].copy_from_slice(&sha1(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut inner: Vec<u8> = k.iter().map(|b| b ^ 0x36).collect();
    inner.extend_from_slice(msg);
    let mut outer: Vec<u8> = k.iter().map(|b| b ^ 0x5c).collect();
    outer.extend_from_slice(&sha1(&inner));
    sha1(&outer)
}

/// The bytes of a base32 secret (RFC 4648). Spaces, dashes, padding and lower case are
/// allowed, as sites print them; any other character makes it not a secret.
pub fn base32(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut buf, mut bits) = (0u32, 0u32);
    for c in text.chars().filter(|c| !matches!(c, ' ' | '-' | '=')) {
        let v = match c.to_ascii_uppercase() {
            c @ 'A'..='Z' => c as u32 - 'A' as u32,
            c @ '2'..='7' => c as u32 - '2' as u32 + 26,
            _ => return None,
        };
        buf = (buf << 5) | v;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    if out.is_empty() { None } else { Some(out) }
}

/// The code for counter `counter` (RFC 4226), `digits` long.
pub fn hotp(key: &[u8], counter: u64, digits: u32) -> String {
    let mac = hmac_sha1(key, &counter.to_be_bytes());
    let at = (mac[19] & 0x0f) as usize;
    let n = u32::from_be_bytes([mac[at] & 0x7f, mac[at + 1], mac[at + 2], mac[at + 3]]);
    format!("{:0width$}", n % 10u32.pow(digits), width = digits as usize)
}

/// What a saved secret says: the key, and how long its codes are and last.
#[derive(Debug, PartialEq)]
pub struct Secret {
    pub key: Vec<u8>,
    pub digits: u32,
    pub period: u64,
}

/// Reads what was saved: a bare base32 secret, or an `otpauth://totp/...?secret=...` link
/// (digits and period read from it when given; only SHA-1 links, the kind nearly every site
/// uses). None when it is neither.
pub fn parse(saved: &str) -> Option<Secret> {
    let s = saved.trim();
    let Some(rest) = s.strip_prefix("otpauth://") else {
        return base32(s).map(|key| Secret { key, digits: DIGITS, period: PERIOD });
    };
    let (kind, query) = rest.split_once('?')?;
    if !kind.to_ascii_lowercase().starts_with("totp/") && !kind.eq_ignore_ascii_case("totp") {
        return None;
    }
    let (mut key, mut digits, mut period) = (None, DIGITS, PERIOD);
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        match k.to_ascii_lowercase().as_str() {
            "secret" => key = base32(&v.replace("%20", "")),
            "digits" => digits = v.parse().ok().filter(|d| (6..=8).contains(d))?,
            "period" => period = v.parse().ok().filter(|p| (1..=300).contains(p))?,
            "algorithm" if !v.eq_ignore_ascii_case("sha1") => return None,
            _ => {}
        }
    }
    Some(Secret { key: key?, digits, period })
}

/// The code at `unix_seconds`, and how many seconds it has left.
pub fn code(secret: &Secret, unix_seconds: u64) -> (String, u64) {
    let step = unix_seconds / secret.period;
    (hotp(&secret.key, step, secret.digits), secret.period - unix_seconds % secret.period)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn sha1_matches_the_standard() {
        // RFC 3174 and FIPS 180 examples
        assert_eq!(hex(&sha1(b"abc")), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(hex(&sha1(b"")), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(hex(&sha1(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq")), "84983e441c3bd26ebaae4aa1f95129e5e54670f1");
        assert_eq!(hex(&sha1(&vec![b'a'; 1_000_000])), "34aa973cd4c4daa4f61eeb2bdbad27316534016f");
    }

    #[test]
    fn hmac_matches_the_standard() {
        // RFC 2202 test cases 1, 2 and 6 (a key longer than a block)
        assert_eq!(hex(&hmac_sha1(&[0x0b; 20], b"Hi There")), "b617318655057264e28bc0b6fb378c8ef146be00");
        assert_eq!(hex(&hmac_sha1(b"Jefe", b"what do ya want for nothing?")), "effcdf6ae5eb2fa2d27416d5f184df9c259a7c79");
        assert_eq!(hex(&hmac_sha1(&[0xaa; 80], b"Test Using Larger Than Block-Size Key - Hash Key First")), "aa4ae5e15272d00e95705637ce8a3b55ed402112");
    }

    #[test]
    fn hotp_matches_rfc_4226() {
        let key = b"12345678901234567890";
        let want = ["755224", "287082", "359152", "969429", "338314", "254676", "287922", "162583", "399871", "520489"];
        for (counter, code) in want.iter().enumerate() {
            assert_eq!(hotp(key, counter as u64, 6), *code);
        }
    }

    #[test]
    fn totp_matches_rfc_6238() {
        let secret = Secret { key: b"12345678901234567890".to_vec(), digits: 8, period: 30 };
        for (t, want) in [(59, "94287082"), (1_111_111_109, "07081804"), (1_111_111_111, "14050471"), (1_234_567_890, "89005924"), (2_000_000_000, "69279037"), (20_000_000_000, "65353130")] {
            assert_eq!(code(&secret, t).0, want, "at {t}");
        }
        assert_eq!(code(&secret, 59).1, 1);
        assert_eq!(code(&secret, 60).1, 30);
    }

    #[test]
    fn base32_reads_secrets_as_sites_print_them() {
        // "12345678901234567890" in base32
        let want = b"12345678901234567890".to_vec();
        assert_eq!(base32("GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ"), Some(want.clone()));
        assert_eq!(base32("gezd gnbv gy3t qojq gezd gnbv gy3t qojq"), Some(want));
        assert_eq!(base32("MZXW6==="), Some(b"foo".to_vec()));
        assert_eq!(base32("not a secret!"), None);
        assert_eq!(base32(""), None);
        assert_eq!(base32("0189"), None); // 0, 1, 8 and 9 are not base32
    }

    #[test]
    fn otpauth_links_are_read() {
        let s = parse("otpauth://totp/Example:me@example.com?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&issuer=Example&digits=8&period=60").unwrap();
        assert_eq!(s, Secret { key: b"12345678901234567890".to_vec(), digits: 8, period: 60 });
        let plain = parse("  GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ ").unwrap();
        assert_eq!((plain.digits, plain.period), (6, 30));
        // Counter codes, other hashes and nonsense are refused rather than shown wrong.
        assert_eq!(parse("otpauth://hotp/x?secret=GEZDGNBV&counter=1"), None);
        assert_eq!(parse("otpauth://totp/x?secret=GEZDGNBV&algorithm=SHA256"), None);
        assert_eq!(parse("otpauth://totp/x?secret=GEZDGNBV&digits=12"), None);
        assert_eq!(parse("otpauth://totp/x?issuer=nobody"), None);
        assert_eq!(parse("hunter2!"), None);
    }
}
