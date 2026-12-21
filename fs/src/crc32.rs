//! CRC-32 (IEEE 802.3, reflected polynomial 0xEDB88320) — GPT headers
//! and entries are CRC32-protected. Bitwise implementation (no table
//! generation state; volumes here are boot-scale).

/// Compute CRC32 of `data` (init/final XOR 0xFFFFFFFF).
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// CRC32 over `data` with the 4 bytes at `zero_offset` treated as zero
/// (GPT header self-CRC layout).
pub fn crc32_with_zeroed(data: &[u8], zero_offset: usize) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for (i, &byte) in data.iter().enumerate() {
        let b = if i >= zero_offset && i < zero_offset + 4 {
            0
        } else {
            byte
        };
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_vector() {
        // Standard CRC-32 check value for "123456789".
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
        // Zeroed-field variant matches when field already zero.
        let mut data = *b"123456789";
        let with_zero = crc32_with_zeroed(&data, 0);
        data[0..4].copy_from_slice(&[0, 0, 0, 0]);
        assert_eq!(with_zero, crc32(&data));
    }
}
