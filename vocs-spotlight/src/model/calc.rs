//! Works out sums as they are typed.

/// The answer, if this is a sum. A lone number is not one.
pub fn answer(text: &str) -> Option<f64> {
    let text = text.trim().trim_end_matches('=').trim_end();
    if is_date(text) {
        return None;
    }
    let tokens = tokens(text)?;
    let sum = tokens.iter().any(|t| !matches!(t, Token::Number(_)) && *t != Token::Op('-'))
        || tokens.windows(2).any(|t| matches!(t, [Token::Number(_), Token::Op('-')]));
    // `pi` alone is worth answering, `e` is only a letter.
    if !sum || matches!(tokens[..], [Token::Word(ref w)] if w == "e") {
        return None;
    }
    let mut reader = Reader { tokens: &tokens, at: 0, depth: 0 };
    let value = reader.sum()?;
    let done = reader.at == tokens.len();
    (done && value.number.is_finite()).then_some(value.number)
}

/// `2026-12-22` and `22/12/2026` are not sums. `1000/10/2` is.
fn is_date(text: &str) -> bool {
    let parts: Option<Vec<u32>> = text.split(['-', '/']).map(|t| t.parse().ok()).collect();
    let within = |year: u32, a: u32, b: u32| {
        (1900..2100).contains(&year)
            && (1..=31).contains(&a)
            && (1..=31).contains(&b)
            && a.min(b) <= 12
    };
    match parts.as_deref() {
        Some(&[a, b, c]) => within(a, b, c) || within(c, a, b),
        _ => false,
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Number(f64),
    Word(String),
    Op(char),
}

fn tokens(text: &str) -> Option<Vec<Token>> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(&c) = chars.get(i) {
        let next = chars.get(i + 1).copied();
        match c {
            _ if c.is_whitespace() => i += 1,
            '0' if matches!(next, Some('x' | 'X' | 'b' | 'B')) => {
                let radix = if matches!(next, Some('x' | 'X')) { 16 } else { 2 };
                let end = end_of(&chars, i + 2, |c| c.is_ascii_alphanumeric());
                let digits: String = chars[i + 2..end].iter().collect();
                out.push(Token::Number(u64::from_str_radix(&digits, radix).ok()? as f64));
                i = end;
            }
            '0'..='9' | '.' => {
                let mut end = end_of(&chars, i, |c| c.is_ascii_digit() || matches!(c, '.' | ','));
                // 1e9, but not the `e` of `2e`.
                if matches!(chars.get(end), Some('e' | 'E')) {
                    let sign = usize::from(matches!(chars.get(end + 1), Some('+' | '-')));
                    let power = end_of(&chars, end + 1 + sign, |c| c.is_ascii_digit());
                    if power > end + 1 + sign {
                        end = power;
                    }
                }
                out.push(Token::Number(number(&chars[i..end].iter().collect::<String>())?));
                i = end;
            }
            '+' | '-' | '*' | '/' | '^' | '%' | '(' | ')' | '!' => {
                let twice = c == '*' && next == Some('*');
                out.push(Token::Op(if twice { '^' } else { c }));
                i += 1 + usize::from(twice);
            }
            '×' | '·' => (out.push(Token::Op('*')), i += 1).1,
            '÷' => (out.push(Token::Op('/')), i += 1).1,
            '−' => (out.push(Token::Op('-')), i += 1).1,
            '√' => (out.push(Token::Word("sqrt".into())), i += 1).1,
            'π' => (out.push(Token::Word("pi".into())), i += 1).1,
            _ if c.is_alphabetic() => {
                let end = end_of(&chars, i, char::is_alphanumeric);
                let word: String = chars[i..end].iter().collect::<String>().to_lowercase();
                out.push(match word.as_str() {
                    "x" | "times" => Token::Op('*'),
                    "plus" => Token::Op('+'),
                    "minus" => Token::Op('-'),
                    "mod" => Token::Op('m'),
                    "of" => Token::Op('o'),
                    _ => Token::Word(word),
                });
                i = end;
            }
            _ => return None,
        }
        if out.len() > 200 {
            return None;
        }
    }
    (!out.is_empty()).then_some(out)
}

