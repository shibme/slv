//! Native shared library exposing the SLV C ABI.
//!
//! Exports the stable C ABI symbols: `SLVGetSecret`, `SLVGetAllSecrets`, and
//! `SLVPutSecret`. Returned buffers are `malloc` allocated so callers can free
//! them with C `free`.

use slv_core::session;
use slv_core::vaults::Vault;
use std::ffi::CStr;
use std::os::raw::{c_char, c_int};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;

fn alloc_bytes(data: &[u8]) -> *mut c_char {
    unsafe {
        let size = data.len().max(1);
        let ptr = libc::malloc(size) as *mut c_char;
        if ptr.is_null() {
            return ptr::null_mut();
        }
        if !data.is_empty() {
            ptr::copy_nonoverlapping(data.as_ptr(), ptr.cast(), data.len());
        }
        ptr
    }
}

fn alloc_cstring(text: &str) -> *mut c_char {
    unsafe {
        let bytes = text.as_bytes();
        let ptr = libc::malloc(bytes.len() + 1) as *mut c_char;
        if ptr.is_null() {
            return ptr::null_mut();
        }
        if !bytes.is_empty() {
            ptr::copy_nonoverlapping(bytes.as_ptr(), ptr.cast(), bytes.len());
        }
        *ptr.add(bytes.len()) = 0;
        ptr
    }
}

unsafe fn input_str<'a>(ptr: *const c_char, name: &str) -> Result<&'a str, String> {
    if ptr.is_null() {
        return Err(format!("{name} is null"));
    }
    unsafe { CStr::from_ptr(ptr) }
        .to_str()
        .map_err(|_| format!("{name} is not valid UTF-8"))
}

unsafe fn input_bytes(ptr: *const c_char, name: &str) -> Result<Vec<u8>, String> {
    if ptr.is_null() {
        return Err(format!("{name} is null"));
    }
    Ok(unsafe { CStr::from_ptr(ptr) }.to_bytes().to_vec())
}

unsafe fn write_success(
    output: Option<Vec<u8>>,
    out_ptr: *mut *mut c_char,
    out_len: *mut c_int,
    err_ptr: *mut *mut c_char,
    err_len: *mut c_int,
) {
    unsafe {
        if !out_ptr.is_null() {
            *out_ptr = output
                .as_ref()
                .map(|d| alloc_bytes(d))
                .unwrap_or(ptr::null_mut());
        }
        if !out_len.is_null() {
            *out_len = output.as_ref().map(|d| d.len() as c_int).unwrap_or(0);
        }
        if !err_ptr.is_null() {
            *err_ptr = ptr::null_mut();
        }
        if !err_len.is_null() {
            *err_len = 0;
        }
    }
}

unsafe fn write_error(
    error: &str,
    out_ptr: *mut *mut c_char,
    out_len: *mut c_int,
    err_ptr: *mut *mut c_char,
    err_len: *mut c_int,
) {
    unsafe {
        if !out_ptr.is_null() {
            *out_ptr = ptr::null_mut();
        }
        if !out_len.is_null() {
            *out_len = 0;
        }
        if !err_ptr.is_null() {
            *err_ptr = alloc_cstring(error);
        }
        if !err_len.is_null() {
            *err_len = error.len() as c_int;
        }
    }
}

fn get_secret_impl(vault_path: &str, secret_name: &str) -> Result<Vec<u8>, String> {
    let secret_key = session::get_secret_key().map_err(|e| e.to_string())?;
    let mut vault = Vault::open(vault_path).map_err(|e| e.to_string())?;
    vault.unlock(&secret_key).map_err(|e| e.to_string())?;
    let item = vault.get(secret_name).map_err(|e| e.to_string())?;
    item.value().map_err(|e| e.to_string())
}

/// The names aren't encrypted, so nobody needs a key for them. The result has always looked like
/// this: `{"name":{},"other":{}}`
fn get_all_secrets_impl(vault_path: &str) -> Result<Vec<u8>, String> {
    let vault = Vault::open(vault_path).map_err(|e| e.to_string())?;
    let names = vault.get_item_names().into_iter();
    let map: serde_json::Map<_, _> = names.map(|name| (name, serde_json::json!({}))).collect();
    serde_json::to_vec(&map).map_err(|e| e.to_string())
}

