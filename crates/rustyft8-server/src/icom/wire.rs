// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! The bytes of Icom's network protocol: packet layouts, builders and parsers. Nothing here
//! touches a socket, so all of it is tested directly.
//!
//! Every packet starts with the same 16-byte header:
//!
//! | bytes | field |
//! |---|---|
//! | 0..4 | total length, little-endian |
//! | 4..6 | type, little-endian |
//! | 6..8 | sequence number, little-endian |
//! | 8..12 | sender's session id, big-endian |
//! | 12..16 | receiver's session id, big-endian |
//!
//! Type 0 packets are "tracked": the receiver can ask for one again by its sequence number.
//! The other types are the link's housekeeping (handshake, pings, retransmit requests).

/// Length of the common header.
pub const HEADER: usize = 16;

/// Packet types (bytes 4..6).
pub mod kind {
    /// Data, or an idle keep-alive when only the header is sent; tracked.
    pub const DATA: u16 = 0x00;
    /// Please send these sequence numbers again.
    pub const RETRANSMIT: u16 = 0x01;
    /// Handshake: are you there?
    pub const ARE_YOU_THERE: u16 = 0x03;
    /// Handshake: I am here (carries the radio's session id).
    pub const I_AM_HERE: u16 = 0x04;
    /// Goodbye.
    pub const DISCONNECT: u16 = 0x05;
    /// Handshake: are you ready? / ready.
    pub const ARE_YOU_READY: u16 = 0x06;
    /// Ping, both ways.
    pub const PING: u16 = 0x07;
}

/// The session ids of one link: ours and the radio's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ids {
    pub local: u32,
    pub remote: u32,
}

/// A parsed header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub len: u32,
    pub kind: u16,
    pub seq: u16,
    pub sender: u32,
    pub receiver: u32,
}

impl Header {
    pub fn parse(p: &[u8]) -> Option<Header> {
        if p.len() < HEADER {
            return None;
        }
        Some(Header {
            len: u32::from_le_bytes(p[0..4].try_into().unwrap()),
            kind: u16::from_le_bytes(p[4..6].try_into().unwrap()),
            seq: u16::from_le_bytes(p[6..8].try_into().unwrap()),
            sender: u32::from_be_bytes(p[8..12].try_into().unwrap()),
            receiver: u32::from_be_bytes(p[12..16].try_into().unwrap()),
        })
    }
}

/// A packet of `len` bytes, zeroed, with its header filled in.
pub fn packet(len: usize, kind: u16, seq: u16, ids: Ids) -> Vec<u8> {
    let mut p = vec![0u8; len];
    p[0..4].copy_from_slice(&(len as u32).to_le_bytes());
    p[4..6].copy_from_slice(&kind.to_le_bytes());
    p[6..8].copy_from_slice(&seq.to_le_bytes());
    p[8..12].copy_from_slice(&ids.local.to_be_bytes());
    p[12..16].copy_from_slice(&ids.remote.to_be_bytes());
    p
}

/// Write a tracked packet's sequence number (sent packets are numbered as they go out).
pub fn set_seq(p: &mut [u8], seq: u16) {
    p[6..8].copy_from_slice(&seq.to_le_bytes());
}

/// Our session id on a link: the low half of our IPv4 address and our UDP port, which is
/// how the radio expects it to be built.
pub fn local_id(addr: std::net::SocketAddr) -> u32 {
    let ip = match addr.ip() {
        std::net::IpAddr::V4(v4) => v4.octets(),
        std::net::IpAddr::V6(v6) => {
            let o = v6.octets();
            [o[12], o[13], o[14], o[15]]
        }
    };
    (ip[2] as u32) << 24 | (ip[3] as u32) << 16 | addr.port() as u32
}

/// A bare header-only packet of `kind`: the handshake, idle and goodbye packets.
pub fn control(kind: u16, seq: u16, ids: Ids) -> Vec<u8> {
    packet(HEADER, kind, seq, ids)
}

/// An idle keep-alive (header only, type 0).
pub fn is_idle(p: &[u8]) -> bool {
    p.len() == HEADER && Header::parse(p).is_some_and(|h| h.kind == kind::DATA)
}

