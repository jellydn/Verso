//! MOBI (`.mobi`, Mobipocket) metadata, synopsis, language sample and cover,
//! read from the Palm database the book is stored in. crengine opens the book
//! itself; this never invokes it and reads only the records it needs.
//!
//! A MOBI is a Palm database of type `BOOKMOBI`. Record 0 holds the PalmDOC
//! header (compression, text record count, encryption), the MOBI header
//! (text encoding, first image record, full name) and, when its flag is set,
//! the EXTH records: 100 author (one record each), 103 description, 104 ISBN,
//! 105 subject, 113 ASIN, 201 cover offset (from the first image record), 202
//! thumbnail offset, 503 updated title and 524 language. Text records follow
//! record 0, PalmDOC-compressed or stored, each with trailing entries the
//! extra-data flags describe. HUFF/CDIC compression gives no language sample.
//!
//! A book with encryption set is DRM-protected: its metadata is still read
//! (EXTH isn't encrypted), and [`refuse_drm`] refuses it before crengine shows
//! scrambled text. Older Palm documents (`TEXtREAd`) and Kindle formats
//! (`.azw3`, KFX) aren't read.
use super::{Creator, Metadata, squash};
use anyhow::{Context, Result, bail, ensure};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// The most records a Palm database may list (the count is 16 bits).
const RECORD_LIMIT: usize = 65_535;
/// The most bytes read of record 0: far more than any header and EXTH.
const HEADER_LIMIT: u64 = 1024 * 1024;
/// A PalmDOC text record holds at most 4,096 bytes of text.
const TEXT_RECORD: usize = 4096;
/// The most text records decompressed for one language sample.
const SAMPLE_RECORDS: usize = 64;
/// The most authors kept.
const CREATOR_LIMIT: usize = 100;
const PALMDOC: u16 = 2;
const STORED: u16 = 1;

/// An open Palm database: the file and each record's start, with the file's
/// length as the end of the last.
struct Database {
    file: File,
    starts: Vec<u64>,
}

impl Database {
    fn open(path: &Path) -> Result<Self> {
        let mut file = File::open(path)?;
        let len = file.metadata()?.len();
        let mut head = [0u8; 78];
        file.read_exact(&mut head).context("too short for a MOBI book")?;
        ensure!(&head[60..68] == b"BOOKMOBI", "not a MOBI book");
        let count = usize::from(u16::from_be_bytes([head[76], head[77]]));
        ensure!(count > 0 && count <= RECORD_LIMIT, "no records in the MOBI book");
        let mut table = vec![0u8; count * 8];
        file.read_exact(&mut table).context("the MOBI record list is cut off")?;
        let mut starts: Vec<u64> = table.as_chunks::<8>().0.iter().map(|e| u64::from(be32(e, 0))).collect();
        starts.push(len);
        // Out-of-order or out-of-range starts make the records after them empty.
        for i in 1..starts.len() {
            starts[i] = starts[i].clamp(starts[i - 1], len);
        }
        Ok(Self { file, starts })
    }

    fn count(&self) -> usize {
        self.starts.len() - 1
    }

    /// Record `index`, refusing one over `limit` bytes.
    fn record(&mut self, index: usize, limit: u64) -> Result<Vec<u8>> {
        ensure!(index < self.count(), "no record {index} in the MOBI book");
        let (start, end) = (self.starts[index], self.starts[index + 1]);
        ensure!(end - start <= limit, "MOBI record {index} exceeds {limit} bytes");
        let mut bytes = vec![0u8; (end - start) as usize];
        self.file.seek(SeekFrom::Start(start))?;
        self.file.read_exact(&mut bytes)?;
        Ok(bytes)
    }
}

