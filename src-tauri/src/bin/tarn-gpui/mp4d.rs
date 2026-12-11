//! A small MP4 demuxer for the background video: one H.264 track, plain
//! (sample tables in `moov`) or fragmented (`moof` + `trun`, as YouTube's
//! DASH files are). Gives each sample's file range, time and keyframe flag.

use std::io::{Read, Seek, SeekFrom};

#[derive(Clone, Debug)]
pub struct Sample {
    pub offset: u64,
    pub size: u32,
    /// Presentation time, ms.
    pub pts_ms: f64,
    /// Decode time, ms.
    #[allow(dead_code)]
    pub dts_ms: f64,
    pub sync: bool,
}

#[derive(Default, Debug)]
pub struct Track {
    pub width: u32,
    pub height: u32,
    pub timescale: u32,
    /// SPS / PPS from `avcC`.
    pub sps: Vec<Vec<u8>>,
    pub pps: Vec<Vec<u8>>,
    /// Bytes of the NAL length prefix.
    pub nal_len: usize,
    pub samples: Vec<Sample>,
}

fn be32(b: &[u8], i: usize) -> u32 {
    u32::from_be_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}
fn be64(b: &[u8], i: usize) -> u64 {
    u64::from_be_bytes([b[i], b[i + 1], b[i + 2], b[i + 3], b[i + 4], b[i + 5], b[i + 6], b[i + 7]])
}
fn be16(b: &[u8], i: usize) -> u16 {
    u16::from_be_bytes([b[i], b[i + 1]])
}

/// Boxes in `b`: (type, body start, body end).
fn boxes(b: &[u8]) -> Vec<([u8; 4], usize, usize)> {
    let mut out = vec![];
    let mut i = 0;
    while i + 8 <= b.len() {
        let mut size = be32(b, i) as usize;
        let ty = [b[i + 4], b[i + 5], b[i + 6], b[i + 7]];
        let mut hdr = 8;
        if size == 1 && i + 16 <= b.len() {
            size = be64(b, i + 8) as usize;
            hdr = 16;
        } else if size == 0 {
            size = b.len() - i;
        }
        if size < hdr || i + size > b.len() {
            break;
        }
        out.push((ty, i + hdr, i + size));
        i += size;
    }
    out
}

fn child<'a>(b: &'a [u8], ty: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(b).into_iter().find(|x| &x.0 == ty).map(|x| &b[x.1..x.2])
}

struct Stbl {
    sizes: Vec<u32>,
    chunk_offs: Vec<u64>,
    stsc: Vec<(u32, u32)>,
    stts: Vec<(u32, u32)>,
    ctts: Vec<(u32, i32)>,
    stss: Option<Vec<u32>>,
}

fn parse_trak(t: &[u8], tr: &mut Track) -> Option<Stbl> {
    let mdia = child(t, b"mdia")?;
    let hdlr = child(mdia, b"hdlr")?;
    if hdlr.len() < 12 || &hdlr[8..12] != b"vide" {
        return None;
    }
    let mdhd = child(mdia, b"mdhd")?;
    tr.timescale = if mdhd[0] == 1 { be32(mdhd, 20) } else { be32(mdhd, 12) };
    let stbl = child(child(mdia, b"minf")?, b"stbl")?;
    let stsd = child(stbl, b"stsd")?;
    // stsd: version/flags(4) count(4) then sample entries
    let entries = &stsd[8..];
    let (ty, s, e) = *boxes(entries).first()?;
    if &ty != b"avc1" && &ty != b"avc3" {
        return None;
    }
    let ent = &entries[s..e];
    // VisualSampleEntry: 6 reserved + 2 dref + 16 pre + w(2) h(2) ... total 78 bytes
    tr.width = be16(ent, 24) as u32;
    tr.height = be16(ent, 26) as u32;
    let avcc = child(&ent[78..], b"avcC")?;
    tr.nal_len = ((avcc[4] & 3) + 1) as usize;
    let mut i = 5;
    let nsps = (avcc[i] & 0x1f) as usize;
    i += 1;
    for _ in 0..nsps {
        let l = be16(avcc, i) as usize;
        tr.sps.push(avcc[i + 2..i + 2 + l].to_vec());
        i += 2 + l;
    }
    let npps = avcc[i] as usize;
    i += 1;
    for _ in 0..npps {
        let l = be16(avcc, i) as usize;
        tr.pps.push(avcc[i + 2..i + 2 + l].to_vec());
        i += 2 + l;
    }
    let mut st = Stbl { sizes: vec![], chunk_offs: vec![], stsc: vec![], stts: vec![], ctts: vec![], stss: None };
    if let Some(b) = child(stbl, b"stsz") {
        let fixed = be32(b, 4);
        let n = be32(b, 8) as usize;
        st.sizes = if fixed != 0 { vec![fixed; n] } else { (0..n).map(|k| be32(b, 12 + 4 * k)).collect() };
    }
    if let Some(b) = child(stbl, b"stco") {
        st.chunk_offs = (0..be32(b, 4) as usize).map(|k| be32(b, 8 + 4 * k) as u64).collect();
    } else if let Some(b) = child(stbl, b"co64") {
        st.chunk_offs = (0..be32(b, 4) as usize).map(|k| be64(b, 8 + 8 * k)).collect();
    }
    if let Some(b) = child(stbl, b"stsc") {
        st.stsc = (0..be32(b, 4) as usize).map(|k| (be32(b, 8 + 12 * k), be32(b, 12 + 12 * k))).collect();
    }
    if let Some(b) = child(stbl, b"stts") {
        st.stts = (0..be32(b, 4) as usize).map(|k| (be32(b, 8 + 8 * k), be32(b, 12 + 8 * k))).collect();
    }
    if let Some(b) = child(stbl, b"ctts") {
        st.ctts = (0..be32(b, 4) as usize).map(|k| (be32(b, 8 + 8 * k), be32(b, 12 + 8 * k) as i32)).collect();
    }
    if let Some(b) = child(stbl, b"stss") {
        st.stss = Some((0..be32(b, 4) as usize).map(|k| be32(b, 8 + 4 * k)).collect());
    }
    Some(st)
}

