use std::fmt;

#[derive(Clone, Debug, PartialEq)]
pub struct Formula {
    expression: String,
    keys: Vec<String>,
    root: Node,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormulaError {
    detail: String,
}

impl FormulaError {
    fn new(detail: impl Into<String>) -> Self {
        Self {
            detail: detail.into(),
        }
    }

    pub fn detail(&self) -> &str {
        &self.detail
    }
}

impl fmt::Display for FormulaError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.detail)
    }
}

impl std::error::Error for FormulaError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Binary {
    Add,
    Subtract,
    Multiply,
    Divide,
    Remainder,
    Power,
    Greater,
    GreaterEqual,
    Less,
    LessEqual,
    Equal,
    NotEqual,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Function {
    Abs,
    Sqrt,
    Exp,
    Ln,
    Log10,
    Floor,
    Ceil,
    Round,
    Min,
    Max,
    Pow,
    Clamp,
    And,
    Or,
    Not,
}

impl Function {
    fn parse(name: &str) -> Option<(Self, usize)> {
        match name {
            "abs" => Some((Self::Abs, 1)),
            "sqrt" => Some((Self::Sqrt, 1)),
            "exp" => Some((Self::Exp, 1)),
            "ln" => Some((Self::Ln, 1)),
            "log10" => Some((Self::Log10, 1)),
            "floor" => Some((Self::Floor, 1)),
            "ceil" => Some((Self::Ceil, 1)),
            "round" => Some((Self::Round, 1)),
            "min" => Some((Self::Min, 2)),
            "max" => Some((Self::Max, 2)),
            "pow" => Some((Self::Pow, 2)),
            "clamp" => Some((Self::Clamp, 3)),
            "and" => Some((Self::And, 2)),
            "or" => Some((Self::Or, 2)),
            "not" => Some((Self::Not, 1)),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Node {
    Number(f64),
    Key(usize),
    Negate(Box<Node>),
    Binary(Binary, Box<Node>, Box<Node>),
    Call(Function, Vec<Node>),
}

impl Formula {
    pub fn parse(expression: &str) -> Result<Self, FormulaError> {
        let mut parser = Parser {
            text: expression,
            position: 0,
            keys: Vec::new(),
        };
        parser.skip_space();
        if parser.done() {
            return Err(FormulaError::new("the expression is empty"));
        }
        let root = parser.parse_comparison()?;
        parser.skip_space();
        if !parser.done() {
            return Err(FormulaError::new(format!(
                "unexpected text at byte {}",
                parser.position
            )));
        }
        Ok(Self {
            expression: expression.to_string(),
            keys: parser.keys,
            root,
        })
    }

    pub fn expression(&self) -> &str {
        &self.expression
    }

    pub fn keys(&self) -> &[String] {
        &self.keys
    }

    pub fn evaluate(&self, values: &[Option<f64>]) -> Option<f64> {
        assert_eq!(
            values.len(),
            self.keys.len(),
            "a formula reads one value per named column"
        );
        evaluate(&self.root, values).filter(|value| value.is_finite())
    }
}

fn evaluate(node: &Node, values: &[Option<f64>]) -> Option<f64> {
    let value = match node {
        Node::Number(number) => *number,
        Node::Key(index) => values[*index]?,
        Node::Negate(inner) => -evaluate(inner, values)?,
        Node::Binary(binary, left, right) => {
            let left = evaluate(left, values)?;
            let right = evaluate(right, values)?;
            match binary {
                Binary::Add => left + right,
                Binary::Subtract => left - right,
                Binary::Multiply => left * right,
                Binary::Divide => {
                    if right == 0.0 {
                        return None;
                    }
                    left / right
                }
                Binary::Remainder => {
                    if right == 0.0 {
                        return None;
                    }
                    left % right
                }
                Binary::Power => left.powf(right),
                Binary::Greater => f64::from(left > right),
                Binary::GreaterEqual => f64::from(left >= right),
                Binary::Less => f64::from(left < right),
                Binary::LessEqual => f64::from(left <= right),
                Binary::Equal => f64::from(left == right),
                Binary::NotEqual => f64::from(left != right),
            }
        }
        Node::Call(function, arguments) => {
            let mut held = Vec::with_capacity(arguments.len());
            for argument in arguments {
                held.push(evaluate(argument, values)?);
            }
            match function {
                Function::Abs => held[0].abs(),
                Function::Sqrt => {
                    if held[0] < 0.0 {
                        return None;
                    }
                    held[0].sqrt()
                }
                Function::Exp => held[0].exp(),
                Function::Ln => {
                    if held[0] <= 0.0 {
                        return None;
                    }
                    held[0].ln()
                }
                Function::Log10 => {
                    if held[0] <= 0.0 {
                        return None;
                    }
                    held[0].log10()
                }
                Function::Floor => held[0].floor(),
                Function::Ceil => held[0].ceil(),
                Function::Round => held[0].round(),
                Function::Min => held[0].min(held[1]),
                Function::Max => held[0].max(held[1]),
                Function::Pow => held[0].powf(held[1]),
                Function::Clamp => {
                    if held[1] > held[2] {
                        return None;
                    }
                    held[0].clamp(held[1], held[2])
                }
                Function::And => f64::from(held[0] != 0.0 && held[1] != 0.0),
                Function::Or => f64::from(held[0] != 0.0 || held[1] != 0.0),
                Function::Not => f64::from(held[0] == 0.0),
            }
        }
    };
    value.is_finite().then_some(value)
}

struct Parser<'a> {
    text: &'a str,
    position: usize,
    keys: Vec<String>,
}

impl Parser<'_> {
    fn done(&self) -> bool {
        self.position >= self.text.len()
    }

    fn peek(&self) -> Option<char> {
        self.text[self.position..].chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let character = self.peek()?;
        self.position += character.len_utf8();
        Some(character)
    }

    fn skip_space(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.bump();
        }
    }

