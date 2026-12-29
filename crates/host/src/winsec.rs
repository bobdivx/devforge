//! Descripteurs de sécurité Windows : DACL limitée au compte courant.
//!
//! Équivalent de `0600` / `0660` : ni `Everyone`, ni les clients anonymes.
//! Les administrateurs locaux peuvent encore prendre possession, comme root
//! sous Unix.

#![cfg(windows)]

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr;
use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, SetFileSecurityW, TokenUser, DACL_SECURITY_INFORMATION,
    PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY,
    TOKEN_USER,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

pub struct LocalSd {
    sd: PSECURITY_DESCRIPTOR,
}

impl LocalSd {
    pub fn as_ptr(&self) -> PSECURITY_DESCRIPTOR {
        self.sd
    }

    pub fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.sd,
            bInheritHandle: 0,
        }
    }
}

impl Drop for LocalSd {
    fn drop(&mut self) {
        if !self.sd.is_null() {
            unsafe {
                LocalFree(self.sd);
            }
            self.sd = ptr::null_mut();
        }
    }
}

/// DACL protégée : accès total uniquement pour l'utilisateur courant.
pub fn owner_only_sd() -> Result<LocalSd, String> {
    let sid = current_user_sid_string()?;
    let sddl = format!("D:P(A;;GA;;;{sid})");
    sd_from_sddl(&sddl)
}

pub fn restrict_path_to_owner(path: &Path) -> Result<(), String> {
    let sd = owner_only_sd()?;
    let wide = wide_path(path);
    let ok = unsafe {
        SetFileSecurityW(
            wide.as_ptr(),
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            sd.as_ptr(),
        )
    };
    if ok == 0 {
        return Err(format!(
            "Impossible de restreindre l'accès à {} : {}",
            path.display(),
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}

fn sd_from_sddl(sddl: &str) -> Result<LocalSd, String> {
    let wide: Vec<u16> = OsStr::new(sddl).encode_wide().chain(Some(0)).collect();
    let mut sd: PSECURITY_DESCRIPTOR = ptr::null_mut();
    let ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide.as_ptr(),
            SDDL_REVISION_1,
            &mut sd,
            ptr::null_mut(),
        )
    };
    if ok == 0 || sd.is_null() {
        return Err(format!(
            "Descripteur de sécurité invalide : {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(LocalSd { sd })
}

fn current_user_sid_string() -> Result<String, String> {
    unsafe {
        let mut token: HANDLE = ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(format!(
                "Jeton de processus illisible : {}",
                std::io::Error::last_os_error()
            ));
        }
        let mut needed = 0u32;
        GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &mut needed);
        let mut buf = vec![0u8; needed as usize];
        let ok = GetTokenInformation(
            token,
            TokenUser,
            buf.as_mut_ptr().cast(),
            needed,
            &mut needed,
        );
        CloseHandle(token);
        if ok == 0 {
            return Err(format!(
                "SID utilisateur illisible : {}",
                std::io::Error::last_os_error()
            ));
        }
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut sid_str: *mut u16 = ptr::null_mut();
        if ConvertSidToStringSidW(user.User.Sid, &mut sid_str) == 0 || sid_str.is_null() {
            return Err(format!(
                "SID utilisateur inconvertible : {}",
                std::io::Error::last_os_error()
            ));
        }
        let mut len = 0;
        while *sid_str.add(len) != 0 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(sid_str, len);
        let out = String::from_utf16_lossy(slice);
        LocalFree(sid_str.cast());
        Ok(out)
    }
}

fn wide_path(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}
