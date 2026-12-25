//! 往不可 seek 的输出流里前推着写 zip（不压缩 + 数据描述符 + zip64）。
//!
//! `zip` crate 的 `ZipWriter` 要求 `Write + Seek`：本地头先写占位的 CRC 与大小，
//! 文件写完再回头改。HTTP 响应体是条只能往前走的管道，回不了头，所以这里按
//! APPNOTE 的「数据描述符」方式自己写：本地头置位 bit 3、CRC 与大小留 0，数据
//! 后面紧跟一段描述符补上；中心目录在末尾一次写全。
//!
//! 条目一律 Store（云盘里多是图片 / 视频，本来就压过），于是每个条目的长度
//! 事先已知，整个归档的字节数可以精确算出（[`archive_len`]）——响应带上准确的
//! `Content-Length`，浏览器自己显示百分比，中途断掉也认得出来。
//!
//! 格式正确性由单测用 `zip` crate 的读取器往返校验（UTF-8 名字、空目录、
//! zip64 的各条路径）。

use std::io::{self, Write};

use chrono::{DateTime, Datelike, Local, Timelike, Utc};

const SIG_LOCAL: u32 = 0x0403_4b50;
const SIG_CENTRAL: u32 = 0x0201_4b50;
const SIG_DESCRIPTOR: u32 = 0x0807_4b50;
const SIG_EOCD64: u32 = 0x0606_4b50;
const SIG_LOCATOR64: u32 = 0x0706_4b50;
const SIG_EOCD: u32 = 0x0605_4b50;
/// bit 3：CRC 与大小在数据描述符里。
const FLAG_DESCRIPTOR: u16 = 0x0008;
/// bit 11：名字是 UTF-8。
const FLAG_UTF8: u16 = 0x0800;
const METHOD_STORE: u16 = 0;
const VERSION_ZIP: u16 = 20;
const VERSION_ZIP64: u16 = 45;
/// zip64 扩展字段的 id。
const EXTRA_ZIP64: u16 = 0x0001;
/// 32 位字段的上限：达到它就得走 zip64（`0xFFFFFFFF` 本身是 zip64 的标记）。
const LIMIT32: u64 = u32::MAX as u64;
/// 条目数上限：EOCD 的 16 位计数装不下就得走 zip64。
const LIMIT_ENTRIES: usize = u16::MAX as usize;

/// 一个待写入的条目。
#[derive(Debug, Clone)]
pub struct ZipEntry {
    /// 归档内的相对路径，目录以 `/` 结尾。
    pub name: String,
    /// 文件字节数（目录为 0）。
    pub size: u64,
    pub modified: Option<DateTime<Utc>>,
    pub dir: bool,
}

/// 每个条目的落位，由整张条目表一次推出；写入时按它对账。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Layout {
    /// 本地头起始偏移。
    offset: u64,
    header: u64,
    descriptor: u64,
    /// 本地头带 zip64 扩展（大小达到门槛）。
    zip64_local: bool,
    /// 中心目录项带 zip64 扩展（大小或偏移达到门槛）。
    zip64_central: bool,
}

struct Plan {
    layouts: Vec<Layout>,
    central_size: u64,
    central_offset: u64,
    /// 要写 zip64 的 EOCD 记录与定位器。
    eocd64: bool,
}

impl Plan {
    fn total_len(&self) -> u64 {
        self.central_offset + self.central_size + if self.eocd64 { 56 + 20 } else { 0 } + 22
    }
}