fn be16(b: &[u8], at: usize) -> u16 {
    b.get(at..at + 2).map_or(0, |s| u16::from_be_bytes([s[0], s[1]]))
}
fn be32(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4).map_or(0, |s| u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

/// What record 0 says about the book.
struct Header {
    compression: u16,
    text_records: usize,
    encrypted: bool,
    utf8: bool,
    first_image: usize,
    /// The extra-data flags of every text record's trailing entries.
    extra_flags: u16,
    full_name: Vec<u8>,
    /// EXTH records in file order, as (type, data).
    exth: Vec<(u32, Vec<u8>)>,
}

impl Header {
    fn read(db: &mut Database) -> Result<Self> {
        let r0 = db.record(0, HEADER_LIMIT)?;
        ensure!(r0.get(16..20) == Some(b"MOBI"), "no MOBI header");
        let mobi_len = be32(&r0, 20) as usize;
        let name_at = be32(&r0, 84) as usize;
        let name_len = be32(&r0, 88) as usize;
        let mut exth = Vec::new();
        if be32(&r0, 128) & 0x40 != 0 {
            let at = 16 + mobi_len;
            if r0.get(at..at + 4) == Some(b"EXTH") {
                let mut pos = at + 12;
                for _ in 0..be32(&r0, at + 8) {
                    let (kind, len) = (be32(&r0, pos), be32(&r0, pos + 4) as usize);
                    let Some(data) = (len >= 8).then(|| r0.get(pos + 8..pos + len)).flatten() else { break };
                    exth.push((kind, data.to_vec()));
                    pos += len;
                }
            }
        }
        Ok(Self {
            compression: be16(&r0, 0),
            text_records: usize::from(be16(&r0, 8)),
            encrypted: be16(&r0, 12) != 0,
            utf8: be32(&r0, 28) == 65001,
            first_image: be32(&r0, 108) as usize,
            extra_flags: if mobi_len >= 0xE4 { be16(&r0, 0xF2) } else { 0 },
            full_name: r0.get(name_at..name_at.saturating_add(name_len)).unwrap_or_default().to_vec(),
            exth,
        })
    }

    fn text(&self, bytes: &[u8]) -> String {
        if self.utf8 {
            String::from_utf8_lossy(bytes).into_owned()
        } else {
            encoding_rs::WINDOWS_1252.decode(bytes).0.into_owned()
        }
    }

    /// Each EXTH record of `kind`, as text with its whitespace collapsed.
    fn all(&self, kind: u32) -> impl Iterator<Item = String> + '_ {
        self.exth.iter().filter(move |(k, _)| *k == kind).map(|(_, data)| squash(&self.text(data)))
    }

    fn first(&self, kind: u32) -> String {
        self.all(kind).find(|s| !s.is_empty()).unwrap_or_default()
    }

    /// The image record an EXTH offset (201 cover, 202 thumbnail) points to.
    fn image(&self, kind: u32) -> Option<usize> {
        let (_, data) = self.exth.iter().find(|(k, d)| *k == kind && d.len() == 4)?;
        let offset = be32(data, 0);
        (offset != u32::MAX).then(|| self.first_image.checked_add(offset as usize)).flatten()
    }
}

/// Reads the book's metadata without filling an empty title from the file
/// name (an upload's `.part` file has the wrong one).
pub fn read_metadata(path: &Path) -> Result<Metadata> {
    let mut db = Database::open(path)?;
    let header = Header::read(&mut db)?;
    let mut m = Metadata { version: Metadata::VERSION, ..Metadata::default() };
    m.title = match header.first(503) {
        title if title.is_empty() => squash(&header.text(&header.full_name)),
        title => title,
    };
    m.creators = header
        .all(100)
        .filter(|name| !name.is_empty())
        .take(CREATOR_LIMIT)
        .map(|name| Creator { name, sort: String::new() })
        .collect();
    m.authors = m.creators.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(", ");
    m.language = header.first(524);
    m.identifier = match header.first(104) {
        isbn if isbn.is_empty() => header.first(113),
        isbn => isbn,
    };
    for subject in header.all(105) {
        super::push_subject(&mut m.subjects, &subject);
    }
    m.synopsis = Some(!strip_html(&header.first(103)).is_empty());
    m.cover = [201, 202]
        .into_iter()
        .filter_map(|kind| header.image(kind))
        .find(|&record| record < db.count())
        .map(|record| record.to_string());
    m.drm_protected = header.encrypted;
    Ok(m)
}

