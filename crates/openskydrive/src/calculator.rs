//! A calculator for the model, which gets sums wrong when it does them in its head.

use osd_engine::protocol::ToolSpec;
use serde_json::{Value, json};
use std::iter::Peekable;
use std::str::Chars;

/// The tool's name.
pub const TOOL_NAME: &str = "calculate";
/// Deepest nesting of brackets, signs and powers.
const MAX_DEPTH: usize = 50;
/// Digits an answer is rounded to: a few less than a number holds, so that 0.1 + 0.2 is 0.3.
const DIGITS: usize = 12;

/// The tool as it is offered to the model.
pub fn tool_spec() -> ToolSpec {
    ToolSpec {
        name: TOOL_NAME.to_owned(),
        description: "Works out an expression exactly, such as (35 * 46) / 7, or 3500 * 0.12 for 12 percent of 3500. Use it for every multiplication, division and percentage, and for adding or subtracting numbers above a hundred: done in your head they come out wrong. It has + - * / ^ and brackets.".to_owned(),
        parameters: json!({
            "type": "object",
            "properties": { "expression": { "type": "string" } },
            "required": ["expression"],
            "additionalProperties": false,
        }),
    }
}

/// Answers a call of the tool.
pub fn answer(arguments: &str) -> String {
    let arguments: Value = serde_json::from_str(arguments).unwrap_or_default();
    let Some(expression) = arguments["expression"].as_str() else {
        return "Give the expression to work out.".to_owned();
    };
    match calculate(expression) {
        Some(value) if value.is_finite() => shown(value),
        Some(_) => "It has no answer: something is divided by zero, or the number is too big.".to_owned(),
        None => "This is not an expression of numbers, + - * / ^ and brackets.".to_owned(),
    }
}

fn calculate(expression: &str) -> Option<f64> {
    let mut parser = Parser { rest: expression.chars().peekable(), depth: 0 };
    let value = parser.sum()?;
    parser.next_sign().is_none().then_some(value)
}

/// `value` without what the last digits of a binary number add to it.
fn shown(value: f64) -> String {
    let rounded: f64 = format!("{value:.*e}", DIGITS - 1).parse().unwrap_or(value);
    rounded.to_string()
}

struct Parser<'a> {
    rest: Peekable<Chars<'a>>,
    depth: usize,
}

impl Parser<'_> {
    /// The next character that is not a space, without taking it.
    fn next_sign(&mut self) -> Option<char> {
        while self.rest.next_if(|letter| letter.is_whitespace()).is_some() {}
        self.rest.peek().copied()
    }

    /// Takes the next character when it is one of `signs`.
    fn take(&mut self, signs: &[char]) -> Option<char> {
        let sign = self.next_sign().filter(|sign| signs.contains(sign))?;
        self.rest.next();
        Some(sign)
    }

    fn sum(&mut self) -> Option<f64> {
        let mut value = self.product()?;
        while let Some(sign) = self.take(&['+', '-', '\u{2212}']) {
            let next = self.product()?;
            value += if sign == '+' { next } else { -next };
        }
        Some(value)
    }

    fn product(&mut self) -> Option<f64> {
        let mut value = self.signed()?;
        while let Some(sign) = self.take(&['*', '/', '\u{d7}', '\u{f7}', ':']) {
            let next = self.signed()?;
            value = if matches!(sign, '*' | '\u{d7}') { value * next } else { value / next };
        }
        Some(value)
    }

    fn signed(&mut self) -> Option<f64> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return None;
        }
        let value = match self.take(&['+', '-', '\u{2212}']) {
            Some('+') => self.signed()?,
            Some(_) => -self.signed()?,
            None => self.power()?,
        };
        self.depth -= 1;
        Some(value)
    }

    fn power(&mut self) -> Option<f64> {
        let value = self.number()?;
        Some(match self.take(&['^']) {
            Some(_) => value.powf(self.signed()?),
            None => value,
        })
    }

    /// A number, or something in brackets.
    fn number(&mut self) -> Option<f64> {
        if self.take(&['(']).is_some() {
            let value = self.sum()?;
            self.take(&[')'])?;
            return Some(value);
        }
        self.next_sign();
        let mut digits = String::new();
        while let Some(digit) = self.rest.next_if(|&letter| letter.is_ascii_digit() || letter == '.') {
            digits.push(digit);
        }
        let value: f64 = digits.parse().ok()?;
        Some(if self.take(&['%']).is_some() { value / 100.0 } else { value })
    }
}

#[cfg(test)]
mod tests {
    use super::answer;

    fn result(expression: &str) -> String {
        answer(&serde_json::json!({ "expression": expression }).to_string())
    }

    #[test]
    fn expressions_are_worked_out_in_the_usual_order() {
        for (expression, value) in [
            ("17 * 23", "391"),
            ("2 + 3 * 4", "14"),
            ("(2 + 3) * 4 - 6 / 4", "18.5"),
            ("100 - 30 - 20", "50"),
            ("3500 * 12%", "420"),
            ("0.1 + 0.2", "0.3"),
            ("1/3", "0.333333333333"),
            ("-2 ^ 2", "-4"),
            ("2 ^ 3 ^ 2", "512"),
            ("2 * -3", "-6"),
            ("12345678.9 * 1000", "12345678900"),
            ("17 \u{d7} 23 \u{2212} 1", "390"),
        ] {
            assert_eq!(result(expression), value, "{expression}");
        }
    }

    #[test]
    fn what_cannot_be_worked_out_is_said() {
        assert!(result("1 / 0").contains("no answer"));
        assert!(result("9 ^ 9 ^ 9").contains("no answer"));
        let nested = "(".repeat(100_000);
        for nonsense in ["", "seventeen", "2 +", "(2", "2 3", "1.2.3", "2)", nested.as_str()] {
            assert!(result(nonsense).contains("not an expression"), "{}", nonsense.len());
        }
        assert_eq!(answer("{}"), "Give the expression to work out.");
    }
}
