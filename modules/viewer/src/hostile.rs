//! Hostile input: every reader gets garbage, truncated files and decompression bombs, and must neither panic nor
//! answer with something huge. Files are untrusted (CLAUDE.md: external input is validated and bounded).

use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

use proptest::prelude::*;

use crate::{render, Options};

fn opts() -> Options {
    Options {
        width: 80,
        color: false,
        line_numbers: true,
    }
}

/// Every name the viewer chooses a reader by.
const NAMES: &[&str] = &[
    "a.docx", "a.pptx", "a.xlsx", "a.xls", "a.ods", "a.odt", "a.odp", "a.epub", "a.ipynb", "a.zip",
    "a.jar", "a.tar", "a.tar.gz", "a.7z", "a.json", "a.yaml", "a.toml", "a.csv", "a.md", "a.rs",
    "a.log", "a.rtf", "a.txt", "a.pdf", "a.db", "a.bin", "a",
];

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn no_reader_panics_on_random_bytes(bytes in proptest::collection::vec(any::<u8>(), 0..2048)) {
        for name in NAMES {
            let out = render(Path::new(name), &bytes, &opts());
            prop_assert!(out.len() < 16 * 1024 * 1024, "{name} answered with {} bytes", out.len());
        }
    }

    #[test]
    fn container_readers_survive_a_valid_start_and_a_broken_rest(
        tail in proptest::collection::vec(any::<u8>(), 0..1024),
        cut in 0usize..200,
    ) {
        // The first bytes of real zip, gzip, 7z and tar files followed by junk.
        let heads: [&[u8]; 4] = [b"PK\x03\x04\x14\x00\x00\x00\x08\x00", b"\x1f\x8b\x08\x00\x00\x00\x00\x00", b"7z\xbc\xaf\x27\x1c\x00\x04", b"ustar\x0000"];
        for head in heads {
            let mut data = head.to_vec();
            data.extend_from_slice(&tail);
            data.truncate(head.len() + cut.min(tail.len()));
            for name in ["a.docx", "a.xlsx", "a.pptx", "a.epub", "a.odt", "a.zip", "a.tar", "a.tgz", "a.7z"] {
                let out = render(Path::new(name), &data, &opts());
                prop_assert!(out.len() < 16 * 1024 * 1024);
            }
        }
    }
}

/// A zip with one entry of `size` zeros: tiny on disk, huge when unpacked.
fn bomb(entry: &str, size: usize) -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut buf);
        let o = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        z.start_file(entry, o).unwrap();
        let chunk = vec![b' '; 1 << 20];
        let mut left = size;
        while left > 0 {
            let n = left.min(chunk.len());
            z.write_all(&chunk[..n]).unwrap();
            left -= n;
        }
        z.finish().unwrap();
    }
    buf.into_inner()
}

#[test]
fn decompression_bombs_are_cut_not_unpacked() {
    // 80 MiB of spaces packs to well under a megabyte.
    let docx = bomb("word/document.xml", 80 << 20);
    assert!(
        docx.len() < 2 << 20,
        "the test bomb is small ({} bytes)",
        docx.len()
    );
    for (name, entry) in [
        ("a.docx", "word/document.xml"),
        ("a.xlsx", "xl/workbook.xml"),
        ("a.epub", "META-INF/container.xml"),
        ("a.odt", "content.xml"),
    ] {
        let data = bomb(entry, 80 << 20);
        let start = Instant::now();
        let out = render(Path::new(name), &data, &opts());
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "{name} took {:?}",
            start.elapsed()
        );
        assert!(
            out.len() < 4 * 1024 * 1024,
            "{name} answered with {} bytes",
            out.len()
        );
    }
    // The archive viewer lists without unpacking and previews only a capped part of one entry.
    let zip = bomb("big.txt", 80 << 20);
    let start = Instant::now();
    let listing = render(Path::new("a.zip"), &zip, &opts());
    assert!(listing.contains("big.txt") && start.elapsed() < Duration::from_secs(5));
    let entry = crate::archive::read_entry(&zip, crate::archive::Format::Zip, "big.txt").unwrap();
    assert!(entry.len() as u64 <= crate::archive::MAX_PREVIEW);
}

#[test]
fn deeply_nested_documents_do_not_overflow_the_stack() {
    let deep_json = format!("{}1{}", "[".repeat(100_000), "]".repeat(100_000));
    let deep_yaml = format!("{}a", "- ".repeat(50_000));
    let deep_xml_inner = format!("<w:p>{}</w:p>", "<w:r>".repeat(50_000));
    let start = Instant::now();
    for (name, text) in [
        ("a.json", deep_json.as_str()),
        ("a.yaml", deep_yaml.as_str()),
        ("a.ipynb", deep_json.as_str()),
    ] {
        let _ = render(Path::new(name), text.as_bytes(), &opts());
    }
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut buf);
        z.start_file(
            "word/document.xml",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        write!(
            z,
            "<w:document><w:body>{deep_xml_inner}</w:body></w:document>"
        )
        .unwrap();
        z.finish().unwrap();
    }
    let _ = render(Path::new("a.docx"), &buf.into_inner(), &opts());
    assert!(start.elapsed() < Duration::from_secs(30));
}

#[test]
fn archives_with_many_entries_are_listed_to_a_limit() {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut buf);
        let o = zip::write::SimpleFileOptions::default();
        for i in 0..20_000 {
            z.start_file(format!("f{i}.txt"), o).unwrap();
        }
        z.finish().unwrap();
    }
    let out = render(Path::new("a.zip"), &buf.into_inner(), &opts());
    assert!(out.contains("cut short"), "the listing says it was cut");
    assert!(out.lines().count() < 6_000);
}
