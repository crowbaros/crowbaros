// SPDX-License-Identifier: MIT

use std::{num::Wrapping, sync::LazyLock};

pub(super) struct Random {
    state: Wrapping<u128>,
    increment: Wrapping<u128>,
    spare: Option<u32>,
}

const MULTIPLIER: Wrapping<u128> = Wrapping(47026247687942121848144207491837523525);

fn seed_sequence(seed: u32) -> [u128; 2] {
    fn mix(mut value: Wrapping<u32>, hash: &mut Wrapping<u32>, factor: u32) -> Wrapping<u32> {
        value ^= *hash;
        *hash *= Wrapping(factor);
        value *= *hash;
        value ^ (value >> 16)
    }

    let mut hash = Wrapping(0x43b0d7e5);
    let mut scramble = |word| mix(word, &mut hash, 0x931e8875);
    let mut pool = [seed, 0, 0, 0].map(|word| scramble(Wrapping(word)));
    for source in 0..4 {
        for target in 0..4 {
            if target != source {
                let value = Wrapping(0xca01f9dd) * pool[target] - Wrapping(0x4973f715) * scramble(pool[source]);
                pool[target] = value ^ (value >> 16);
            }
        }
    }
    let mut hash = Wrapping(0x8b51f9dd);
    std::array::from_fn(|_| {
        let [a, b, c, d] = pool.map(|word| u128::from(mix(word, &mut hash, 0x58f38ded).0));
        a << 64 | b << 96 | c | d << 32
    })
}

const NORMAL_EDGE: f64 = 3.654152885361009;
const EXPONENTIAL_EDGE: f64 = 7.69711747013105;

struct Strip {
    width: f64,
    density: f64,
    inner: f64,
}

fn ziggurat(edge: f64, area: f64, density: fn(f64) -> f64, inverse: fn(f64) -> f64) -> [Strip; 256] {
    let mut widths = [0.0; 256];
    widths[0] = area / density(edge);
    widths[255] = edge;
    for i in (1..255).rev() {
        let next = widths[i + 1];
        widths[i] = inverse(density(next) + area / next);
    }
    std::array::from_fn(|i| Strip {
        width: widths[i],
        density: if i == 0 { 1.0 } else { density(widths[i]) },
        inner: if i == 1 {
            0.0
        } else {
            widths[(i + 255) % 256] / widths[i]
        },
    })
}

static NORMAL: LazyLock<[Strip; 256]> = LazyLock::new(|| {
    ziggurat(
        NORMAL_EDGE,
        0.004928673233974658,
        |x| (-0.5 * x * x).exp(),
        |y| (-2.0 * y.ln()).sqrt(),
    )
});
static EXPONENTIAL: LazyLock<[Strip; 256]> =
    LazyLock::new(|| ziggurat(EXPONENTIAL_EDGE, 0.003949659822581556, |x| (-x).exp(), |y| -y.ln()));
static NORMAL32: LazyLock<[(f32, f32, u32); 256]> = LazyLock::new(|| {
    let scale = f64::from(1 << 23);
    std::array::from_fn(|i| {
        let strip = &NORMAL[i];
        (
            (strip.width / scale) as f32,
            strip.density as f32,
            (strip.inner * scale).round() as u32,
        )
    })
});

impl Random {
    pub(super) fn new(seed: u32) -> Self {
        let [initial, stream] = seed_sequence(seed);
        let increment = Wrapping(stream << 1 | 1);
        Self {
            state: (Wrapping(initial) + increment) * MULTIPLIER + increment,
            increment,
            spare: None,
        }
    }

    fn word(&mut self) -> u64 {
        self.state = self.state * MULTIPLIER + self.increment;
        let high = (self.state.0 >> 64) as u64;
        (high ^ self.state.0 as u64).rotate_right((high >> 58) as u32)
    }

    pub(super) fn half(&mut self) -> u32 {
        if let Some(bits) = self.spare.take() {
            return bits;
        }
        let bits = self.word();
        self.spare = Some((bits >> 32) as u32);
        bits as u32
    }

    pub(super) fn integer(&mut self, low: i32, high: i32) -> i32 {
        let range = high.saturating_sub(low);
        if range <= 1 {
            return low;
        }
        let range = range as u32;
        let threshold = range.wrapping_neg() % range;
        for _ in 0..32 {
            let product = u64::from(self.half()) * u64::from(range);
            if product as u32 >= threshold {
                return low + (product >> 32) as i32;
            }
        }
        low
    }

    pub(super) fn uniform(&mut self) -> f64 {
        (self.word() >> 11) as f64 / (1_u64 << 53) as f64
    }

    pub(super) fn fraction(&mut self) -> f32 {
        (self.half() >> 8) as f32 / (1 << 24) as f32
    }

    pub(super) fn normal(&mut self) -> f32 {
        let strips = &*NORMAL32;
        for _ in 0..32 {
            let bits = self.half();
            let index = (bits & 255) as usize;
            let count = bits >> 9;
            let (scale, density, inner) = strips[index];
            let x = count as f32 * scale;
            if count < inner
                || (index > 0
                    && f64::from(density + self.fraction() * (strips[index - 1].1 - density))
                        < (-0.5 * f64::from(x) * f64::from(x)).exp())
            {
                return if bits & 256 == 0 { x } else { -x };
            }
            if index == 0 {
                for _ in 0..32 {
                    let tail = -(-self.fraction()).ln_1p() * (1.0 / NORMAL_EDGE) as f32;
                    if -2.0 * (-self.fraction()).ln_1p() > tail * tail {
                        let x = NORMAL_EDGE as f32 + tail;
                        return if count & 256 == 0 { x } else { -x };
                    }
                }
            }
        }
        0.0
    }

    pub(super) fn normal64(&mut self) -> f64 {
        let scale = (1_u64 << 52) as f64;
        for _ in 0..32 {
            let bits = self.word();
            let index = (bits & 255) as usize;
            let count = (bits >> 9) & ((1_u64 << 52) - 1);
            let strip = &NORMAL[index];
            let x = count as f64 * strip.width / scale;
            if count < (strip.inner * scale) as u64
                || (index > 0
                    && strip.density + self.uniform() * (NORMAL[index - 1].density - strip.density)
                        < (-0.5 * x * x).exp())
            {
                return if bits & 256 == 0 { x } else { -x };
            }
            if index == 0 {
                for _ in 0..32 {
                    let tail = -(-self.uniform()).ln_1p() / NORMAL_EDGE;
                    if -2.0 * (-self.uniform()).ln_1p() > tail * tail {
                        let x = NORMAL_EDGE + tail;
                        return if count & 256 == 0 { x } else { -x };
                    }
                }
            }
        }
        0.0
    }

    pub(super) fn exponential(&mut self) -> f64 {
        let scale = (1_u64 << 53) as f64;
        for _ in 0..32 {
            let bits = self.word() >> 3;
            let index = (bits & 255) as usize;
            let count = bits >> 8;
            let strip = &EXPONENTIAL[index];
            let x = count as f64 * strip.width / scale;
            if count < (strip.inner * scale) as u64
                || (index > 0
                    && strip.density + self.uniform() * (EXPONENTIAL[index - 1].density - strip.density) < (-x).exp())
            {
                return x;
            }
            if index == 0 {
                return EXPONENTIAL_EDGE - (-self.uniform()).ln_1p();
            }
        }
        0.0
    }
}