fn table_samples(st: &Stbl, ts: f64) -> Vec<Sample> {
    let n = st.sizes.len();
    let mut out = Vec::with_capacity(n);
    // offsets via stsc
    let mut offs = Vec::with_capacity(n);
    let nch = st.chunk_offs.len();
    let mut si = 0;
    for (ci, off) in st.chunk_offs.iter().enumerate() {
        let c1 = ci as u32 + 1;
        let per = st.stsc.iter().rev().find(|(first, _)| *first <= c1).map(|x| x.1).unwrap_or(1);
        let mut o = *off;
        for _ in 0..per {
            if si >= n {
                break;
            }
            offs.push(o);
            o += st.sizes[si] as u64;
            si += 1;
        }
        let _ = nch;
    }
    let mut dts = 0u64;
    let mut durs = st.stts.iter().flat_map(|(c, d)| std::iter::repeat_n(*d, *c as usize));
    let mut cts = st.ctts.iter().flat_map(|(c, o)| std::iter::repeat_n(*o, *c as usize));
    for k in 0..n.min(offs.len()) {
        let d = durs.next().unwrap_or(0);
        let c = cts.next().unwrap_or(0);
        let sync = st.stss.as_ref().is_none_or(|s| s.binary_search(&(k as u32 + 1)).is_ok());
        out.push(Sample {
            offset: offs[k],
            size: st.sizes[k],
            dts_ms: dts as f64 * 1000. / ts,
            pts_ms: (dts as i64 + c as i64) as f64 * 1000. / ts,
            sync,
        });
        dts += d as u64;
    }
    out
}

/// Samples of one `moof` (its file offset `moof_at`).
fn frag_samples(moof: &[u8], moof_at: u64, ts: f64, trex: (u32, u32, u32), out: &mut Vec<Sample>, next_dts: &mut u64) {
    for (ty, s, e) in boxes(moof) {
        if &ty != b"traf" {
            continue;
        }
        let traf = &moof[s..e];
        let Some(tfhd) = child(traf, b"tfhd") else { continue };
        let fl = be32(tfhd, 0) & 0xff_ffff;
        let mut i = 8;
        let mut base = moof_at;
        if fl & 1 != 0 {
            base = be64(tfhd, i);
            i += 8;
        }
        if fl & 2 != 0 {
            i += 4;
        }
        let (mut ddur, mut dsize, mut dflags) = trex;
        if fl & 8 != 0 {
            ddur = be32(tfhd, i);
            i += 4;
        }
        if fl & 0x10 != 0 {
            dsize = be32(tfhd, i);
            i += 4;
        }
        if fl & 0x20 != 0 {
            dflags = be32(tfhd, i);
        }
        if let Some(tfdt) = child(traf, b"tfdt") {
            *next_dts = if tfdt[0] == 1 { be64(tfdt, 4) } else { be32(tfdt, 4) as u64 };
        }
        for (ty2, s2, e2) in boxes(traf) {
            if &ty2 != b"trun" {
                continue;
            }
            let t = &traf[s2..e2];
            let ver = t[0];
            let tf = be32(t, 0) & 0xff_ffff;
            let n = be32(t, 4) as usize;
            let mut j = 8;
            let mut off = base;
            if tf & 1 != 0 {
                off = (base as i64 + be32(t, j) as i32 as i64) as u64;
                j += 4;
            }
            let mut first_flags = None;
            if tf & 4 != 0 {
                first_flags = Some(be32(t, j));
                j += 4;
            }
            for k in 0..n {
                let mut dur = ddur;
                let mut size = dsize;
                let mut flags = if k == 0 { first_flags.unwrap_or(dflags) } else { dflags };
                let mut cto: i64 = 0;
                if tf & 0x100 != 0 {
                    dur = be32(t, j);
                    j += 4;
                }
                if tf & 0x200 != 0 {
                    size = be32(t, j);
                    j += 4;
                }
                if tf & 0x400 != 0 {
                    flags = be32(t, j);
                    j += 4;
                }
                if tf & 0x800 != 0 {
                    cto = if ver == 0 { be32(t, j) as i64 } else { be32(t, j) as i32 as i64 };
                    j += 4;
                }
                let sync = flags & 0x0001_0000 == 0;
                out.push(Sample {
                    offset: off,
                    size,
                    dts_ms: *next_dts as f64 * 1000. / ts,
                    pts_ms: (*next_dts as i64 + cto) as f64 * 1000. / ts,
                    sync,
                });
                off += size as u64;
                *next_dts += dur as u64;
            }
        }
    }
}

