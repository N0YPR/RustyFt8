// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! PSKReporter's upload format: IPFIX (RFC 7011) with PSKReporter's enterprise-specific fields.
//!
//! A port of WSJT-X's `Network/PSKReporterIPFIX.cpp` (Edson Pereira PY2SDR, Bill Somerville
//! G4WJS; GPLv3), byte for byte: the same templates, field order, size limits and padding.
//!
//! A packet is an IPFIX message holding, in order: the two template sets (when they are being
//! (re)sent), a receiver set (who is reporting), and a sender set (the stations heard).
//! Packets are kept to 952 bytes so a UDP datagram is never fragmented.

/// Largest IPFIX payload for UDP: a 1000-byte IP packet less IPv6 and UDP headers.
pub const MAX_UDP_PAYLOAD: usize = 1000 - 40 - 8;

const CALLSIGN_LIMIT: usize = 32;
const LOCATOR_LIMIT: usize = 16;
const MODE_LIMIT: usize = 16;
const PROGRAM_INFO_LIMIT: usize = 80;
const ANTENNA_LIMIT: usize = 128;
const RIG_INFORMATION_LIMIT: usize = 128;

/// PSKReporter's IANA private enterprise number.
const PEN: u32 = 30351;
const SENDER_TEMPLATE_ID: u16 = 0x50e3;
const RECEIVER_TEMPLATE_ID: u16 = 0x50e2;

/// The reporting station.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Receiver {
    pub callsign: String,
    pub locator: String,
    /// Decoding software, e.g. `RustyFT8 0.1.0`.
    pub program_info: String,
    pub antenna: String,
    pub rig_information: String,
}

/// One station heard.
#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    pub callsign: String,
    pub locator: String,
    pub snr: i32,
    /// RF frequency, Hz (dial plus audio offset).
    pub frequency: u64,
    pub mode: String,
    /// Unix seconds.
    pub time: u32,
}

/// One packet, and how many spots it carries (the sequence number advances by that much).
#[derive(Clone, Debug, PartialEq)]
pub struct Packet {
    pub payload: Vec<u8>,
    pub spot_count: u32,
}

fn pad_len(len: usize) -> usize {
    (4 - len % 4) % 4
}

/// UTF-8 of `value`, cut to at most `max` bytes without splitting a character.
fn bounded_utf8(value: &str, max: usize) -> &[u8] {
    if value.len() <= max {
        return value.as_bytes();
    }
    let mut end = max;
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    &value.as_bytes()[..end]
}

fn put_str(out: &mut Vec<u8>, value: &str, max: usize) {
    let b = bounded_utf8(value, max);
    out.push(b.len() as u8);
    out.extend_from_slice(b);
}

/// Pad `buf` to a multiple of 4 and write its length (u16) at `offset`.
fn set_length(buf: &mut Vec<u8>, offset: usize) {
    buf.resize(buf.len() + pad_len(buf.len()), 0);
    let len = (buf.len() as u16).to_be_bytes();
    buf[offset..offset + 2].copy_from_slice(&len);
}

fn u16s(out: &mut Vec<u8>, vals: &[u16]) {
    for v in vals {
        out.extend_from_slice(&v.to_be_bytes());
    }
}

/// An enterprise field specifier: id with the enterprise bit, length (0xffff = variable), PEN.
fn field(out: &mut Vec<u8>, id: u16, len: u16) {
    u16s(out, &[0x8000 + id, len]);
    out.extend_from_slice(&PEN.to_be_bytes());
}

/// The sender template and the receiver options template.
fn descriptor_sets() -> Vec<u8> {
    let mut sets = Vec::new();
    // Sender information: callsign, frequency, SNR, mode, locator, information source, time.
    let mut d = Vec::new();
    u16s(&mut d, &[2, 0, SENDER_TEMPLATE_ID, 7]);
    field(&mut d, 1, 0xffff); // senderCallsign
    field(&mut d, 5, 5); // frequency, 5-byte unsigned
    field(&mut d, 6, 1); // sNR
    field(&mut d, 10, 0xffff); // mode
    field(&mut d, 3, 0xffff); // senderLocator
    field(&mut d, 11, 1); // informationSource
    u16s(&mut d, &[150, 4]); // dateTimeSeconds (IANA)
    set_length(&mut d, 2);
    sets.extend(d);
    // Receiver information options template; receiverCallsign is its single scope field.
    let mut d = Vec::new();
    u16s(&mut d, &[3, 0, RECEIVER_TEMPLATE_ID, 5, 1]);
    field(&mut d, 2, 0xffff); // receiverCallsign (scope)
    field(&mut d, 4, 0xffff); // receiverLocator
    field(&mut d, 8, 0xffff); // decodingSoftware
    field(&mut d, 9, 0xffff); // antennaInformation
    field(&mut d, 13, 0xffff); // rigInformation
    set_length(&mut d, 2);
    sets.extend(d);
    sets
}

