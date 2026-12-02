use anyhow::{Context, Result, ensure};

#[cfg(windows)]
mod native {
    use super::*;
    use windows_sys::Win32::Foundation::{
        CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT,
    };
    use windows_sys::Win32::Security::Credentials::{
        CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree,
        CredReadW, CredWriteW,
    };
    use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

    fn name(id: &str) -> Vec<u16> {
        format!("HubProjetos/Cloud/{id}")
            .encode_utf16()
            .chain([0])
            .collect()
    }

    // Interleaved Windows vault reads and writes can lose independent entries.
    // Hold this session-wide guard only around the short native vault calls.
    pub(crate) struct VaultGuard(HANDLE);
    impl Drop for VaultGuard {
        fn drop(&mut self) {
            unsafe {
                ReleaseMutex(self.0);
                CloseHandle(self.0);
            }
        }
    }
    pub(crate) fn lock_vault() -> Result<VaultGuard> {
        let name: Vec<u16> = "Local\\HubProjetos.CredentialManager"
            .encode_utf16()
            .chain([0])
            .collect();
        let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        if handle.is_null() {
            return Err(std::io::Error::last_os_error().into());
        }
        let status = unsafe { WaitForSingleObject(handle, 10_000) };
        if matches!(status, WAIT_OBJECT_0 | WAIT_ABANDONED) {
            return Ok(VaultGuard(handle));
        }
        let error = std::io::Error::last_os_error();
        unsafe {
            CloseHandle(handle);
        }
        ensure!(
            status != WAIT_TIMEOUT,
            "O cofre de credenciais está ocupado. Tente novamente."
        );
        Err(error.into())
    }

    pub fn save(id: &str, secret: &str) -> Result<()> {
        let mut name = name(id);
        let bytes = secret.as_bytes();
        ensure!(
            !bytes.is_empty() && bytes.len() <= 2560,
            "A credencial deve ter entre 1 e 2560 bytes."
        );
        let entry = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: name.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            CredentialBlobSize: bytes.len() as u32,
            CredentialBlob: bytes.as_ptr().cast_mut(),
            ..Default::default()
        };
        // Windows copies the input buffers before CredWriteW returns.
        let _guard = lock_vault()?;
        if unsafe { CredWriteW(&entry, 0) } == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(())
    }

    pub fn read_optional(id: &str) -> Result<Option<String>> {
        let name = name(id);
        let _guard = lock_vault()?;
        let mut entry = std::ptr::null_mut();
        if unsafe { CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut entry) } == 0 {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() == Some(1168) {
                return Ok(None);
            }
            return Err(error).context("O Windows não conseguiu abrir a credencial.");
        }
        // Successful CredReadW returns a single allocation owned by the caller.
        let data = unsafe {
            let record = &*entry;
            let copy = if record.CredentialBlobSize == 0 || record.CredentialBlob.is_null() {
                None
            } else {
                Some(
                    std::slice::from_raw_parts(
                        record.CredentialBlob,
                        record.CredentialBlobSize as usize,
                    )
                    .to_owned(),
                )
            };
            CredFree(entry.cast());
            copy
        };
        Ok(data.map(String::from_utf8).transpose()?)
    }

    pub fn erase(id: &str) -> Result<()> {
        let name = name(id);
        let _guard = lock_vault()?;
        if unsafe { CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() != Some(1168) {
                return Err(error.into());
            }
        }
        Ok(())
    }
}

#[cfg(windows)]
pub(crate) use native::lock_vault;
#[cfg(windows)]
pub use native::{erase, read_optional, save};

#[cfg(not(windows))]
pub fn save(_: &str, _: &str) -> Result<()> {
    anyhow::bail!("O cofre de credenciais requer Windows.")
}
#[cfg(not(windows))]
pub fn read_optional(_: &str) -> Result<Option<String>> {
    anyhow::bail!("O cofre de credenciais requer Windows.")
}

#[cfg(not(windows))]
pub fn erase(_: &str) -> Result<()> {
    anyhow::bail!("O cofre de credenciais requer Windows.")
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn credential_round_trip() -> anyhow::Result<()> {
        let id = format!("teste-{}", uuid::Uuid::new_v4());
        super::save(&id, "credencial fictícia")?;
        let value = super::read_optional(&id);
        super::erase(&id)?;
        assert_eq!(value?.as_deref(), Some("credencial fictícia"));
        assert!(super::read_optional(&id)?.is_none());
        Ok(())
    }
}
