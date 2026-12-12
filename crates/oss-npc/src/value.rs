//! The loosely typed values the checker reads: a TOML document or a JSON input,
//! with whole numbers and other numbers kept apart, as the npc page does.

use std::collections::BTreeMap;

/// A value of a pack file or of the check's input.
#[derive(Debug, Clone, Default)]
pub enum Value {
    /// No value: a field that is absent, or JSON `null`.
    #[default]
    Null,
    /// `true` or `false`.
    Bool(bool),
    /// A whole number.
    Int(i64),
    /// Any other number.
    Float(f64),
    /// Text.
    Str(String),
    /// A list (a TOML array).
    List(Vec<Value>),
    /// A table, its keys in order.
    Dict(BTreeMap<String, Value>),
    /// A value no field accepts, such as a TOML date.
    Other,
}

/// The shared absent value, for lookups that find nothing.
pub(crate) static NULL: Value = Value::Null;

impl PartialEq for Value {
    /// Equality as the reference model has it: numbers compare by value, so
    /// `1` equals `1.0`.
    fn eq(&self, other: &Self) -> bool {
        use Value::*;
        match (self, other) {
            (Null, Null) | (Other, Other) => true,
            (Bool(a), Bool(b)) => a == b,
            (Str(a), Str(b)) => a == b,
            (List(a), List(b)) => a == b,
            (Dict(a), Dict(b)) => a == b,
            _ => match (self.num(), other.num()) {
                (Some(a), Some(b)) => match (self, other) {
                    (Int(x), Int(y)) => x == y,
                    _ => a == b,
                },
                _ => false,
            },
        }
    }
}

impl Value {
    /// The text, if this is text.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    /// The table, if this is one.
    pub fn as_dict(&self) -> Option<&BTreeMap<String, Value>> {
        match self {
            Value::Dict(d) => Some(d),
            _ => None,
        }
    }

    /// The list, if this is one.
    pub fn as_list(&self) -> Option<&[Value]> {
        match self {
            Value::List(l) => Some(l),
            _ => None,
        }
    }

    /// The number as `f64`, if this is a number (not a boolean).
    pub fn num(&self) -> Option<f64> {
        match self {
            Value::Int(i) => Some(*i as f64),
            Value::Float(f) => Some(*f),
            _ => None,
        }
    }

    /// The whole number, if this is one.
    pub fn as_int(&self) -> Option<i64> {
        match self {
            Value::Int(i) => Some(*i),
            _ => None,
        }
    }