/// 推出整张条目表的落位。`limit` 是走 zip64 的字节门槛（正式用 [`LIMIT32`]，
/// 单测调低它来覆盖 zip64 的各条路径）。
fn plan(entries: &[ZipEntry], limit: u64) -> Plan {
    let mut offset = 0u64;
    let mut layouts = Vec::with_capacity(entries.len());
    for e in entries {
        let name = e.name.len() as u64;
        let zip64_local = e.size >= limit;
        let header = 30 + name + if zip64_local { 20 } else { 0 };
        let descriptor = if e.dir {
            0
        } else if zip64_local {
            24
        } else {
            16
        };
        layouts.push(Layout {
            offset,
            header,
            descriptor,
            zip64_local,
            zip64_central: false,
        });
        offset += header + e.size + descriptor;
    }
    let mut central_size = 0u64;
    for (l, e) in layouts.iter_mut().zip(entries) {
        l.zip64_central = e.size >= limit || l.offset >= limit;
        central_size += 46 + e.name.len() as u64 + if l.zip64_central { 28 } else { 0 };
    }
    let central_offset = offset;
    let eocd64 = entries.len() >= LIMIT_ENTRIES || central_size >= limit || central_offset >= limit;
    Plan {
        layouts,
        central_size,
        central_offset,
        eocd64,
    }
}

/// 整个归档的字节数（`Content-Length` 用）。
pub fn archive_len(entries: &[ZipEntry]) -> u64 {
    plan(entries, LIMIT32).total_len()
}

/// 前推式 zip 写入器。按条目表的顺序：目录 [`Self::add_directory`]，文件
/// [`Self::start_file`] → 若干次 [`std::io::Write::write`] → [`Self::finish_file`]，
/// 最后 [`Self::finish`]。
pub struct ZipStream<W: Write> {
    out: W,
    entries: Vec<ZipEntry>,
    plan: Plan,
    /// 已写到输出流的字节数（与落位对账）。
    written: u64,
    next: usize,
    current: Option<Current>,
    central: Vec<u8>,
}

struct Current {
    crc: Crc32,
    size: u64,
}

impl<W: Write> ZipStream<W> {
    pub fn new(out: W, entries: Vec<ZipEntry>) -> Self {
        Self::with_limit(out, entries, LIMIT32)
    }

    fn with_limit(out: W, entries: Vec<ZipEntry>, limit: u64) -> Self {
        for e in &entries {
            assert!(e.name.len() <= u16::MAX as usize, "条目名过长");
            assert!(!e.dir || e.size == 0, "目录条目不能有数据");
        }
        let plan = plan(&entries, limit);
        Self {
            out,
            entries,
            plan,
            written: 0,
            next: 0,
            current: None,
            central: Vec::new(),
        }
    }

    fn check_next(&self, dir: bool) -> io::Result<usize> {
        if self.current.is_some() {
            return Err(io::Error::other("上一个文件还没收尾"));
        }
        let Some(e) = self.entries.get(self.next) else {
            return Err(io::Error::other("条目表已写完"));
        };
        if e.dir != dir {
            return Err(io::Error::other("条目类型与条目表不符"));
        }
        Ok(self.next)
    }

    fn put(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.out.write_all(bytes)?;
        self.written += bytes.len() as u64;
        Ok(())
    }

    /// 写下一个条目（目录）的本地头。
    pub fn add_directory(&mut self) -> io::Result<()> {
        let idx = self.check_next(true)?;
        self.put(&local_header(&self.entries[idx], self.plan.layouts[idx]))?;
        self.central.extend_from_slice(&central_header(
            &self.entries[idx],
            self.plan.layouts[idx],
            0,
            0,
        ));
        self.next += 1;
        Ok(())
    }

    /// 开始写下一个条目（文件）：本地头。
    pub fn start_file(&mut self) -> io::Result<()> {
        let idx = self.check_next(false)?;
        self.put(&local_header(&self.entries[idx], self.plan.layouts[idx]))?;
        self.current = Some(Current {
            crc: Crc32::new(),
            size: 0,
        });
        Ok(())
    }

