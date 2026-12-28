//! Expressions of e-TeX: `\numexpr`, `\dimexpr`, `\glueexpr` and `\muexpr`.
//!
//! An expression is a sum of terms, a term is a factor that is multiplied and
//! divided by integers, and a factor is a number of the wanted type or an
//! expression in parentheses. Open parentheses are kept in an explicit stack, so
//! their depth is not limited by the native stack.

use crate::constants::*;
use crate::state::*;

const PLUS: i32 = OTHER_TOKEN + b'+' as i32;
const MINUS: i32 = OTHER_TOKEN + b'-' as i32;
const TIMES: i32 = OTHER_TOKEN + b'*' as i32;
const SLASH: i32 = OTHER_TOKEN + b'/' as i32;
const OPEN_PAREN: i32 = OTHER_TOKEN + b'(' as i32;
const CLOSE_PAREN: i32 = OTHER_TOKEN + b')' as i32;

/// More of them count as an exhausted memory.
const MAX_OPEN_PARENS: usize = 500_000;

/// The result has left the range of its type.
struct Overflow;

type Checked<T> = Result<T, Overflow>;

/// `x`, or `-x` if it is subtracted.
fn signed(x: i32, minus: bool) -> i64 {
    if minus { -i64::from(x) } else { i64::from(x) }
}

/// A stretch or shrink component: amount and order of infinity.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) struct Elastic {
    pub amount: Scaled,
    pub order: i32,
}

impl Elastic {
    /// Zero is always finite.
    fn new(amount: Scaled, order: i32) -> Self {
        let order = if amount == 0 { NORMAL } else { order };
        Self { amount, order }
    }

    /// The sum or the difference. The component of higher order wins; pdfTeX does
    /// not change its sign when it is subtracted.
    fn add(self, other: Self, minus: bool) -> Checked<Self> {
        Ok(if self.order == other.order {
            let sum = i64::from(self.amount) + signed(other.amount, minus);
            Self::new(in_range(sum, MAX_DIMEN)?, self.order)
        } else if self.order > other.order {
            self
        } else {
            other
        })
    }

    fn map(self, f: impl Fn(i32) -> Checked<i32>) -> Checked<Self> {
        Ok(Self::new(f(self.amount)?, self.order))
    }
}

/// A value while an expression is evaluated. An integer or a dimension uses only
/// the field `width`.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) struct Quantity {
    pub width: i32,
    pub stretch: Elastic,
    pub shrink: Elastic,
}

impl Quantity {
    pub fn from_int(width: i32) -> Self {
        Self {
            width,
            ..Self::default()
        }
    }

    /// The sum or the difference.
    fn add(self, other: Self, minus: bool, max: i32) -> Checked<Self> {
        let width = i64::from(self.width) + signed(other.width, minus);
        Ok(Self {
            width: in_range(width, max)?,
            stretch: self.stretch.add(other.stretch, minus)?,
            shrink: self.shrink.add(other.shrink, minus)?,
        })
    }

    pub fn negated(self) -> Self {
        let negative = |x: Elastic| Elastic {
            amount: x.amount.wrapping_neg(),
            ..x
        };
        Self {
            width: self.width.wrapping_neg(),
            stretch: negative(self.stretch),
            shrink: negative(self.shrink),
        }
    }

    fn map(self, f: impl Fn(i32) -> Checked<i32>) -> Checked<Self> {
        Ok(Self {
            width: f(self.width)?,
            stretch: self.stretch.map(&f)?,
            shrink: self.shrink.map(&f)?,
        })
    }
}

/// `x` if its absolute value is at most `max`.
fn in_range(x: i64, max: i32) -> Checked<i32> {
    if x.abs() <= i64::from(max) {
        Ok(x as i32)
    } else {
        Err(Overflow)
    }
}

/// `n / d`, rounded to the nearest integer, halves away from zero. The absolute
/// value of `n` is below 2^62.
fn rounded_quotient(n: i64, d: i64, max: i32) -> Checked<i32> {
    if d == 0 {
        return Err(Overflow);
    }
    let (n, d) = if d < 0 { (-n, -d) } else { (n, d) };
    let quotient = (2 * n.abs() + d) / (2 * d);
    in_range(if n < 0 { -quotient } else { quotient }, max)
}

/// The operator in front of the factor that is scanned next.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Operator {
    /// No operator: the factor starts a term.
    None,
    Times,
    Over,
    /// The term is multiplied by this number and then divided by the factor; the
    /// product is not rounded or limited.
    Scale(i32),
}

/// One level of parentheses.
struct Level {
    /// `INT_VAL` to `MU_VAL`
    kind: i32,
    /// The finished terms.
    sum: Quantity,
    /// The next term is subtracted.
    minus: bool,
    term: Quantity,
    operator: Operator,
}

impl Level {
    fn new(kind: i32) -> Self {
        Self {
            kind,
            sum: Quantity::default(),
            minus: false,
            term: Quantity::default(),
            operator: Operator::None,
        }
    }

    /// The largest value of this type.
    fn max(&self) -> i32 {
        if self.kind == INT_VAL {
            INFINITY
        } else {
            MAX_DIMEN
        }
    }

    /// The type of the next factor: a term is multiplied and divided only by
    /// integers.
    fn factor_kind(&self) -> i32 {
        if self.operator == Operator::None {
            self.kind
        } else {
            INT_VAL
        }
    }

