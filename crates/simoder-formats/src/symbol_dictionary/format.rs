//! Reverse-lookup diagnostic formatters that append canonical symbol names to raw IDs.

use simoder_core::Tgi;

use super::{find_property_by_id, find_resource_by_tgi, find_type_by_id};

/// Format one PROP resource TGI with its canonical symbol when the dictionary knows it.
///
/// Known TGIs produce `"<symbol> (<TYPE:GROUP:INSTANCE>)"`; unknown TGIs stay raw hexadecimal
/// (`"TYPE:GROUP:INSTANCE"`).
pub fn format_tgi_with_symbol(tgi: Tgi) -> String {
    match find_resource_by_tgi(tgi) {
        Some(entry) => format!("{} ({tgi})", entry.symbol),
        None => tgi.to_string(),
    }
}

/// Format one property hash with its canonical symbol when the dictionary knows it.
///
/// Known IDs produce `"<symbol> (0xXXXXXXXX)"`; unknown IDs stay raw hexadecimal (`"0xXXXXXXXX"`).
pub fn format_property_with_symbol(property_id: u32) -> String {
    match find_property_by_id(property_id) {
        Some(entry) => format!("{} (0x{property_id:08X})", entry.symbol),
        None => format!("0x{property_id:08X}"),
    }
}

/// Format one DBPF file type ID with its canonical symbol when the dictionary knows it.
///
/// Known types produce `"<symbol> (0xXXXXXXXX)"`; unknown types stay raw hexadecimal (`"0xXXXXXXXX"`).
pub fn format_type_with_symbol(type_id: u32) -> String {
    match find_type_by_id(type_id) {
        Some(entry) => format!("{} (0x{type_id:08X})", entry.symbol),
        None => format!("0x{type_id:08X}"),
    }
}
