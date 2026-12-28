//! Plain sums and tables about the hardware.

/// What the firmware says about the memory modules.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modules {
    pub slots: u32,
    pub used: u32,
    /// Speed in MT/s; 0 when nobody said.
    pub mts: u32,
}

/// Reads the SMBIOS structure table (without the 8-byte header Windows puts in front of it).
pub fn modules(table: &[u8]) -> Modules {
    let mut out = Modules::default();
    let mut offset = 0usize;
    while offset + 4 <= table.len() {
        let ty = table[offset];
        let len = table[offset + 1] as usize;
        if len < 4 || offset + len > table.len() || ty == 127 {
            break;
        }
        if ty == 17 {
            out.slots += 1;
            let size = if len >= 0x0E { u16::from_le_bytes([table[offset + 0x0C], table[offset + 0x0D]]) } else { 0 };
            if size != 0 {
                out.used += 1;
                let valid = |v: Option<u16>| v.filter(|&x| x != 0 && x != 0xFFFF);
                let speed = (len >= 0x17).then(|| u16::from_le_bytes([table[offset + 0x15], table[offset + 0x16]]));
                let configured = (len >= 0x22).then(|| u16::from_le_bytes([table[offset + 0x20], table[offset + 0x21]]));
                if let Some(s) = valid(configured).or_else(|| valid(speed)) {
                    out.mts = out.mts.max(u32::from(s));
                }
            }
        }
        // Each SMBIOS structure is followed by NUL-terminated strings ending in a double NUL.
        let mut pos = offset + len;
        let mut found = false;
        while pos + 1 < table.len() {
            if table[pos] == 0 && table[pos + 1] == 0 {
                offset = pos + 2;
                found = true;
                break;
            }
            pos += 1;
        }
        if !found {
            break;
        }
    }
    out
}