fn end_of(chars: &[char], from: usize, belongs: impl Fn(char) -> bool) -> usize {
    from + chars[from..].iter().take_while(|&&c| belongs(c)).count()
}

/// Commas only where they group thousands, so `1,5` is refused rather than read as 15.
pub fn number(text: &str) -> Option<f64> {
    let whole = text.split(['.', 'e', 'E']).next().unwrap_or_default();
    let mut groups = whole.split(',');
    let first = groups.next().unwrap_or_default();
    let grouped = whole.contains(',');
    if (grouped && !(1..=3).contains(&first.len())) || groups.any(|g| g.len() != 3) {
        return None;
    }
    let rest = &text[whole.len()..];
    if rest.contains(',') {
        return None;
    }
    format!("{}{rest}", whole.replace(',', "")).parse().ok()
}

#[derive(Clone, Copy)]
struct Value {
    number: f64,
    /// Written with a percent sign, so `200 + 10%` means 220.
    percent: bool,
}

fn plain(number: f64) -> Value {
    Value { number, percent: false }
}

struct Reader<'a> {
    tokens: &'a [Token],
    at: usize,
    depth: u32,
}

impl Reader<'_> {
    fn op(&self) -> Option<char> {
        match self.tokens.get(self.at) {
            Some(Token::Op(c)) => Some(*c),
            _ => None,
        }
    }

    fn eat(&mut self, op: char) -> bool {
        let there = self.op() == Some(op);
        self.at += usize::from(there);
        there
    }

    fn sum(&mut self) -> Option<Value> {
        let mut left = self.product()?;
        while let Some(op @ ('+' | '-')) = self.op() {
            self.at += 1;
            let right = self.product()?;
            let amount = match right.percent && !left.percent {
                true => left.number * right.number,
                false => right.number,
            };
            left.number += if op == '+' { amount } else { -amount };
            left.percent &= right.percent;
        }
        Some(left)
    }

    fn product(&mut self) -> Option<Value> {
        let mut left = self.signed()?;
        loop {
            let op = match self.op() {
                Some(op @ ('*' | '/' | '%' | 'm' | 'o')) => {
                    self.at += 1;
                    op
                }
                // 2(3 + 4) and 2 pi.
                Some('(') => '*',
                None if matches!(self.tokens.get(self.at), Some(Token::Word(_))) => '*',
                _ => return Some(left),
            };
            let right = self.signed()?.number;
            left = plain(match op {
                '/' => left.number / right,
                'm' | '%' => left.number.rem_euclid(right),
                _ => left.number * right,
            });
        }
    }

    fn signed(&mut self) -> Option<Value> {
        if self.eat('-') {
            let deeper = self.deeper(Self::signed)?;
            return Some(Value { number: -deeper.number, ..deeper });
        }
        if self.eat('+') {
            return self.deeper(Self::signed);
        }
        self.power()
    }

    fn power(&mut self) -> Option<Value> {
        let mut base = self.atom()?;
        loop {
            if self.eat('!') {
                base = plain(factorial(base.number)?);
            } else if !self.is_remainder() && self.eat('%') {
                base = Value { number: base.number / 100.0, percent: true };
            } else {
                break;
            }
        }
        if self.eat('^') {
            let power = self.deeper(Self::signed)?;
            return Some(plain(base.number.powf(power.number)));
        }
        Some(base)
    }

    /// `17 % 5`, with something to divide by, is a remainder. `17%` is a share.
    fn is_remainder(&self) -> bool {
        self.op() == Some('%') && matches!(self.tokens.get(self.at + 1), Some(Token::Number(_)))
    }

    fn atom(&mut self) -> Option<Value> {
        let token = self.tokens.get(self.at)?.clone();
        self.at += 1;
        match token {
            Token::Number(n) => Some(plain(n)),
            Token::Op('(') => {
                let inner = self.deeper(Self::sum)?;
                // The last bracket may still be missing while typing.
                (self.eat(')') || self.at == self.tokens.len()).then_some(plain(inner.number))
            }
            Token::Word(word) => {
                let constant = match word.as_str() {
                    "pi" => Some(std::f64::consts::PI),
                    "tau" => Some(std::f64::consts::TAU),
                    "e" => Some(std::f64::consts::E),
                    _ => None,
                };
                if let Some(constant) = constant {
                    return Some(plain(constant));
                }
                let of: fn(f64) -> f64 = match word.as_str() {
                    "sqrt" | "root" => f64::sqrt,
                    "cbrt" => f64::cbrt,
                    "abs" => f64::abs,
                    "round" => f64::round,
                    "floor" => f64::floor,
                    "ceil" => f64::ceil,
                    "ln" => f64::ln,
                    "log" | "log10" => f64::log10,
                    "log2" => f64::log2,
                    "exp" => f64::exp,
                    "sin" => f64::sin,
                    "cos" => f64::cos,
                    "tan" => f64::tan,
                    "asin" => f64::asin,
                    "acos" => f64::acos,
                    "atan" => f64::atan,
                    "deg" => f64::to_degrees,
                    "rad" => f64::to_radians,
                    _ => return None,
                };
                Some(plain(of(self.deeper(Self::power)?.number)))
            }
            Token::Op(_) => None,
        }
    }

    /// A thousand brackets must not exhaust the stack.
    fn deeper(&mut self, read: fn(&mut Self) -> Option<Value>) -> Option<Value> {
        if self.depth > 60 {
            return None;
        }
        self.depth += 1;
        let value = read(self);
        self.depth -= 1;
        value
    }
}

