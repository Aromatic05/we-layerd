/// Converts a standard Windows `.ico` file into a Win32 binary `.res` file containing
/// `RT_ICON` (type 3) entries and an `RT_GROUP_ICON` (type 14, id 1) directory.
///
/// MSVC `link.exe` accepts `.res` files directly as linker inputs and invokes `cvtres`
/// automatically for both x64 and ARM64 targets, without requiring `rc.exe` on `PATH`.
pub(crate) fn compile_ico_to_res(ico: &[u8]) -> Result<Vec<u8>, String> {
    if ico.len() < 6 {
        return Err("ICO file is shorter than 6-byte ICONDIR header".to_string());
    }
    let reserved = u16::from_le_bytes([ico[0], ico[1]]);
    let ico_type = u16::from_le_bytes([ico[2], ico[3]]);
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    if reserved != 0 || ico_type != 1 || count == 0 {
        return Err(format!(
            "invalid ICO header (reserved={reserved}, type={ico_type}, count={count})"
        ));
    }
    let dir_end = 6 + count * 16;
    if ico.len() < dir_end {
        return Err("ICO file truncated inside ICONDIRENTRY table".to_string());
    }

    let mut res = Vec::with_capacity(ico.len() + count * 64 + 128);
    // 32-byte empty resource header identifying a 32-bit Win32 .res file.
    res.extend_from_slice(&[
        0x00, 0x00, 0x00, 0x00, // DataSize = 0
        0x20, 0x00, 0x00, 0x00, // HeaderSize = 32
        0xFF, 0xFF, 0x00, 0x00, // Type = 0
        0xFF, 0xFF, 0x00, 0x00, // Name = 0
        0x00, 0x00, 0x00, 0x00, // DataVersion = 0
        0x00, 0x00, // MemoryFlags = 0
        0x00, 0x00, // LanguageId = 0
        0x00, 0x00, 0x00, 0x00, // Version = 0
        0x00, 0x00, 0x00, 0x00, // Characteristics = 0
    ]);

    // GRPICONDIR header (6 bytes) + count * GRPICONDIRENTRY (14 bytes each).
    let mut group_icon = Vec::with_capacity(6 + count * 14);
    group_icon.extend_from_slice(&ico[0..6]);

    for idx in 0..count {
        let entry_off = 6 + idx * 16;
        let entry = &ico[entry_off..entry_off + 16];
        let bytes_in_res =
            u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]) as usize;
        let image_offset =
            u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]) as usize;
        let image_end = image_offset
            .checked_add(bytes_in_res)
            .ok_or_else(|| format!("ICO entry {idx} offset overflow"))?;
        if image_end > ico.len() || bytes_in_res == 0 {
            return Err(format!(
                "ICO entry {idx} out of bounds (offset={image_offset}, len={bytes_in_res}, total={})",
                ico.len()
            ));
        }

        let icon_id = u16::try_from(idx + 1).map_err(|_| "too many ICO entries".to_string())?;
        // RT_ICON = 3
        push_res_entry(&mut res, 3, icon_id, &ico[image_offset..image_end]);

        group_icon.extend_from_slice(&entry[0..12]);
        group_icon.extend_from_slice(&icon_id.to_le_bytes());
    }

    // RT_GROUP_ICON = 14, Name = 1 (first icon group in PE, used by Windows Explorer & Taskbar).
    push_res_entry(&mut res, 14, 1, &group_icon);

    Ok(res)
}

fn push_res_entry(out: &mut Vec<u8>, res_type: u16, res_id: u16, data: &[u8]) {
    let data_size = u32::try_from(data.len()).expect("resource payload fits in u32");
    out.extend_from_slice(&data_size.to_le_bytes()); // DataSize
    out.extend_from_slice(&32u32.to_le_bytes()); // HeaderSize
    out.extend_from_slice(&0xFFFFu16.to_le_bytes()); // Type ordinal marker
    out.extend_from_slice(&res_type.to_le_bytes()); // Type ID
    out.extend_from_slice(&0xFFFFu16.to_le_bytes()); // Name ordinal marker
    out.extend_from_slice(&res_id.to_le_bytes()); // Name ID
    out.extend_from_slice(&0u32.to_le_bytes()); // DataVersion
    out.extend_from_slice(&0x1030u16.to_le_bytes()); // MemoryFlags (MOVEABLE | PURE | DISCARDABLE)
    out.extend_from_slice(&0x0409u16.to_le_bytes()); // LanguageId (en-US)
    out.extend_from_slice(&0u32.to_le_bytes()); // Version
    out.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
    out.extend_from_slice(data);
    while out.len() % 4 != 0 {
        out.push(0);
    }
}