    fn parse_sum(&mut self) -> Result<Node, FormulaError> {
        let mut left = self.parse_product()?;
        loop {
            self.skip_space();
            let binary = match self.peek() {
                Some('+') => Binary::Add,
                Some('-') => Binary::Subtract,
                _ => break,
            };
            self.bump();
            let right = self.parse_product()?;
            left = Node::Binary(binary, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_comparison(&mut self) -> Result<Node, FormulaError> {
        let mut left = self.parse_sum()?;
        loop {
            self.skip_space();
            let rest = &self.text[self.position..];
            let (binary, width) = if rest.starts_with(">=") {
                (Binary::GreaterEqual, 2)
            } else if rest.starts_with("<=") {
                (Binary::LessEqual, 2)
            } else if rest.starts_with("==") {
                (Binary::Equal, 2)
            } else if rest.starts_with("!=") {
                (Binary::NotEqual, 2)
            } else if rest.starts_with('>') {
                (Binary::Greater, 1)
            } else if rest.starts_with('<') {
                (Binary::Less, 1)
            } else {
                break;
            };
            self.position += width;
            let right = self.parse_sum()?;
            left = Node::Binary(binary, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_product(&mut self) -> Result<Node, FormulaError> {
        let mut left = self.parse_unary()?;
        loop {
            self.skip_space();
            let binary = match self.peek() {
                Some('*') => Binary::Multiply,
                Some('/') => Binary::Divide,
                Some('%') => Binary::Remainder,
                _ => break,
            };
            self.bump();
            let right = self.parse_unary()?;
            left = Node::Binary(binary, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<Node, FormulaError> {
        self.skip_space();
        match self.peek() {
            Some('-') => {
                self.bump();
                Ok(Node::Negate(Box::new(self.parse_unary()?)))
            }
            Some('+') => {
                self.bump();
                self.parse_unary()
            }
            _ => self.parse_power(),
        }
    }

    fn parse_power(&mut self) -> Result<Node, FormulaError> {
        let base = self.parse_primary()?;
        self.skip_space();
        if self.peek() == Some('^') {
            self.bump();
            let exponent = self.parse_unary()?;
            return Ok(Node::Binary(
                Binary::Power,
                Box::new(base),
                Box::new(exponent),
            ));
        }
        Ok(base)
    }

    fn parse_primary(&mut self) -> Result<Node, FormulaError> {
        self.skip_space();
        match self.peek() {
            Some('(') => {
                self.bump();
                let inner = self.parse_comparison()?;
                self.skip_space();
                if self.bump() != Some(')') {
                    return Err(FormulaError::new(
                        "an opening parenthesis lacks its closing pair",
                    ));
                }
                Ok(inner)
            }
            Some(character) if character.is_ascii_digit() || character == '.' => {
                self.parse_number()
            }
            Some(character) if character.is_ascii_alphabetic() || character == '_' => {
                self.parse_named()
            }
            Some(character) => Err(FormulaError::new(format!(
                "unexpected character {character} at byte {}",
                self.position
            ))),
            None => Err(FormulaError::new("the expression ends before a value")),
        }
    }

    fn parse_number(&mut self) -> Result<Node, FormulaError> {
        let start = self.position;
        let mut seen_dot = false;
        while let Some(character) = self.peek() {
            match character {
                '0'..='9' => {
                    self.bump();
                }
                '.' if !seen_dot => {
                    seen_dot = true;
                    self.bump();
                }
                _ => break,
            }
        }
        if matches!(self.peek(), Some('e') | Some('E')) {
            let mark = self.position;
            self.bump();
            if matches!(self.peek(), Some('+') | Some('-')) {
                self.bump();
            }
            if !self
                .peek()
                .is_some_and(|character| character.is_ascii_digit())
            {
                self.position = mark;
            } else {
                while self
                    .peek()
                    .is_some_and(|character| character.is_ascii_digit())
                {
                    self.bump();
                }
            }
        }
        let text = &self.text[start..self.position];
        let number = text
            .parse::<f64>()
            .map_err(|_| FormulaError::new(format!("the number {text} is malformed")))?;
        if !number.is_finite() {
            return Err(FormulaError::new(format!(
                "the number {text} is not finite"
            )));
        }
        Ok(Node::Number(number))
    }

    fn parse_named(&mut self) -> Result<Node, FormulaError> {
        let start = self.position;
        while self
            .peek()
            .is_some_and(|character| character.is_ascii_alphanumeric() || character == '_')
        {
            self.bump();
        }
        let name = &self.text[start..self.position];
        self.skip_space();
        if self.peek() == Some('(') {
            let Some((function, arity)) = Function::parse(name) else {
                return Err(FormulaError::new(format!("the function {name} is unknown")));
            };
            self.bump();
            let mut arguments = Vec::new();
            self.skip_space();
            if self.peek() == Some(')') {
                return Err(FormulaError::new(format!(
                    "the function {name} reads {arity} arguments"
                )));
            }
            loop {
                arguments.push(self.parse_comparison()?);
                self.skip_space();
                match self.peek() {
                    Some(',') => {
                        self.bump();
                    }
                    Some(')') => {
                        self.bump();
                        break;
                    }
                    _ => {
                        return Err(FormulaError::new(format!(
                            "the function {name} lacks its closing parenthesis"
                        )));
                    }
                }
            }
            if arguments.len() != arity {
                return Err(FormulaError::new(format!(
                    "the function {name} reads {arity} arguments"
                )));
            }
            return Ok(Node::Call(function, arguments));
        }
        let index = match self.keys.iter().position(|key| key == name) {
            Some(index) => index,
            None => {
                self.keys.push(name.to_string());
                self.keys.len() - 1
            }
        };
        Ok(Node::Key(index))
    }
}

#[cfg(test)]
mod tests {
    use super::Formula;

    fn value(expression: &str, values: &[Option<f64>]) -> Option<f64> {
        Formula::parse(expression)
            .expect("the formula parses")
            .evaluate(values)
    }

    #[test]
    fn evaluates_arithmetic_and_functions() {
        assert_eq!(value("2 + 3 * 4", &[]), Some(14.0));
        assert_eq!(value("(2 + 3) * 4", &[]), Some(20.0));
        assert_eq!(value("-2^2", &[]), Some(-4.0));
        assert_eq!(value("2^-1", &[]), Some(0.5));
        assert_eq!(value("sqrt(area_um2) + max(1, 2)", &[Some(9.0)]), Some(5.0));
        assert_eq!(
            value(
                "clamp(volume_um3 / area_um2, 0, 4)",
                &[Some(20.0), Some(8.0)]
            ),
            Some(2.5)
        );
        assert_eq!(value("round(ln(exp(2.4)))", &[]), Some(2.0));
        assert_eq!(value("2 >= 1 + 1", &[]), Some(1.0));
        assert_eq!(value("3 < 2", &[]), Some(0.0));
        assert_eq!(
            value("min(a > 2, b != 1)", &[Some(4.0), Some(1.0)]),
            Some(0.0)
        );
        assert_eq!(
            value("and(a >= 2, not(b == 1))", &[Some(2.0), Some(0.0)]),
            Some(1.0)
        );
    }

    #[test]
    fn names_distinct_columns_in_order() {
        let formula = Formula::parse("a + b * a").expect("the formula parses");
        assert_eq!(formula.keys(), &["a".to_string(), "b".to_string()]);
        assert_eq!(formula.evaluate(&[Some(2.0), Some(3.0)]), Some(8.0));
    }

    #[test]
    fn absent_and_undefined_values_yield_absent() {
        assert_eq!(value("a + 1", &[None]), None);
        assert_eq!(value("1 / (a - 2)", &[Some(2.0)]), None);
        assert_eq!(value("sqrt(a)", &[Some(-1.0)]), None);
        assert_eq!(value("ln(0)", &[]), None);
        assert_eq!(value("clamp(1, 3, 2)", &[]), None);
    }

    #[test]
    fn rejects_malformed_expressions() {
        for expression in ["", "1 +", "(1 + 2", "unknown(1)", "min(1)", "1 2", "a..b"] {
            assert!(
                Formula::parse(expression).is_err(),
                "the formula {expression} is rejected"
            );
        }
    }
}
