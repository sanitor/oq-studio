use std::{
    fs::OpenOptions,
    io::{Read, Seek, SeekFrom, Write},
    ops::Range,
    path::Path,
};

struct Atom {
    kind: [u8; 4],
    start: usize,
    payload: usize,
    end: usize,
}

fn atom_header(header: &[u8], start: usize, parent_end: usize) -> Result<Atom, String> {
    let first = header.get(..8).ok_or("Truncated MP4 atom header")?;
    let length = u32::from_be_bytes(first[..4].try_into().unwrap());
    let (size, header_size) = match length {
        0 => (parent_end - start, 8),
        1 => (
            usize::try_from(u64::from_be_bytes(header.get(8..16)
                .ok_or("Truncated extended MP4 atom size")?.try_into().unwrap()))
                .map_err(|_| "Extended MP4 atom exceeds the address space")?,
            16,
        ),
        _ => (length as usize, 8),
    };
    let end = start.checked_add(size).filter(|end| *end <= parent_end && size >= header_size)
        .ok_or("Invalid MP4 atom length")?;
    Ok(Atom { kind: first[4..8].try_into().unwrap(), start, payload: start + header_size, end })
}

fn children(data: &[u8], parent: Range<usize>) -> Result<Vec<Atom>, String> {
    let mut offset = parent.start;
    let mut result = Vec::new();
    while offset < parent.end {
        let bytes = data.get(offset..parent.end).ok_or("MP4 child range is outside its parent")?;
        let atom = atom_header(bytes, offset, parent.end)?;
        offset = atom.end;
        result.push(atom);
    }
    Ok(result)
}

fn find_sample(data: &[u8], parent: &Atom, chain: &[[u8; 4]], path: &mut Vec<Atom>) -> Result<bool, String> {
    let payload = parent.payload + if &parent.kind == b"stsd" { 8 } else { 0 };
    for atom in children(data, payload..parent.end)? {
        if chain.is_empty() {
            if &atom.kind == b"hvc1" || &atom.kind == b"hev1" {
                path.push(atom);
                return Ok(true);
            }
        } else if atom.kind == chain[0] && find_sample(data, &atom, &chain[1..], path)? {
            path.push(atom);
            return Ok(true);
        }
    }
    Ok(false)
}

fn mastering_atom() -> Vec<u8> {
    let mut box_data = Vec::with_capacity(32);
    box_data.extend_from_slice(&32u32.to_be_bytes());
    box_data.extend_from_slice(b"mdcv");
    for coordinate in [8500u16, 39850, 6550, 2300, 35400, 14600, 15635, 16450] {
        box_data.extend_from_slice(&coordinate.to_be_bytes());
    }
    box_data.extend_from_slice(&10_000_000u32.to_be_bytes());
    box_data.extend_from_slice(&50u32.to_be_bytes());
    box_data
}

fn io(error: std::io::Error) -> String {
    format!("Cannot update MP4 metadata: {error}")
}

fn read_movie(file: &mut std::fs::File) -> Result<(Atom, Vec<u8>), String> {
    let len = usize::try_from(file.metadata().map_err(io)?.len()).map_err(|_| "MP4 is too large")?;
    let mut offset = 0;
    let mut movie = None;
    while offset < len {
        file.seek(SeekFrom::Start(offset as u64)).map_err(io)?;
        let mut header = [0u8; 16];
        file.read_exact(&mut header[..8]).map_err(io)?;
        if header[..4] == 1u32.to_be_bytes() {
            file.read_exact(&mut header[8..]).map_err(io)?;
        }
        let atom = atom_header(&header, offset, len)?;
        if &atom.kind == b"moov" {
            movie = Some(atom);
            break;
        }
        offset = atom.end;
    }
    let movie = movie.ok_or("Encoded MP4 has no movie atom")?;
    let size = movie.end - movie.start;
    if size > 128 * 1024 * 1024 {
        return Err("MP4 movie metadata exceeds the supported size".into());
    }
    let mut data = vec![0u8; size];
    file.seek(SeekFrom::Start(movie.start as u64)).map_err(io)?;
    file.read_exact(&mut data).map_err(io)?;
    Ok((movie, data))
}

