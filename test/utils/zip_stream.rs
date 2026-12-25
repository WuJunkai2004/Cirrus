use super::*;
use std::io::Read;

fn sample() -> Vec<(ZipEntry, Vec<u8>)> {
    // 目录条目没有数据。
    let big: Vec<u8> = (0u32..1 << 20)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
        .collect();
    vec![
        (
            ZipEntry {
                name: "相册/".into(),
                size: 0,
                modified: Some("2024-05-06T07:08:09Z".parse().unwrap()),
                dir: true,
            },
            Vec::new(),
        ),
        (
            ZipEntry {
                name: "相册/你好 world.txt".into(),
                size: 13,
                modified: None,
                dir: false,
            },
            b"hello, \xe4\xbd\xa0\xe5\xa5\xbd".to_vec(),
        ),
        (
            ZipEntry {
                name: "b.bin".into(),
                size: big.len() as u64,
                modified: None,
                dir: false,
            },
            big,
        ),
        (
            ZipEntry {
                name: "empty/".into(),
                size: 0,
                modified: None,
                dir: true,
            },
            Vec::new(),
        ),
    ]
}

fn entries_of(sample: &[(ZipEntry, Vec<u8>)]) -> Vec<ZipEntry> {
    sample.iter().map(|(e, _)| e.clone()).collect()
}

fn encode(sample: &[(ZipEntry, Vec<u8>)], limit: u64) -> Vec<u8> {
    let mut zip = ZipStream::with_limit(Vec::new(), entries_of(sample), limit);
    for (e, data) in sample {
        if e.dir {
            zip.add_directory().unwrap();
            continue;
        }
        zip.start_file().unwrap();
        // 分多块写，覆盖跨块的 CRC 累加。
        for chunk in data.chunks(64 * 1024) {
            zip.write_all(chunk).unwrap();
        }
        zip.finish_file().unwrap();
    }
    zip.finish().unwrap()
}

fn round_trip(sample: &[(ZipEntry, Vec<u8>)], limit: u64) {
    let bytes = encode(sample, limit);
    assert_eq!(
        bytes.len() as u64,
        plan(&entries_of(sample), limit).total_len(),
        "写出的字节数与落位一致"
    );
    if limit == LIMIT32 {
        assert_eq!(bytes.len() as u64, archive_len(&entries_of(sample)));
    }
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&bytes)).unwrap();
    assert_eq!(archive.len(), sample.len());
    for (i, (e, data)) in sample.iter().enumerate() {
        let mut file = archive.by_index(i).unwrap();
        assert_eq!(file.name(), e.name, "第 {i} 项名字");
        assert_eq!(file.is_dir(), e.dir, "第 {i} 项类型");
        assert_eq!(file.size(), e.size, "第 {i} 项大小");
        let mut got = Vec::new();
        file.read_to_end(&mut got).unwrap();
        assert_eq!(got, *data, "第 {i} 项内容");
        let mut crc = Crc32::new();
        crc.update(data);
        assert_eq!(file.crc32(), crc.value(), "第 {i} 项 CRC");
    }
}

#[test]
fn round_trips_through_the_zip_reader() {
    round_trip(&sample(), LIMIT32);
}

#[test]
fn zip64_paths_round_trip() {
    // 门槛压到 4 KiB：1 MiB 的文件走 zip64 本地头 + 64 位描述符，
    // 它之后的条目偏移超门槛 → zip64 中心目录项，归档整体走 zip64 EOCD。
    round_trip(&sample(), 4096);
}

#[test]
fn empty_archive_is_just_the_eocd() {
    let bytes = encode(&[], LIMIT32);
    assert_eq!(bytes.len(), 22);
    assert_eq!(archive_len(&[]), 22);
    let archive = zip::ZipArchive::new(std::io::Cursor::new(&bytes)).unwrap();
    assert_eq!(archive.len(), 0);
}

#[test]
fn declared_length_matches_written_bytes() {
    let entries = vec![
        ZipEntry {
            name: "a".into(),
            size: 10,
            modified: None,
            dir: false,
        },
        ZipEntry {
            name: "d/".into(),
            size: 0,
            modified: None,
            dir: true,
        },
    ];
    // 30+1+10+16 + 30+2 + (46+1) + (46+2) + 22
    assert_eq!(archive_len(&entries), 57 + 32 + 47 + 48 + 22);
}

#[test]
fn crc32_matches_reference() {
    let mut crc = Crc32::new();
    crc.update(b"123456789");
    assert_eq!(crc.value(), 0xCBF4_3926);
}

#[test]
fn size_mismatch_is_rejected() {
    let entries = vec![
        ZipEntry {
            name: "a".into(),
            size: 5,
            modified: None,
            dir: false,
        },
        ZipEntry {
            name: "d/".into(),
            size: 0,
            modified: None,
            dir: true,
        },
    ];
    let mut zip = ZipStream::new(Vec::new(), entries);
    // 条目表第一项是文件，不能当目录写。
    assert!(zip.add_directory().is_err());
    // 没打开文件就写。
    assert!(zip.write_all(b"x").is_err());
    zip.start_file().unwrap();
    // 写少了不能收尾。
    zip.write_all(b"1234").unwrap();
    assert!(zip.finish_file().is_err());
    // 写多了当场拒绝。
    assert!(zip.write_all(b"567").is_err());
    zip.write_all(b"5").unwrap();
    zip.finish_file().unwrap();
    // 条目表没写完不能收尾。
    assert!(ZipStream::finish(zip).is_err());
}