    /// 文件写完：数据描述符 + 记下中心目录项。大小不符时状态不变，可以接着写。
    pub fn finish_file(&mut self) -> io::Result<()> {
        let Some(cur) = self.current.as_ref() else {
            return Err(io::Error::other("没有打开的文件"));
        };
        if cur.size != self.entries[self.next].size {
            return Err(io::Error::other("条目数据与条目表的大小不符"));
        }
        let Some(cur) = self.current.take() else {
            unreachable!("上面刚确认有打开的文件");
        };
        let layout = self.plan.layouts[self.next];
        let mut descriptor = Vec::with_capacity(24);
        put_u32(&mut descriptor, SIG_DESCRIPTOR);
        put_u32(&mut descriptor, cur.crc.value());
        if layout.zip64_local {
            put_u64(&mut descriptor, cur.size);
            put_u64(&mut descriptor, cur.size);
        } else {
            put_u32(&mut descriptor, cur.size as u32);
            put_u32(&mut descriptor, cur.size as u32);
        }
        self.put(&descriptor)?;
        self.central.extend_from_slice(&central_header(
            &self.entries[self.next],
            layout,
            cur.crc.value(),
            cur.size,
        ));
        self.next += 1;
        Ok(())
    }

    /// 收尾：中心目录与 EOCD，交还输出流。
    pub fn finish(mut self) -> io::Result<W> {
        if self.current.is_some() || self.next != self.entries.len() {
            return Err(io::Error::other("条目表还有没写完的条目"));
        }
        let central = std::mem::take(&mut self.central);
        self.put(&central)?;
        let entries = self.entries.len() as u64;
        let mut tail = Vec::with_capacity(56 + 20 + 22);
        if self.plan.eocd64 {
            put_u32(&mut tail, SIG_EOCD64);
            put_u64(&mut tail, 44);
            put_u16(&mut tail, VERSION_ZIP64);
            put_u16(&mut tail, VERSION_ZIP64);
            put_u32(&mut tail, 0);
            put_u32(&mut tail, 0);
            put_u64(&mut tail, entries);
            put_u64(&mut tail, entries);
            put_u64(&mut tail, self.plan.central_size);
            put_u64(&mut tail, self.plan.central_offset);
            put_u32(&mut tail, SIG_LOCATOR64);
            put_u32(&mut tail, 0);
            put_u64(&mut tail, self.plan.central_offset + self.plan.central_size);
            put_u32(&mut tail, 1);
        }
        let saturated = |v: u64| v.min(LIMIT32) as u32;
        put_u32(&mut tail, SIG_EOCD);
        put_u16(&mut tail, 0);
        put_u16(&mut tail, 0);
        put_u16(&mut tail, entries.min(LIMIT_ENTRIES as u64) as u16);
        put_u16(&mut tail, entries.min(LIMIT_ENTRIES as u64) as u16);
        put_u32(&mut tail, saturated(self.plan.central_size));
        put_u32(&mut tail, saturated(self.plan.central_offset));
        put_u16(&mut tail, 0);
        self.put(&tail)?;
        debug_assert_eq!(self.written, self.plan.total_len());
        Ok(self.out)
    }
}

impl<W: Write> Write for ZipStream<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let Self {
            out,
            current,
            entries,
            written,
            next,
            ..
        } = self;
        let Some(cur) = current.as_mut() else {
            return Err(io::Error::other("没有打开的文件"));
        };
        let len = buf.len() as u64;
        if cur.size + len > entries[*next].size {
            return Err(io::Error::other("写入超出条目表的大小"));
        }
        out.write_all(buf)?;
        cur.crc.update(buf);
        cur.size += len;
        *written += len;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

fn flags(e: &ZipEntry) -> u16 {
    FLAG_UTF8 | if e.dir { 0 } else { FLAG_DESCRIPTOR }
}