/// Megabits per second.
pub fn mbps(bytes: u64, secs: f64) -> f64 {
    if !secs.is_finite() || secs <= 0.0 {
        return 0.0;
    }
    (bytes as f64) * 8.0 / 1e6 / secs
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rng(u64);

    impl Rng {
        fn new(seed: u64) -> Self {
            Self(seed)
        }

        fn next_u64(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }

        fn next_u16(&mut self) -> u16 {
            (self.next_u64() & 0xFFFF) as u16
        }

        fn next_usize(&mut self, bound: usize) -> usize {
            (self.next_u64() as usize) % bound
        }

        fn next_bool(&mut self) -> bool {
            self.next_u64() & 1 == 1
        }
    }

    fn push_struct(buf: &mut Vec<u8>, ty: u8, handle: u16, formatted_body: &[u8], strings: &[&str]) {
        let len = 4 + formatted_body.len();
        assert!(len <= u8::MAX as usize);
        buf.push(ty);
        buf.push(len as u8);
        buf.extend_from_slice(&handle.to_le_bytes());
        buf.extend_from_slice(formatted_body);
        if strings.is_empty() {
            buf.extend_from_slice(&[0, 0]);
        } else {
            for s in strings {
                assert!(!s.is_empty() && !s.as_bytes().contains(&0));
                buf.extend_from_slice(s.as_bytes());
                buf.push(0);
            }
            buf.push(0);
        }
    }

    fn push_type17(buf: &mut Vec<u8>, handle: u16, len: usize, size: u16, speed: Option<u16>, configured: Option<u16>, strings: &[&str]) {
        assert!(len >= 0x0E && len <= u8::MAX as usize);
        let mut body = vec![0u8; len - 4];
        body[0x0C - 4..0x0E - 4].copy_from_slice(&size.to_le_bytes());
        if let Some(sp) = speed {
            assert!(len >= 0x17);
            body[0x15 - 4..0x17 - 4].copy_from_slice(&sp.to_le_bytes());
        }
        if let Some(cfg) = configured {
            assert!(len >= 0x22);
            body[0x20 - 4..0x22 - 4].copy_from_slice(&cfg.to_le_bytes());
        }
        push_struct(buf, 17, handle, &body, strings);
    }

    fn push_end(buf: &mut Vec<u8>) {
        push_struct(buf, 127, 0xFEFF, &[], &[]);
    }

    fn assert_close(actual: f64, expected: f64, rel_tol: f64) {
        assert!(actual.is_finite(), "expected finite value near {expected}, got {actual}");
        let diff = (actual - expected).abs();
        let scale = expected.abs().max(1.0);
        assert!(diff <= rel_tol * scale, "actual {actual} != expected {expected} (diff {diff})");
    }

    #[test]
    fn modules_empty_and_short_inputs() {
        assert_eq!(modules(&[]), Modules::default());
        assert_eq!(modules(&[17]), Modules::default());
        assert_eq!(modules(&[17, 4]), Modules::default());
        assert_eq!(modules(&[17, 4, 0]), Modules::default());
    }

    #[test]
    fn modules_mixed_slots_and_max_speed() {
        let mut table = Vec::new();
        push_struct(&mut table, 0, 0x0000, &[0u8; 20], &["BIOSVendor", "1.0"]);
        push_struct(&mut table, 16, 0x0010, &[0u8; 19], &[]);
        push_type17(&mut table, 0x0011, 0x28, 16384, Some(4800), Some(4800), &["DIMM_A1", "BANK 0"]);
        push_type17(&mut table, 0x0012, 0x28, 0, Some(0), Some(0), &["DIMM_A2"]);
        push_type17(&mut table, 0x0013, 0x28, 16384, Some(5600), Some(5200), &["DIMM_B1", "BANK 1"]);
        push_type17(&mut table, 0x0014, 0x28, 0, None, None, &[]);
        push_end(&mut table);

        assert_eq!(modules(&table), Modules { slots: 4, used: 2, mts: 5200 });
    }

    #[test]
    fn modules_prefers_configured_speed_over_higher_raw_speed() {
        let mut table = Vec::new();
        push_type17(&mut table, 1, 0x28, 8192, Some(4800), Some(3200), &["DIMM0"]);
        push_end(&mut table);

        assert_eq!(modules(&table), Modules { slots: 1, used: 1, mts: 3200 });
    }

    #[test]
    fn modules_falls_back_when_configured_is_zero_or_ffff() {
        let mut table = Vec::new();
        push_type17(&mut table, 1, 0x28, 8192, Some(2400), Some(0), &[]);
        push_type17(&mut table, 2, 0x28, 8192, Some(3600), Some(0xFFFF), &[]);
        push_type17(&mut table, 3, 0x28, 8192, Some(0xFFFF), Some(0xFFFF), &[]);
        push_type17(&mut table, 4, 0x28, 8192, Some(0), Some(0), &[]);
        push_end(&mut table);

        assert_eq!(modules(&table), Modules { slots: 4, used: 4, mts: 3600 });
    }

    #[test]
    fn modules_ignores_speed_of_empty_slots() {
        let mut table = Vec::new();
        push_type17(&mut table, 1, 0x28, 0, Some(6400), Some(6000), &["EMPTY"]);
        push_type17(&mut table, 2, 0x28, 8192, Some(3200), Some(2933), &["USED"]);
        push_end(&mut table);

        assert_eq!(modules(&table), Modules { slots: 2, used: 1, mts: 2933 });

        let mut all_empty = Vec::new();
        push_type17(&mut all_empty, 1, 0x28, 0, Some(4800), Some(4800), &[]);
        push_type17(&mut all_empty, 2, 0x28, 0, Some(3200), Some(0), &[]);
        push_end(&mut all_empty);

        assert_eq!(modules(&all_empty), Modules { slots: 2, used: 0, mts: 0 });
    }

    #[test]
    fn modules_special_size_sentinels_count_as_used() {
        let mut table = Vec::new();
        push_type17(&mut table, 1, 0x28, 0xFFFF, Some(2666), Some(0), &[]);
        push_type17(&mut table, 2, 0x28, 0x7FFF, Some(3200), Some(3200), &[]);
        push_end(&mut table);

        assert_eq!(modules(&table), Modules { slots: 2, used: 2, mts: 3200 });
    }

    #[test]
    fn modules_respects_formatted_length_boundaries() {
        // SMBIOS 2.1: length 0x15 has Size (0x0C) but no Speed (0x15) or Configured (0x20).
        let mut t21 = Vec::new();
        push_type17(&mut t21, 1, 0x15, 4096, None, None, &["ZZZZ"]);
        assert_eq!(modules(&t21), Modules { slots: 1, used: 1, mts: 0 });

        // Length 0x16 is 1 byte short of Speed (0x15..0x17); must not bleed into string bytes.
        let mut t16 = Vec::new();
        push_type17(&mut t16, 1, 0x16, 4096, None, None, &["ZZZZ"]);
        assert_eq!(modules(&t16), Modules { slots: 1, used: 1, mts: 0 });

        // Length 0x17 has Speed, no Configured.
        let mut t17 = Vec::new();
        push_type17(&mut t17, 1, 0x17, 4096, Some(2133), None, &["ZZZZ"]);
        assert_eq!(modules(&t17), Modules { slots: 1, used: 1, mts: 2133 });

        // Length 0x21 is 1 byte short of Configured (0x20..0x22); must fall back to Speed.
        let mut t21_cfg = Vec::new();
        push_type17(&mut t21_cfg, 1, 0x21, 4096, Some(2400), None, &["ZZZZ"]);
        assert_eq!(modules(&t21_cfg), Modules { slots: 1, used: 1, mts: 2400 });

        // Length 0x22 is exact minimum for Configured.
        let mut t22 = Vec::new();
        push_type17(&mut t22, 1, 0x22, 4096, Some(3200), Some(2666), &["ZZZZ"]);
        assert_eq!(modules(&t22), Modules { slots: 1, used: 1, mts: 2666 });
    }

    #[test]
    fn modules_stops_at_type_127() {
        let mut table = Vec::new();
        push_type17(&mut table, 1, 0x28, 8192, Some(3200), Some(3200), &["BEFORE"]);
        push_end(&mut table);
        push_type17(&mut table, 2, 0x28, 8192, Some(6400), Some(6400), &["AFTER"]);

        assert_eq!(modules(&table), Modules { slots: 1, used: 1, mts: 3200 });
    }

    #[test]
    fn modules_stops_on_invalid_length_and_truncation() {
        // length == 0 must stop immediately (no infinite loop) and preserve prior results.
        let mut zero_len = Vec::new();
        push_type17(&mut zero_len, 1, 0x28, 8192, Some(3200), Some(3200), &[]);
        zero_len.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
        push_type17(&mut zero_len, 2, 0x28, 8192, Some(6400), Some(6400), &[]);
        assert_eq!(modules(&zero_len), Modules { slots: 1, used: 1, mts: 3200 });

        // length == 3 (< 4) must stop and preserve prior results.
        let mut short_len = Vec::new();
        push_type17(&mut short_len, 1, 0x28, 8192, Some(3200), Some(3200), &[]);
        short_len.extend_from_slice(&[1, 3, 0, 0, 0, 0]);
        push_type17(&mut short_len, 2, 0x28, 8192, Some(6400), Some(6400), &[]);
        assert_eq!(modules(&short_len), Modules { slots: 1, used: 1, mts: 3200 });

        // Truncated formatted section of second structure must stop cleanly.
        let mut truncated = Vec::new();
        push_type17(&mut truncated, 1, 0x28, 8192, Some(3200), Some(3200), &[]);
        truncated.extend_from_slice(&[17, 0x28, 2, 0, 0, 0, 0, 0]);
        assert_eq!(modules(&truncated), Modules { slots: 1, used: 1, mts: 3200 });

        // Unterminated string table and tiny Type 17 must not panic or hang.
        let mut unterminated = Vec::new();
        push_type17(&mut unterminated, 1, 0x28, 8192, Some(3200), Some(3200), &["DIMM"]);
        unterminated.pop(); // remove final NUL
        let m = modules(&unterminated);
        assert!(m.used <= m.slots && m.slots <= 1);

        let mut tiny17 = Vec::new();
        push_struct(&mut tiny17, 17, 1, &[0u8; 4], &[]);
        let m = modules(&tiny17);
        assert!(m.used <= m.slots && m.slots <= 1);
    }

    #[test]
    fn modules_randomized_valid_tables_match_oracle() {
        let mut rng = Rng::new(0x5EED_1717_CAFE_BABE);
        let type17_lens = [0x15, 0x16, 0x17, 0x1B, 0x21, 0x22, 0x28, 0x5C];
        let other_types = [0u8, 1, 2, 3, 4, 7, 16, 19, 32];
        let sample_strings = ["DIMM_A1", "Bank 0", "VendorX", "SN123456"];

        for case in 0..200 {
            let mut table = Vec::new();
            let mut expected = Modules::default();
            let count = rng.next_usize(14);
            let mut ended = false;

            for i in 0..count {
                let handle = (i + 1) as u16;
                let str_count = rng.next_usize(4);
                let strings = &sample_strings[..str_count];

                let pick = rng.next_usize(10);
                if pick == 0 && !ended {
                    push_end(&mut table);
                    ended = true;
                    continue;
                }

                if pick <= 5 {
                    let len = type17_lens[rng.next_usize(type17_lens.len())];
                    let size = match rng.next_usize(5) {
                        0 => 0,
                        1 => 0xFFFF,
                        2 => 0x7FFF,
                        _ => (rng.next_u16() % 32767) + 1,
                    };
                    let gen_speed = |r: &mut Rng| -> u16 {
                        match r.next_usize(5) {
                            0 => 0,
                            1 => 0xFFFF,
                            _ => 800 + (r.next_u16() % 6400),
                        }
                    };
                    let speed = (len >= 0x17).then(|| gen_speed(&mut rng));
                    let configured = (len >= 0x22).then(|| gen_speed(&mut rng));
                    push_type17(&mut table, handle, len, size, speed, configured, strings);

                    if !ended {
                        expected.slots += 1;
                        if size != 0 {
                            expected.used += 1;
                            let valid = |v: Option<u16>| v.filter(|&x| x != 0 && x != 0xFFFF);
                            if let Some(s) = valid(configured).or_else(|| valid(speed)) {
                                expected.mts = expected.mts.max(u32::from(s));
                            }
                        }
                    }
                } else {
                    let ty = other_types[rng.next_usize(other_types.len())];
                    let body_len = rng.next_usize(48);
                    let mut body = vec![0u8; body_len];
                    for b in &mut body {
                        *b = (rng.next_u64() & 0xFF) as u8;
                    }
                    push_struct(&mut table, ty, handle, &body, strings);
                }
            }

            if !ended && rng.next_bool() {
                push_end(&mut table);
            }

            assert_eq!(modules(&table), expected, "mismatch on random case {case}");
        }
    }

    #[test]
    fn modules_randomized_garbage_and_truncations_never_panic() {
        let mut rng = Rng::new(0xBAD5_EED0_DEAD_BEEF);

        for fill in [0x00u8, 0xFF, 0x11, 0x7F] {
            let buf = vec![fill; 128];
            let m = modules(&buf);
            assert!(m.used <= m.slots);
            assert!(m.mts <= u32::from(u16::MAX - 1));
        }

        for _ in 0..500 {
            let len = rng.next_usize(256);
            let mut buf = vec![0u8; len];
            for b in &mut buf {
                *b = (rng.next_u64() & 0xFF) as u8;
            }
            let m = modules(&buf);
            assert!(m.used <= m.slots);
            assert!(m.mts <= u32::from(u16::MAX - 1));
        }

        // Every prefix of a valid table must parse without panicking.
        let mut valid = Vec::new();
        push_struct(&mut valid, 0, 1, &[1, 2, 3, 4], &["BIOS"]);
        push_type17(&mut valid, 2, 0x28, 16384, Some(4800), Some(4800), &["DIMM0", "BANK0"]);
        push_type17(&mut valid, 3, 0x28, 0, Some(3200), Some(3200), &["DIMM1"]);
        push_end(&mut valid);

        for cut in 0..=valid.len() {
            let m = modules(&valid[..cut]);
            assert!(m.used <= m.slots);
            assert!(m.slots <= 2);
            assert!(m.mts <= 4800);
        }
    }

    #[test]
    fn mbps_basic_values() {
        assert_eq!(mbps(0, 1.0), 0.0);
        assert_close(mbps(125_000, 1.0), 1.0, 1e-12);
        assert_close(mbps(125_000_000, 1.0), 1000.0, 1e-12);
        assert_close(mbps(12_500_000, 0.5), 200.0, 1e-12);
        assert_close(mbps(1_000_000, 8.0), 1.0, 1e-12);
    }

    #[test]
    fn mbps_non_positive_or_non_finite_secs_returns_zero() {
        for bad_secs in [0.0, -0.0, -1e-12, -1.0, f64::NEG_INFINITY, f64::INFINITY, f64::NAN] {
            let res = mbps(1_000_000, bad_secs);
            assert_eq!(res, 0.0, "expected 0.0 for secs={bad_secs:?}, got {res:?}");
            assert!(res.is_finite());
        }
    }

    #[test]
    fn mbps_large_bytes_no_u64_overflow() {
        let max_expected = (u64::MAX as f64) * 8.0 / 1e6;
        assert_close(mbps(u64::MAX, 1.0), max_expected, 1e-12);

        let big = 1u64 << 62;
        let big_expected = (big as f64) * 8.0 / 1e6 / 10.0;
        assert_close(mbps(big, 10.0), big_expected, 1e-12);
    }

    #[test]
    fn mbps_randomized_properties() {
        let mut rng = Rng::new(0xA1B2_C3D4_E5F6_0718);
        for _ in 0..500 {
            let b1 = rng.next_u64();
            let b2 = rng.next_u64();
            let (lo, hi) = if b1 <= b2 { (b1, b2) } else { (b2, b1) };
            // Positive finite secs spanning [1e-6, 1e6].
            let exp = ((rng.next_u64() % 1200) as f64) / 100.0 - 6.0;
            let secs = 10f64.powf(exp);

            let r_lo = mbps(lo, secs);
            let r_hi = mbps(hi, secs);
            let expected_lo = (lo as f64) * 8.0 / 1e6 / secs;
            let expected_hi = (hi as f64) * 8.0 / 1e6 / secs;

            assert!(r_lo >= 0.0 && r_hi >= 0.0);
            assert!(r_lo <= r_hi);
            assert_close(r_lo, expected_lo, 1e-12);
            assert_close(r_hi, expected_hi, 1e-12);
            assert_close(mbps(hi, secs * 2.0), r_hi / 2.0, 1e-12);
        }
    }
}
