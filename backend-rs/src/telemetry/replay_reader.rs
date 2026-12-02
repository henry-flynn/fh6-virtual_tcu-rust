use std::fs::File;
use std::io::{self, BufReader, Read};
use std::path::Path;

use flate2::read::GzDecoder;

pub const LOG_MAGIC: &[u8; 8] = b"TCULOG01";

fn read_exact_or_eof<R: Read>(reader: &mut R, buf: &mut [u8]) -> io::Result<usize> {
    let mut read_total = 0;
    while read_total < buf.len() {
        match reader.read(&mut buf[read_total..]) {
            Ok(0) => break,
            Ok(n) => read_total += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(read_total)
}

fn iter_stream_records<R: Read>(mut reader: R) -> Result<Vec<(u32, Vec<u8>)>, String> {
    let mut magic = [0u8; 8];
    let n = read_exact_or_eof(&mut reader, &mut magic).map_err(|e| e.to_string())?;
    if n < 8 || &magic != LOG_MAGIC {
        return Err(format!(
            "invalid replay magic: {:?} (expected b'TCULOG01')",
            &magic[..n]
        ));
    }

    let mut records = Vec::new();
    let mut header = [0u8; 6];
    loop {
        let h_read = read_exact_or_eof(&mut reader, &mut header).map_err(|e| e.to_string())?;
        if h_read == 0 {
            break;
        }
        if h_read < 6 {
            return Err("truncated record header".to_string());
        }
        let rel_ms = u32::from_le_bytes(header[0..4].try_into().unwrap());
        let packet_len = u16::from_le_bytes(header[4..6].try_into().unwrap()) as usize;
        let mut payload = vec![0u8; packet_len];
        let p_read = read_exact_or_eof(&mut reader, &mut payload).map_err(|e| e.to_string())?;
        if p_read < packet_len {
            return Err(format!(
                "truncated packet at {rel_ms} ms (expected {packet_len} bytes, got {p_read})"
            ));
        }
        records.push((rel_ms, payload));
    }
    Ok(records)
}

/// Read all `(rel_ms, raw_packet)` records from a `.bin` or `.bin.gz` `TCULOG01` replay file.
pub fn read_replay_records(path: &Path) -> Result<Vec<(u32, Vec<u8>)>, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let buffered = BufReader::new(file);
    let is_gz = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("gz"));

    if is_gz {
        iter_stream_records(GzDecoder::new(buffered))
    } else {
        iter_stream_records(buffered)
    }
}
