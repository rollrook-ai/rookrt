use runa_bin::{
    AgentField, BinaryOp, Builtin, CompareOp, Comparison, Constant, DictEntry, Expr, Keyword,
    UnaryOp, ValueField,
};

/// Reads a Python expression a person types at the debugger, a watch's or a value to set, into the
/// expression tree runa-eval evaluates: literals, names, operators, comparisons, `and`, `or`,
/// `not`, conditionals, fields, methods, indexing, slicing and calls of Python's built-ins. Names
/// are resolved as they are read; one that resolves to nothing is refused.
pub struct ExpressionParser<'a> {
    list_tokens: Vec<Token>,
    position: usize,
    resolve: &'a dyn Fn(&str) -> Option<Expr>,
}

/// A token of an expression.
#[derive(Debug, Clone, PartialEq)]
enum Token {
    Name(String),
    Int(i64),
    Float(f64),
    Str(String),
    Op(&'static str),
}

impl<'a> ExpressionParser<'a> {
    /// How a failure to resolve a name begins.
    pub const PARSER_NO_NAME: &'static str = "no variable named";
    /// The operators, longest first, so `//` is read before `/`.
    const PARSER_OPERATORS: [&'static str; 26] = [
        "**", "//", "==", "!=", "<=", ">=", "+", "-", "*", "/", "%", "<", ">", "(", ")", "[", "]",
        "{", "}", ",", ":", ".", "=", "|", "&", "~",
    ];

    /// Read an expression, resolving each name it reads through `resolve`.
    ///
    /// # Errors
    ///
    /// What the text is not: a token not read, a name not known, a construct not supported.
    pub fn parse(text: &str, resolve: &'a dyn Fn(&str) -> Option<Expr>) -> Result<Expr, String> {
        let mut parser = ExpressionParser {
            list_tokens: ExpressionParser::tokens(text)?,
            position: 0,
            resolve,
        };
        if parser.list_tokens.is_empty() {
            return Err("give an expression".to_string());
        }
        let expr = parser.expression()?;
        match parser.peek() {
            None => Ok(expr),
            Some(token) => Err(format!(
                "{} is not read here",
                ExpressionParser::shown(token)
            )),
        }
    }

    /// Read a Python literal: `None`, `True`, a number, a string, or a list, tuple or dict of them.
    ///
    /// # Errors
    ///
    /// What the text is not, or that it names something a literal cannot.
    pub fn parse_literal(text: &str) -> Result<Expr, String> {
        let expr = ExpressionParser::parse(text, &|_| None)?;
        if ExpressionParser::is_literal(&expr) {
            Ok(expr)
        } else {
            Err("it computes; give the value itself".to_string())
        }
    }

    /// Whether an expression is a literal: a constant, a signed number, or a list, tuple or dict of
    /// literals.
    fn is_literal(expr: &Expr) -> bool {
        match expr {
            Expr::Const { .. } => true,
            Expr::Unary {
                op: UnaryOp::Neg | UnaryOp::Pos,
                operand,
            } => matches!(
                operand.as_ref(),
                Expr::Const {
                    value: Constant::Int { .. } | Constant::Float { .. }
                }
            ),
            Expr::List { list_items } | Expr::Tuple { list_items } => {
                list_items.iter().all(ExpressionParser::is_literal)
            }
            Expr::Dict { list_entries } => list_entries.iter().all(|entry| {
                ExpressionParser::is_literal(&entry.key)
                    && ExpressionParser::is_literal(&entry.value)
            }),
            _ => false,
        }
    }

