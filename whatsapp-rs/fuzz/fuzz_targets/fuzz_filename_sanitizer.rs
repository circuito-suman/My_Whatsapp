#![no_main]

use libfuzzer_sys::fuzz_target;
use whatsapp_core::downloads::sanitize_file_name;

fuzz_target!(|data: &[u8]| {
    let input = String::from_utf8_lossy(data);
    let clean = sanitize_file_name(&input, "application/pdf");
    assert!(!clean.is_empty());
    assert!(!clean.contains(".."));
    assert!(!clean.contains('/'));
    assert!(!clean.contains('\\'));
    assert!(!clean.contains('\0'));
});
