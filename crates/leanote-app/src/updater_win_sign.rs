//! Authenticode signer check for the staged Windows build (updater.rs,
//! ADR-0016). No UI and no revocation lookup: an update must also work
//! offline. Compiled only for the Windows target.

use std::os::windows::ffi::OsStrExt as _;
use std::path::Path;

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::Security::Cryptography::{
    CertGetCertificateContextProperty, CERT_HASH_PROP_ID,
};
use windows::Win32::Security::WinTrust::{
    WTHelperGetProvCertFromChain, WTHelperGetProvSignerFromChain, WTHelperProvDataFromStateData,
    WinVerifyTrust, WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0,
    WINTRUST_FILE_INFO, WTD_CHOICE_FILE, WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE,
    WTD_STATEACTION_VERIFY, WTD_UI_NONE,
};

/// SHA-1 thumbprint of the certificate a file is signed with — `None`
/// when it is unsigned or its signature or chain does not verify.
pub fn signer_thumbprint(path: &Path) -> Option<[u8; 20]> {
    // SAFETY: textbook WinVerifyTrust usage; every pointer outlives both calls.
    unsafe {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut file = WINTRUST_FILE_INFO {
            cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32,
            pcwszFilePath: PCWSTR(wide.as_ptr()),
            hFile: HANDLE::default(),
            pgKnownSubject: std::ptr::null_mut(),
        };
        let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
        let mut data = WINTRUST_DATA {
            cbStruct: std::mem::size_of::<WINTRUST_DATA>() as u32,
            pPolicyCallbackData: std::ptr::null_mut(),
            pSIPClientData: std::ptr::null_mut(),
            dwUIChoice: WTD_UI_NONE,
            fdwRevocationChecks: WTD_REVOKE_NONE,
            dwUnionChoice: WTD_CHOICE_FILE,
            Anonymous: WINTRUST_DATA_0 { pFile: &mut file },
            dwStateAction: WTD_STATEACTION_VERIFY,
            hWVTStateData: HANDLE::default(),
            pwszURLReference: PWSTR::null(),
            dwProvFlags: Default::default(),
            dwUIContext: Default::default(),
            pSignatureSettings: std::ptr::null_mut(),
        };
        let verify = WinVerifyTrust(HWND::default(), &mut action, &mut data as *mut _ as *mut _);
        let thumbprint = (verify == 0)
            .then(|| {
                let provider = WTHelperProvDataFromStateData(data.hWVTStateData);
                if provider.is_null() {
                    return None;
                }
                let signer = WTHelperGetProvSignerFromChain(provider, 0, false, 0);
                if signer.is_null() {
                    return None;
                }
                let cert = WTHelperGetProvCertFromChain(signer, 0);
                if cert.is_null() {
                    return None;
                }
                let mut hash = [0u8; 20];
                let mut len = hash.len() as u32;
                CertGetCertificateContextProperty(
                    (*cert).pCert,
                    CERT_HASH_PROP_ID,
                    Some(hash.as_mut_ptr().cast()),
                    &mut len,
                )
                .ok()?;
                Some(hash)
            })
            .flatten();
        // Free the state WinVerifyTrust allocated, whatever the outcome.
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrust(HWND::default(), &mut action, &mut data as *mut _ as *mut _);
        thumbprint
    }
}