/// The sequence numbers a retransmit request asks for: one (16 bytes), or ranges after the
/// header as little-endian (first, last) pairs.
pub fn retransmit_request(p: &[u8]) -> Option<Vec<u16>> {
    let h = Header::parse(p)?;
    if h.kind != kind::RETRANSMIT {
        return None;
    }
    if p.len() == HEADER {
        return Some(vec![h.seq]);
    }
    let mut out = Vec::new();
    for pair in p[HEADER..].chunks_exact(4) {
        let first = u16::from_le_bytes([pair[0], pair[1]]);
        let last = u16::from_le_bytes([pair[2], pair[3]]);
        let mut s = first;
        // A range is short (a few lost packets); refuse anything that looks like garbage.
        for _ in 0..64 {
            out.push(s);
            if s == last {
                break;
            }
            s = s.wrapping_add(1);
        }
    }
    Some(out)
}

/// Ask for `seqs` again: a single-packet request, or one range request.
pub fn build_retransmit(first: u16, last: u16, ids: Ids) -> Vec<u8> {
    if first == last {
        return control(kind::RETRANSMIT, first, ids);
    }
    let mut p = packet(HEADER + 4, kind::RETRANSMIT, 0, ids);
    p[16..18].copy_from_slice(&first.to_le_bytes());
    p[18..20].copy_from_slice(&last.to_le_bytes());
    p
}

// ---- pings --------------------------------------------------------------------------------

/// Ping packets are 21 bytes: the header, a reply flag, and four bytes the reply echoes.
pub const PING_LEN: usize = 21;

/// A ping: ours (`reply` false, with a fresh `token`) or our answer to the radio's.
pub fn ping(seq: u16, ids: Ids, reply: bool, token: [u8; 4]) -> Vec<u8> {
    let mut p = packet(PING_LEN, kind::PING, seq, ids);
    p[16] = reply as u8;
    p[17..21].copy_from_slice(&token);
    p
}

/// A ping the radio sent: `Some((seq, token, is_reply))`. Its first byte is not always the
/// length, so only the type is checked.
pub fn parse_ping(p: &[u8]) -> Option<(u16, [u8; 4], bool)> {
    if p.len() != PING_LEN || p[1..6] != [0, 0, 0, kind::PING as u8, 0] {
        return None;
    }
    let seq = u16::from_le_bytes([p[6], p[7]]);
    Some((seq, p[17..21].try_into().unwrap(), p[16] != 0))
}

// ---- credentials --------------------------------------------------------------------------

/// The substitution the radio uses for user names and passwords in the login: printable
/// ASCII (32..=126) to printable ASCII, after adding the character's position.
const SUBSTITUTE: [u8; 95] = [
    0x47, 0x5d, 0x4c, 0x42, 0x66, 0x20, 0x23, 0x46, 0x4e, 0x57, // 32..
    0x45, 0x3d, 0x67, 0x76, 0x60, 0x41, 0x62, 0x39, 0x59, 0x2d, // 42..
    0x68, 0x7e, 0x7c, 0x65, 0x7d, 0x49, 0x29, 0x72, 0x73, 0x78, // 52..
    0x21, 0x6e, 0x5a, 0x5e, 0x4a, 0x3e, 0x71, 0x2c, 0x2a, 0x54, // 62..
    0x3c, 0x3a, 0x63, 0x4f, 0x43, 0x75, 0x27, 0x79, 0x5b, 0x35, // 72..
    0x70, 0x48, 0x6b, 0x56, 0x6f, 0x34, 0x32, 0x6c, 0x30, 0x61, // 82..
    0x6d, 0x7b, 0x2f, 0x4b, 0x64, 0x38, 0x2b, 0x2e, 0x50, 0x40, // 92..
    0x3f, 0x55, 0x33, 0x37, 0x25, 0x77, 0x24, 0x26, 0x74, 0x6a, // 102..
    0x28, 0x53, 0x4d, 0x69, 0x22, 0x5c, 0x44, 0x31, 0x36, 0x58, // 112..
    0x3b, 0x7a, 0x51, 0x5f, 0x52, // 122..126
];

/// A user name or password as the login carries it: 16 bytes, zero padded (longer is cut).
pub fn encode_credential(s: &str) -> [u8; 16] {
    let mut out = [0u8; 16];
    for (i, b) in s.bytes().take(16).enumerate() {
        let mut p = b as usize + i;
        if p > 126 {
            p = 32 + p % 127;
        }
        out[i] = if p >= 32 { SUBSTITUTE[p - 32] } else { 0 };
    }
    out
}

