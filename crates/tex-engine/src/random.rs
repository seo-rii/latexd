//! Random numbers as in METAFONT and MetaPost (Knuth, "METAFONT: The Program",
//! sections 146 to 152), which pdfTeX uses for `\pdfuniformdeviate`.

const FRACTION_ONE: i32 = 1 << 28;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Random {
    pub seed: i32,
    numbers: Vec<i32>,
    next: usize,
}

impl Default for Random {
    fn default() -> Self {
        Self::new(0)
    }
}

/// `floor(q * f / 2^28 + 1/2)` for `q` and `f` as integers.
fn take_fraction(q: i64, f: i64) -> i64 {
    let product = q * f;
    let half = 1 << 27;
    if product >= 0 {
        (product + half) >> 28
    } else {
        -((-product + half) >> 28)
    }
}

impl Random {
    /// 150: `init_randoms`
    pub fn new(seed: i32) -> Self {
        let mut j = seed.unsigned_abs() as i32;
        while j >= FRACTION_ONE {
            j /= 2;
        }
        let mut k = 1;
        let mut numbers = vec![0; 55];
        for i in 0..55 {
            let jj = k;
            k = j - k;
            j = jj;
            if k < 0 {
                k += FRACTION_ONE;
            }
            numbers[i * 21 % 55] = j;
        }
        let mut random = Self {
            seed,
            numbers,
            next: 0,
        };
        for _ in 0..3 {
            random.renew();
        }
        random
    }

    /// 149: `new_randoms`
    fn renew(&mut self) {
        for k in 0..55 {
            let other = if k < 24 { k + 31 } else { k - 24 };
            let x = self.numbers[k] - self.numbers[other];
            self.numbers[k] = if x < 0 { x + FRACTION_ONE } else { x };
        }
        self.next = 54;
    }

    fn fraction(&mut self) -> i64 {
        if self.next == 0 {
            self.renew();
        } else {
            self.next -= 1;
        }
        i64::from(self.numbers[self.next])
    }

    /// 151: a number from 0 to `x - 1`, or from `x + 1` to 0.
    pub fn uniform(&mut self, x: i32) -> i32 {
        let magnitude = i64::from(x).abs();
        let y = take_fraction(magnitude, self.fraction());
        if y == magnitude {
            0
        } else if x > 0 {
            y as i32
        } else {
            -y as i32
        }
    }

    /// A normally distributed number with mean 0 and standard deviation 65536.
    pub fn normal(&mut self) -> i32 {
        loop {
            // 152, with the ratio of two uniform deviates.
            let mut x;
            let mut u;
            loop {
                x = take_fraction(112429, self.fraction() - i64::from(FRACTION_ONE / 2));
                u = self.fraction();
                if x.abs() < u {
                    break;
                }
            }
            let x = (x as f64 * f64::from(FRACTION_ONE) / u as f64).round();
            let log = -((u as f64 / f64::from(FRACTION_ONE)).ln()) * 4.0 * 65536.0 * 65536.0;
            if log >= x * x {
                return x as i32;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deviates_stay_in_range_and_repeat_for_a_seed() {
        let mut a = Random::new(42);
        let mut b = Random::new(42);
        let mut seen = [0; 10];
        for _ in 0..2000 {
            let value = a.uniform(10);
            assert_eq!(value, b.uniform(10));
            seen[value as usize] += 1;
        }
        assert!(seen.iter().all(|&count| count > 100), "{seen:?}");
        assert!((0..100).all(|_| (-9..=0).contains(&a.uniform(-10))));
        let mean: i64 = (0..4000).map(|_| i64::from(a.normal())).sum::<i64>() / 4000;
        assert!(mean.abs() < 6000, "{mean}");
    }
}
