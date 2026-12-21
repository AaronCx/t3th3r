//! Offline embedded Authenticode policy for the locked system NVML file.
//! Relies on Windows trust policy and the verified leaf's O and CN, without
//! key pinning. No fallback to a catalog, an unrelated signer or online checks.

use super::{Handle, Module};
use std::ffi::{CStr, c_void};
use std::mem::{offset_of, size_of, transmute};
use std::ptr::{null_mut, without_provenance_mut};

const WTD_UI_NONE: u32 = 2;
const WTD_CHOICE_FILE: u32 = 1;
const WTD_STATEACTION_VERIFY: u32 = 1;
const WTD_STATEACTION_CLOSE: u32 = 2;
const WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT: u32 = 0x80;
const WTD_CACHE_ONLY_URL_RETRIEVAL: u32 = 0x1000;
const WTD_DISABLE_MD2_MD4: u32 = 0x2000;
const CERT_NAME_ATTR_TYPE: u32 = 3;

#[repr(C)]
struct Guid(u32, u16, u16, [u8; 8]);

const WINTRUST_ACTION_GENERIC_VERIFY_V2: Guid = Guid(
    0x00aa_c56b,
    0xcd44,
    0x11d0,
    [0x8c, 0xc2, 0x00, 0xc0, 0x4f, 0xc2, 0x95, 0xee],
);

#[repr(C)]
struct FileInfo {
    size: u32,
    path: *const u16,
    file: Handle,
    subject: *mut Guid,
}

#[repr(C)]
#[derive(Default)]
struct TrustData {
    size: u32,
    policy: Handle,
    sip: Handle,
    ui: u32,
    additional_revocation_checks: u32,
    choice: u32,
    info: *mut FileInfo,
    action: u32,
    state: Handle,
    url: *mut u16,
    flags: u32,
    context: u32,
    signature_settings: Handle,
}

// Borrowed CRYPT_PROVIDER_CERT prefix. WinTrust owns the entire record.
#[repr(C)]
struct CertPrefix {
    size: u32,
    cert: *const c_void,
}

const _: () = {
    assert!(size_of::<Guid>() == 16);
    assert!(size_of::<FileInfo>() == 32);
    assert!(offset_of!(FileInfo, path) == 8);
    assert!(offset_of!(FileInfo, file) == 16);
    assert!(size_of::<TrustData>() == 88);
    assert!(offset_of!(TrustData, ui) == 24);
    assert!(offset_of!(TrustData, choice) == 32);
    assert!(offset_of!(TrustData, info) == 40);
    assert!(offset_of!(TrustData, action) == 48);
    assert!(offset_of!(TrustData, state) == 56);
    assert!(offset_of!(TrustData, flags) == 72);
    assert!(size_of::<CertPrefix>() == 16);
    assert!(offset_of!(CertPrefix, cert) == 8);
};

type Verify = unsafe extern "system" fn(Handle, *mut Guid, *mut TrustData) -> i32;
type Provider = unsafe extern "system" fn(Handle) -> Handle;
type Signer = unsafe extern "system" fn(Handle, u32, i32, u32) -> Handle;
type Certificate = unsafe extern "system" fn(Handle, u32) -> *const CertPrefix;
type Name = unsafe extern "system" fn(*const c_void, u32, u32, *const c_void, *mut u16, u32) -> u32;

struct Api {
    verify: Verify,
    provider: Provider,
    signer: Signer,
    certificate: Certificate,
    name: Name,
}

impl Api {
    fn resolve(wintrust: &Module, crypt32: &Module) -> Option<Self> {
        // SAFETY: Exact system DLL exports with the SDK signatures checked by
        // scripts/check_windows_sdk.cpp. Both modules outlive verification.
        unsafe {
            Some(Self {
                verify: transmute::<Handle, Verify>(wintrust.symbol(c"WinVerifyTrust")?),
                provider: transmute::<Handle, Provider>(
                    wintrust.symbol(c"WTHelperProvDataFromStateData")?,
                ),
                signer: transmute::<Handle, Signer>(
                    wintrust.symbol(c"WTHelperGetProvSignerFromChain")?,
                ),
                certificate: transmute::<Handle, Certificate>(
                    wintrust.symbol(c"WTHelperGetProvCertFromChain")?,
                ),
                name: transmute::<Handle, Name>(crypt32.symbol(c"CertGetNameStringW")?),
            })
        }
    }

    // SAFETY: state belongs to this successful VERIFY and remains live until CLOSE.
    unsafe fn publisher(&self, state: Handle) -> bool {
        // SAFETY: Each helper borrows the previous result within the same
        // state. Select the primary signer (never a countersigner) and leaf.
        unsafe {
            let provider = (self.provider)(state);
            if provider.is_null() {
                return false;
            }
            let signer = (self.signer)(provider, 0, 0, 0);
            if signer.is_null() {
                return false;
            }
            let leaf = (self.certificate)(signer, 0);
            if leaf.is_null()
                || (*leaf).size < size_of::<CertPrefix>() as u32
                || (*leaf).cert.is_null()
            {
                return false;
            }
            let matches = |oid: &CStr| {
                exact_name(|out, len| {
                    (self.name)(
                        (*leaf).cert,
                        CERT_NAME_ATTR_TYPE,
                        0,
                        oid.as_ptr().cast(),
                        out,
                        len,
                    )
                })
            };
            matches(c"2.5.4.10") && matches(c"2.5.4.3")
        }
    }
}