// ---- the control link: logging in and opening the other two links --------------------------

/// What our login, token and stream-request packets share after the header: a payload length
/// at 16..20 (big-endian), request/reply and request type, an inner sequence number and the
/// token the radio issued.
fn inner(p: &mut [u8], request: u8, inner_seq: u16, token: &[u8; 6]) {
    let payload = (p.len() - HEADER) as u32;
    p[16..20].copy_from_slice(&payload.to_be_bytes());
    p[20] = 0x01; // a request
    p[21] = request;
    p[23..25].copy_from_slice(&inner_seq.to_le_bytes());
    p[26..32].copy_from_slice(token);
}

/// Name we log in as (shown in the radio's list of connected clients).
pub const CLIENT_NAME: &str = "rustyft8";

/// The login (128 bytes). `token_request` is two random bytes the radio echoes in the token
/// it issues.
pub fn login(ids: Ids, inner_seq: u16, token_request: [u8; 2], user: &str, password: &str) -> Vec<u8> {
    let mut p = packet(0x80, kind::DATA, 0, ids);
    inner(&mut p, 0x00, inner_seq, &[token_request[0], token_request[1], 0, 0, 0, 0]);
    p[64..80].copy_from_slice(&encode_credential(user));
    p[80..96].copy_from_slice(&encode_credential(password));
    let name = CLIENT_NAME.as_bytes();
    p[96..96 + name.len()].copy_from_slice(name);
    p
}

/// The radio's answer to a login (96 bytes): the token, or `Err` for a wrong user name or
/// password.
pub fn parse_login_reply(p: &[u8]) -> Option<Result<[u8; 6], ()>> {
    if p.len() != 0x60 || Header::parse(p)?.kind != kind::DATA {
        return None;
    }
    if p[48..52] == [0xff, 0xff, 0xff, 0xfe] {
        return Some(Err(()));
    }
    Some(Ok(p[26..32].try_into().unwrap()))
}

/// What a token packet asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenOp {
    /// Confirm the token just issued (right after the login).
    Confirm = 0x02,
    /// Keep it alive (and once more after the confirmation); the radio expects this every minute.
    Renew = 0x05,
    /// Give it up, when disconnecting.
    Remove = 0x01,
}

/// A token packet (64 bytes).
pub fn token(ids: Ids, inner_seq: u16, token: &[u8; 6], op: TokenOp) -> Vec<u8> {
    let mut p = packet(0x40, kind::DATA, 0, ids);
    inner(&mut p, op as u8, inner_seq, token);
    p
}

/// The radio's answer to a token renewal (64 bytes, request type 0x05).
pub fn is_token_renewed(p: &[u8]) -> bool {
    p.len() == 0x40 && Header::parse(p).is_some_and(|h| h.kind == kind::DATA) && p[20] == 0x02 && p[21] == TokenOp::Renew as u8
}

/// What the radio says about itself after the login: a 66-byte header with the number of
/// radios at 64..66 (big-endian), then 102 bytes for each. A radio describes only itself; a
/// server on a PC (Icom's Remote Utility, wfview) can list several.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Capabilities {
    /// Identifies the radio in the stream request.
    pub guid: [u8; 16],
    /// Model, e.g. "IC-705".
    pub name: String,
    /// The radio's CI-V address (0xA4 for an IC-705).
    pub civ_address: u8,
}

pub fn parse_capabilities(p: &[u8]) -> Option<Vec<Capabilities>> {
    const HEAD: usize = 66;
    const RADIO: usize = 102;
    if p.len() < HEAD + RADIO || (p.len() - HEAD) % RADIO != 0 || Header::parse(p)?.kind != kind::DATA {
        return None;
    }
    let n = u16::from_be_bytes([p[64], p[65]]) as usize;
    if n == 0 || n != (p.len() - HEAD) / RADIO {
        return None;
    }
    Some(
        p[HEAD..]
            .chunks_exact(RADIO)
            .map(|r| Capabilities { guid: r[0..16].try_into().unwrap(), name: c_string(&r[16..48]), civ_address: r[82] })
            .collect(),
    )
}