    /// Whether this is [`Value::Null`].
    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }

    /// The table entry `key`, or [`Value::Null`] when there is none or this is no table.
    pub fn get(&self, key: &str) -> &Value {
        match self {
            Value::Dict(d) => d.get(key).unwrap_or(&NULL),
            _ => &NULL,
        }
    }

    /// Whether this is a table with the entry `key`.
    pub fn has(&self, key: &str) -> bool {
        self.as_dict().is_some_and(|d| d.contains_key(key))
    }

    /// Python truthiness: false for null, false, zero, empty text, lists and tables.
    pub(crate) fn truthy(&self) -> bool {
        match self {
            Value::Null => false,
            Value::Bool(b) => *b,
            Value::Int(i) => *i != 0,
            Value::Float(f) => *f != 0.0,
            Value::Str(s) => !s.is_empty(),
            Value::List(l) => !l.is_empty(),
            Value::Dict(d) => !d.is_empty(),
            Value::Other => true,
        }
    }

    /// Sets a table entry; does nothing on a value that is no table.
    pub(crate) fn set(&mut self, key: &str, v: Value) {
        if let Value::Dict(d) = self {
            d.insert(key.to_string(), v);
        }
    }

    /// Converts a parsed TOML value.
    pub fn from_toml(v: toml::Value) -> Value {
        match v {
            toml::Value::String(s) => Value::Str(s),
            toml::Value::Integer(i) => Value::Int(i),
            toml::Value::Float(f) => Value::Float(f),
            toml::Value::Boolean(b) => Value::Bool(b),
            toml::Value::Datetime(_) => Value::Other,
            toml::Value::Array(a) => Value::List(a.into_iter().map(Value::from_toml).collect()),
            toml::Value::Table(t) => Value::Dict(
                t.into_iter()
                    .map(|(k, v)| (k, Value::from_toml(v)))
                    .collect(),
            ),
        }
    }

    /// Converts a JSON value. Numbers written with a fraction or exponent are [`Value::Float`].
    pub fn from_json(v: &serde_json::Value) -> Value {
        match v {
            serde_json::Value::Null => Value::Null,
            serde_json::Value::Bool(b) => Value::Bool(*b),
            serde_json::Value::Number(n) => match n.as_i64() {
                Some(i) => Value::Int(i),
                None => Value::Float(n.as_f64().unwrap_or(f64::NAN)),
            },
            serde_json::Value::String(s) => Value::Str(s.clone()),
            serde_json::Value::Array(a) => Value::List(a.iter().map(Value::from_json).collect()),
            serde_json::Value::Object(o) => Value::Dict(
                o.iter()
                    .map(|(k, v)| (k.clone(), Value::from_json(v)))
                    .collect(),
            ),
        }
    }

    /// Converts to JSON. [`Value::Other`] becomes `null`, and so does a number JSON cannot hold.
    pub fn to_json(&self) -> serde_json::Value {
        match self {
            Value::Null | Value::Other => serde_json::Value::Null,
            Value::Bool(b) => (*b).into(),
            Value::Int(i) => (*i).into(),
            Value::Float(f) => {
                serde_json::Number::from_f64(*f).map_or(serde_json::Value::Null, Into::into)
            }
            Value::Str(s) => s.clone().into(),
            Value::List(l) => l.iter().map(Value::to_json).collect(),
            Value::Dict(d) => d.iter().map(|(k, v)| (k.clone(), v.to_json())).collect(),
        }
    }
}

impl From<&str> for Value {
    fn from(s: &str) -> Value {
        Value::Str(s.to_string())
    }
}

impl From<String> for Value {
    fn from(s: String) -> Value {
        Value::Str(s)
    }
}

impl From<i64> for Value {
    fn from(i: i64) -> Value {
        Value::Int(i)
    }
}

impl From<Option<i64>> for Value {
    fn from(v: Option<i64>) -> Value {
        v.map_or(Value::Null, Value::Int)
    }
}

impl From<Option<String>> for Value {
    fn from(v: Option<String>) -> Value {
        v.map_or(Value::Null, Value::Str)
    }
}

impl From<Vec<Value>> for Value {
    fn from(v: Vec<Value>) -> Value {
        Value::List(v)
    }
}

impl From<bool> for Value {
    fn from(b: bool) -> Value {
        Value::Bool(b)
    }
}

/// A number as the npc page writes it in a message: whole numbers plainly,
/// others as the shortest decimal that reads back the same.
pub(crate) fn fmt_num(x: f64) -> String {
    if x.is_finite() && x.fract() == 0.0 && x.abs() < 1e17 {
        return format!("{}", x as i64);
    }
    if x.is_nan() {
        return "nan".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "inf".into() } else { "-inf".into() };
    }
    format!("{x}")
}

/// Any value as a message shows it: text as it is, numbers by [`fmt_num`].
pub(crate) fn fmt(v: &Value) -> String {
    match v {
        Value::Bool(b) => if *b { "true" } else { "false" }.into(),
        Value::Int(i) => i.to_string(),
        Value::Float(f) => fmt_num(*f),
        Value::Str(s) => s.clone(),
        Value::Null => "None".into(),
        _ => format!("{:?}", v.to_json()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_written_as_the_page_writes_them() {
        assert_eq!(fmt_num(10.0), "10");
        assert_eq!(fmt_num(0.1), "0.1");
        assert_eq!(fmt_num(1.5), "1.5");
        assert_eq!(fmt(&Value::Float(2.0)), "2");
        assert_eq!(fmt(&Value::Bool(true)), "true");
        assert_eq!(Value::Int(1), Value::Float(1.0));
        assert_ne!(Value::Int(1), Value::Bool(true));
    }
}
