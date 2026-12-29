use std::{ptr, slice};

use thiserror::Error;
use windows::{
    Win32::Security::Credentials::{
        CRED_MAX_CREDENTIAL_BLOB_SIZE, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW,
        CredFree, CredReadW, CredWriteW,
    },
    core::{PCWSTR, PWSTR},
};
use zeroize::Zeroizing;

const TARGET_NAME: &str = "WordBubbleAI.GeminiApiKey";
const NOT_FOUND_HRESULT: u32 = 0x8007_0490;

pub struct SecretString(Zeroizing<String>);

impl SecretString {
    pub fn expose_secret(&self) -> &str {
        self.0.as_str()
    }
}

impl std::fmt::Debug for SecretString {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("SecretString([REDACTED])")
    }
}

#[derive(Debug, Error)]
pub enum CredentialError {
    #[error("Windows Credential Manager operation failed: {0}")]
    Windows(#[from] windows::core::Error),
    #[error("The stored Gemini API key is invalid")]
    InvalidKey,
    #[error("The stored Gemini API key could not be decoded")]
    InvalidStoredKey,
}

pub fn read_api_key() -> Result<Option<SecretString>, CredentialError> {
    let target_name: Vec<u16> = format!("{TARGET_NAME}\0").encode_utf16().collect();
    let mut credential = ptr::null_mut();
    let result = unsafe {
        CredReadW(
            PCWSTR(target_name.as_ptr()),
            CRED_TYPE_GENERIC,
            None,
            &mut credential,
        )
    };

    if let Err(error) = result {
        if error.code().0 as u32 == NOT_FOUND_HRESULT {
            return Ok(None);
        }
        return Err(error.into());
    }
    if credential.is_null() {
        return Err(CredentialError::InvalidStoredKey);
    }
    let _credential_guard = CredentialGuard(credential);
    let stored = unsafe { &*credential };
    let size = stored.CredentialBlobSize as usize;
    if size == 0
        || size > CRED_MAX_CREDENTIAL_BLOB_SIZE as usize
        || !size.is_multiple_of(size_of::<u16>())
        || stored.CredentialBlob.is_null()
    {
        return Err(CredentialError::InvalidStoredKey);
    }

    let words = unsafe {
        slice::from_raw_parts(stored.CredentialBlob.cast::<u16>(), size / size_of::<u16>())
    };
    let key =
        Zeroizing::new(String::from_utf16(words).map_err(|_| CredentialError::InvalidStoredKey)?);
    validate_key(&key)?;
    Ok(Some(SecretString(key)))
}

pub fn write_api_key(input: &str) -> Result<(), CredentialError> {
    let key = input.trim();
    validate_key(key)?;

    let mut blob = Zeroizing::new(
        key.encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>(),
    );
    if blob.len() > CRED_MAX_CREDENTIAL_BLOB_SIZE as usize {
        return Err(CredentialError::InvalidKey);
    }

    let target_name: Vec<u16> = format!("{TARGET_NAME}\0").encode_utf16().collect();
    let user_name: Vec<u16> = "UwU\0".encode_utf16().collect();
    let credential = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(target_name.as_ptr() as *mut u16),
        CredentialBlobSize: blob
            .len()
            .try_into()
            .map_err(|_| CredentialError::InvalidKey)?,
        CredentialBlob: blob.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        UserName: PWSTR(user_name.as_ptr() as *mut u16),
        ..Default::default()
    };
    unsafe { CredWriteW(&credential, 0)? };
    Ok(())
}

fn validate_key(key: &str) -> Result<(), CredentialError> {
    if key.is_empty()
        || !key.is_ascii()
        || key
            .bytes()
            .any(|byte| byte.is_ascii_control() || byte.is_ascii_whitespace())
        || key.encode_utf16().count() * size_of::<u16>() > CRED_MAX_CREDENTIAL_BLOB_SIZE as usize
    {
        return Err(CredentialError::InvalidKey);
    }
    Ok(())
}

struct CredentialGuard(*mut CREDENTIALW);

impl Drop for CredentialGuard {
    fn drop(&mut self) {
        unsafe { CredFree(self.0.cast()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_ascii_keys_and_rejects_empty_or_whitespace_keys() {
        assert!(validate_key("AIzaSyExampleKey123").is_ok());
        assert!(validate_key("").is_err());
        assert!(validate_key("key with spaces").is_err());
        assert!(validate_key("ключ").is_err());
    }
}