/// The audio format asked for: 16-bit little-endian PCM, mono.
pub const CODEC_PCM16_MONO: u8 = 0x04;
/// Sample rate asked for, both ways. 48 kHz goes to and from the 12 kHz the decoder uses by a
/// factor of four.
pub const SAMPLE_RATE: u32 = 48_000;

/// What we want opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamRequest {
    pub user: String,
    pub civ_port: u16,
    pub audio_port: u16,
    /// How much transmit audio the radio buffers, milliseconds.
    pub tx_buffer_ms: u16,
}

/// Ask for the CI-V and audio links (144 bytes).
pub fn stream_request(ids: Ids, inner_seq: u16, token: &[u8; 6], caps: &Capabilities, r: &StreamRequest) -> Vec<u8> {
    let mut p = packet(0x90, kind::DATA, 0, ids);
    inner(&mut p, 0x03, inner_seq, token);
    p[32..48].copy_from_slice(&caps.guid);
    let name = caps.name.as_bytes();
    p[64..64 + name.len().min(32)].copy_from_slice(&name[..name.len().min(32)]);
    p[96..112].copy_from_slice(&encode_credential(&r.user));
    p[112] = 0x01; // receive audio
    p[113] = 0x01; // transmit audio
    p[114] = CODEC_PCM16_MONO;
    p[115] = CODEC_PCM16_MONO;
    p[116..120].copy_from_slice(&SAMPLE_RATE.to_be_bytes());
    p[120..124].copy_from_slice(&SAMPLE_RATE.to_be_bytes());
    p[124..128].copy_from_slice(&(r.civ_port as u32).to_be_bytes());
    p[128..132].copy_from_slice(&(r.audio_port as u32).to_be_bytes());
    p[132..136].copy_from_slice(&(r.tx_buffer_ms as u32).to_be_bytes());
    p[136] = 0x01;
    p
}

/// The radio has opened the links (144 bytes, success flag at 96). It may have changed the
/// session ids and token meanwhile, so they come back too.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamsOpened {
    pub ids: Ids,
    pub token: [u8; 6],
    pub name: String,
}

pub fn parse_streams_opened(p: &[u8]) -> Option<StreamsOpened> {
    let h = Header::parse(p)?;
    if p.len() != 0x90 || h.kind != kind::DATA || p[96] != 1 {
        return None;
    }
    Some(StreamsOpened {
        ids: Ids { local: h.receiver, remote: h.sender },
        token: p[26..32].try_into().unwrap(),
        name: c_string(&p[64..96]),
    })
}

/// The radio's status reports (80 bytes) that matter: it refused us, or dropped us.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Refused,
    Disconnected,
}

pub fn parse_status(p: &[u8]) -> Option<Status> {
    if p.len() != 0x50 || Header::parse(p)?.kind != kind::DATA {
        return None;
    }
    if p[48..51] == [0xff, 0xff, 0xff] {
        Some(Status::Refused)
    } else if p[48..51] == [0, 0, 0] && p[64] == 0x01 {
        Some(Status::Disconnected)
    } else {
        None
    }
}

fn c_string(b: &[u8]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).into_owned()
}

// ---- the CI-V link -------------------------------------------------------------------------

/// CI-V bytes for the radio (21-byte header, then the frame). `civ_seq` is the link's own
/// count of CI-V packets, big-endian, besides the tracked sequence number.
pub fn civ_data(ids: Ids, civ_seq: u16, frame: &[u8]) -> Vec<u8> {
    let mut p = packet(21 + frame.len(), kind::DATA, 0, ids);
    p[16] = 0xc1;
    p[17] = frame.len() as u8;
    p[19..21].copy_from_slice(&civ_seq.to_be_bytes());
    p[21..].copy_from_slice(frame);
    p
}

/// Open (or close) the CI-V link once it is connected.
pub fn civ_open(ids: Ids, civ_seq: u16, open: bool) -> Vec<u8> {
    let mut p = packet(22, kind::DATA, 0, ids);
    p[16] = 0xc0;
    p[17] = 0x01;
    p[19..21].copy_from_slice(&civ_seq.to_be_bytes());
    p[21] = if open { 0x05 } else { 0x00 };
    p
}

