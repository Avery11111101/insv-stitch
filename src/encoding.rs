//! 子程序輸出文字安全解碼工具。
//!
//! Windows 主控台與第三方執行檔（如 MediaSDKTest.exe）可能輸出 UTF-8 或 CP950（Big5）。
//! 此模組確保讀取 stdout/stderr 時不會因無效 UTF-8 位元組而發生 panic。

/// 將位元組序列解碼為安全的可顯示字串。
/// 優先嘗試 UTF-8；若失敗則透過 `String::from_utf8_lossy` 並標註來源編碼提示。
pub fn decode_output(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => {
            #[cfg(windows)]
            {
                if let Some(decoded) = try_decode_cp950_windows(bytes) {
                    return decoded;
                }
            }
            String::from_utf8_lossy(bytes).into_owned()
        }
    }
}

#[cfg(windows)]
fn try_decode_cp950_windows(bytes: &[u8]) -> Option<String> {
    // 雛形階段直接呼叫系統內建 MultiByteToWideChar(CP_950=950) 以免引入額外外部套件。
    extern "system" {
        fn MultiByteToWideChar(
            code_page: u32,
            dw_flags: u32,
            lp_multi_byte_str: *const u8,
            cb_multi_byte: i32,
            lp_wide_char_str: *mut u16,
            cch_wide_char: i32,
        ) -> i32;
    }

    if bytes.is_empty() {
        return Some(String::new());
    }
    let len = i32::try_from(bytes.len()).ok()?;
    let cp950: u32 = 950;
    // SAFETY: 先查詢所需緩衝區大小，再配置正確長度的 Vec<u16> 寫入。
    let required = unsafe {
        MultiByteToWideChar(cp950, 0, bytes.as_ptr(), len, std::ptr::null_mut(), 0)
    };
    if required <= 0 {
        return None;
    }
    let mut wide = vec![0u16; required as usize];
    let written = unsafe {
        MultiByteToWideChar(cp950, 0, bytes.as_ptr(), len, wide.as_mut_ptr(), required)
    };
    if written <= 0 {
        return None;
    }
    wide.truncate(written as usize);
    Some(String::from_utf16_lossy(&wide))
}

#[cfg(test)]
mod tests {
    use super::decode_output;

    #[test]
    fn decodes_valid_utf8() {
        let s = "拼接完成：成功";
        assert_eq!(decode_output(s.as_bytes()), s);
    }

    #[test]
    fn never_panics_on_invalid_utf8() {
        // Big5 編碼的「中」字位元組為 0xA4 0xA4
        let decoded = decode_output(&[0xA4, 0xA4]);
        assert!(!decoded.is_empty());
    }
}
