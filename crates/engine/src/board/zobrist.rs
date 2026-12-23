const SEED: u64 = 0x4d59_5df4_d0f3_3173;

const fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut value = *state;
    value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^ (value >> 31)
}

const fn piece_keys() -> [[u64; 64]; 12] {
    let mut state = SEED;
    let mut keys = [[0; 64]; 12];
    let mut piece = 0;
    while piece < 12 {
        let mut square = 0;
        while square < 64 {
            keys[piece][square] = splitmix64(&mut state);
            square += 1;
        }
        piece += 1;
    }
    keys
}

const fn castling_keys() -> [u64; 16] {
    let mut state = SEED ^ 0xa5a5_5a5a_dead_beef;
    let mut keys = [0; 16];
    let mut index = 0;
    while index < 16 {
        keys[index] = splitmix64(&mut state);
        index += 1;
    }
    keys
}

const fn ep_file_keys() -> [u64; 8] {
    let mut state = SEED ^ 0x1234_5678_9abc_def0;
    let mut keys = [0; 8];
    let mut index = 0;
    while index < 8 {
        keys[index] = splitmix64(&mut state);
        index += 1;
    }
    keys
}

const fn side_key() -> u64 {
    let mut state = SEED ^ 0xf00d_cafe_1234_5678;
    splitmix64(&mut state)
}

pub const PIECE_KEYS: [[u64; 64]; 12] = piece_keys();
pub const CASTLING_KEYS: [u64; 16] = castling_keys();
pub const EP_FILE_KEYS: [u64; 8] = ep_file_keys();
pub const SIDE_KEY: u64 = side_key();

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_deterministic_and_nonzero() {
        assert_eq!(PIECE_KEYS, piece_keys());
        assert!(PIECE_KEYS.iter().flatten().all(|key| *key != 0));
        assert!(CASTLING_KEYS.iter().all(|key| *key != 0));
        assert!(EP_FILE_KEYS.iter().all(|key| *key != 0));
        assert_ne!(SIDE_KEY, 0);
    }
}
