use std::collections::BTreeMap;
use std::io::{self, Write};
use std::str::{Chars, FromStr};

use super::BackupError;

const MAX_DEPTH: usize = 16;

pub(super) enum Json {
    Array(Vec<Json>),
    Bool(bool),
    Null,
    Number(String),
    Object(BTreeMap<String, Json>),
    String(String),
}

impl Json {
    pub(super) fn parse(input: &str) -> Result<Self, BackupError> {
        let mut parser = Parser { chars: input.chars() };
        let value = parser.value(0)?;
        parser.whitespace();
        if parser.peek().is_some() {
            return Err(BackupError::format("trailing data after JSON document"));
        }
        Ok(value)
    }

    pub(super) fn field(&self, key: &str) -> Result<&Self, BackupError> {
        if let Self::Object(fields) = self {
            return fields.get(key).ok_or_else(|| BackupError::format(format!("missing field {key}")));
        }
        Err(BackupError::format("expected an object"))
    }

    pub(super) fn text(&self) -> Result<&str, BackupError> {
        match self {
            Self::String(value) => Ok(value),
            _ => Err(BackupError::format("expected a string")),
        }
    }

    pub(super) fn boolean(&self) -> Result<bool, BackupError> {
        match self {
            Self::Bool(value) => Ok(*value),
            _ => Err(BackupError::format("expected a boolean")),
        }
    }

    pub(super) fn unsigned<T: FromStr>(&self) -> Result<T, BackupError> {
        if let Self::Number(number) = self {
            if number.bytes().all(|byte| byte.is_ascii_digit()) {
                return number.parse().map_err(|_| BackupError::format("integer out of range"));
            }
        }
        Err(BackupError::format("expected an unsigned integer"))
    }

    pub(super) fn array(&self) -> Result<&[Self], BackupError> {
        match self {
            Self::Array(values) => Ok(values),
            _ => Err(BackupError::format("expected an array")),
        }
    }
}

