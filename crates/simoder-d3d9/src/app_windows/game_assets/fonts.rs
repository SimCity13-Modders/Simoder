#![forbid(unsafe_code)]

//! OpenType / TrueType (`0x276CA4B9`) metadata reader and `@font-face` generator
//! for serving installed SimCity fonts (`EAAGSimCityStdBk`, `EAMaxisSimoleanSC`,
//! `Lucida Typewriter Std`, `Arial Unicode EA`, etc.) directly from `SimCityData/*.package`.

/// Parsed OpenType / TrueType font face descriptor extracted from a `0x276CA4B9` DBPF entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameFontDescriptor {
    /// DBPF instance identifier (`0x58AC109E`, `0x851F8484`, etc.).
    pub instance: u32,
    /// Canonical CSS `font-family` name (OpenType `nameID` 16 or 1).
    pub family: String,
    /// Optional typographic / PostScript alias (`nameID` 6) when distinct from `family`.
    pub postscript_name: Option<String>,
    /// Numeric CSS `font-weight` (`100..=900`, e.g. `400` for Regular, `700` for Bold).
    pub weight: u16,
    /// Whether the font face is italic/oblique.
    pub italic: bool,
    /// HTTP MIME type (`"font/ttf"` or `"font/otf"`).
    pub mime: &'static str,
    /// File extension (`"ttf"` or `"otf"`).
    pub ext: &'static str,
}

fn read_u16_be(bytes: &[u8], offset: usize) -> Option<u16> {
    let slice = bytes.get(offset..offset + 2)?;
    Some(u16::from_be_bytes([slice[0], slice[1]]))
}