fn exact_name(mut read: impl FnMut(*mut u16, u32) -> u32) -> bool {
    const PUBLISHER: &str = "NVIDIA Corporation";
    // Both lengths include the terminator. Check the full required length
    // before copying so a longer name can never match by truncation.
    let mut name = [u16::MAX; PUBLISHER.len() + 1];
    let len = name.len() as u32;
    read(null_mut(), 0) == len
        && read(name.as_mut_ptr(), len) == len
        && name.into_iter().eq(PUBLISHER.encode_utf16().chain([0]))
}

fn check_file(
    path: &[u16],
    file: Handle,
    mut verify: impl FnMut(&mut TrustData) -> i32,
    publisher: impl FnOnce(Handle) -> bool,
) -> bool {
    let mut info = FileInfo {
        size: size_of::<FileInfo>() as u32,
        path: path.as_ptr(),
        file,
        subject: null_mut(),
    };
    let mut data = TrustData {
        size: size_of::<TrustData>() as u32,
        ui: WTD_UI_NONE,
        choice: WTD_CHOICE_FILE,
        info: &raw mut info,
        action: WTD_STATEACTION_VERIFY,
        // Request chain checks via the provider flags, without an additional
        // whole-chain check. No retries if the local cache cannot establish trust.
        flags: WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT
            | WTD_CACHE_ONLY_URL_RETRIEVAL
            | WTD_DISABLE_MD2_MD4,
        ..TrustData::default()
    };
    // WinVerifyTrust returns a LONG. Only zero means success. Every VERIFY
    // requires CLOSE, even on a failure with no state handle.
    let trusted = verify(&mut data) == 0 && !data.state.is_null() && publisher(data.state);
    data.action = WTD_STATEACTION_CLOSE;
    verify(&mut data) == 0 && trusted
}

pub(super) fn verified(wintrust: &Module, crypt32: &Module, path: &[u16], file: Handle) -> bool {
    let Some(api) = Api::resolve(wintrust, crypt32) else {
        return false;
    };
    let Some((&0, path_body)) = path.split_last() else {
        return false;
    };
    if path_body.is_empty() || path_body.contains(&0) {
        return false;
    }
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    check_file(
        path,
        file,
        // SAFETY: The caller keeps the corresponding locked file open. The
        // path, file info and action live through CLOSE. INVALID_HANDLE_VALUE
        // explicitly denies UI, in addition to WTD_UI_NONE.
        |data| unsafe { (api.verify)(without_provenance_mut(usize::MAX), &raw mut action, data) },
        // SAFETY: check_file only supplies a successful, live VERIFY state.
        |state| unsafe { api.publisher(state) },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publisher_requires_full_exact_terminated_attribute() {
        for (value, expected) in [
            ("NVIDIA Corporation", true),
            ("NVIDIA Corporation Extra", false),
            ("NVIDIA Corporation\0", false),
            ("NVIDIA\0Corporation", false),
            ("NVIDIA CORPORATION", false),
            ("", false),
        ] {
            let name: Vec<_> = value.encode_utf16().chain([0]).collect();
            let matches = exact_name(|out, len| {
                if !out.is_null() {
                    assert_eq!(len as usize, name.len());
                    // SAFETY: The output holds exactly name.len() UTF-16 units.
                    unsafe { out.copy_from_nonoverlapping(name.as_ptr(), name.len()) };
                }
                name.len() as u32
            });
            assert_eq!(matches, expected);
        }
    }

    #[test]
    fn verification_is_offline_and_always_closed() {
        let state = std::ptr::dangling_mut::<c_void>();
        for (status, handle, publisher, close, expected) in [
            (0, state, true, 0, true),
            (1, state, true, 0, false),
            (-1, null_mut(), true, 0, false),
            (0, null_mut(), true, 0, false),
            (0, state, false, 0, false),
            (0, state, true, 1, false),
        ] {
            let mut actions = Vec::new();
            let result = check_file(
                &[1, 0],
                state,
                |data| {
                    actions.push(data.action);
                    assert_eq!(data.ui, WTD_UI_NONE);
                    assert_eq!(data.choice, WTD_CHOICE_FILE);
                    assert_eq!(data.flags, 0x3080);
                    if data.action == WTD_STATEACTION_VERIFY {
                        data.state = handle;
                        status
                    } else {
                        assert_eq!(data.state, handle);
                        close
                    }
                },
                |verified| {
                    assert_eq!(status, 0);
                    assert_eq!(verified, state);
                    publisher
                },
            );
            assert_eq!(actions, [WTD_STATEACTION_VERIFY, WTD_STATEACTION_CLOSE]);
            assert_eq!(result, expected);
        }
    }
}