pub(super) fn write_string(output: &mut impl Write, text: &str) -> io::Result<()> {
    output.write_all(b"\"")?;
    for chunk in text.as_bytes().chunks(4096) {
        let mut start = 0;
        for (offset, &byte) in chunk.iter().enumerate() {
            if !matches!(byte, b'"' | b'\\' | 0..=0x1f) {
                continue;
            }
            output.write_all(&chunk[start..offset])?;
            match byte {
                b'"' => output.write_all(br#"\""#)?,
                b'\\' => output.write_all(br"\\")?,
                b'\n' => output.write_all(br"\n")?,
                b'\r' => output.write_all(br"\r")?,
                b'\t' => output.write_all(br"\t")?,
                _ => write!(output, "\\u{byte:04X}")?,
            }
            start = offset + 1;
        }
        output.write_all(&chunk[start..])?;
    }
    output.write_all(b"\"")
}

struct Parser<'a> {
    chars: Chars<'a>,
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.chars.clone().next()
    }

    fn consume(&mut self, expected: char) -> bool {
        if self.peek() != Some(expected) {
            return false;
        }
        self.chars.next();
        true
    }

    fn expect(&mut self, expected: char) -> Result<(), BackupError> {
        if self.consume(expected) {
            return Ok(());
        }
        Err(BackupError::format(format!("expected {expected:?}")))
    }

    fn whitespace(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t' | '\n' | '\r')) {
            self.chars.next();
        }
    }

    fn literal(&mut self, text: &str, value: Json) -> Result<Json, BackupError> {
        for ch in text.chars() {
            self.expect(ch)?;
        }
        Ok(value)
    }

    fn value(&mut self, depth: usize) -> Result<Json, BackupError> {
        if depth >= MAX_DEPTH {
            return Err(BackupError::format("JSON document is nested too deeply"));
        }
        self.whitespace();
        match self.peek() {
            Some('[') => self.array(depth + 1),
            Some('{') => self.object(depth + 1),
            Some('"') => self.string().map(Json::String),
            Some('t') => self.literal("true", Json::Bool(true)),
            Some('f') => self.literal("false", Json::Bool(false)),
            Some('n') => self.literal("null", Json::Null),
            Some('-' | '0'..='9') => self.number(),
            _ => Err(BackupError::format("expected a JSON value")),
        }
    }

    fn object(&mut self, depth: usize) -> Result<Json, BackupError> {
        self.expect('{')?;
        self.whitespace();
        let mut fields = BTreeMap::new();
        if !self.consume('}') {
            loop {
                self.whitespace();
                let name = self.string()?;
                self.whitespace();
                self.expect(':')?;
                if fields.insert(name, self.value(depth)?).is_some() {
                    return Err(BackupError::format("duplicate JSON field"));
                }
                self.whitespace();
                if self.consume('}') {
                    break;
                }
                self.expect(',')?;
            }
        }
        Ok(Json::Object(fields))
    }

    fn array(&mut self, depth: usize) -> Result<Json, BackupError> {
        self.expect('[')?;
        self.whitespace();
        let mut values = Vec::new();
        if !self.consume(']') {
            loop {
                values.push(self.value(depth)?);
                self.whitespace();
                if self.consume(']') {
                    break;
                }
                self.expect(',')?;
            }
        }
        Ok(Json::Array(values))
    }

    fn digits(&mut self) -> Result<(), BackupError> {
        if !matches!(self.peek(), Some('0'..='9')) {
            return Err(BackupError::format("expected a digit"));
        }
        while matches!(self.peek(), Some('0'..='9')) {
            self.chars.next();
        }
        Ok(())
    }

    fn number(&mut self) -> Result<Json, BackupError> {
        let start = self.chars.as_str();
        self.consume('-');
        if !self.consume('0') {
            self.digits()?;
        }
        if self.consume('.') {
            self.digits()?;
        }
        if self.consume('e') || self.consume('E') {
            if !self.consume('+') {
                self.consume('-');
            }
            self.digits()?;
        }
        let length = start.len() - self.chars.as_str().len();
        Ok(Json::Number(start[..length].to_owned()))
    }

    fn string(&mut self) -> Result<String, BackupError> {
        self.expect('"')?;
        let mut text = String::new();
        loop {
            match self.chars.next() {
                Some('"') => return Ok(text),
                Some('\\') => text.push(self.escape()?),
                Some('\u{0000}'..='\u{001f}') | None => {
                    return Err(BackupError::format("invalid JSON string"));
                }
                Some(ch) => text.push(ch),
            }
        }
    }

    fn escape(&mut self) -> Result<char, BackupError> {
        match self.chars.next() {
            Some(ch @ ('"' | '\\' | '/')) => Ok(ch),
            Some('b') => Ok('\u{0008}'),
            Some('f') => Ok('\u{000c}'),
            Some('n') => Ok('\n'),
            Some('r') => Ok('\r'),
            Some('t') => Ok('\t'),
            Some('u') => self.unicode_escape(),
            _ => Err(BackupError::format("invalid JSON escape")),
        }
    }

    fn unicode_escape(&mut self) -> Result<char, BackupError> {
        let first = self.hex_code_unit()?;
        let scalar = if (0xd800..=0xdbff).contains(&first) {
            self.expect('\\')?;
            self.expect('u')?;
            let second = self.hex_code_unit()?;
            if !(0xdc00..=0xdfff).contains(&second) {
                return Err(BackupError::format("invalid JSON surrogate pair"));
            }
            ((first - 0xd800) << 10) + (second - 0xdc00) + 0x10000
        } else {
            first
        };
        char::from_u32(scalar).ok_or_else(|| BackupError::format("invalid JSON Unicode value"))
    }

    fn hex_code_unit(&mut self) -> Result<u32, BackupError> {
        let mut unit = 0;
        for _ in 0..4 {
            let digit = self.chars.next().and_then(|ch| ch.to_digit(16))
                .ok_or_else(|| BackupError::format("invalid hexadecimal JSON escape"))?;
            unit = (unit << 4) | digit;
        }
        Ok(unit)
    }
}
