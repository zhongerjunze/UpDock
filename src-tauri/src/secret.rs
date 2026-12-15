//! 敏感字段加密（Windows DPAPI）。
//!
//! Token 用**当前用户 + 本机**绑定的系统密钥加密，换个用户或换台机器都解不开。
//! 落盘的是 base64 密文，不是明文；明文只在内存里短暂存在。
//!
//! 非 Windows 平台直接明文存（项目只面向 Windows，这里只是为了能编译）。

#[cfg(windows)]
use base64::{engine::general_purpose::STANDARD, Engine as _};

#[cfg(windows)]
#[repr(C)]
struct DataBlob {
    cb_data: u32,
    pb_data: *mut u8,
}

#[cfg(windows)]
#[link(name = "crypt32")]
extern "system" {
    fn CryptProtectData(
        data_in: *const DataBlob,
        data_descr: *const u16,
        optional_entropy: *const DataBlob,
        reserved: *mut std::ffi::c_void,
        prompt_struct: *mut std::ffi::c_void,
        flags: u32,
        data_out: *mut DataBlob,
    ) -> i32;

    fn CryptUnprotectData(
        data_in: *const DataBlob,
        data_descr: *mut *mut u16,
        optional_entropy: *const DataBlob,
        reserved: *mut std::ffi::c_void,
        prompt_struct: *mut std::ffi::c_void,
        flags: u32,
        data_out: *mut DataBlob,
    ) -> i32;
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn LocalFree(mem: *mut std::ffi::c_void) -> *mut std::ffi::c_void;
}

/// 明文 → base64(密文)
#[cfg(windows)]
pub fn protect(plain: &str) -> Result<String, String> {
    if plain.is_empty() {
        return Ok(String::new());
    }

    let bytes = plain.as_bytes();
    let input = DataBlob {
        cb_data: bytes.len() as u32,
        pb_data: bytes.as_ptr() as *mut u8,
    };
    let mut output = DataBlob {
        cb_data: 0,
        pb_data: std::ptr::null_mut(),
    };

    let ok = unsafe {
        CryptProtectData(
            &input,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            0,
            &mut output,
        )
    };

    if ok == 0 || output.pb_data.is_null() {
        return Err("加密 Token 失败".to_string());
    }

    let cipher = unsafe { std::slice::from_raw_parts(output.pb_data, output.cb_data as usize) };
    let encoded = STANDARD.encode(cipher);

    unsafe {
        LocalFree(output.pb_data as *mut std::ffi::c_void);
    }

    Ok(encoded)
}

/// base64(密文) → 明文
#[cfg(windows)]
pub fn unprotect(encoded: &str) -> Result<String, String> {
    if encoded.is_empty() {
        return Ok(String::new());
    }

    let cipher = STANDARD
        .decode(encoded)
        .map_err(|_| "Token 密文格式不对".to_string())?;

    let input = DataBlob {
        cb_data: cipher.len() as u32,
        pb_data: cipher.as_ptr() as *mut u8,
    };
    let mut output = DataBlob {
        cb_data: 0,
        pb_data: std::ptr::null_mut(),
    };

    let ok = unsafe {
        CryptUnprotectData(
            &input,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            0,
            &mut output,
        )
    };

    if ok == 0 || output.pb_data.is_null() {
        return Err("Token 解密失败（可能换了用户或机器）".to_string());
    }

    let plain = unsafe { std::slice::from_raw_parts(output.pb_data, output.cb_data as usize) };
    let text = String::from_utf8(plain.to_vec()).map_err(|_| "Token 不是合法文本".to_string());

    unsafe {
        LocalFree(output.pb_data as *mut std::ffi::c_void);
    }

    text
}

#[cfg(not(windows))]
pub fn protect(plain: &str) -> Result<String, String> {
    Ok(plain.to_string())
}

#[cfg(not(windows))]
pub fn unprotect(encoded: &str) -> Result<String, String> {
    Ok(encoded.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 加解密往返() {
        let plain = "ghp_test_token_1234567890";
        let cipher = protect(plain).unwrap();

        assert_ne!(cipher, plain, "密文不应等于明文");
        assert_eq!(unprotect(&cipher).unwrap(), plain);
    }

    #[test]
    fn 空值不报错() {
        assert_eq!(protect("").unwrap(), "");
        assert_eq!(unprotect("").unwrap(), "");
    }

    #[test]
    fn 非法密文返回错误而不是崩溃() {
        assert!(unprotect("!!!not-base64!!!").is_err());
    }
}