    fn tokens(text: &str) -> Result<Vec<Token>, String> {
        let list_chars: Vec<char> = text.chars().collect();
        let mut list_tokens = Vec::new();
        let mut index = 0;
        while index < list_chars.len() {
            let character = list_chars[index];
            if character.is_whitespace() {
                index += 1;
                continue;
            }
            if character.is_alphabetic() || character == '_' {
                let start = index;
                while index < list_chars.len()
                    && (list_chars[index].is_alphanumeric() || list_chars[index] == '_')
                {
                    index += 1;
                }
                let word: String = list_chars[start..index].iter().collect();
                let is_prefix = matches!(word.as_str(), "r" | "R" | "f" | "F" | "b" | "B");
                if is_prefix && matches!(list_chars.get(index), Some('"' | '\'')) {
                    if !matches!(word.as_str(), "r" | "R") {
                        return Err(format!("{word}-strings are not read here"));
                    }
                    let (text, next) = ExpressionParser::string_at(&list_chars, index, true)?;
                    list_tokens.push(Token::Str(text));
                    index = next;
                } else {
                    list_tokens.push(Token::Name(word));
                }
                continue;
            }
            if character.is_ascii_digit()
                || (character == '.' && list_chars.get(index + 1).is_some_and(char::is_ascii_digit))
            {
                let (token, next) = ExpressionParser::number_at(&list_chars, index)?;
                list_tokens.push(token);
                index = next;
                continue;
            }
            if character == '"' || character == '\'' {
                let (text, next) = ExpressionParser::string_at(&list_chars, index, false)?;
                list_tokens.push(Token::Str(text));
                index = next;
                continue;
            }
            let rest: String = list_chars[index..].iter().take(2).collect();
            let Some(operator) = ExpressionParser::PARSER_OPERATORS
                .iter()
                .find(|operator| rest.starts_with(**operator))
            else {
                return Err(format!("{character} is not read here"));
            };
            list_tokens.push(Token::Op(operator));
            index += operator.chars().count();
        }
        Ok(list_tokens)
    }

    fn number_at(list_chars: &[char], start: usize) -> Result<(Token, usize), String> {
        let mut index = start;
        let mut is_float = false;
        while index < list_chars.len() {
            let character = list_chars[index];
            let is_exponent_sign = matches!(character, '+' | '-')
                && index > start
                && matches!(list_chars[index - 1], 'e' | 'E');
            if character.is_ascii_digit() || character == '_' || is_exponent_sign {
                index += 1;
            } else if matches!(character, '.' | 'e' | 'E') {
                is_float = true;
                index += 1;
            } else {
                break;
            }
        }
        let text: String = list_chars[start..index]
            .iter()
            .filter(|character| **character != '_')
            .collect();
        let token = if is_float {
            text.parse::<f64>()
                .map(Token::Float)
                .map_err(|_| format!("{text} is not a number"))?
        } else {
            text.parse::<i64>()
                .map(Token::Int)
                .map_err(|_| format!("{text} is not a 64-bit integer"))?
        };
        Ok((token, index))
    }

    fn string_at(
        list_chars: &[char],
        start: usize,
        is_raw: bool,
    ) -> Result<(String, usize), String> {
        let quote = list_chars[start];
        let mut index = start + 1;
        let mut text = String::new();
        while index < list_chars.len() {
            let character = list_chars[index];
            if character == quote {
                return Ok((text, index + 1));
            }
            if character == '\\' && !is_raw {
                let Some(escaped) = list_chars.get(index + 1) else {
                    break;
                };
                index += 2;
                match escaped {
                    'n' => text.push('\n'),
                    't' => text.push('\t'),
                    'r' => text.push('\r'),
                    '0' => text.push('\0'),
                    '\\' | '\'' | '"' => text.push(*escaped),
                    'x' | 'u' => {
                        let width = if *escaped == 'x' { 2 } else { 4 };
                        let digits: String = list_chars.iter().skip(index).take(width).collect();
                        let code = u32::from_str_radix(&digits, 16)
                            .ok()
                            .and_then(char::from_u32)
                            .ok_or_else(|| format!("\\{escaped}{digits} is not an escape"))?;
                        text.push(code);
                        index += width;
                    }
                    other => return Err(format!("\\{other} is not an escape")),
                }
                continue;
            }
            text.push(character);
            index += 1;
        }
        Err("a string is not closed".to_string())
    }

    fn shown(token: &Token) -> String {
        match token {
            Token::Name(name) => name.clone(),
            Token::Int(value) => value.to_string(),
            Token::Float(value) => value.to_string(),
            Token::Str(text) => format!("{text:?}"),
            Token::Op(operator) => (*operator).to_string(),
        }
    }

    fn peek(&self) -> Option<&Token> {
        self.list_tokens.get(self.position)
    }

    fn is_op(&self, operator: &str) -> bool {
        matches!(self.peek(), Some(Token::Op(found)) if *found == operator)
    }

    fn is_name(&self, name: &str) -> bool {
        matches!(self.peek(), Some(Token::Name(found)) if found == name)
    }