fn local_header(e: &ZipEntry, layout: Layout) -> Vec<u8> {
    let name = e.name.as_bytes();
    let mut h = Vec::with_capacity(30 + name.len() + 20);
    put_u32(&mut h, SIG_LOCAL);
    put_u16(
        &mut h,
        if layout.zip64_local {
            VERSION_ZIP64
        } else {
            VERSION_ZIP
        },
    );
    put_u16(&mut h, flags(e));
    put_u16(&mut h, METHOD_STORE);
    let (time, date) = dos_datetime(e.modified);
    put_u16(&mut h, time);
    put_u16(&mut h, date);
    // CRC 与大小都在数据描述符里；zip64 条目用全 1 标记。
    put_u32(&mut h, 0);
    let marker = if layout.zip64_local { u32::MAX } else { 0 };
    put_u32(&mut h, marker);
    put_u32(&mut h, marker);
    put_u16(&mut h, name.len() as u16);
    put_u16(&mut h, if layout.zip64_local { 20 } else { 0 });
    h.extend_from_slice(name);
    if layout.zip64_local {
        put_u16(&mut h, EXTRA_ZIP64);
        put_u16(&mut h, 16);
        put_u64(&mut h, 0);
        put_u64(&mut h, 0);
    }
    h
}

fn central_header(e: &ZipEntry, layout: Layout, crc: u32, size: u64) -> Vec<u8> {
    let name = e.name.as_bytes();
    let mut h = Vec::with_capacity(46 + name.len() + 28);
    put_u32(&mut h, SIG_CENTRAL);
    put_u16(&mut h, VERSION_ZIP);
    put_u16(
        &mut h,
        if layout.zip64_local || layout.zip64_central {
            VERSION_ZIP64
        } else {
            VERSION_ZIP
        },
    );
    put_u16(&mut h, flags(e));
    put_u16(&mut h, METHOD_STORE);
    let (time, date) = dos_datetime(e.modified);
    put_u16(&mut h, time);
    put_u16(&mut h, date);
    put_u32(&mut h, crc);
    // 走 zip64 的条目三个字段一律标全 1、都放进扩展字段（顺序：原始大小、压缩后大小、本地头偏移）。
    let size_field = if layout.zip64_central {
        u32::MAX
    } else {
        size as u32
    };
    put_u32(&mut h, size_field);
    put_u32(&mut h, size_field);
    put_u16(&mut h, name.len() as u16);
    put_u16(&mut h, if layout.zip64_central { 28 } else { 0 });
    put_u16(&mut h, 0);
    put_u16(&mut h, 0);
    put_u16(&mut h, 0);
    put_u32(&mut h, if e.dir { 0x10 } else { 0 });
    put_u32(
        &mut h,
        if layout.zip64_central {
            u32::MAX
        } else {
            layout.offset as u32
        },
    );
    h.extend_from_slice(name);
    if layout.zip64_central {
        put_u16(&mut h, EXTRA_ZIP64);
        put_u16(&mut h, 24);
        put_u64(&mut h, size);
        put_u64(&mut h, size);
        put_u64(&mut h, layout.offset);
    }
    h
}

/// 云端修改时间 → DOS 的日期 / 时间字段（本地时区；早于 1980 的封到 1980）。
fn dos_datetime(t: Option<DateTime<Utc>>) -> (u16, u16) {
    let t = t.unwrap_or_else(Utc::now).with_timezone(&Local);
    let years = (t.year() - 1980).clamp(0, 127) as u16;
    let time = ((t.hour() as u16) << 11) | ((t.minute() as u16) << 5) | (t.second() / 2) as u16;
    let date = (years << 9) | ((t.month() as u16) << 5) | t.day() as u16;
    (time, date)
}

fn put_u16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_u64(out: &mut Vec<u8>, v: u64) {
    out.extend_from_slice(&v.to_le_bytes());
}

/// CRC-32（IEEE 802.3，zip 用的那只）。
struct Crc32(u32);

static CRC_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            k += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
};

impl Crc32 {
    fn new() -> Self {
        Self(0xFFFF_FFFF)
    }

    fn update(&mut self, buf: &[u8]) {
        for &b in buf {
            let idx = ((self.0 ^ b as u32) & 0xFF) as usize;
            self.0 = CRC_TABLE[idx] ^ (self.0 >> 8);
        }
    }

    fn value(&self) -> u32 {
        !self.0
    }
}

#[cfg(test)]
mod tests {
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
}