fn put_secret_impl(vault_path: &str, secret_name: &str, value: &[u8]) -> Result<(), String> {
    let mut vault = Vault::open(vault_path).map_err(|e| e.to_string())?;
    vault
        .put(secret_name, value, true)
        .map_err(|e| e.to_string())
}

/// Returns the value of a single secret from a vault.
///
/// # Safety
/// Pointers must be valid C strings/out pointers; returned buffers must be freed with C `free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn SLVGetSecret(
    vault_path: *const c_char,
    secret_name: *const c_char,
    secret_value: *mut *mut c_char,
    secret_length: *mut c_int,
    err_message: *mut *mut c_char,
    err_length: *mut c_int,
) {
    let result = catch_unwind(AssertUnwindSafe(|| unsafe {
        let vault_path = input_str(vault_path, "vaultPath")?;
        let secret_name = input_str(secret_name, "secretName")?;
        get_secret_impl(vault_path, secret_name)
    }))
    .unwrap_or_else(|_| Err("panic in shared library".to_string()));
    unsafe {
        match result {
            Ok(value) => write_success(
                Some(value),
                secret_value,
                secret_length,
                err_message,
                err_length,
            ),
            Err(err) => write_error(&err, secret_value, secret_length, err_message, err_length),
        }
    }
}

/// Returns the names of all secrets of a vault, as those of a JSON object.
///
/// # Safety
/// Pointers must be valid C strings/out pointers; returned buffers must be freed with C `free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn SLVGetAllSecrets(
    vault_path: *const c_char,
    secrets_json: *mut *mut c_char,
    secrets_json_length: *mut c_int,
    err_message: *mut *mut c_char,
    err_length: *mut c_int,
) {
    let result = catch_unwind(AssertUnwindSafe(|| unsafe {
        let vault_path = input_str(vault_path, "vaultPath")?;
        get_all_secrets_impl(vault_path)
    }))
    .unwrap_or_else(|_| Err("panic in shared library".to_string()));
    unsafe {
        match result {
            Ok(value) => write_success(
                Some(value),
                secrets_json,
                secrets_json_length,
                err_message,
                err_length,
            ),
            Err(err) => write_error(
                &err,
                secrets_json,
                secrets_json_length,
                err_message,
                err_length,
            ),
        }
    }
}