fn receiver_set(r: &Receiver) -> Vec<u8> {
    let mut d = Vec::new();
    u16s(&mut d, &[RECEIVER_TEMPLATE_ID, 0]);
    put_str(&mut d, &r.callsign, CALLSIGN_LIMIT);
    put_str(&mut d, &r.locator, LOCATOR_LIMIT);
    put_str(&mut d, &r.program_info, PROGRAM_INFO_LIMIT);
    put_str(&mut d, &r.antenna, ANTENNA_LIMIT);
    put_str(&mut d, &r.rig_information, RIG_INFORMATION_LIMIT);
    set_length(&mut d, 2);
    d
}

fn spot_record(s: &Spot) -> Vec<u8> {
    let mut d = Vec::new();
    put_str(&mut d, &s.callsign, CALLSIGN_LIMIT);
    d.push(((s.frequency >> 32) & 0xff) as u8);
    d.extend_from_slice(&((s.frequency & 0xffff_ffff) as u32).to_be_bytes());
    d.push(s.snr.clamp(-128, 127) as i8 as u8);
    put_str(&mut d, &s.mode, MODE_LIMIT);
    put_str(&mut d, &s.locator, LOCATOR_LIMIT);
    d.push(1); // informationSource: automatically extracted
    d.extend_from_slice(&s.time.to_be_bytes());
    d
}

fn sender_set_len(record_bytes: usize) -> usize {
    let len = 4 + record_bytes;
    len + pad_len(len)
}

fn message_len(set_bytes: usize) -> usize {
    let len = 4 + 12 + set_bytes;
    len + pad_len(len)
}

fn sender_set(records: &[Vec<u8>]) -> Vec<u8> {
    let mut d = Vec::new();
    u16s(&mut d, &[SENDER_TEMPLATE_ID, 0]);
    for r in records {
        d.extend_from_slice(r);
    }
    set_length(&mut d, 2);
    d
}

fn message(sets: &[u8], sequence: u32, observation_id: u32, export_time: u32) -> Vec<u8> {
    let mut d = Vec::new();
    u16s(&mut d, &[10, 0]); // IPFIX version 10, length filled in below
    d.extend_from_slice(&export_time.to_be_bytes());
    d.extend_from_slice(&sequence.to_be_bytes());
    d.extend_from_slice(&observation_id.to_be_bytes());
    d.extend_from_slice(sets);
    set_length(&mut d, 2);
    d
}