/// [`read_metadata`] with an empty title filled from the file name.
pub fn read(path: &Path) -> Result<Metadata> {
    let mut metadata = read_metadata(path)?;
    if metadata.title.is_empty() {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        metadata.title = super::format::split_name(&name).0.to_owned();
    }
    Ok(metadata)
}

/// The description (EXTH 103) as plain text; `None` when it has none.
pub fn synopsis(path: &Path) -> Result<Option<String>> {
    let header = Header::read(&mut Database::open(path)?)?;
    let text = strip_html(&header.first(103));
    Ok((!text.is_empty()).then_some(text))
}

/// The image record `id` (`Metadata::cover`), refusing one over `limit` bytes.
pub fn cover(path: &Path, id: &str, limit: u64) -> Result<Vec<u8>> {
    let record = id.parse().context("not a MOBI cover record")?;
    Database::open(path)?.record(record, limit)
}

/// Refuses a DRM-protected MOBI with the EPUB's DRM message, before crengine
/// shows scrambled text. A file this can't read is left for the engine to judge.
pub fn refuse_drm(path: &Path) -> Result<()> {
    let drm = Database::open(path).and_then(|mut db| Header::read(&mut db)).is_ok_and(|h| h.encrypted);
    ensure!(!drm, super::epub::DRM_MESSAGE);
    Ok(())
}

/// At least the first `limit` bytes of text from the middle of the book (all
/// of it in a shorter book), for language detection. Empty for HUFF/CDIC
/// compression and for DRM-protected books.
pub fn sample(path: &Path, limit: usize) -> Result<String> {
    let mut db = Database::open(path)?;
    let header = Header::read(&mut db)?;
    if header.encrypted || !matches!(header.compression, PALMDOC | STORED) {
        return Ok(String::new());
    }
    let last = header.text_records.min(db.count() - 1);
    let middle = (last / 2).max(1);
    let mut text = sample_from(&mut db, &header, middle, last, limit)?;
    if text.len() < limit && middle > 1 {
        text = sample_from(&mut db, &header, 1, last, limit)?;
    }
    Ok(text)
}

fn sample_from(db: &mut Database, header: &Header, first: usize, last: usize, limit: usize) -> Result<String> {
    let mut html = Vec::new();
    for index in (first..=last).take(SAMPLE_RECORDS) {
        let record = db.record(index, 2 * TEXT_RECORD as u64)?;
        let body = &record[..record.len() - trailing(&record, header.extra_flags)];
        if header.compression == PALMDOC {
            palmdoc(body, &mut html)?;
        } else {
            html.extend_from_slice(body);
        }
        // Markup takes room: stop once there is plenty of text.
        if html.len() >= 4 * limit {
            break;
        }
    }
    Ok(strip_html(&header.text(&html)))
}

/// The length of a text record's trailing entries: one backward-encoded
/// size for each extra-data flag above bit 0, then bit 0's multibyte bytes.
fn trailing(record: &[u8], flags: u16) -> usize {
    let mut len = 0usize;
    for bit in 1..16 {
        if flags & (1 << bit) == 0 {
            continue;
        }
        let end = record.len().saturating_sub(len);
        let mut size = 0usize;
        for &byte in &record[end.saturating_sub(4)..end] {
            if byte & 0x80 != 0 {
                size = 0;
            }
            size = (size << 7) | usize::from(byte & 0x7F);
        }
        len += size;
    }
    if flags & 1 != 0
        && let Some(&byte) = record.len().checked_sub(len + 1).and_then(|at| record.get(at))
    {
        len += usize::from(byte & 3) + 1;
    }
    len.min(record.len())
}

