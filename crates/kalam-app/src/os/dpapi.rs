//! Encrypts the API keys for the current Windows user, so a copied file is useless on another PC or account.
use kalam_core::data::secrets::Protector;
use kalam_core::data::{Error, Result};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{LocalFree, HLOCAL};
use windows::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
};

pub struct Dpapi;

impl Protector for Dpapi {
    fn protect(&self, plain: &[u8]) -> Result<Vec<u8>> {
        convert(plain, |input, output| {
            // SAFETY: `input` points into `plain`; Windows allocates `output`, which `convert` frees.
            unsafe { CryptProtectData(input, PCWSTR::null(), None, None, None, CRYPTPROTECT_UI_FORBIDDEN, output) }
        })
    }

    fn unprotect(&self, sealed: &[u8]) -> Result<Vec<u8>> {
        convert(sealed, |input, output| {
            // SAFETY: as above.
            unsafe { CryptUnprotectData(input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, output) }
        })
    }
}

fn convert(
    bytes: &[u8],
    call: impl FnOnce(&CRYPT_INTEGER_BLOB, &mut CRYPT_INTEGER_BLOB) -> windows::core::Result<()>,
) -> Result<Vec<u8>> {
    let size = u32::try_from(bytes.len()).map_err(|_| Error::Crypto("too long".into()))?;
    let input = CRYPT_INTEGER_BLOB { cbData: size, pbData: bytes.as_ptr().cast_mut() };
    let mut output = CRYPT_INTEGER_BLOB::default();
    call(&input, &mut output).map_err(|e| Error::Crypto(e.message()))?;
    if output.pbData.is_null() {
        return Err(Error::Crypto("no data".into()));
    }
    // SAFETY: on success Windows returns `cbData` bytes at `pbData`, allocated with LocalAlloc.
    unsafe {
        let result = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(Some(HLOCAL(output.pbData.cast())));
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_survives_the_round_trip_and_is_not_readable_in_between() {
        let sealed = Dpapi.protect(b"AIza-secret").unwrap();
        assert!(!sealed.windows(6).any(|part| part == b"secret"));
        assert_eq!(Dpapi.unprotect(&sealed).unwrap(), b"AIza-secret");
    }

    #[test]
    fn a_damaged_blob_is_an_error() {
        assert!(Dpapi.unprotect(b"not a blob").is_err());
    }
}