fn factorial(n: f64) -> Option<f64> {
    ((0.0..=170.0).contains(&n) && n.fract() == 0.0)
        .then(|| (1..=n as u32).map(f64::from).product())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[track_caller]
    fn gives(text: &str, expected: f64) {
        let is = answer(text).unwrap_or_else(|| panic!("{text} is not understood"));
        assert!((is - expected).abs() < 1e-9 * expected.abs().max(1.0), "{text} = {is}");
    }

    #[test]
    fn sums_follow_the_usual_order() {
        gives("2+3*4", 14.0);
        gives("(2+3)*4", 20.0);
        gives("2^3^2", 512.0);
        gives("-2^2", -4.0);
        gives("10 - 4 - 3", 3.0);
        gives("7/2=", 3.5);
        gives("1000/10/2", 50.0);
        gives("1000-10-2", 988.0);
        gives("2000/20/20", 5.0);
        gives("1,234,567 + 1", 1_234_568.0);
        gives("5!", 120.0);
        gives("17 mod 5", 2.0);
        gives("17 % 5", 2.0);
        gives("1.5e3 * 2", 3000.0);
        gives("0xff + 0b11", 258.0);
    }

    #[test]
    fn shares_mean_what_people_mean() {
        gives("200 + 10%", 220.0);
        gives("200 - 10%", 180.0);
        gives("15% of 80", 12.0);
        gives("50%", 0.5);
        gives("20% * 30", 6.0);
    }

    #[test]
    fn functions_and_constants() {
        gives("sqrt(16) + 1", 5.0);
        gives("√81", 9.0);
        gives("2pi", std::f64::consts::TAU);
        gives("3(4+1)", 15.0);
        gives("sin(pi/2)", 1.0);
        gives("6 × 7 ÷ 2", 21.0);
        gives("4 x 5", 20.0);
        gives("(1+2", 3.0);
    }

    #[test]
    fn everything_else_is_left_alone() {
        for text in [
            "",
            "42",
            "-5",
            "e",
            "1,5 + 1",
            "hello",
            "7zip",
            "c++",
            "2 +",
            "1/0",
            "3 apples",
            "file-2",
            "2026-",
            "sqrt",
            "()",
            "x",
            "1.2.3 + 1",
            "a+b",
            "0xzz",
            "2026-12-22",
            "22/12/2026",
        ] {
            assert_eq!(answer(text), None, "{text}");
        }
        assert_eq!(answer(&"(".repeat(5000)), None);
        assert_eq!(answer(&"-".repeat(190)), None);
    }
}