/// The CI-V bytes in a packet from the radio, if it carries any.
pub fn parse_civ(p: &[u8]) -> Option<&[u8]> {
    if p.len() < 22 || p[16] != 0xc1 || p[17] as usize != p.len() - 21 || Header::parse(p)?.kind != kind::DATA {
        return None;
    }
    Some(&p[21..])
}

// ---- the audio link ------------------------------------------------------------------------

/// Bytes of audio per packet, both ways. 20 ms of 48 kHz 16-bit audio (1920 bytes) goes as one
/// packet of each size.
pub const AUDIO_PARTS: [usize; 2] = [1364, 556];
/// Bytes of audio in 20 ms.
pub const AUDIO_FRAME: usize = 1920;

/// Transmit audio (24-byte header, then the samples). `audio_seq` counts audio packets,
/// big-endian, besides the tracked sequence number.
pub fn audio(ids: Ids, audio_seq: u16, pcm: &[u8]) -> Vec<u8> {
    let mut p = packet(24 + pcm.len(), kind::DATA, 0, ids);
    p[16] = 0x80;
    p[18..20].copy_from_slice(&audio_seq.to_be_bytes());
    p[22..24].copy_from_slice(&(pcm.len() as u16).to_be_bytes());
    p[24..].copy_from_slice(pcm);
    p
}

/// The audio in a packet from the radio (16-bit little-endian samples), if it carries any.
pub fn parse_audio(p: &[u8]) -> Option<&[u8]> {
    let h = Header::parse(p)?;
    if h.kind != kind::DATA || p.len() <= 24 || h.len as usize != p.len() || p[16] == 0xc1 {
        return None;
    }
    let n = u16::from_be_bytes([p[22], p[23]]) as usize;
    (n == p.len() - 24 && n % 2 == 0).then(|| &p[24..])
}

#[cfg(test)]
mod tests {
    use super::*;

    const IDS: Ids = Ids { local: 0xbed9_f263, remote: 0xe435_dd72 };

    #[test]
    fn header_round_trip() {
        let p = packet(16, kind::ARE_YOU_THERE, 0x1234, IDS);
        assert_eq!(&p[..8], &[0x10, 0, 0, 0, 0x03, 0x00, 0x34, 0x12]);
        assert_eq!(&p[8..16], &[0xbe, 0xd9, 0xf2, 0x63, 0xe4, 0x35, 0xdd, 0x72]);
        let h = Header::parse(&p).unwrap();
        assert_eq!((h.len, h.kind, h.seq, h.sender, h.receiver), (16, 3, 0x1234, IDS.local, IDS.remote));
    }

    #[test]
    fn local_id_is_the_low_half_of_the_address_and_the_port() {
        assert_eq!(local_id("192.168.3.7:50001".parse().unwrap()), 0x0307_c351);
    }

    #[test]
    fn pings_from_the_radio_are_recognised_and_answered() {
        // A ping as the radio sends it: first byte 0, reply flag 0.
        let theirs = [0x00, 0, 0, 0, 0x07, 0x00, 0x1c, 0x0e, 0xe4, 0x35, 0xdd, 0x72, 0xbe, 0xd9, 0xf2, 0x63, 0x00, 0x57, 0x2b, 0x12, 0x00];
        let (seq, token, reply) = parse_ping(&theirs).unwrap();
        assert_eq!((seq, token, reply), (0x0e1c, [0x57, 0x2b, 0x12, 0x00], false));
        let ours = ping(seq, IDS, true, token);
        assert_eq!(ours, [0x15, 0, 0, 0, 0x07, 0x00, 0x1c, 0x0e, 0xbe, 0xd9, 0xf2, 0x63, 0xe4, 0x35, 0xdd, 0x72, 0x01, 0x57, 0x2b, 0x12, 0x00]);
        assert!(parse_ping(&control(kind::DATA, 0, IDS)).is_none());
    }

