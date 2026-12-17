#![no_main]

use libfuzzer_sys::fuzz_target;
use whatsapp_core::csv_export::{ChatMessage, format_csv, sanitize_csv_cell};

fuzz_target!(|data: &[u8]| {
    let input = String::from_utf8_lossy(data);
    let safe = sanitize_csv_cell(&input);
    assert!(!safe.starts_with(['=', '+', '-', '@', '\t', '\r']));

    let csv = format_csv(&[ChatMessage {
        timestamp: input.to_string(),
        sender: input.to_string(),
        content: input.to_string(),
    }]);
    assert!(csv.starts_with("Timestamp,Sender,Message\n"));
});