/// Read the H.264 track of `f`.
pub fn open<R: Read + Seek>(f: &mut R) -> Option<Track> {
    let len = f.seek(SeekFrom::End(0)).ok()?;
    let mut tr = Track::default();
    let mut stbl = None;
    let mut trex = (0, 0, 0);
    let mut pos = 0u64;
    let mut frags = vec![];
    let mut next_dts = 0u64;
    while pos + 8 <= len {
        f.seek(SeekFrom::Start(pos)).ok()?;
        let mut h = [0u8; 16];
        f.read_exact(&mut h[..8]).ok()?;
        let mut size = be32(&h, 0) as u64;
        let ty = [h[4], h[5], h[6], h[7]];
        let mut hdr = 8;
        if size == 1 {
            f.read_exact(&mut h[8..16]).ok()?;
            size = be64(&h, 8);
            hdr = 16;
        } else if size == 0 {
            size = len - pos;
        }
        if size < hdr {
            break;
        }
        if &ty == b"moov" || &ty == b"moof" {
            let mut b = vec![0u8; (size - hdr) as usize];
            f.read_exact(&mut b).ok()?;
            if &ty == b"moov" {
                for (t, s, e) in boxes(&b) {
                    if &t == b"trak" && stbl.is_none() {
                        let mut cand = Track::default();
                        if let Some(st) = parse_trak(&b[s..e], &mut cand) {
                            tr = cand;
                            stbl = Some(st);
                        }
                    }
                    if &t == b"mvex" {
                        if let Some(x) = child(&b[s..e], b"trex") {
                            trex = (be32(x, 12), be32(x, 16), be32(x, 20));
                        }
                    }
                }
            } else if stbl.is_some() {
                frags.push((pos, b));
            }
        }
        pos += size;
    }
    let st = stbl?;
    let ts = tr.timescale.max(1) as f64;
    tr.samples = table_samples(&st, ts);
    for (at, b) in &frags {
        frag_samples(b, *at, ts, trex, &mut tr.samples, &mut next_dts);
    }
    // Presentation starts at the first frame (what an edit list usually says).
    let p0 = tr.samples.iter().map(|s| s.pts_ms).fold(f64::INFINITY, f64::min);
    if p0.is_finite() {
        for s in &mut tr.samples {
            s.pts_ms -= p0;
        }
    }
    (!tr.samples.is_empty()).then_some(tr)
}

/// One sample as Annex B (start codes), with SPS/PPS before keyframes.
pub fn annexb<R: Read + Seek>(f: &mut R, tr: &Track, s: &Sample) -> Option<Vec<u8>> {
    let mut b = vec![0u8; s.size as usize];
    f.seek(SeekFrom::Start(s.offset)).ok()?;
    f.read_exact(&mut b).ok()?;
    let mut o = Vec::with_capacity(b.len() + 64);
    if s.sync {
        for p in tr.sps.iter().chain(tr.pps.iter()) {
            o.extend_from_slice(&[0, 0, 0, 1]);
            o.extend_from_slice(p);
        }
    }
    let nl = tr.nal_len;
    let mut k = 0;
    while k + nl <= b.len() {
        let mut l = 0usize;
        for x in &b[k..k + nl] {
            l = (l << 8) | *x as usize;
        }
        k += nl;
        let end = (k + l).min(b.len());
        o.extend_from_slice(&[0, 0, 0, 1]);
        o.extend_from_slice(&b[k..end]);
        k = end;
    }
    Some(o)
}