/// Build the packets for `spots`, split to fit `max_payload` bytes. Templates go in the first
/// packet only, when `include_descriptors`; every packet carries the receiver set.
pub fn build_packets(
    receiver: &Receiver,
    spots: &[Spot],
    include_descriptors: bool,
    mut sequence: u32,
    observation_id: u32,
    export_time: u32,
    max_payload: usize,
) -> Vec<Packet> {
    let mut first = if include_descriptors { descriptor_sets() } else { Vec::new() };
    let receiver = receiver_set(receiver);
    first.extend_from_slice(&receiver);
    if spots.is_empty() {
        return vec![Packet { payload: message(&first, sequence, observation_id, export_time), spot_count: 0 }];
    }
    let mut packets = Vec::new();
    let (mut records, mut bytes) = (Vec::new(), 0usize);
    let mut base = first;
    for s in spots {
        let rec = spot_record(s);
        if !records.is_empty() && message_len(base.len() + sender_set_len(bytes + rec.len())) > max_payload {
            let mut sets = base.clone();
            sets.extend(sender_set(&records));
            packets.push(Packet { payload: message(&sets, sequence, observation_id, export_time), spot_count: records.len() as u32 });
            sequence += records.len() as u32;
            records.clear();
            bytes = 0;
            base = receiver.clone(); // follow-on packets repeat the receiver, not the templates
        }
        bytes += rec.len();
        records.push(rec);
    }
    let mut sets = base;
    sets.extend(sender_set(&records));
    packets.push(Packet { payload: message(&sets, sequence, observation_id, export_time), spot_count: records.len() as u32 });
    packets
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u16_at(b: &[u8], i: usize) -> u16 {
        u16::from_be_bytes([b[i], b[i + 1]])
    }

    fn receiver() -> Receiver {
        Receiver { callsign: "N0YPR".into(), locator: "DN70".into(), program_info: "RustyFT8 0.1.0".into(), ..Receiver::default() }
    }

    fn spot(call: &str) -> Spot {
        Spot { callsign: call.into(), locator: "FN42".into(), snr: -12, frequency: 14_075_234, mode: "FT8".into(), time: 1_766_448_030 }
    }

    /// Walk a message's sets, returning (set id, set length) for each, checking the lengths add up.
    fn sets(p: &[u8]) -> Vec<(u16, u16)> {
        assert_eq!(u16_at(p, 0), 10, "IPFIX version");
        assert_eq!(u16_at(p, 2) as usize, p.len(), "message length");
        assert_eq!(p.len() % 4, 0, "padded");
        let mut out = Vec::new();
        let mut i = 16;
        while i < p.len() {
            let (id, len) = (u16_at(p, i), u16_at(p, i + 2));
            assert!(len >= 4 && len as usize % 4 == 0, "set {id:#x} length {len}");
            out.push((id, len));
            i += len as usize;
        }
        assert_eq!(i, p.len(), "sets fill the message exactly");
        out
    }

    #[test]
    fn a_packet_with_templates_receiver_and_spots() {
        let p = build_packets(&receiver(), &[spot("K1ABC"), spot("W9XYZ")], true, 7, 0xdeadbeef, 1_766_448_100, MAX_UDP_PAYLOAD);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].spot_count, 2);
        let b = &p[0].payload;
        assert_eq!(u32::from_be_bytes(b[4..8].try_into().unwrap()), 1_766_448_100, "export time");
        assert_eq!(u32::from_be_bytes(b[8..12].try_into().unwrap()), 7, "sequence");
        assert_eq!(u32::from_be_bytes(b[12..16].try_into().unwrap()), 0xdeadbeef, "observation id");
        let ids: Vec<u16> = sets(b).iter().map(|s| s.0).collect();
        assert_eq!(ids, [2, 3, RECEIVER_TEMPLATE_ID, SENDER_TEMPLATE_ID], "template, options template, receiver, senders");
        // The sender template: 7 fields, the first being enterprise field 1 (senderCallsign).
        assert_eq!((u16_at(b, 20), u16_at(b, 22)), (SENDER_TEMPLATE_ID, 7));
        assert_eq!((u16_at(b, 24), u16_at(b, 26)), (0x8001, 0xffff));
    }

    #[test]
    fn a_spot_record_is_laid_out_as_the_template_says() {
        let r = spot_record(&Spot { frequency: 0x01_0203_0405, snr: -12, ..spot("K1ABC") });
        let mut want = vec![5u8];
        want.extend(b"K1ABC");
        want.extend([0x01, 0x02, 0x03, 0x04, 0x05]); // 5-byte frequency, big-endian
        want.push((-12i8) as u8);
        want.push(3);
        want.extend(b"FT8");
        want.push(4);
        want.extend(b"FN42");
        want.push(1);
        want.extend(1_766_448_030u32.to_be_bytes());
        assert_eq!(r, want);
    }

    #[test]
    fn no_spots_still_reports_the_receiver_and_long_text_is_cut_cleanly() {
        let p = build_packets(&receiver(), &[], false, 0, 1, 2, MAX_UDP_PAYLOAD);
        assert_eq!(p.len(), 1);
        assert_eq!(sets(&p[0].payload), [(RECEIVER_TEMPLATE_ID, 32)]);
        assert_eq!(bounded_utf8("ÅÅÅ", 3), "Å".as_bytes(), "never splits a character");
        assert_eq!(bounded_utf8(&"X".repeat(40), CALLSIGN_LIMIT).len(), 32);
    }

    #[test]
    fn many_spots_split_into_packets_that_fit() {
        let spots: Vec<Spot> = (0..200).map(|i| spot(&format!("K{i}ABC"))).collect();
        let p = build_packets(&receiver(), &spots, true, 100, 1, 2, MAX_UDP_PAYLOAD);
        assert!(p.len() > 1);
        assert_eq!(p.iter().map(|x| x.spot_count).sum::<u32>(), 200);
        let mut seq = 100;
        for (i, pk) in p.iter().enumerate() {
            assert!(pk.payload.len() <= MAX_UDP_PAYLOAD);
            assert_eq!(u32::from_be_bytes(pk.payload[8..12].try_into().unwrap()), seq, "sequence advances by spots sent");
            seq += pk.spot_count;
            let ids: Vec<u16> = sets(&pk.payload).iter().map(|s| s.0).collect();
            let want: &[u16] = if i == 0 { &[2, 3, RECEIVER_TEMPLATE_ID, SENDER_TEMPLATE_ID] } else { &[RECEIVER_TEMPLATE_ID, SENDER_TEMPLATE_ID] };
            assert_eq!(ids, want, "templates only in the first");
        }
    }
}
