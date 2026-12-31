use email_address::EmailAddress;
use totp_rs::{Builder, Secret, Totp, TotpError};

pub fn totp(
    secret: Secret,
    email: &EmailAddress,
) -> Result<Totp, TotpError> {
    Builder::new()
        .with_skew(1)
        .with_secret(secret)
        .with_issuer(Some("Nectan"))
        .with_account_name(email.as_str())
        .build()
}

pub fn new_secret() -> Secret {
    Secret::generate()
}

/// Returns PNG of the setup QR code.
pub fn qr(
    secret: Secret,
    email: &EmailAddress,
) -> Result<Vec<u8>, TotpError> {
    totp(secret, email)?.to_qr_png()
}

pub fn verify(
    secret: Secret,
    email: &EmailAddress,
    code: &str,
    last_step: Option<u64>,
) -> Result<Option<u64>, TotpError> {
    let step = totp(secret, email)?.check_current(code);
    Ok(step.filter(|&s| last_step.is_none_or(|last| s > last)))
}