    #[test]
    fn credentials_use_the_radios_substitution() {
        // The table maps printable ASCII onto itself, one to one.
        let mut seen = [false; 95];
        for &b in &SUBSTITUTE {
            assert!((32..=126).contains(&b));
            assert!(!seen[b as usize - 32], "{b:#x} twice");
            seen[b as usize - 32] = true;
        }
        // Position is added before the lookup, wrapping past '~'.
        assert_eq!(encode_credential("a")[0], SUBSTITUTE[(b'a' - 32) as usize]);
        assert_eq!(encode_credential("aa")[1], SUBSTITUTE[(b'a' + 1 - 32) as usize]);
        assert_eq!(encode_credential("~~")[1], SUBSTITUTE[(32 + 127 % 127) - 32]);
        assert_eq!(&encode_credential("ab")[2..], &[0u8; 14]);
        assert_eq!(encode_credential(&"x".repeat(40)).len(), 16);
    }

    #[test]
    fn login_layout() {
        let p = login(IDS, 0x0102, [0xaa, 0xbb], "admin", "secret");
        assert_eq!(p.len(), 128);
        assert_eq!(&p[..6], &[0x80, 0, 0, 0, 0, 0]);
        assert_eq!(&p[16..32], &[0, 0, 0, 0x70, 0x01, 0x00, 0x00, 0x02, 0x01, 0x00, 0xaa, 0xbb, 0, 0, 0, 0]);
        assert_eq!(&p[64..80], &encode_credential("admin"));
        assert_eq!(&p[80..96], &encode_credential("secret"));
        assert_eq!(&p[96..104], b"rustyft8");
    }

    #[test]
    fn login_reply_gives_the_token_or_a_refusal() {
        let mut r = packet(0x60, kind::DATA, 1, IDS);
        r[26..32].copy_from_slice(&[0xaa, 0xbb, 0x12, 0x82, 0x3b, 0xde]);
        assert_eq!(parse_login_reply(&r), Some(Ok([0xaa, 0xbb, 0x12, 0x82, 0x3b, 0xde])));
        r[48..52].copy_from_slice(&[0xff, 0xff, 0xff, 0xfe]);
        assert_eq!(parse_login_reply(&r), Some(Err(())));
        assert_eq!(parse_login_reply(&r[..64]), None);
    }

    #[test]
    fn token_packets() {
        let t = [1, 2, 3, 4, 5, 6];
        let p = token(IDS, 7, &t, TokenOp::Renew);
        assert_eq!(p.len(), 64);
        assert_eq!(&p[16..32], &[0, 0, 0, 0x30, 0x01, 0x05, 0x00, 0x07, 0x00, 0x00, 1, 2, 3, 4, 5, 6]);
        assert!(!is_token_renewed(&p), "our own request is not the radio's answer");
        // The radio answers with request/reply 0x02 and the same type.
        let mut answer = p.clone();
        answer[20] = 0x02;
        assert!(is_token_renewed(&answer));
        assert_eq!(token(IDS, 7, &t, TokenOp::Remove)[21], 0x01);
    }

    fn caps_packet() -> Vec<u8> {
        let mut p = packet(0xa8, kind::DATA, 2, IDS);
        for (i, b) in p[66..82].iter_mut().enumerate() {
            *b = i as u8 + 1;
        }
        p[82..88].copy_from_slice(b"IC-705");
        p[114..125].copy_from_slice(b"ICOM_VAUDIO");
        p[148] = 0xa4;
        p[65] = 1;
        p
    }

    #[test]
    fn a_server_can_list_several_radios() {
        let mut p = caps_packet();
        let mut second = vec![0u8; 102];
        second[16..23].copy_from_slice(b"IC-9700");
        second[82] = 0xa2;
        p.extend_from_slice(&second);
        let len = p.len() as u32;
        p[0..4].copy_from_slice(&len.to_le_bytes());
        p[65] = 2;
        let radios = parse_capabilities(&p).unwrap();
        assert_eq!(radios.iter().map(|r| (r.name.as_str(), r.civ_address)).collect::<Vec<_>>(), [("IC-705", 0xa4), ("IC-9700", 0xa2)]);
        p[65] = 3;
        assert_eq!(parse_capabilities(&p), None, "the count must match the entries");
        assert_eq!(parse_capabilities(&p[..100]), None);
    }