/// Writes (encrypts) a secret into the vault.
///
/// # Safety
/// Pointers must be valid C strings/out pointers; returned error buffers must be freed with C `free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn SLVPutSecret(
    vault_path: *const c_char,
    secret_name: *const c_char,
    secret_value: *const c_char,
    err_message: *mut *mut c_char,
    err_length: *mut c_int,
) {
    let result = catch_unwind(AssertUnwindSafe(|| unsafe {
        let vault_path = input_str(vault_path, "vaultPath")?;
        let secret_name = input_str(secret_name, "secretName")?;
        let value = input_bytes(secret_value, "secretValue")?;
        put_secret_impl(vault_path, secret_name, &value)
    }))
    .unwrap_or_else(|_| Err("panic in shared library".to_string()));
    unsafe {
        match result {
            Ok(()) => write_success(
                None,
                ptr::null_mut(),
                ptr::null_mut(),
                err_message,
                err_length,
            ),
            Err(err) => write_error(
                &err,
                ptr::null_mut(),
                ptr::null_mut(),
                err_message,
                err_length,
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use slv_core::crypto::{KeyType, SecretKey};
    use std::ffi::CString;
    use std::fs;
    use std::path::{Path, PathBuf};

    fn test_dir(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-tmp")
            .join(format!("{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    unsafe fn take_string(ptr: *mut c_char, len: c_int) -> Vec<u8> {
        if ptr.is_null() {
            return Vec::new();
        }
        let out =
            unsafe { std::slice::from_raw_parts(ptr as *const u8, len.max(0) as usize) }.to_vec();
        unsafe { libc::free(ptr as *mut libc::c_void) };
        out
    }

    #[test]
    fn c_abi_get_put_get_all_and_free() {
        let dir = test_dir("sharedlib-abi");
        let vault_path = dir.join("v.slv.yaml");
        let mut env_sk = SecretKey::new(KeyType::Environment).unwrap();
        let env_pk = env_sk.public_key(true).unwrap();
        let sk_str = env_sk.to_slv_string();
        let _vault = Vault::new(
            vault_path.to_str().unwrap(),
            "v",
            "",
            false,
            true,
            &[env_pk],
        )
        .unwrap();
        // Nothing but the names can be read without a key.
        let names = |path: &Path| get_all_secrets_impl(path.to_str().unwrap());
        assert_eq!(names(&vault_path).unwrap(), b"{}");
        assert!(names(&dir.join("missing.slv.yaml")).is_err());
        // Unsafe env mutation is scoped to this single test.
        unsafe { std::env::set_var("SLV_ENV_SECRET_KEY", &sk_str) };
        let vault_c = CString::new(vault_path.to_str().unwrap()).unwrap();
        let name_a = CString::new("alpha").unwrap();
        let value_a = CString::new("one").unwrap();
        let name_b = CString::new("beta").unwrap();
        let value_b = CString::new("two").unwrap();

        let mut err_ptr: *mut c_char = ptr::null_mut();
        let mut err_len: c_int = 0;
        unsafe {
            SLVPutSecret(
                vault_c.as_ptr(),
                name_a.as_ptr(),
                value_a.as_ptr(),
                &mut err_ptr,
                &mut err_len,
            );
        }
        assert!(err_ptr.is_null(), "put failed: {:?}", unsafe {
            take_string(err_ptr, err_len)
        });
        unsafe {
            SLVPutSecret(
                vault_c.as_ptr(),
                name_b.as_ptr(),
                value_b.as_ptr(),
                &mut err_ptr,
                &mut err_len,
            );
        }
        assert!(err_ptr.is_null());

        let mut out_ptr: *mut c_char = ptr::null_mut();
        let mut out_len: c_int = 0;
        unsafe {
            SLVGetSecret(
                vault_c.as_ptr(),
                name_a.as_ptr(),
                &mut out_ptr,
                &mut out_len,
                &mut err_ptr,
                &mut err_len,
            );
        }
        assert!(err_ptr.is_null());
        assert_eq!(unsafe { take_string(out_ptr, out_len) }, b"one");

        let missing = CString::new("missing").unwrap();
        let mut out_ptr: *mut c_char = ptr::null_mut();
        let mut out_len: c_int = 0;
        unsafe {
            SLVGetSecret(
                vault_c.as_ptr(),
                missing.as_ptr(),
                &mut out_ptr,
                &mut out_len,
                &mut err_ptr,
                &mut err_len,
            );
        }
        assert!(out_ptr.is_null());
        assert_eq!(out_len, 0);
        assert!(!err_ptr.is_null());
        let err_bytes = unsafe { take_string(err_ptr, err_len) };
        assert!(String::from_utf8_lossy(&err_bytes).contains("no secret with this name"));

        let mut json_ptr: *mut c_char = ptr::null_mut();
        let mut json_len: c_int = 0;
        unsafe {
            SLVGetAllSecrets(
                vault_c.as_ptr(),
                &mut json_ptr,
                &mut json_len,
                &mut err_ptr,
                &mut err_len,
            );
        }
        assert!(err_ptr.is_null());
        let json = unsafe { take_string(json_ptr, json_len) };
        assert_eq!(
            String::from_utf8(json).unwrap(),
            r#"{"alpha":{},"beta":{}}"#
        );

        // Null pointers return errors instead of crashing.
        unsafe {
            SLVGetSecret(
                ptr::null(),
                name_a.as_ptr(),
                &mut out_ptr,
                &mut out_len,
                &mut err_ptr,
                &mut err_len,
            );
        }
        assert!(!err_ptr.is_null());
        assert!(
            String::from_utf8_lossy(&unsafe { take_string(err_ptr, err_len) }).contains("null")
        );
        unsafe { std::env::remove_var("SLV_ENV_SECRET_KEY") };
        let _ = fs::remove_dir_all(&dir);
    }
}