fn read_u32_be(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn decode_name_string(platform_id: u16, raw: &[u8]) -> Option<String> {
    let decoded = match platform_id {
        0 | 3 => {
            if !raw.len().is_multiple_of(2) {
                return None;
            }
            let units: Vec<u16> = raw
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
                .collect();
            String::from_utf16(&units).ok()?
        }
        1 => raw.iter().map(|&b| char::from(b)).collect(),
        _ => return None,
    };
    let trimmed = decoded.trim_matches('\0').trim();
    if trimmed.is_empty()
        || trimmed.len() > 128
        || trimmed
            .chars()
            .any(|c| c.is_control() || matches!(c, '"' | '\'' | '\\' | ';' | '{' | '}'))
    {
        return None;
    }
    Some(trimmed.to_string())
}

/// Inspect an OpenType / TrueType payload (`\x00\x01\x00\x00` or `OTTO`) and extract its
/// CSS family name, weight (`400`/`700`), style, and container format without extracting files to disk.
pub fn parse_opentype_descriptor(instance: u32, bytes: &[u8]) -> Option<GameFontDescriptor> {
    if bytes.len() < 12 {
        return None;
    }
    let sfnt = &bytes[..4];
    let (mime, ext) = match sfnt {
        [0x00, 0x01, 0x00, 0x00] | b"true" => ("font/ttf", "ttf"),
        b"OTTO" => ("font/otf", "otf"),
        _ => return None,
    };

    let num_tables = usize::from(read_u16_be(bytes, 4)?);
    let mut name_table: Option<(usize, usize)> = None;
    let mut os2_table: Option<(usize, usize)> = None;

    for idx in 0..num_tables.min(64) {
        let rec = 12 + idx * 16;
        let tag = bytes.get(rec..rec + 4)?;
        let offset = usize::try_from(read_u32_be(bytes, rec + 8)?).ok()?;
        let length = usize::try_from(read_u32_be(bytes, rec + 12)?).ok()?;
        if offset.checked_add(length)? > bytes.len() {
            continue;
        }
        if tag == b"name" {
            name_table = Some((offset, length));
        } else if tag == b"OS/2" {
            os2_table = Some((offset, length));
        }
    }

    let (name_off, name_len) = name_table?;
    let name_buf = bytes.get(name_off..name_off + name_len)?;
    let count = usize::from(read_u16_be(name_buf, 2)?);
    let str_storage = usize::from(read_u16_be(name_buf, 4)?);

    let mut family_1: Option<String> = None;
    let mut subfamily_2: Option<String> = None;
    let mut postscript_6: Option<String> = None;
    let mut typographic_16: Option<String> = None;
    let mut typographic_sub_17: Option<String> = None;

    for idx in 0..count.min(256) {
        let rec = 6 + idx * 12;
        let Some(platform_id) = read_u16_be(name_buf, rec) else {
            break;
        };
        let language_id = read_u16_be(name_buf, rec + 4).unwrap_or(0);
        let name_id = read_u16_be(name_buf, rec + 6).unwrap_or(0);
        let length = usize::from(read_u16_be(name_buf, rec + 8).unwrap_or(0));
        let str_off = usize::from(read_u16_be(name_buf, rec + 10).unwrap_or(0));
        let Some(start) = str_storage.checked_add(str_off) else {
            continue;
        };
        let Some(end) = start.checked_add(length) else {
            continue;
        };
        let Some(raw_str) = name_buf.get(start..end) else {
            continue;
        };
        let Some(text) = decode_name_string(platform_id, raw_str) else {
            continue;
        };

        // Prefer Windows English (platform 3, lang 0x0409) when available; otherwise keep first valid entry.
        let prefer = platform_id == 3 && (language_id == 0x0409 || language_id == 0);
        let assign = |slot: &mut Option<String>| {
            if slot.is_none() || prefer {
                *slot = Some(text.clone());
            }
        };
        match name_id {
            1 => assign(&mut family_1),
            2 => assign(&mut subfamily_2),
            6 => assign(&mut postscript_6),
            16 => assign(&mut typographic_16),
            17 => assign(&mut typographic_sub_17),
            _ => {}
        }
    }

    let family = typographic_16.or(family_1)?;
    let sub_lower = typographic_sub_17
        .or(subfamily_2)
        .unwrap_or_default()
        .to_ascii_lowercase();

    let mut weight = if sub_lower.contains("bold") || sub_lower.contains("black") || sub_lower.contains("heavy") {
        700u16
    } else if sub_lower.contains("medium") || sub_lower.contains("semibold") || sub_lower.contains("demi") {
        600u16
    } else if sub_lower.contains("light") || sub_lower.contains("thin") {
        300u16
    } else {
        400u16
    };

    if let Some((os2_off, os2_len)) = os2_table
        && os2_len >= 6
        && let Some(raw_w) = read_u16_be(bytes, os2_off + 4)
        && (100..=900).contains(&raw_w)
    {
        // Keep bold subfamily authoritative if OS/2 reports 400 on a bold-named face.
        if !(weight == 700 && raw_w == 400) {
            weight = raw_w;
        }
    }

    let italic = sub_lower.contains("italic") || sub_lower.contains("oblique");
    let postscript_name = postscript_6.filter(|ps| !ps.eq_ignore_ascii_case(&family));

    Some(GameFontDescriptor {
        instance,
        family,
        postscript_name,
        weight,
        italic,
        mime,
        ext,
    })
}

/// Format `@font-face` CSS rules for a discovered [`GameFontDescriptor`].
pub fn format_font_face_css(desc: &GameFontDescriptor) -> String {
    let style = if desc.italic { "italic" } else { "normal" };
    let fmt = if desc.ext == "otf" { "opentype" } else { "truetype" };
    let url = format!("/game/font/{:08X}.{}", desc.instance, desc.ext);
    let mut out = format!(
        "@font-face {{ font-family: \"{}\"; src: url(\"{url}\") format(\"{fmt}\"); font-weight: {}; font-style: {style}; }}",
        desc.family, desc.weight
    );
    if let Some(ps) = &desc.postscript_name {
        out.push('\n');
        out.push_str(&format!(
            "@font-face {{ font-family: \"{ps}\"; src: url(\"{url}\") format(\"{fmt}\"); font-weight: {}; font-style: {style}; }}",
            desc.weight
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_minimal_ttf(family: &str, subfamily: &str, postscript: &str, os2_weight: u16) -> Vec<u8> {
        fn utf16be(s: &str) -> Vec<u8> {
            s.encode_utf16().flat_map(u16::to_be_bytes).collect()
        }
        let f_bytes = utf16be(family);
        let s_bytes = utf16be(subfamily);
        let p_bytes = utf16be(postscript);

        let mut storage = Vec::new();
        let f_off = 0u16;
        storage.extend_from_slice(&f_bytes);
        let s_off = u16::try_from(storage.len()).unwrap();
        storage.extend_from_slice(&s_bytes);
        let p_off = u16::try_from(storage.len()).unwrap();
        storage.extend_from_slice(&p_bytes);

        let records = [
            (1u16, u16::try_from(f_bytes.len()).unwrap(), f_off),
            (2u16, u16::try_from(s_bytes.len()).unwrap(), s_off),
            (6u16, u16::try_from(p_bytes.len()).unwrap(), p_off),
        ];
        let str_offset = u16::try_from(6 + records.len() * 12).unwrap();
        let mut name_tbl = Vec::new();
        name_tbl.extend_from_slice(&0u16.to_be_bytes());
        name_tbl.extend_from_slice(&u16::try_from(records.len()).unwrap().to_be_bytes());
        name_tbl.extend_from_slice(&str_offset.to_be_bytes());
        for (nid, len, roff) in records {
            name_tbl.extend_from_slice(&3u16.to_be_bytes()); // Windows
            name_tbl.extend_from_slice(&1u16.to_be_bytes()); // Unicode BMP
            name_tbl.extend_from_slice(&0x0409u16.to_be_bytes());
            name_tbl.extend_from_slice(&nid.to_be_bytes());
            name_tbl.extend_from_slice(&len.to_be_bytes());
            name_tbl.extend_from_slice(&roff.to_be_bytes());
        }
        name_tbl.extend_from_slice(&storage);

        let mut os2_tbl = vec![0u8; 8];
        os2_tbl[4..6].copy_from_slice(&os2_weight.to_be_bytes());

        let header_len = 12 + 2 * 16;
        let name_offset = u32::try_from(header_len).unwrap();
        let os2_offset = u32::try_from(header_len + name_tbl.len()).unwrap();

        let mut ttf = Vec::new();
        ttf.extend_from_slice(&[0x00, 0x01, 0x00, 0x00]);
        ttf.extend_from_slice(&2u16.to_be_bytes());
        ttf.extend_from_slice(&[0u8; 6]);

        // name record
        ttf.extend_from_slice(b"name");
        ttf.extend_from_slice(&0u32.to_be_bytes());
        ttf.extend_from_slice(&name_offset.to_be_bytes());
        ttf.extend_from_slice(&u32::try_from(name_tbl.len()).unwrap().to_be_bytes());

        // OS/2 record
        ttf.extend_from_slice(b"OS/2");
        ttf.extend_from_slice(&0u32.to_be_bytes());
        ttf.extend_from_slice(&os2_offset.to_be_bytes());
        ttf.extend_from_slice(&u32::try_from(os2_tbl.len()).unwrap().to_be_bytes());

        ttf.extend_from_slice(&name_tbl);
        ttf.extend_from_slice(&os2_tbl);
        ttf
    }

    #[test]
    fn parses_regular_and_bold_simcity_fonts_and_formats_font_face() {
        let reg = build_minimal_ttf("EAAGSimCityStdBk", "Regular", "EAAGSimCityStd-Bk", 400);
        let bold = build_minimal_ttf("EAAGSimCityStdBk", "Bold", "EAAGSimCityStd-BkBold", 700);

        let reg_desc = parse_opentype_descriptor(0x58AC_109E, &reg).unwrap();
        assert_eq!(reg_desc.family, "EAAGSimCityStdBk");
        assert_eq!(reg_desc.weight, 400);
        assert!(!reg_desc.italic);

        let bold_desc = parse_opentype_descriptor(0x851F_8484, &bold).unwrap();
        assert_eq!(bold_desc.family, "EAAGSimCityStdBk");
        assert_eq!(bold_desc.weight, 700);

        let css = format_font_face_css(&bold_desc);
        assert!(css.contains("font-family: \"EAAGSimCityStdBk\""));
        assert!(css.contains("/game/font/851F8484.ttf"));
        assert!(css.contains("font-weight: 700"));
        assert!(css.contains("EAAGSimCityStd-BkBold"));
    }
}