    #[test]
    fn capabilities_and_the_stream_request() {
        let caps = parse_capabilities(&caps_packet()).unwrap().remove(0);
        assert_eq!((caps.name.as_str(), caps.civ_address, caps.guid[0], caps.guid[15]), ("IC-705", 0xa4, 1, 16));
        let req = StreamRequest { user: "admin".into(), civ_port: 50002, audio_port: 50003, tx_buffer_ms: 300 };
        let p = stream_request(IDS, 3, &[9; 6], &caps, &req);
        assert_eq!(p.len(), 144);
        assert_eq!(&p[16..26], &[0, 0, 0, 0x80, 0x01, 0x03, 0x00, 0x03, 0x00, 0x00]);
        assert_eq!(&p[32..48], &caps.guid);
        assert_eq!(&p[64..72], b"IC-705\0\0");
        assert_eq!(&p[96..112], &encode_credential("admin"));
        assert_eq!(
            &p[112..144],
            &[
                0x01, 0x01, 0x04, 0x04, 0x00, 0x00, 0xbb, 0x80, 0x00, 0x00, 0xbb, 0x80, 0x00, 0x00, 0xc3, 0x52, //
                0x00, 0x00, 0xc3, 0x53, 0x00, 0x00, 0x01, 0x2c, 0x01, 0, 0, 0, 0, 0, 0, 0
            ]
        );
    }

    #[test]
    fn streams_opened_and_status() {
        let mut p = packet(0x90, kind::DATA, 0x19, Ids { local: 0xc65f_6f0c, remote: 0x5f8b_1e89 });
        p[26..32].copy_from_slice(&[0x31, 0x30, 0x31, 0x47, 0x39, 0x07]);
        p[64..70].copy_from_slice(b"IC-705");
        assert_eq!(parse_streams_opened(&p), None, "not until the success flag is set");
        p[96] = 1;
        let o = parse_streams_opened(&p).unwrap();
        assert_eq!(o.ids, Ids { local: 0x5f8b_1e89, remote: 0xc65f_6f0c }, "the radio's sender id is our remote");
        assert_eq!((o.name.as_str(), o.token[0]), ("IC-705", 0x31));

        let mut s = packet(0x50, kind::DATA, 3, IDS);
        assert_eq!(parse_status(&s), None);
        s[48..51].copy_from_slice(&[0xff; 3]);
        assert_eq!(parse_status(&s), Some(Status::Refused));
        s[48..51].copy_from_slice(&[0; 3]);
        s[64] = 1;
        assert_eq!(parse_status(&s), Some(Status::Disconnected));
    }

    #[test]
    fn retransmit_requests_both_shapes() {
        assert_eq!(retransmit_request(&build_retransmit(5, 5, IDS)), Some(vec![5]));
        assert_eq!(retransmit_request(&build_retransmit(0xfffe, 1, IDS)), Some(vec![0xfffe, 0xffff, 0, 1]));
        assert_eq!(retransmit_request(&control(kind::DATA, 5, IDS)), None);
    }

    #[test]
    fn civ_packets() {
        let frame = [0xfe, 0xfe, 0xa4, 0xe0, 0x03, 0xfd];
        let p = civ_data(IDS, 0x0102, &frame);
        assert_eq!(p.len(), 27);
        assert_eq!(&p[16..21], &[0xc1, 6, 0x00, 0x01, 0x02]);
        assert_eq!(parse_civ(&p), Some(&frame[..]));
        assert_eq!(&civ_open(IDS, 1, true)[16..22], &[0xc0, 0x01, 0x00, 0x00, 0x01, 0x05]);
        assert_eq!(parse_civ(&civ_open(IDS, 1, true)), None);
    }

    #[test]
    fn audio_packets() {
        let pcm = vec![7u8; AUDIO_PARTS[0]];
        let p = audio(IDS, 0, &pcm);
        assert_eq!(&p[..6], &[0x6c, 0x05, 0, 0, 0, 0]);
        assert_eq!(&p[16..24], &[0x80, 0x00, 0x00, 0x00, 0x00, 0x00, 0x05, 0x54]);
        assert_eq!(parse_audio(&p), Some(&pcm[..]));
        let p = audio(IDS, 1, &vec![0u8; AUDIO_PARTS[1]]);
        assert_eq!(&p[..2], &[0x44, 0x02]);
        assert_eq!(AUDIO_PARTS.iter().sum::<usize>(), AUDIO_FRAME);
        assert_eq!(parse_audio(&civ_data(IDS, 0, &[0xfe; 10])), None);
        assert_eq!(parse_audio(&control(kind::DATA, 0, IDS)), None);
    }
}
