// SPDX-License-Identifier: MIT

const N: usize = 624;

pub(super) struct Branches {
    state: [u32; N],
    cursor: usize,
}

impl Branches {
    pub(super) fn new(seed: u32) -> Self {
        let mut state = [0_u32; N];
        state[0] = 19_650_218;
        for i in 1..N {
            let v = state[i - 1];
            state[i] = (v ^ (v >> 30)).wrapping_mul(1_812_433_253).wrapping_add(i as u32);
        }
        let mut i = 1;
        for pass in 0..2 {
            for _ in 0..N - pass {
                let v = state[i - 1];
                let mixed = v ^ (v >> 30);
                state[i] = if pass == 0 {
                    (state[i] ^ mixed.wrapping_mul(1_664_525)).wrapping_add(seed)
                } else {
                    (state[i] ^ mixed.wrapping_mul(1_566_083_941)).wrapping_sub(i as u32)
                };
                i += 1;
                if i == N {
                    state[0] = state[N - 1];
                    i = 1;
                }
            }
        }
        state[0] = 1 << 31;
        Self { state, cursor: 0 }
    }

    fn word(&mut self) -> u32 {
        let i = self.cursor;
        self.cursor = (i + 1) % N;
        let halves = (self.state[i] & 0x8000_0000) | (self.state[self.cursor] & 0x7fff_ffff);
        let twist = if halves & 1 == 0 { 0 } else { 0x9908_b0df };
        let mut v = self.state[(i + 397) % N] ^ (halves >> 1) ^ twist;
        self.state[i] = v;
        v ^= v >> 11;
        v ^= (v << 7) & 0x9d2c_5680;
        v ^= (v << 15) & 0xefc6_0000;
        v ^ (v >> 18)
    }

    pub(super) fn uniform(&mut self, low: f64, high: f64) -> f64 {
        let bits = (u64::from(self.word() >> 5) << 26) | u64::from(self.word() >> 6);
        low + (high - low) * (bits as f64 / (1_u64 << 53) as f64)
    }
}
