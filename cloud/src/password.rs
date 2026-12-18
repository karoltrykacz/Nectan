use thiserror::Error;
use zeroize::{Zeroize, ZeroizeOnDrop};

#[derive(Zeroize, ZeroizeOnDrop)]
pub struct Password(String);

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PasswordError {
    #[error("Must be at least {} characters", Password::MIN_LEN)]
    TooShort,
    #[error("Must be at most {} characters", Password::MAX_LEN)]
    TooLong,
    #[error("Needs a lowercase letter")]
    MissingLowercase,
    #[error("Needs an uppercase letter")]
    MissingUppercase,
    #[error("Needs a digit")]
    MissingDigit,
    #[error("Needs a special character")]
    MissingSpecial,
}

impl Password {
    const MIN_LEN: usize = 14;
    const MAX_LEN: usize = 128;

    pub fn new(
        s: impl Into<String>,
    ) -> Result<Self, Vec<PasswordError>> {
        let mut s = s.into();
        let mut errs = Vec::new();
        let len = s.chars().count();

        if len < Self::MIN_LEN {
            errs.push(PasswordError::TooShort);
        }
        if len > Self::MAX_LEN {
            errs.push(PasswordError::TooLong);
        }
        if !s.chars().any(|c| c.is_lowercase()) {
            errs.push(PasswordError::MissingLowercase);
        }
        if !s.chars().any(|c| c.is_uppercase()) {
            errs.push(PasswordError::MissingUppercase);
        }
        if !s.chars().any(|c| c.is_ascii_digit()) {
            errs.push(PasswordError::MissingDigit);
        }
        if !s
            .chars()
            .any(|c| !c.is_alphanumeric() && !c.is_whitespace())
        {
            errs.push(PasswordError::MissingSpecial);
        }

        if errs.is_empty() {
            Ok(Self(s))
        } else {
            s.zeroize();
            Err(errs)
        }
    }

    pub fn get(&self) -> &str {
        &self.0
    }
}
