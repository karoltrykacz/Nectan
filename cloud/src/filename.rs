use crate::crypto::{
    CHACHA20_NONCE_LEN, CHACHA20_TAG_LEN, Key, PlainKey, open, seal,
};
use chacha20poly1305::ChaCha20Poly1305;
use rusqlite::{
    Result as SqlResult,
    types::{
        FromSql, FromSqlError, FromSqlResult, ToSql, ToSqlOutput,
        ValueRef,
    },
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::{ffi::OsStr, marker::PhantomData, path::Path};
use thiserror::Error;
use tracing::error;
use uuid::Uuid;

pub const MAX_FILENAME_LEN: usize = 255;

pub const MAX_SEALED_LEN: usize =
    MAX_FILENAME_LEN + CHACHA20_NONCE_LEN + CHACHA20_TAG_LEN;

/// Filename should have at least one character.
pub const MIN_SEALED_LEN: usize =
    CHACHA20_NONCE_LEN + CHACHA20_TAG_LEN + 1;

#[derive(Debug, Error)]
pub enum NameError {
    #[error("Name cannot be empty.")]
    Empty,
    #[error("Name is too long. [{len} bytes, limit is {max}].")]
    TooLong { len: usize, max: usize },
    #[error("Sealed name is too shor. [{len} bytes, min is {min}].")]
    TooShort { len: usize, min: usize },
    #[error("Name is not valid UTF-8")]
    InvalidUtf8(#[from] std::string::FromUtf8Error),
    #[error("Decryption failed.")]
    Decryption,
    #[error("Name is not portable across operating systems.")]
    NotPortable,
}

pub struct SealedName;
pub struct PlainText;

pub trait State {
    type Inner;
}

impl State for SealedName {
    type Inner = Vec<u8>;
}

impl State for PlainText {
    type Inner = String;
}

pub struct FileName<S: State>(S::Inner, PhantomData<S>);

impl<S: State> Clone for FileName<S>
where
    S::Inner: Clone,
{
    fn clone(&self) -> Self {
        Self(self.0.clone(), PhantomData)
    }
}

impl<S: State> PartialEq for FileName<S>
where
    S::Inner: PartialEq,
{
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl<S: State> Eq for FileName<S> where S::Inner: Eq {}

impl std::fmt::Debug for FileName<PlainText> {
    fn fmt(
        &self,
        f: &mut std::fmt::Formatter<'_>,
    ) -> std::fmt::Result {
        write!(f, "FileName<PlainText>[{}]", &self.0)
    }
}

impl std::fmt::Debug for FileName<SealedName> {
    fn fmt(
        &self,
        f: &mut std::fmt::Formatter<'_>,
    ) -> std::fmt::Result {
        write!(f, "<sealed-filename>[{} bytes]", self.0.len())
    }
}

impl FileName<PlainText> {
    pub fn new(s: impl AsRef<OsStr>) -> Result<Self, NameError> {
        let os = s.as_ref();
        let Some(s) = os.to_str() else {
            return Err(non_utf8_err(os.as_encoded_bytes()).into());
        };
        if s.is_empty() {
            return Err(NameError::Empty);
        }
        if s.len() > MAX_FILENAME_LEN {
            return Err(NameError::TooLong {
                len: s.len(),
                max: MAX_FILENAME_LEN,
            });
        }
        if s.ends_with(['.', ' '])
            || s.chars().any(is_forbidden)
            || is_windows_device(s)
        {
            return Err(NameError::NotPortable);
        }
        Ok(Self(s.to_owned(), PhantomData))
    }

    /// Construct filename from path.
    pub fn from_path(
        path: impl AsRef<Path>,
    ) -> Result<Self, NameError> {
        Self::new(path.as_ref().file_name().ok_or(NameError::Empty)?)
    }

    pub fn from_bytes(b: Vec<u8>) -> Result<Self, NameError> {
        if b.len() > MAX_FILENAME_LEN {
            return Err(NameError::TooLong {
                len: b.len(),
                max: MAX_FILENAME_LEN,
            });
        }
        Self::new(String::from_utf8(b)?)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Produce keyed name hash.
    pub fn hash(&self, key: &[u8; 32]) -> blake3::Hash {
        blake3::keyed_hash(key, self.0.as_bytes())
    }

    pub fn seal(
        &self,
        id: Uuid,
        cipher: &ChaCha20Poly1305,
    ) -> FileName<SealedName> {
        let bytes = seal(cipher, id.as_bytes(), self.0.as_bytes());
        FileName::<SealedName>::from_bytes(&bytes).unwrap()
    }

    /// `file-a1b2c3d4`, with a random 8-char hex suffix.
    pub fn default_name() -> Self {
        let short = &Uuid::new_v4().simple().to_string()[..8];
        let name = format!("file-{short}");
        Self::from_bytes(name.into_bytes())
            .expect("default name must satisfy PlainText validation")
    }

    /// Convert `report.pdf` into `report (2).pdf`.
    /// Truncate stem so the result fits MAX_FILENAME_LEN.
    pub fn with_counter(&self, n: u32) -> Self {
        if n == 0 {
            return self.clone();
        }
        let name = self.0.as_str();
        let (stem, ext) = match name.rfind('.') {
            Some(i) if i > 0 => name.split_at(i),
            _ => (name, ""),
        };
        let suffix = format!(" ({n})");

        let (stem, ext) =
            if suffix.len() + ext.len() + 4 > MAX_FILENAME_LEN {
                (name, "")
            } else {
                (stem, ext)
            };

        let mut end = stem
            .len()
            .min(MAX_FILENAME_LEN - suffix.len() - ext.len());
        while !stem.is_char_boundary(end) {
            end -= 1;
        }
        Self(format!("{}{suffix}{ext}", &stem[..end]), PhantomData)
    }

    pub async fn unique<F, Fut, E>(
        &self,
        key: &Key<PlainKey>,
        mut is_taken: F,
    ) -> Result<Self, E>
    where
        F: FnMut(blake3::Hash) -> Fut,
        Fut: std::future::Future<Output = Result<bool, E>>,
    {
        let mut n = 0;
        loop {
            let candidate = self.with_counter(n);
            if !is_taken(candidate.hash(key.as_bytes())).await? {
                return Ok(candidate);
            }
            n += 1;
        }
    }
}

impl FileName<SealedName> {
    pub fn from_bytes(b: &[u8]) -> Result<Self, NameError> {
        if b.len() < MIN_SEALED_LEN {
            return Err(NameError::TooShort {
                len: b.len(),
                min: MIN_SEALED_LEN,
            });
        }
        if b.len() > MAX_SEALED_LEN {
            return Err(NameError::TooLong {
                len: b.len(),
                max: MAX_SEALED_LEN,
            });
        }
        Ok(Self(b.to_vec(), PhantomData))
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    pub fn open(
        &self,
        id: Uuid,
        cipher: &ChaCha20Poly1305,
    ) -> Result<FileName<PlainText>, NameError> {
        let Some(bytes) = open(cipher, id.as_bytes(), &self.0) else {
            error!("Failed to decrypt filename!");
            return Err(NameError::Decryption);
        };
        FileName::<PlainText>::from_bytes(bytes)
    }

    pub fn open_or_default(
        &self,
        id: Uuid,
        cipher: &ChaCha20Poly1305,
    ) -> FileName<PlainText> {
        match self.open(id, cipher) {
            Ok(name) => name,
            Err(e) => {
                error!("{e}");
                FileName::<PlainText>::default_name()
            }
        }
    }
}

impl std::fmt::Display for FileName<PlainText> {
    fn fmt(
        &self,
        f: &mut std::fmt::Formatter<'_>,
    ) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::fmt::Display for FileName<SealedName> {
    fn fmt(
        &self,
        f: &mut std::fmt::Formatter<'_>,
    ) -> std::fmt::Result {
        f.write_str("<sealed-filename>")
    }
}

impl Serialize for FileName<SealedName> {
    fn serialize<Ser: Serializer>(
        &self,
        s: Ser,
    ) -> Result<Ser::Ok, Ser::Error> {
        self.0.serialize(s)
    }
}

impl<'de> Deserialize<'de> for FileName<SealedName> {
    fn deserialize<D: Deserializer<'de>>(
        d: D,
    ) -> Result<Self, D::Error> {
        let b = Vec::<u8>::deserialize(d)?;
        Self::from_bytes(&b).map_err(serde::de::Error::custom)
    }
}

impl Default for FileName<PlainText> {
    fn default() -> Self {
        let id = Uuid::new_v4().simple().to_string();
        Self::new(format!("filename-{}", &id[..8])).unwrap()
    }
}

impl From<FileName<SealedName>> for Vec<u8> {
    fn from(name: FileName<SealedName>) -> Self {
        name.0
    }
}

impl AsRef<[u8]> for FileName<SealedName> {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl ToSql for FileName<SealedName> {
    fn to_sql(&self) -> SqlResult<ToSqlOutput<'_>> {
        self.0.to_sql()
    }
}

impl FromSql for FileName<PlainText> {
    fn column_result(v: ValueRef<'_>) -> FromSqlResult<Self> {
        let s = v.as_str()?;
        FileName::<PlainText>::new(s.to_owned())
            .map_err(|e| FromSqlError::Other(Box::new(e)))
    }
}

impl FromSql for FileName<SealedName> {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        let b = value.as_blob()?;
        Self::from_bytes(b)
            .map_err(|e| FromSqlError::Other(Box::new(e)))
    }
}

impl Serialize for FileName<PlainText> {
    fn serialize<Ser: Serializer>(
        &self,
        s: Ser,
    ) -> Result<Ser::Ok, Ser::Error> {
        s.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for FileName<PlainText> {
    fn deserialize<D: Deserializer<'de>>(
        d: D,
    ) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Self::new(s).map_err(serde::de::Error::custom)
    }
}

fn non_utf8_err(bytes: &[u8]) -> std::string::FromUtf8Error {
    String::from_utf8(bytes.to_vec())
        .expect_err("Expected invalid UTF-8 bytes")
}

/// True if `name` is a single path component usable on every OS.
pub fn is_portable(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_FILENAME_LEN
        && !name.ends_with(['.', ' '])
        && !name.chars().any(is_forbidden)
        && !is_windows_device(name)
}

fn is_forbidden(c: char) -> bool {
    c.is_control() || r#"<>:"/\|?*"#.contains(c)
}

/// Reserved even with an extension: `nul.txt`, `CON .log`, `COM¹`.
fn is_windows_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name);
    let stem = stem.trim_end_matches(' ').to_ascii_uppercase();
    if matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return true;
    }
    let number = stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"));
    number.is_some_and(|n| {
        let mut chars = n.chars();
        matches!(
            (chars.next(), chars.next()),
            (Some('0'..='9' | '¹' | '²' | '³'), None)
        )
    })
}

#[cfg(test)]
mod tests {
    use super::is_portable;

    const DEVICES: &[&str] = &[
        "CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$", "COM0",
        "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7",
        "COM8", "COM9", "LPT0", "LPT1", "LPT2", "LPT3", "LPT4",
        "LPT5", "LPT6", "LPT7", "LPT8", "LPT9", "COM¹", "COM²",
        "COM³", "LPT¹", "LPT²", "LPT³",
    ];

    fn reject(name: &str) {
        assert!(!is_portable(name), "should reject {name:?}");
    }

    fn accept(name: &str) {
        assert!(is_portable(name), "should accept {name:?}");
    }

    #[test]
    fn device_names_in_every_shape() {
        for d in DEVICES {
            let mixed: String = d
                .chars()
                .enumerate()
                .map(|(i, c)| {
                    if i % 2 == 0 {
                        c.to_ascii_lowercase()
                    } else {
                        c
                    }
                })
                .collect();
            for base in [d.to_string(), d.to_ascii_lowercase(), mixed]
            {
                for suffix in [
                    "", ".", " ", ".txt", ".tar.gz", " .txt",
                    "  .log", "..",
                ] {
                    reject(&format!("{base}{suffix}"));
                }
            }
        }
    }

    #[test]
    fn forbidden_characters_at_every_position() {
        let bad = (0u32..=0x1f)
            .chain(0x7f..=0x9f)
            .filter_map(char::from_u32)
            .chain(r#"<>:"/\|?*"#.chars());
        for c in bad {
            for name in [
                format!("{c}"),
                format!("{c}ab"),
                format!("a{c}b"),
                format!("ab{c}"),
            ] {
                reject(&name);
            }
        }
    }

    #[test]
    fn dots_spaces_and_traversal() {
        for name in [
            "",
            ".",
            "..",
            "...",
            "....",
            " ",
            "  ",
            "a.",
            "a ",
            "a..",
            "a. ",
            "a .",
            "a. .",
            "file.txt.",
            "file.txt ",
            "../a",
            "..\\a",
            "a/..",
            "/",
            "\\",
            "/etc/passwd",
            "C:",
            "C:\\a",
            "\\\\server\\share",
            "\\\\?\\C:",
            "file::$DATA",
            "file.txt:stream",
        ] {
            reject(name);
        }
    }

    #[test]
    fn length_limit_is_in_bytes() {
        accept(&"a".repeat(255));
        reject(&"a".repeat(256));
        accept(&"é".repeat(127)); // 254 bytes
        reject(&"é".repeat(128)); // 256 bytes
        accept(&"😀".repeat(63)); // 252 bytes
        reject(&"😀".repeat(64)); // 256 bytes
    }

    #[test]
    fn legitimate_names_survive() {
        for name in [
            "a",
            "file.txt",
            "archive.tar.gz",
            ".gitignore",
            ".env",
            "..a",
            "a..b",
            " leading",
            "two  spaces",
            "report (2).pdf",
            "CONSOLE",
            "CONTRACT.pdf",
            "COM",
            "LPT",
            "COM10",
            "COM⁴",
            "COMA",
            "nul_",
            "_nul",
            "my.con",
            "a.nul",
            "auxiliary",
            "-rf",
            "~tmp",
            "$HOME",
            "%PATH%",
            "a&b;c",
            "it's",
            "[x]{y}",
            "#1 @2 !3",
            "zażółć gęślą jaźń.txt",
            "日本語.md",
            "Ελληνικά",
            "עברית",
            "😀.png",
            "👨‍👩‍👧.jpg",
        ] {
            accept(name);
        }
    }
}
