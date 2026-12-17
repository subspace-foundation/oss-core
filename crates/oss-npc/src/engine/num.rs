//! The engine's integer arithmetic: millionths, square roots, rotations, and
//! the named random streams.

use std::collections::HashMap;

use crate::value::Value;

/// One, in millionths.
pub const PPM: i64 = 1_000_000;

/// The 40 ship rotations as unit vectors in thousandths: rotation 0 points up
/// (−y), 10 right, 20 down, 30 left.
pub const ROT: [(i64, i64); 40] = [
    (0, -1000),
    (156, -988),
    (309, -951),
    (454, -891),
    (588, -809),
    (707, -707),
    (809, -588),
    (891, -454),
    (951, -309),
    (988, -156),
    (1000, 0),
    (988, 156),
    (951, 309),
    (891, 454),
    (809, 588),
    (707, 707),
    (588, 809),
    (454, 891),
    (309, 951),
    (156, 988),
    (0, 1000),
    (-156, 988),
    (-309, 951),
    (-454, 891),
    (-588, 809),
    (-707, 707),
    (-809, 588),
    (-891, 454),
    (-951, 309),
    (-988, 156),
    (-1000, 0),
    (-988, -156),
    (-951, -309),
    (-891, -454),
    (-809, -588),
    (-707, -707),
    (-588, -809),
    (-454, -891),
    (-309, -951),
    (-156, -988),
];

/// Division rounded down (toward minus infinity), as the page writes `//`.
pub fn fdiv(a: i64, b: i64) -> i64 {
    let q = a / b;
    if a % b != 0 && ((a < 0) != (b < 0)) {
        q - 1
    } else {
        q
    }
}

/// The non-negative remainder of `a` by a positive `b`.
pub fn fmod(a: i64, b: i64) -> i64 {
    a.rem_euclid(b)
}

/// Division rounded toward zero.
pub fn tdiv(a: i64, b: i64) -> i64 {
    let q = a.abs() / b.abs();
    if (a >= 0) == (b > 0) { q } else { -q }
}

/// The integer square root, rounded down (0 for n ≤ 0).
pub fn isqrt(n: i64) -> i64 {
    if n <= 0 {
        return 0;
    }
    let mut x = n;
    let mut y = (x + 1) / 2;
    while y < x {
        x = y;
        y = (x + n / x) / 2;
    }
    x
}

/// The rotation whose vector points most nearly along (dx, dy), or `default` for no direction.
pub fn rot_toward(dx: i64, dy: i64, default: usize) -> usize {
    if dx == 0 && dy == 0 {
        return default;
    }
    let (mut best, mut bk) = (None, 0);
    for (k, (vx, vy)) in ROT.iter().enumerate() {
        let d = dx as i128 * *vx as i128 + dy as i128 * *vy as i128;
        if best.is_none_or(|b| d > b) {
            best = Some(d);
            bk = k;
        }
    }
    bk
}

/// The rotation nearest an angle in millidegrees (clockwise from up).
pub fn rot_of_mdeg(a: i64) -> usize {
    fmod(fdiv(a + 4500, 9000), 40) as usize
}

/// FNV-1a, 64 bits.
pub fn fnv1a64(text: &str) -> u64 {
    let mut h: u64 = 0xCBF2_9CE4_8422_2325;
    for b in text.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01B3);
    }
    h
}

/// A decimal text times one million, rounded half away from zero.
fn ppm_text(s: &str) -> i64 {
    let s = s.trim();
    let (neg, s) = match s.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, s.strip_prefix('+').unwrap_or(s)),
    };
    let (mant, exp) = match s.find(['e', 'E']) {
        Some(i) => (&s[..i], s[i + 1..].parse::<i32>().unwrap_or(0)),
        None => (s, 0),
    };
    let (int, frac) = mant.split_once('.').unwrap_or((mant, ""));
    let digits: String = int
        .chars()
        .chain(frac.chars())
        .filter(char::is_ascii_digit)
        .collect();
    let digits = digits.trim_start_matches('0');
    // A digit string that fits i128 is used exactly. Longer ones keep 38
    // significant digits, round with the next digit, and add the discarded
    // count to the exponent, so they saturate or round like the exact value
    // instead of becoming 0.
    let (d, exp) = match digits.parse::<i128>() {
        Ok(d) => (d, exp),
        Err(_) if digits.len() > 38 => {
            let mut d = digits[..38].parse::<i128>().unwrap_or(0);
            if digits.as_bytes()[38] >= b'5' {
                d += 1;
            }
            (d, exp.saturating_add((digits.len() - 38) as i32))
        }
        Err(_) => (0, exp),
    };
    // value = d × 10^(exp − frac.len()); times 10^6. The shift is taken in i64
    // so that an exponent at either end of i32 cannot overflow it.
    let shift = 6 + i64::from(exp) - frac.len() as i64;
    let v = if shift >= 0 {
        d.saturating_mul(10i128.saturating_pow(shift as u32))
    } else {
        match 10i128.checked_pow(u32::try_from(-shift).unwrap_or(u32::MAX)) {
            // r ≥ p − r is 2r ≥ p without overflowing 2r.
            Some(p) => {
                let (q, r) = (d / p, d % p);
                if r >= p - r { q + 1 } else { q }
            }
            // The power is past i128, hence past every d, and d is less than
            // half of it, so the value rounds to 0.
            None => 0,
        }
    };
    let v = v.clamp(i64::MIN as i128, i64::MAX as i128) as i64;
    if neg { -v } else { v }
}

