use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

/// ISO BMFF track identity and media time, independent of decoder stream order.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct VideoTrack {
    pub id: u32,
    pub width: u32,
    pub height: u32,
    pub timescale: u32,
    pub duration: u64,
}

struct Atom {
    kind: [u8; 4],
    data: u64,
    end: u64,
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn read_atom(reader: &mut (impl Read + Seek), limit: u64) -> io::Result<Option<Atom>> {
    let start = reader.stream_position()?;
    if start == limit {
        return Ok(None);
    }
    if limit.saturating_sub(start) < 8 {
        return Err(invalid("Truncated MP4 box header"));
    }
    let mut header = [0; 8];
    reader.read_exact(&mut header)?;
    let size = match u32::from_be_bytes(header[..4].try_into().unwrap()) {
        0 => limit - start,
        1 => {
            if limit - start < 16 {
                return Err(invalid("Truncated extended MP4 box header"));
            }
            let mut extended = [0; 8];
            reader.read_exact(&mut extended)?;
            u64::from_be_bytes(extended)
        }
        size => u64::from(size),
    };
    let data = reader.stream_position()?;
    let end = start
        .checked_add(size)
        .filter(|end| *end >= data && *end <= limit)
        .ok_or_else(|| invalid("Invalid MP4 box extent"))?;
    Ok(Some(Atom {
        kind: header[4..].try_into().unwrap(),
        data,
        end,
    }))
}

fn children(reader: &mut (impl Read + Seek), parent: &Atom) -> io::Result<Vec<Atom>> {
    reader.seek(SeekFrom::Start(parent.data))?;
    let mut entries = Vec::new();
    while let Some(atom) = read_atom(reader, parent.end)? {
        reader.seek(SeekFrom::Start(atom.end))?;
        entries.push(atom);
    }
    Ok(entries)
}

impl Atom {
    fn read<const N: usize>(
        &self,
        reader: &mut (impl Read + Seek),
        offset: u64,
    ) -> io::Result<[u8; N]> {
        if offset.saturating_add(N as u64) > self.end - self.data {
            return Err(invalid("Truncated MP4 track metadata"));
        }
        reader.seek(SeekFrom::Start(self.data + offset))?;
        let mut bytes = [0; N];
        reader.read_exact(&mut bytes)?;
        Ok(bytes)
    }
}

fn video_track(reader: &mut (impl Read + Seek), track: &Atom) -> io::Result<Option<VideoTrack>> {
    let boxes = children(reader, track)?;
    let Some(media) = boxes.iter().find(|atom| &atom.kind == b"mdia") else {
        return Ok(None);
    };
    let media_boxes = children(reader, media)?;
    let Some(handler) = media_boxes.iter().find(|atom| &atom.kind == b"hdlr") else {
        return Ok(None);
    };
    if &handler.read::<4>(reader, 8)? != b"vide" {
        return Ok(None);
    }
    let header = boxes
        .iter()
        .find(|atom| &atom.kind == b"tkhd")
        .ok_or_else(|| invalid("Missing MP4 track header"))?;
    let clock = media_boxes
        .iter()
        .find(|atom| &atom.kind == b"mdhd")
        .ok_or_else(|| invalid("Missing MP4 video media header"))?;
    let (id_offset, dimensions_offset) = match header.read::<1>(reader, 0)?[0] {
        0 => (12, 76),
        1 => (20, 88),
        _ => return Err(invalid("Unsupported MP4 track header version")),
    };
    let (timescale_offset, duration) = match clock.read::<1>(reader, 0)?[0] {
        0 => (12, u64::from(u32::from_be_bytes(clock.read(reader, 16)?))),
        1 => (20, u64::from_be_bytes(clock.read(reader, 24)?)),
        _ => return Err(invalid("Unsupported MP4 media header version")),
    };
    let result = VideoTrack {
        id: u32::from_be_bytes(header.read(reader, id_offset)?),
        width: u32::from_be_bytes(header.read(reader, dimensions_offset)?) >> 16,
        height: u32::from_be_bytes(header.read(reader, dimensions_offset + 4)?) >> 16,
        timescale: u32::from_be_bytes(clock.read(reader, timescale_offset)?),
        duration,
    };
    if result.timescale == 0 {
        return Err(invalid("Invalid MP4 video timescale"));
    }
    Ok(Some(result))
}

/// Read just the movie and track headers. Large video payloads are skipped.
pub(crate) fn video_tracks(path: &Path) -> io::Result<Vec<VideoTrack>> {
    let (mut file, boxes) = movie_boxes(path)?;
    boxes.iter().filter(|atom| &atom.kind == b"trak")
        .filter_map(|track| video_track(&mut file, track).transpose())
        .collect()
}

fn movie_boxes(path: &Path) -> io::Result<(File, Vec<Atom>)> {
    let mut file = File::open(path)?;
    let end = file.metadata()?.len();
    while let Some(atom) = read_atom(&mut file, end)? {
        if &atom.kind == b"moov" {
            let boxes = children(&mut file, &atom)?;
            return Ok((file, boxes));
        }
        file.seek(SeekFrom::Start(atom.end))?;
    }
    Err(invalid("Missing MP4 movie metadata"))
}

#[cfg(any(target_os = "ios", target_os = "android"))]
pub(crate) fn camera_track_format(path: &Path, id: u32) -> io::Result<(VideoTrack, &'static str, u32)> {
    let (mut file, movie) = movie_boxes(path)?;
    for track in movie.iter().filter(|atom| &atom.kind == b"trak") {
        let Some(video) = video_track(&mut file, track)? else { continue };
        if video.id != id { continue; }
        let child = |file: &mut File, atom, kind: &[u8; 4]| -> io::Result<Atom> {
            children(file, atom)?.into_iter().find(|child| &child.kind == kind)
                .ok_or_else(|| invalid("Missing camera sample table"))
        };
        let media = child(&mut file, track, b"mdia")?;
        let information = child(&mut file, &media, b"minf")?;
        let table = child(&mut file, &information, b"stbl")?;
        let entries = children(&mut file, &table)?;
        let description = entries.iter().find(|atom| &atom.kind == b"stsd")
            .ok_or_else(|| invalid("Missing camera sample description"))?;
        let codec = match &description.read::<4>(&mut file, 12)? {
            b"hvc1" | b"hev1" => "hevc",
            b"avc1" | b"avc3" => "h264",
            _ => return Err(invalid("Unsupported panorama codec")),
        };
        let samples = entries.iter().find(|atom| &atom.kind == b"stsz" || &atom.kind == b"stz2")
            .ok_or_else(|| invalid("Missing camera sample count"))?;
        return Ok((video, codec, u32::from_be_bytes(samples.read(&mut file, 8)?)));
    }
    Err(invalid("Missing camera video track"))
}

pub(crate) fn check_import(path: &Path) -> Result<(), String> {
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default();
    if extension.eq_ignore_ascii_case("lrv") {
        return Err("An LRV is a camera proxy. Select its matching panoramic original.".into());
    }
    if extension.eq_ignore_ascii_case("insv") || extension.eq_ignore_ascii_case("osv") {
        let tracks = video_tracks(path)
            .map_err(|error| format!("Cannot read camera video tracks: {error}"))?;
        if tracks.len() > 1 {
            return Err("This panoramic original has multiple lens tracks in an unsupported camera format or recording mode.".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn atom(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let size = (payload.len() as u32 + 8).to_be_bytes();
        [&size[..], kind, payload].concat()
    }

    fn track(id: u32, handler: &[u8; 4], duration: u32) -> Vec<u8> {
        let mut header = [0; 84];
        header[12..16].copy_from_slice(&id.to_be_bytes());
        header[76..80].copy_from_slice(&(3840u32 << 16).to_be_bytes());
        header[80..84].copy_from_slice(&(3840u32 << 16).to_be_bytes());
        let mut clock = [0; 24];
        clock[12..16].copy_from_slice(&30_000u32.to_be_bytes());
        clock[16..20].copy_from_slice(&duration.to_be_bytes());
        let media = [
            atom(b"hdlr", &[&[0; 8][..], handler].concat()),
            atom(b"mdhd", &clock),
        ]
        .concat();
        atom(
            b"trak",
            &[atom(b"tkhd", &header), atom(b"mdia", &media)].concat(),
        )
    }

    #[test]
    fn dual_video_tracks_preserve_their_individual_clock_and_ids() {
        let movie = atom(
            b"moov",
            &[
                track(1, b"vide", 90_000),
                track(2, b"soun", 90_000),
                track(3, b"vide", 89_000),
            ]
            .concat(),
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fixture.insv");
        std::fs::write(&path, [atom(b"mdat", &[0; 13]), movie].concat()).unwrap();
        let tracks = video_tracks(&path).unwrap();
        assert_eq!(
            tracks,
            vec![
                VideoTrack {
                    id: 1,
                    width: 3840,
                    height: 3840,
                    timescale: 30_000,
                    duration: 90_000
                },
                VideoTrack {
                    id: 3,
                    width: 3840,
                    height: 3840,
                    timescale: 30_000,
                    duration: 89_000
                },
            ]
        );
        assert!(check_import(&path)
            .unwrap_err()
            .contains("multiple lens tracks"));
    }

    #[test]
    fn truncated_movie_is_rejected_before_parsing_child_boxes() {
        let path = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(path.path(), [0, 0, 0, 16, b'm', b'o', b'o', b'v']).unwrap();
        assert_eq!(
            video_tracks(path.path()).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn extended_atom_and_version_one_headers_keep_64_bit_duration() {
        let mut header = [0; 96];
        header[0] = 1;
        header[20..24].copy_from_slice(&42u32.to_be_bytes());
        header[88..92].copy_from_slice(&(1664u32 << 16).to_be_bytes());
        header[92..96].copy_from_slice(&(832u32 << 16).to_be_bytes());
        let mut clock = [0; 36];
        clock[0] = 1;
        clock[20..24].copy_from_slice(&30_000u32.to_be_bytes());
        let duration = u64::from(u32::MAX) + 7;
        clock[24..32].copy_from_slice(&duration.to_be_bytes());
        let media = atom(
            b"mdia",
            &[
                atom(b"hdlr", b"\0\0\0\0\0\0\0\0vide"),
                atom(b"mdhd", &clock),
            ]
            .concat(),
        );
        let payload = atom(b"trak", &[atom(b"tkhd", &header), media].concat());
        let mut movie = b"\0\0\0\x01moov".to_vec();
        movie.extend_from_slice(&(payload.len() as u64 + 16).to_be_bytes());
        movie.extend(payload);
        let path = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(path.path(), movie).unwrap();
        assert_eq!(
            video_tracks(path.path()).unwrap(),
            vec![VideoTrack {
                id: 42,
                width: 1664,
                height: 832,
                timescale: 30_000,
                duration,
            }]
        );
    }

    #[test]
    fn import_guard_is_case_insensitive_and_preserves_single_track_camera_media() {
        let dir = tempfile::tempdir().unwrap();
        let proxy = dir.path().join("proxy.LRV");
        let original = dir.path().join("original.INSV");
        std::fs::write(&original, atom(b"moov", &track(1, b"vide", 30_000))).unwrap();
        assert!(check_import(&proxy).unwrap_err().contains("camera proxy"));
        assert!(check_import(&original).is_ok());
        assert!(check_import(&dir.path().join("unrelated.mp4")).is_ok());
    }
}
