#![forbid(unsafe_code)]

//! Big-endian `08068AEE` wire codec (version 0, bounded rows, strict length).

use super::{MAX_TRADE_ROWS, TRADE_TABLE_VERSION, TradeRoutesError, TradeTable};

/// Encode a trade table in the big-endian `08068AEE` wire format.
///
/// `version = 0`; `n` first rows of four `u32`; `m` second rows of five `u32`. An empty table
/// encodes as 12 zero bytes.
pub fn encode_trade_routes(table: &TradeTable) -> Vec<u8> {
    let n = table.first.len() as u32;
    let m = table.second.len() as u32;
    let mut bytes = Vec::with_capacity(12 + table.first.len() * 16 + table.second.len() * 20);
    bytes.extend_from_slice(&TRADE_TABLE_VERSION.to_be_bytes());
    bytes.extend_from_slice(&n.to_be_bytes());
    for row in &table.first {
        for word in row {
            bytes.extend_from_slice(&word.to_be_bytes());
        }
    }
    bytes.extend_from_slice(&m.to_be_bytes());
    for row in &table.second {
        for word in row {
            bytes.extend_from_slice(&word.to_be_bytes());
        }
    }
    bytes
}

/// Decode a `08068AEE` payload (strict: version 0, exact length, row count <= 4096).
///
/// # Errors
///
/// Returns [`TradeRoutesError::Format`] for a payload shorter than 12 bytes, a non-zero version,
/// an oversized row count, a truncated body or trailing bytes.
pub fn decode_trade_routes(bytes: &[u8]) -> Result<TradeTable, TradeRoutesError> {
    let mut cursor = 0_usize;
    let read_u32 = |cursor: &mut usize| -> Result<u32, TradeRoutesError> {
        let end = cursor
            .checked_add(4)
            .ok_or_else(|| TradeRoutesError::Format("offset overflow".to_string()))?;
        let slice = bytes
            .get(*cursor..end)
            .ok_or_else(|| TradeRoutesError::Format(format!("truncated at byte {}", *cursor)))?;
        *cursor = end;
        Ok(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
    };
    let version = read_u32(&mut cursor)?;
    if version != TRADE_TABLE_VERSION {
        return Err(TradeRoutesError::Format(format!(
            "unsupported route table version {version}; expected {TRADE_TABLE_VERSION}"
        )));
    }
    let n = read_u32(&mut cursor)? as usize;
    if n > MAX_TRADE_ROWS {
        return Err(TradeRoutesError::Format(format!(
            "first-segment row count {n} exceeds the {MAX_TRADE_ROWS}-row bound"
        )));
    }
    let first_bytes = n
        .checked_mul(16)
        .ok_or_else(|| TradeRoutesError::Format("row count overflow".to_string()))?;
    if bytes.len() < cursor.saturating_add(first_bytes).saturating_add(4) {
        return Err(TradeRoutesError::Format(format!(
            "truncated first-segment rows: need {} bytes for {n} rows",
            first_bytes
        )));
    }
    let mut first = Vec::with_capacity(n);
    for _ in 0..n {
        first.push([
            read_u32(&mut cursor)?,
            read_u32(&mut cursor)?,
            read_u32(&mut cursor)?,
            read_u32(&mut cursor)?,
        ]);
    }
    let m = read_u32(&mut cursor)? as usize;
    if m > MAX_TRADE_ROWS {
        return Err(TradeRoutesError::Format(format!(
            "second-segment row count {m} exceeds the {MAX_TRADE_ROWS}-row bound"
        )));
    }
    let second_bytes = m
        .checked_mul(20)
        .ok_or_else(|| TradeRoutesError::Format("row count overflow".to_string()))?;
    let expected = cursor
        .checked_add(second_bytes)
        .ok_or_else(|| TradeRoutesError::Format("length overflow".to_string()))?;
    if bytes.len() != expected {
        return Err(TradeRoutesError::Format(format!(
            "payload length {} does not match the declared header (expected {expected} bytes)",
            bytes.len()
        )));
    }
    let mut second = Vec::with_capacity(m);
    for _ in 0..m {
        second.push([
            read_u32(&mut cursor)?,
            read_u32(&mut cursor)?,
            read_u32(&mut cursor)?,
            read_u32(&mut cursor)?,
            read_u32(&mut cursor)?,
        ]);
    }
    Ok(TradeTable { first, second })
}