    fn take_op(&mut self, operator: &str) -> bool {
        let is_there = self.is_op(operator);
        if is_there {
            self.position += 1;
        }
        is_there
    }

    fn take_name(&mut self, name: &str) -> bool {
        let is_there = self.is_name(name);
        if is_there {
            self.position += 1;
        }
        is_there
    }

    fn expect_op(&mut self, operator: &str) -> Result<(), String> {
        if self.take_op(operator) {
            Ok(())
        } else {
            Err(match self.peek() {
                Some(token) => format!(
                    "{operator} is wanted where {} is",
                    ExpressionParser::shown(token)
                ),
                None => format!("{operator} is wanted at the end"),
            })
        }
    }

    fn expression(&mut self) -> Result<Expr, String> {
        let value = self.or_test()?;
        if !self.take_name("if") {
            return Ok(value);
        }
        let test = self.or_test()?;
        if !self.take_name("else") {
            return Err("a conditional wants its else".to_string());
        }
        let otherwise = self.expression()?;
        Ok(Expr::If {
            test: Box::new(test),
            then: Box::new(value),
            otherwise: Box::new(otherwise),
        })
    }

    fn or_test(&mut self) -> Result<Expr, String> {
        let mut list_operands = vec![self.and_test()?];
        while self.take_name("or") {
            list_operands.push(self.and_test()?);
        }
        Ok(match list_operands.len() {
            1 => list_operands.remove(0),
            _ => Expr::Or { list_operands },
        })
    }

    fn and_test(&mut self) -> Result<Expr, String> {
        let mut list_operands = vec![self.not_test()?];
        while self.take_name("and") {
            list_operands.push(self.not_test()?);
        }
        Ok(match list_operands.len() {
            1 => list_operands.remove(0),
            _ => Expr::And { list_operands },
        })
    }

    fn not_test(&mut self) -> Result<Expr, String> {
        if self.take_name("not") {
            return Ok(Expr::Unary {
                op: UnaryOp::Not,
                operand: Box::new(self.not_test()?),
            });
        }
        self.comparison()
    }

    fn comparison(&mut self) -> Result<Expr, String> {
        let left = self.arith()?;
        let mut list_comparisons = Vec::new();
        loop {
            let op = if self.take_op("==") {
                CompareOp::Eq
            } else if self.take_op("!=") {
                CompareOp::Ne
            } else if self.take_op("<=") {
                CompareOp::Le
            } else if self.take_op(">=") {
                CompareOp::Ge
            } else if self.take_op("<") {
                CompareOp::Lt
            } else if self.take_op(">") {
                CompareOp::Gt
            } else if self.take_name("in") {
                CompareOp::In
            } else if self.is_name("not")
                && matches!(self.list_tokens.get(self.position + 1), Some(Token::Name(name)) if name == "in")
            {
                self.position += 2;
                CompareOp::NotIn
            } else if self.take_name("is") {
                if self.take_name("not") {
                    CompareOp::IsNot
                } else {
                    CompareOp::Is
                }
            } else {
                break;
            };
            list_comparisons.push(Comparison {
                op,
                right: self.arith()?,
            });
        }
        if list_comparisons.is_empty() {
            return Ok(left);
        }
        Ok(Expr::Compare {
            left: Box::new(left),
            list_comparisons,
        })
    }

    fn arith(&mut self) -> Result<Expr, String> {
        let mut left = self.term()?;
        loop {
            let op = if self.take_op("+") {
                BinaryOp::Add
            } else if self.take_op("-") {
                BinaryOp::Sub
            } else {
                return Ok(left);
            };
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(self.term()?),
            };
        }
    }

