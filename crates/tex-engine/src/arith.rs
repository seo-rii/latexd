//! Integer and fixed-point arithmetic (part 7).
//!
//! Values that a document can drive out of range wrap around, as they do in the
//! compiled Pascal program.

use crate::constants::*;
use crate::state::*;

impl Engine {
    /// 100
    pub fn half(&mut self, x: i32) -> i32 {
        if x % 2 != 0 {
            x.wrapping_add(1) / 2
        } else {
            x / 2
        }
    }

    /// 102
    pub fn round_decimals(&mut self, k: i32) -> i32 {
        let mut a = 0;
        for k in (0..k as usize).rev() {
            a = (a + self.dig[k] * TWO) / 10;
        }
        (a + 1) / 2
    }

    /// 103
    pub fn print_scaled(&mut self, s: i32) {
        let mut s = s;
        if s < 0 {
            self.print_char(i32::from(b'-'));
            s = s.wrapping_neg();
        }
        self.print_int(s / UNITY);
        self.print_char(i32::from(b'.'));
        s = 10 * (s % UNITY) + 5;
        let mut delta = 10;
        loop {
            if delta > UNITY {
                // Round the last digit.
                s += 0o100000 - 50000;
            }
            self.print_char(i32::from(b'0') + s / UNITY);
            s = 10 * (s % UNITY);
            delta *= 10;
            if s <= delta {
                break;
            }
        }
    }

    /// 105
    pub fn mult_and_add(&mut self, n: i32, x: i32, y: i32, max_answer: i32) -> i32 {
        let (mut n, mut x) = (n, x);
        if n < 0 {
            x = x.wrapping_neg();
            n = n.wrapping_neg();
        }
        if n == 0 {
            y
        } else if x <= max_answer.wrapping_sub(y) / n
            && x.wrapping_neg() <= max_answer.wrapping_add(y) / n
        {
            n.wrapping_mul(x).wrapping_add(y)
        } else {
            self.arith_error = true;
            0
        }
    }

    /// 106
    pub fn x_over_n(&mut self, x: i32, n: i32) -> i32 {
        let (mut x, mut n) = (x, n);
        let mut negative = false;
        let quotient;
        if n == 0 {
            self.arith_error = true;
            quotient = 0;
            self.remainder = x;
        } else {
            if n < 0 {
                x = x.wrapping_neg();
                n = n.wrapping_neg();
                negative = true;
            }
            if x >= 0 {
                quotient = x / n;
                self.remainder = x % n;
            } else {
                quotient = (x.wrapping_neg() / n).wrapping_neg();
                self.remainder = -(x.wrapping_neg() % n);
            }
        }
        if negative {
            self.remainder = self.remainder.wrapping_neg();
        }
        quotient
    }

    /// 107
    pub fn xn_over_d(&mut self, x: i32, n: i32, d: i32) -> i32 {
        let positive = x >= 0;
        let x = if positive { x } else { x.wrapping_neg() };
        let t = (x % 0o100000).wrapping_mul(n);
        let mut u = (x / 0o100000).wrapping_mul(n).wrapping_add(t / 0o100000);
        let v = (u % d).wrapping_mul(0o100000).wrapping_add(t % 0o100000);
        if u / d >= 0o100000 {
            self.arith_error = true;
        } else {
            u = (u / d).wrapping_mul(0o100000).wrapping_add(v / d);
        }
        if positive {
            self.remainder = v % d;
            u
        } else {
            self.remainder = -(v % d);
            u.wrapping_neg()
        }
    }

    /// 108
    pub fn badness(&mut self, t: i32, s: i32) -> i32 {
        if t == 0 {
            0
        } else if s <= 0 {
            INF_BAD
        } else {
            let r = if t <= 7_230_584 {
                t.wrapping_mul(297) / s
            } else if s >= 1_663_497 {
                t / (s / 297)
            } else {
                t
            };
            if r > 1290 {
                INF_BAD
            } else {
                r.wrapping_mul(r).wrapping_mul(r).wrapping_add(0o400000) / 0o1000000
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine() -> Box<Engine> {
        let mut e = Engine::blank(Config::default(), None);
        e.get_strings_started();
        e.set_int_par(NEW_LINE_CHAR_CODE, -1);
        e.selector = TERM_ONLY;
        e
    }

    fn scaled_text(e: &mut Engine, s: i32) -> String {
        e.term_out.clear();
        e.term_offset = 0;
        e.print_scaled(s);
        String::from_utf8_lossy(&e.term_out).into_owned()
    }

    #[test]
    fn scaled_numbers_round_trip() {
        let mut e = engine();
        for (s, text) in [
            (0, "0.0"),
            (1, "0.00002"),
            (UNITY, "1.0"),
            (-UNITY / 2, "-0.5"),
            (26214, "0.4"),
            (MAX_DIMEN, "16383.99998"),
            (i32::MIN, "--32768.0"),
        ] {
            assert_eq!(scaled_text(&mut e, s), text);
        }
        for s in (0..UNITY).step_by(97) {
            let text = scaled_text(&mut e, s);
            let digits = text.split_once('.').unwrap().1;
            for (k, c) in digits.bytes().enumerate() {
                e.dig[k] = i32::from(c - b'0');
            }
            assert_eq!(e.round_decimals(digits.len() as i32), s, "{text}");
        }
    }

    #[test]
    fn products_and_quotients() {
        let mut e = engine();
        assert_eq!((e.half(7), e.half(-7), e.half(6)), (4, -3, 3));
        assert_eq!(e.mult_and_add(-3, 5, 1, MAX_DIMEN), -14);
        assert_eq!(e.mult_and_add(0, 5, 9, INFINITY), 9);
        assert!(!e.arith_error);
        assert_eq!(e.mult_and_add(2, MAX_DIMEN, 0, MAX_DIMEN), 0);
        assert!(std::mem::take(&mut e.arith_error));
        for (x, n) in [(17, 5), (-17, 5), (17, -5), (-17, -5)] {
            assert_eq!((e.x_over_n(x, n), e.remainder), (x / n, x % n));
        }
        assert_eq!((e.x_over_n(3, 0), e.remainder), (0, 3));
        assert!(std::mem::take(&mut e.arith_error));
        // 1in in scaled points
        assert_eq!(
            (e.xn_over_d(UNITY, 7227, 100), e.remainder),
            (4_736_286, 72)
        );
        assert_eq!(
            (e.xn_over_d(-UNITY, 7227, 100), e.remainder),
            (-4_736_286, -72)
        );
        assert!(!e.arith_error);
        e.xn_over_d(MAX_DIMEN, 7227, 100);
        assert!(e.arith_error);
    }

    #[test]
    fn badness_values() {
        let mut e = engine();
        assert_eq!(e.badness(0, 0), 0);
        assert_eq!(e.badness(1, 0), INF_BAD);
        assert_eq!(e.badness(UNITY, UNITY), 100);
        assert_eq!(e.badness(UNITY, 2 * UNITY), 12);
        assert_eq!(e.badness(10 * UNITY, UNITY), INF_BAD);
        assert_eq!(e.badness(200 * UNITY, 200 * UNITY), 100);
        assert_eq!(e.badness(7_230_585, 1_663_496), INF_BAD);
    }
}
