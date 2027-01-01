//! A fast hasher for the tables a style pass looks names and nodes up in,
//! several times for each element. The standard library's resists chosen
//! keys, at several times the cost; a page that chose its class names to
//! collide here would only slow its own styles.

/// See the module's documentation.
#[derive(Clone, Copy, Default)]
pub struct FastHasher(u64);

/// A map hashed with [`FastHasher`].
pub type FastMap<K, V> = std::collections::HashMap<K, V, std::hash::BuildHasherDefault<FastHasher>>;
/// A set hashed with [`FastHasher`].
pub type FastSet<K> = std::collections::HashSet<K, std::hash::BuildHasherDefault<FastHasher>>;

impl FastHasher {
    fn add(&mut self, word: u64) {
        self.0 = (self.0 ^ word).wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(29);
    }
}

impl std::hash::Hasher for FastHasher {
    fn write(&mut self, bytes: &[u8]) {
        let (words, rest) = bytes.as_chunks::<8>();
        for w in words {
            self.add(u64::from_le_bytes(*w));
        }
        if !rest.is_empty() {
            let mut tail = [0u8; 8];
            tail[..rest.len()].copy_from_slice(rest);
            self.add(u64::from_le_bytes(tail) ^ (rest.len() as u64) << 56);
        }
    }

    fn write_u8(&mut self, v: u8) {
        self.add(u64::from(v));
    }

    fn write_u32(&mut self, v: u32) {
        self.add(u64::from(v));
    }

    fn write_usize(&mut self, v: usize) {
        self.add(v as u64);
    }

    // The table uses the lowest bits and the highest seven.
    fn finish(&self) -> u64 {
        let h = self.0.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        h ^ (h >> 32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::hash::BuildHasher;

    #[test]
    fn hashes_spread_over_the_low_bits() {
        let b = std::hash::BuildHasherDefault::<FastHasher>::default();
        let buckets = |hashes: Vec<u64>| hashes.iter().map(|h| h & 1023).collect::<std::collections::HashSet<_>>().len();
        // 1024 keys in 1024 buckets fill about 647 when spread at random.
        assert!(buckets((0u32..1024).map(|i| b.hash_one(i)).collect()) > 550);
        assert!(buckets((0u32..1024).map(|i| b.hash_one(i * 64)).collect()) > 550);
        assert!(buckets((0u32..1024).map(|i| b.hash_one(format!("ytp-class-{i}"))).collect()) > 550);
        assert_ne!(b.hash_one("a"), b.hash_one("a\0"));
    }
}