    fn term(&mut self) -> Result<Expr, String> {
        let mut left = self.factor()?;
        loop {
            let op = if self.take_op("*") {
                BinaryOp::Mul
            } else if self.take_op("//") {
                BinaryOp::FloorDiv
            } else if self.take_op("/") {
                BinaryOp::Div
            } else if self.take_op("%") {
                BinaryOp::Mod
            } else {
                return Ok(left);
            };
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(self.factor()?),
            };
        }
    }

    fn factor(&mut self) -> Result<Expr, String> {
        let op = if self.take_op("-") {
            UnaryOp::Neg
        } else if self.take_op("+") {
            UnaryOp::Pos
        } else {
            return self.power();
        };
        let operand = self.factor()?;
        Ok(match (op, operand) {
            (
                UnaryOp::Neg,
                Expr::Const {
                    value: Constant::Int { value },
                },
            ) => Expr::constant(Constant::Int { value: -value }),
            (
                UnaryOp::Neg,
                Expr::Const {
                    value: Constant::Float { value },
                },
            ) => Expr::constant(Constant::Float { value: -value }),
            (op, operand) => Expr::Unary {
                op,
                operand: Box::new(operand),
            },
        })
    }

    fn power(&mut self) -> Result<Expr, String> {
        let base = self.postfix()?;
        if !self.take_op("**") {
            return Ok(base);
        }
        Ok(Expr::Binary {
            op: BinaryOp::Pow,
            left: Box::new(base),
            right: Box::new(self.factor()?),
        })
    }

    fn postfix(&mut self) -> Result<Expr, String> {
        let mut value = self.atom()?;
        loop {
            if self.take_op(".") {
                let Some(Token::Name(name)) = self.peek().cloned() else {
                    return Err("a name is wanted after .".to_string());
                };
                self.position += 1;
                if self.take_op("(") {
                    let (list_args, list_kwargs) = self.arguments()?;
                    value = Expr::Method {
                        receiver: Box::new(value),
                        method: name,
                        list_args,
                        list_kwargs,
                    };
                } else {
                    let field: ValueField = serde_json::from_value(serde_json::json!(name))
                        .map_err(|_| format!("no value has a field {name}"))?;
                    value = Expr::Field {
                        value: Box::new(value),
                        field,
                    };
                }
            } else if self.take_op("[") {
                value = self.subscript(value)?;
            } else {
                return Ok(value);
            }
        }
    }

    fn subscript(&mut self, value: Expr) -> Result<Expr, String> {
        let mut list_parts: Vec<Option<Expr>> = vec![None];
        let mut colons = 0;
        while !self.is_op("]") {
            if self.take_op(":") {
                colons += 1;
                list_parts.push(None);
                continue;
            }
            let part = self.expression()?;
            if let Some(last) = list_parts.last_mut() {
                *last = Some(part);
            }
        }
        self.expect_op("]")?;
        if colons == 0 {
            let index = list_parts
                .pop()
                .flatten()
                .ok_or_else(|| "an index is wanted in []".to_string())?;
            return Ok(Expr::Index {
                value: Box::new(value),
                index: Box::new(index),
            });
        }
        if colons > 2 {
            return Err("a slice has at most two colons".to_string());
        }
        let mut list_bounds = list_parts.into_iter().map(|part| part.map(Box::new));
        Ok(Expr::Slice {
            value: Box::new(value),
            lower: list_bounds.next().flatten(),
            upper: list_bounds.next().flatten(),
            step: list_bounds.next().flatten(),
        })
    }

    fn arguments(&mut self) -> Result<(Vec<Expr>, Vec<Keyword>), String> {
        let mut list_args = Vec::new();
        let mut list_kwargs = Vec::new();
        while !self.is_op(")") {
            let is_keyword = matches!(self.peek(), Some(Token::Name(_)))
                && matches!(
                    self.list_tokens.get(self.position + 1),
                    Some(Token::Op("="))
                );
            if is_keyword {
                let Some(Token::Name(name)) = self.peek().cloned() else {
                    return Err("a keyword is wanted".to_string());
                };
                self.position += 2;
                list_kwargs.push(Keyword {
                    name,
                    value: self.expression()?,
                });
            } else {
                list_args.push(self.expression()?);
            }
            if !self.take_op(",") {
                break;
            }
        }
        self.expect_op(")")?;
        Ok((list_args, list_kwargs))
    }

    fn atom(&mut self) -> Result<Expr, String> {
        let Some(token) = self.peek().cloned() else {
            return Err("the expression ends too soon".to_string());
        };
        self.position += 1;
        match token {
            Token::Int(value) => Ok(Expr::constant(Constant::Int { value })),
            Token::Float(value) => Ok(Expr::constant(Constant::Float { value })),
            Token::Str(mut text) => {
                while let Some(Token::Str(more)) = self.peek().cloned() {
                    text.push_str(&more);
                    self.position += 1;
                }
                Ok(Expr::constant(Constant::str(text)))
            }
            Token::Name(name) => self.named(&name),
            Token::Op("(") => {
                if self.take_op(")") {
                    return Ok(Expr::Tuple {
                        list_items: Vec::new(),
                    });
                }
                let first = self.expression()?;
                if self.take_op(")") {
                    return Ok(first);
                }
                let mut list_items = vec![first];
                while self.take_op(",") && !self.is_op(")") {
                    list_items.push(self.expression()?);
                }
                self.expect_op(")")?;
                Ok(Expr::Tuple { list_items })
            }
            Token::Op("[") => {
                let mut list_items = Vec::new();
                while !self.is_op("]") {
                    list_items.push(self.expression()?);
                    if !self.take_op(",") {
                        break;
                    }
                }
                self.expect_op("]")?;
                Ok(Expr::List { list_items })
            }
            Token::Op("{") => {
                let mut list_entries = Vec::new();
                while !self.is_op("}") {
                    let key = self.expression()?;
                    self.expect_op(":")?;
                    let value = self.expression()?;
                    list_entries.push(DictEntry { key, value });
                    if !self.take_op(",") {
                        break;
                    }
                }
                self.expect_op("}")?;
                Ok(Expr::Dict { list_entries })
            }
            other => Err(format!(
                "{} is not read here",
                ExpressionParser::shown(&other)
            )),
        }
    }

    fn named(&mut self, name: &str) -> Result<Expr, String> {
        match name {
            "None" => return Ok(Expr::constant(Constant::None)),
            "True" => return Ok(Expr::constant(Constant::Bool { value: true })),
            "False" => return Ok(Expr::constant(Constant::Bool { value: false })),
            _ => {}
        }
        if self.is_op("(") {
            let Some(function) = Builtin::from_name(name) else {
                return Err(format!("{name} is not a built-in this reads"));
            };
            self.position += 1;
            let (list_args, list_kwargs) = self.arguments()?;
            return Ok(Expr::Call {
                function,
                list_args,
                list_kwargs,
            });
        }
        if name == "agent" && self.take_op(".") {
            let field = match self.peek() {
                Some(Token::Name(field)) if field == "model" => AgentField::Model,
                Some(Token::Name(field)) if field == "harness" => AgentField::Harness,
                _ => return Err("agent has the fields model and harness".to_string()),
            };
            self.position += 1;
            return Ok(Expr::Agent { field });
        }
        let mut dotted = name.to_string();
        while self.is_op(".")
            && let Some(Token::Name(part)) = self.list_tokens.get(self.position + 1).cloned()
        {
            let longer = format!("{dotted}.{part}");
            if (self.resolve)(&longer).is_none() && (self.resolve)(&dotted).is_some() {
                break;
            }
            dotted = longer;
            self.position += 2;
        }
        (self.resolve)(&dotted).ok_or_else(|| {
            format!(
                "{} {dotted} where the run is",
                ExpressionParser::PARSER_NO_NAME
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use runa_bin::Slot;

    fn locals(name: &str) -> Option<Expr> {
        match name {
            "files" => Some(Expr::Slot { slot: Slot(0) }),
            "diag.threshold" => Some(Expr::Global {
                global: runa_bin::GlobalId(2),
            }),
            _ => None,
        }
    }

    #[test]
    fn literals_read_as_python_writes_them() {
        assert_eq!(
            ExpressionParser::parse_literal("-3")
                .unwrap_or_else(|error| Expr::constant(Constant::str(error))),
            Expr::constant(Constant::Int { value: -3 })
        );
        let parsed = ExpressionParser::parse_literal("{'a': [1, 2.5, None], \"b\": (True,)}");
        assert!(matches!(parsed, Ok(Expr::Dict { .. })));
        assert!(ExpressionParser::parse_literal("files").is_err());
        assert!(ExpressionParser::parse_literal("f'x'").is_err());
    }

    #[test]
    fn names_fields_methods_and_slices_resolve() {
        let parsed = ExpressionParser::parse("len(files[1:]) > 0 and files[0].strip()", &locals);
        assert!(matches!(parsed, Ok(Expr::And { .. })));
        assert_eq!(
            ExpressionParser::parse("diag.threshold", &locals),
            Ok(Expr::Global {
                global: runa_bin::GlobalId(2)
            })
        );
        assert!(ExpressionParser::parse("missing + 1", &locals).is_err());
    }
}