#[cfg(target_os = "ios")]
pub(super) fn preserve_aac_priming(path: &Path, priming: i32) -> Result<(), String> {
    if priming == 0 {
        return Ok(());
    }
    let mut file = OpenOptions::new().read(true).write(true).open(path).map_err(io)?;
    let (movie, data) = read_movie(&mut file)?;
    let root = atom_header(&data, 0, data.len())?;
    let child = |parent: &Atom, kind: &[u8; 4]| {
        Ok::<_, String>(children(&data, parent.payload..parent.end)?
            .into_iter().find(|atom| &atom.kind == kind))
    };
    for track in children(&data, root.payload..root.end)?.into_iter().filter(|atom| &atom.kind == b"trak") {
        let Some(media) = child(&track, b"mdia")? else { continue; };
        let Some(handler) = child(&media, b"hdlr")? else { continue; };
        if data.get(handler.payload + 8..handler.payload + 12) != Some(b"soun") {
            continue;
        }
        let media_header = child(&media, b"mdhd")?.ok_or("MP4 audio has no media header")?;
        let scale_offset = media_header.payload + match data.get(media_header.payload) {
            Some(0) => 12,
            Some(1) => 20,
            _ => return Err("Unrecognized MP4 audio media header version".into()),
        };
        let scale = u32::from_be_bytes(data.get(scale_offset..scale_offset + 4)
            .ok_or("Truncated MP4 audio timescale")?.try_into().unwrap());
        if u64::from(scale) != crate::document::SAMPLE_RATE {
            return Err("MP4 audio timescale differs from the AAC encoder rate".into());
        }
        let edits = child(&track, b"edts")?.ok_or("MP4 audio has no edit atom")?;
        let list = child(&edits, b"elst")?.ok_or("MP4 audio has no edit list")?;
        let (start, bytes) = match data.get(list.payload).copied() {
            Some(0) => (list.payload + 12, 4),
            Some(1) => (list.payload + 16, 8),
            _ => return Err("Unrecognized MP4 audio edit list version".into()),
        };
        if data.get(list.payload + 4..list.payload + 8) != Some(&1u32.to_be_bytes()) || start + bytes > list.end {
            return Err("MP4 audio edit list must contain one complete edit".into());
        }
        // AVAssetExportSession can copy the AAC packets but drop the encoder
        // delay from the M4A edit. Restore the media start in the existing edit.
        if data[start..start + bytes].iter().all(|byte| *byte == 0) {
            let encoded = i64::from(priming).to_be_bytes();
            file.seek(SeekFrom::Start((movie.start + start) as u64)).map_err(io)?;
            file.write_all(&encoded[encoded.len() - bytes..]).map_err(io)?;
        }
        return Ok(());
    }
    Err("Encoded MP4 has no audio track".into())
}

pub(super) fn attach_hdr10_mastering(path: &Path) -> Result<(), String> {
    let mut file = OpenOptions::new().read(true).write(true).open(path).map_err(io)?;
    let (movie, mut data) = read_movie(&mut file)?;
    let size = data.len();
    let root = atom_header(&data, 0, size)?;
    let mut sample_path = Vec::new();
    if !find_sample(&data, &root, &[*b"trak", *b"mdia", *b"minf", *b"stbl", *b"stsd"], &mut sample_path)? {
        return Err("Encoded HDR10 MP4 has no HEVC sample entry".into());
    }
    let sample = &sample_path[0];
    if children(&data, sample.payload + 78..sample.end)?.iter().any(|atom| &atom.kind == b"mdcv") {
        return Ok(());
    }
    let insertion = sample.end;
    let metadata = mastering_atom();
    sample_path.push(root);
    for atom in sample_path {
        let length = (atom.end - atom.start + metadata.len()) as u64;
        if atom.payload - atom.start == 16 {
            data[atom.start + 8..atom.start + 16].copy_from_slice(&length.to_be_bytes());
        } else {
            let length = u32::try_from(length).map_err(|_| "MP4 metadata atom exceeds 32-bit size")?;
            data[atom.start..atom.start + 4].copy_from_slice(&length.to_be_bytes());
        }
    }
    data.splice(insertion..insertion, metadata);
    // Move only the movie index. The original space becomes a free atom,
    // leaving every existing compressed sample and chunk offset unchanged.
    file.seek(SeekFrom::End(0)).map_err(io)?;
    file.write_all(&data).map_err(io)?;
    file.seek(SeekFrom::Start(movie.start as u64 + 4)).map_err(io)?;
    file.write_all(b"free").map_err(io)?;
    Ok(())
}