    /// Applies the operator in front of a factor. The next token `tok` is needed
    /// because a product in front of a division is not computed yet.
    fn apply(&mut self, factor: Quantity, tok: i32) -> Checked<()> {
        let operator = self.operator;
        if operator == Operator::Times && tok == SLASH {
            self.operator = Operator::Scale(factor.width);
            return Ok(());
        }
        // The next factor is scanned even if this one gives an overflow.
        self.operator = match tok {
            TIMES => Operator::Times,
            SLASH => Operator::Over,
            _ => Operator::None,
        };
        let (max, n) = (self.max(), i64::from(factor.width));
        self.term = match operator {
            Operator::None => factor,
            Operator::Times => self.term.map(|x| in_range(i64::from(x) * n, max))?,
            Operator::Over => self.term.map(|x| rounded_quotient(i64::from(x), n, max))?,
            Operator::Scale(m) => self
                .term
                .map(|x| rounded_quotient(i64::from(x) * i64::from(m), n, max))?,
        };
        if self.operator == Operator::None {
            self.finish_term()?;
            self.minus = tok == MINUS;
        }
        Ok(())
    }

    fn finish_term(&mut self) -> Checked<()> {
        self.sum = self.sum.add(self.term, self.minus, self.max())?;
        Ok(())
    }
}

impl Engine {
    /// Scans an expression of type `kind` (`INT_VAL` to `MU_VAL`), together with
    /// the `\relax` that ends it.
    pub(crate) fn scan_expression(&mut self, kind: i32) -> R<Quantity> {
        self.enter_expansion()?;
        let mut overflow = false;
        let mut open: Vec<Level> = Vec::new();
        let mut level = Level::new(kind);
        let result = 'expression: loop {
            self.next_non_blank()?;
            if self.cur_tok == OPEN_PAREN {
                if open.len() == MAX_OPEN_PARENS {
                    return self.overflow("main memory size", MEM_END_MAX);
                }
                let inner = Level::new(level.factor_kind());
                open.push(std::mem::replace(&mut level, inner));
                continue;
            }
            self.back_input()?;
            let mut factor = self.scan_factor(level.factor_kind())?;
            loop {
                self.next_non_blank()?;
                let is_operator = matches!(self.cur_tok, PLUS | MINUS | TIMES | SLASH);
                overflow |= level.apply(factor, self.cur_tok).is_err();
                if is_operator {
                    continue 'expression;
                }
                // The end of this level.
                factor = level.sum;
                match open.pop() {
                    None => break 'expression factor,
                    Some(outer) => level = outer,
                }
                if self.cur_tok != CLOSE_PAREN {
                    self.print_err("Missing ) inserted for expression");
                    self.help(&["I was expecting to see `+', `-', `*', `/', or `)'. Didn't."]);
                    self.back_error()?;
                }
            }
        };
        self.expand_depth -= 1;
        if self.cur_cmd != RELAX {
            self.back_input()?;
        }
        if overflow {
            self.print_err("Arithmetic overflow");
            self.help(&[
                "I can't evaluate this expression,",
                "since the result is out of range.",
            ]);
            self.error()?;
            return Ok(Quantity::default());
        }
        Ok(result)
    }

    /// Scans a number, a dimension or glue as a factor of an expression.
    fn scan_factor(&mut self, kind: i32) -> R<Quantity> {
        match kind {
            INT_VAL => self.scan_int()?,
            DIMEN_VAL => self.scan_normal_dimen()?,
            _ => {
                self.scan_glue(kind)?;
                let glue = self.take_glue();
                return Ok(Quantity {
                    width: glue.width,
                    stretch: Elastic::new(glue.stretch.amount, glue.stretch.order),
                    shrink: Elastic::new(glue.shrink.amount, glue.shrink.order),
                });
            }
        }
        Ok(Quantity::from_int(self.cur_val))
    }

    /// The value of the glue specification `cur_val`, which loses one reference.
    pub(crate) fn take_glue(&mut self) -> Quantity {
        let p = self.cur_val;
        let value = Quantity {
            width: self.width(p),
            stretch: Elastic {
                amount: self.stretch(p),
                order: self.stretch_order(p),
            },
            shrink: Elastic {
                amount: self.shrink(p),
                order: self.shrink_order(p),
            },
        };
        self.delete_glue_ref(p);
        value
    }

    /// A new glue specification.
    pub(crate) fn quantity_spec(&mut self, value: Quantity) -> Ptr {
        let p = self.new_spec(ZERO_GLUE);
        self.set_width(p, value.width);
        self.set_stretch(p, value.stretch.amount);
        self.set_stretch_order(p, value.stretch.order);
        self.set_shrink(p, value.shrink.amount);
        self.set_shrink_order(p, value.shrink.order);
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quotient(n: i64, d: i64) -> Option<i32> {
        rounded_quotient(n, d, INFINITY).ok()
    }

    #[test]
    fn quotients_are_rounded_away_from_zero() {
        assert_eq!(quotient(7, 2), Some(4));
        assert_eq!(quotient(-7, 2), Some(-4));
        assert_eq!(quotient(5, -2), Some(-3));
        assert_eq!(quotient(-21, -2), Some(11));
        assert_eq!(quotient(4, 3), Some(1));
        assert_eq!(quotient(0, -5), Some(0));
        assert_eq!(quotient(1, 0), None);
        let max = i64::from(INFINITY);
        assert_eq!(quotient(max * max, max), Some(INFINITY));
        assert_eq!(quotient(max * max, 1), None);
    }

    #[test]
    fn the_higher_order_of_infinity_wins() {
        let fil = Elastic::new(3, FIL);
        let finite = Elastic::new(5, NORMAL);
        let sum = |a: Elastic, b: Elastic| a.add(b, false).ok();
        assert_eq!(sum(fil, finite), Some(fil));
        assert_eq!(sum(finite, fil), Some(fil));
        assert_eq!(
            sum(fil, Elastic::new(-3, FIL)),
            Some(Elastic::new(0, NORMAL))
        );
        assert_eq!(sum(Elastic::new(MAX_DIMEN, FIL), fil), None);
    }
}