/// Appends one PalmDOC-compressed record, decompressed, to `out`.
fn palmdoc(input: &[u8], out: &mut Vec<u8>) -> Result<()> {
    let base = out.len();
    let mut i = 0;
    while i < input.len() {
        let c = input[i];
        i += 1;
        match c {
            1..=8 => {
                let end = (i + usize::from(c)).min(input.len());
                out.extend_from_slice(&input[i..end]);
                i = end;
            }
            0x80..=0xBF => {
                let Some(&next) = input.get(i) else { bail!("PalmDOC record ends in a back-reference") };
                i += 1;
                let pair = (usize::from(c) << 8) | usize::from(next);
                let (distance, len) = ((pair >> 3) & 0x7FF, (pair & 7) + 3);
                ensure!(distance > 0 && distance <= out.len() - base, "PalmDOC back-reference out of range");
                for _ in 0..len {
                    out.push(out[out.len() - distance]);
                }
            }
            0xC0..=0xFF => out.extend_from_slice(&[b' ', c ^ 0x80]),
            _ => out.push(c),
        }
    }
    Ok(())
}

/// The text of a piece of HTML: every tag a word break, the content of
/// `head`, `style` and `script` dropped, entities other than `&amp;`, `&lt;`,
/// `&gt;` and `&quot;` read as spaces, and whitespace collapsed.
fn strip_html(html: &str) -> String {
    let mut text = String::with_capacity(html.len());
    let mut rest = html;
    let mut hidden: Option<&str> = None;
    while let Some(at) = rest.find(['<', '&']) {
        if hidden.is_none() {
            text.push_str(&rest[..at]);
        }
        rest = &rest[at..];
        if rest.starts_with('<') {
            let end = rest.find('>').map_or(rest.len(), |e| e + 1);
            let tag = rest[1..end].trim_start_matches('/').to_ascii_lowercase();
            let name = tag.split(|c: char| !c.is_ascii_alphanumeric()).next().unwrap_or_default();
            match hidden {
                Some(open) if rest.starts_with("</") && name == open => hidden = None,
                None if !rest.starts_with("</") && !tag.ends_with("/>") => {
                    hidden = ["head", "style", "script"].into_iter().find(|h| *h == name);
                }
                _ => {}
            }
            text.push(' ');
            rest = &rest[end..];
        } else {
            let end = rest.find(';').filter(|&e| e <= 10);
            let entity = end.map(|e| &rest[1..e]).unwrap_or_default();
            if hidden.is_none() {
                text.push_str(match entity {
                    "amp" => "&",
                    "lt" => "<",
                    "gt" => ">",
                    "quot" => "\"",
                    _ => " ",
                });
            }
            rest = &rest[end.map_or(1, |e| e + 1)..];
        }
    }
    if hidden.is_none() {
        text.push_str(rest);
    }
    squash(&text)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A MOBI with `exth` records, these raw text records (each followed by
    /// one multibyte trailing byte, extra-data flag 1) and one image record,
    /// written to `dir`.
    fn book(dir: &Path, exth: &[(u32, &[u8])], texts: &[&[u8]], encrypted: bool) -> std::path::PathBuf {
        let mut ex = Vec::new();
        for (kind, data) in exth {
            ex.extend_from_slice(&kind.to_be_bytes());
            ex.extend_from_slice(&(data.len() as u32 + 8).to_be_bytes());
            ex.extend_from_slice(data);
        }
        let mut r0 = vec![0u8; 16 + 0xE8];
        r0[0..2].copy_from_slice(&PALMDOC.to_be_bytes());
        r0[8..10].copy_from_slice(&(texts.len() as u16).to_be_bytes());
        r0[12..14].copy_from_slice(&u16::from(encrypted).to_be_bytes());
        r0[16..20].copy_from_slice(b"MOBI");
        r0[20..24].copy_from_slice(&0xE8u32.to_be_bytes());
        r0[28..32].copy_from_slice(&65001u32.to_be_bytes());
        r0[108..112].copy_from_slice(&(texts.len() as u32 + 1).to_be_bytes());
        r0[128..132].copy_from_slice(&0x40u32.to_be_bytes());
        r0[0xF2..0xF4].copy_from_slice(&1u16.to_be_bytes());
        r0.extend_from_slice(b"EXTH");
        r0.extend_from_slice(&(ex.len() as u32 + 12).to_be_bytes());
        r0.extend_from_slice(&(exth.len() as u32).to_be_bytes());
        r0.extend_from_slice(&ex);
        let mut records = vec![r0];
        records.extend(texts.iter().map(|t| [*t, &[0u8][..]].concat()));
        records.push(b"\x89PNG cover".to_vec());
        let mut file = vec![0u8; 78];
        file[60..68].copy_from_slice(b"BOOKMOBI");
        file[76..78].copy_from_slice(&(records.len() as u16).to_be_bytes());
        let mut at = 78 + 8 * records.len();
        for record in &records {
            file.extend_from_slice(&(at as u32).to_be_bytes());
            file.extend_from_slice(&[0; 4]);
            at += record.len();
        }
        records.iter().for_each(|r| file.extend_from_slice(r));
        let path = dir.join("book.mobi");
        std::fs::write(&path, file).unwrap();
        path
    }

    #[test]
    fn metadata_comes_from_exth_with_the_cover_record() {
        let dir = tempfile::tempdir().unwrap();
        let exth: &[(u32, &[u8])] = &[
            (503, b"Fox  and Crow"),
            (100, b"Melissa Wiley"),
            (100, b"Sam Ricks"),
            (524, b"en"),
            (103, b"<p>Two friends &amp; a <b>picnic</b>.</p>"),
            (201, &0u32.to_be_bytes()),
        ];
        let path = book(dir.path(), exth, &[b"text"], false);
        let m = read_metadata(&path).unwrap();
        assert_eq!(
            (m.title.as_str(), m.authors.as_str(), m.language.as_str()),
            ("Fox and Crow", "Melissa Wiley, Sam Ricks", "en")
        );
        assert_eq!((m.cover.as_deref(), m.synopsis, m.drm_protected), (Some("2"), Some(true), false));
        assert_eq!(cover(&path, "2", 1024).unwrap(), b"\x89PNG cover");
        assert_eq!(synopsis(&path).unwrap().as_deref(), Some("Two friends & a picnic ."));
    }

    #[test]
    fn encrypted_books_are_flagged_and_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = book(dir.path(), &[(503, b"Locked")], &[b"text"], true);
        assert!(read_metadata(&path).unwrap().drm_protected);
        assert!(refuse_drm(&path).is_err());
        assert_eq!(sample(&path, 100).unwrap(), "");
    }

    #[test]
    fn other_palm_databases_are_not_mobi() {
        let dir = tempfile::tempdir().unwrap();
        let path = book(dir.path(), &[], &[b"text"], false);
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[60..68].copy_from_slice(b"TEXtREAd");
        std::fs::write(&path, bytes).unwrap();
        assert!(read_metadata(&path).is_err());
    }

    /// PalmDOC literals, a 1..=8 run, a back-reference and a space pair,
    /// with each record's trailing byte cut off.
    #[test]
    fn samples_decompress_palmdoc_without_trailing_entries() {
        let dir = tempfile::tempdir().unwrap();
        // "<p>abc" literal, "abc" copied from 3 back (0x80 | distance 3 << 3 | len 0),
        // then " x" as 0xC0 ^ 'x', then a run of 2 raw bytes.
        let first: &[u8] = &[b'<', b'p', b'>', b'a', b'b', b'c', 0x80, 0x18, 0xF8, 2, b'o', b'k'];
        let path = book(dir.path(), &[], &[first, b"</p><head><title>no</title></head>end"], false);
        assert_eq!(sample(&path, 1000).unwrap(), "abcabc xok end");
    }
}
