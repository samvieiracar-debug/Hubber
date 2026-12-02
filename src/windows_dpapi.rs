use anyhow::{Context, Result, ensure};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    },
};

pub enum Operation {
    Protect,
    Unprotect,
}

pub fn dpapi(operation: Operation, bytes: &[u8]) -> Result<Vec<u8>> {
    use std::ptr::{null, null_mut};
    ensure!(!bytes.is_empty(), "Dados de proteção vazios.");
    let input = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(bytes.len())?,
        pbData: bytes.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // DPAPI reads the input during the call and returns a buffer owned by LocalFree.
    // Omitting CRYPTPROTECT_LOCAL_MACHINE binds the identity to the Windows user.
    let success = unsafe {
        match operation {
            Operation::Protect => CryptProtectData(
                &input,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            ),
            Operation::Unprotect => CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            ),
        }
    };
    if success == 0 {
        return Err(std::io::Error::last_os_error())
            .context("Acessar dados protegidos pelo Windows.");
    }
    ensure!(
        !output.pbData.is_null(),
        "O Windows retornou dados de proteção vazios."
    );
    let copied = unsafe {
        let data = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(output.pbData.cast());
        data
    };
    Ok(copied)
}
