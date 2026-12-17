use std::fmt;

use laravel::db::{Decode, Driver, Nullable, Row, Value};
use laravel::str::{Ulid, Uuid};

use crate::config::KeyType;

/// Bind the exact spelling that the destination morph column can represent.
pub(crate) fn morph_key(id: &str, kind: KeyType, driver: Driver) -> Option<Value<'static>> {
    match kind {
        KeyType::Id => {
            let number: u64 = id.parse().ok()?;
            if number.to_string() != id {
                return None;
            }
            if let Ok(number) = i64::try_from(number) {
                Some(Value::BigInteger(Some(number)))
            } else {
                matches!(driver, Driver::MySql | Driver::MariaDb)
                    .then_some(Value::UnsignedInteger(Some(number)))
            }
        }
        KeyType::Uuid => {
            let uuid = Uuid::parse_str(id).ok()?;
            let canonical = uuid.to_string();
            if !id.eq_ignore_ascii_case(&canonical) {
                return None;
            }
            if matches!(driver, Driver::Postgres | Driver::MariaDb) {
                (id == canonical).then_some(Value::Uuid(Some(uuid)))
            } else {
                Some(Value::Text(Some(id.to_owned().into())))
            }
        }
        KeyType::Ulid => id
            .parse::<Ulid>()
            .ok()
            .map(|_| Value::Text(Some(id.to_owned().into()))),
    }
}

/// A role or permission key: an integer, or a UUID or ULID as text.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Int(i64),
    Text(String),
}

impl Key {
    /// A new primary key of `kind`, or `None` when the database assigns it.
    pub(crate) fn generate(kind: KeyType) -> Option<Self> {
        match kind {
            KeyType::Id => None,
            KeyType::Uuid => Some(Self::Text(laravel::str::uuid7().to_string())),
            KeyType::Ulid => Some(Self::Text(laravel::str::ulid().to_string())),
        }
    }

    /// Parse a key typed on the command line.
    pub(crate) fn parse(text: &str, kind: KeyType) -> Self {
        let fallback = |_| Self::Text(text.to_owned());
        match kind {
            KeyType::Id => text.parse().map_or_else(fallback, Self::Int),
            KeyType::Uuid => text
                .parse::<Uuid>()
                .map_or_else(|_| Self::from(text), Self::from),
            KeyType::Ulid => text
                .parse::<Ulid>()
                .map_or_else(|_| Self::from(text), Self::from),
        }
    }

    /// The key as a value bound for a column of `kind`. A UUID binds as a UUID, so PostgreSQL's
    /// `uuid` columns compare it without a cast.
    pub(crate) fn bind(&self, kind: KeyType) -> Value<'static> {
        match (self, kind) {
            (Self::Int(id), _) => Value::BigInteger(Some(*id)),
            (Self::Text(text), KeyType::Uuid) => match Uuid::parse_str(text) {
                Ok(uuid) => Value::Uuid(Some(uuid)),
                Err(_) => Value::Text(Some(text.clone().into())),
            },
            (Self::Text(text), KeyType::Ulid) => match text.parse::<Ulid>() {
                Ok(ulid) => Value::Ulid(Some(ulid)),
                Err(_) => Value::Text(Some(text.clone().into())),
            },
            (Self::Text(text), KeyType::Id) => Value::Text(Some(text.clone().into())),
        }
    }

    /// `key` bound for a column of `kind`, with the NULL of that column's type for `None`.
    pub(crate) fn bind_option(key: Option<&Self>, kind: KeyType) -> Value<'static> {
        match (key, kind) {
            (Some(key), _) => key.bind(kind),
            (None, KeyType::Id) => Value::BigInteger(None),
            (None, KeyType::Uuid) => Value::Uuid(None),
            (None, KeyType::Ulid) => Value::Ulid(None),
        }
    }
}

impl serde::Serialize for Key {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Int(id) => serializer.serialize_i64(*id),
            Self::Text(text) => serializer.serialize_str(text),
        }
    }
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Int(id) => write!(f, "{id}"),
            Self::Text(text) => f.write_str(text),
        }
    }
}

impl From<i64> for Key {
    fn from(id: i64) -> Self {
        Self::Int(id)
    }
}

impl From<i32> for Key {
    fn from(id: i32) -> Self {
        Self::Int(id.into())
    }
}

impl From<&str> for Key {
    fn from(text: &str) -> Self {
        Self::Text(text.to_owned())
    }
}

impl From<String> for Key {
    fn from(text: String) -> Self {
        Self::Text(text)
    }
}

impl From<Uuid> for Key {
    fn from(uuid: Uuid) -> Self {
        Self::Text(uuid.to_string())
    }
}

impl From<Ulid> for Key {
    fn from(ulid: Ulid) -> Self {
        Self::Text(ulid.to_string())
    }
}

impl Decode for Key {
    fn decode(row: &Row, index: usize) -> laravel::Result<Self> {
        if let Ok(id) = i64::decode(row, index) {
            return Ok(Self::Int(id));
        }
        if let Ok(text) = String::decode(row, index) {
            return Ok(Self::Text(text));
        }
        // MySQL stores exact-match text keys in VARBINARY columns.
        if let Ok(bytes) = Vec::<u8>::decode(row, index) {
            return Ok(Self::Text(String::from_utf8(bytes)?));
        }
        if let Ok(uuid) = Uuid::decode(row, index) {
            return Ok(uuid.into());
        }
        Ulid::decode(row, index).map(Into::into)
    }
}

impl From<Key> for Value<'_> {
    fn from(key: Key) -> Self {
        match key {
            Key::Int(id) => Value::BigInteger(Some(id)),
            Key::Text(text) => Value::Text(Some(text.into())),
        }
    }
}

impl From<&Key> for Value<'_> {
    fn from(key: &Key) -> Self {
        key.clone().into()
    }
}

impl Nullable for Key {
    fn null() -> Value<'static> {
        Value::BigInteger(None)
    }
}