/// A fraction or multiplier as a whole number of millionths, rounded half away
/// from zero, worked exactly from the number's shortest decimal text.
pub fn ppm(x: &Value) -> i64 {
    match x {
        Value::Int(i) => i.saturating_mul(PPM),
        Value::Float(f) => ppm_text(&format!("{f}")),
        Value::Str(s) => ppm_text(s),
        _ => 0,
    }
}

/// A number written in a condition or event, in millionths.
pub fn num_text(text: &str) -> i64 {
    if text.contains('.') {
        ppm_text(text)
    } else {
        text.parse::<i64>().unwrap_or(0).saturating_mul(PPM)
    }
}

/// SplitMix64 streams, one per name, each seeded by the seed xor the name's FNV-1a.
#[derive(Debug, Clone)]
pub struct Rng {
    seed: u64,
    streams: HashMap<String, u64>,
}

impl Rng {
    /// Streams for a seed.
    pub fn new(seed: u64) -> Rng {
        Rng {
            seed,
            streams: HashMap::new(),
        }
    }

    /// The next 64 bits of the named stream.
    pub fn next(&mut self, name: &str) -> u64 {
        let s = *self
            .streams
            .get(name)
            .unwrap_or(&(self.seed ^ fnv1a64(name)));
        let s = s.wrapping_add(0x9E37_79B9_7F4A_7C15);
        self.streams.insert(name.to_string(), s);
        let mut z = s;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A number from 0 to n − 1 from the named stream.
    pub fn below(&mut self, name: &str, n: i64) -> i64 {
        (self.next(name) % n.max(1) as u64) as i64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn millionths_round_half_away_from_zero() {
        assert_eq!(ppm(&Value::Float(1.0000025)), 1_000_003);
        assert_eq!(ppm(&Value::Float(-0.0000005)), -1);
        assert_eq!(ppm(&Value::Float(0.1)), 100_000);
        assert_eq!(ppm(&Value::Int(2)), 2_000_000);
        assert_eq!(num_text("0.25"), 250_000);
        assert_eq!(num_text("3"), 3_000_000);
        assert_eq!(ppm_text("1e-7"), 0);
        assert_eq!(ppm_text("5e-7"), 1);
    }

    #[test]
    fn ppm_text_extremes_saturate_and_round() {
        // Exponents at either end of i32 must not overflow the shift.
        assert_eq!(ppm_text("1e2147483647"), i64::MAX);
        assert_eq!(ppm_text("-1e2147483647"), -i64::MAX);
        assert_eq!(ppm_text("1.0000000000e-2147483648"), 0);
        // A long digit string against a power past i128 must not overflow 2r,
        // and the tiny value rounds to 0.
        assert_eq!(ppm_text("99999999999999999999999999999999999999e-100"), 0);
        assert_eq!(ppm_text("-99999999999999999999999999999999999999e-100"), 0);
        // Huge values still saturate, as before; tiny ones still round to 0.
        assert_eq!(ppm_text("7e300"), i64::MAX);
        assert_eq!(ppm_text("0.00000000000000000000000000000000000000001"), 0);
    }

    #[test]
    fn ppm_text_long_digit_strings_follow_the_exponent() {
        // A digit string over 38 digits must not collapse to 0: it saturates
        // when huge, rounds to 0 when tiny, and stays exact when normal.
        let huge = format!("1{}", "0".repeat(50));
        assert_eq!(ppm_text(&huge), i64::MAX);
        assert_eq!(ppm_text(&format!("-{huge}")), -i64::MAX);
        let tiny = format!("0.{}e-60", "9".repeat(50));
        assert_eq!(ppm_text(&tiny), 0);
        assert_eq!(
            ppm_text("12345678901234567890123456789012345678901234567890e-45"),
            12_345_678_901
        );
        // 39 digits that still fit i128 are used exactly. Cut to 38 and rounded
        // with the 39th, the tail 4999…95 would become 5000…0 and round up.
        let d39 = format!("1{}4{}5e-26", "0".repeat(18), "9".repeat(18));
        assert_eq!(ppm_text(&d39), 1_000_000_000_000_000_000);
    }

    #[test]
    fn ppm_is_total_on_arbitrary_text() {
        // A deterministic stream, so no dependencies: strings shaped like
        // numbers, and strings of arbitrary characters, must all convert.
        let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut word = move || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            state ^ (state >> 33)
        };
        let shaped = [
            "",
            "0",
            "1",
            "5",
            "9",
            ".",
            "e",
            "E",
            "-",
            "+",
            "2147483647",
            "2147483648",
            "99999999999999999999999999999999999999",
            "1e2147483647",
            "1.0000000000e-2147483648",
            "0.00000000000000000000000000000000000000001",
        ];
        let chars: Vec<char> = "0123456789.-+eE \t"
            .chars()
            .chain('a'..='z')
            .chain('A'..='Z')
            .collect();
        for round in 0..2000 {
            let text = if round % 2 == 0 {
                let mut s = String::new();
                for _ in 0..(word() % 12) {
                    s.push_str(shaped[(word() % shaped.len() as u64) as usize]);
                }
                s
            } else {
                (0..word() % 40)
                    .map(|_| chars[(word() % chars.len() as u64) as usize])
                    .collect()
            };
            let _ = ppm(&Value::Str(text));
            let _ = ppm(&Value::Float(f64::from_bits(word())));
        }
    }

    #[test]
    fn integer_helpers() {
        assert_eq!(fdiv(-7, 2), -4);
        assert_eq!(tdiv(-7, 2), -3);
        assert_eq!(isqrt(99), 9);
        assert_eq!(rot_of_mdeg(-4500), 0);
        assert_eq!(rot_of_mdeg(-4501), 39);
        assert_eq!(rot_toward(1, 0, 3), 10);
        assert_eq!(rot_toward(0, 0, 3), 3);
    }
}
