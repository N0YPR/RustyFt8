// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! LDPC(174,91) encoder, belief-propagation decoder and ordered-statistics decoder.
//!
//! Ported from WSJT-X `encode_with_crc.f90`, `decode.f90` and `ordered_statistics.f90`.

use crate::fec::crc;
use crate::fec::tables::{GEN_HEX, MN, NM, NRW};
use std::sync::OnceLock;

pub const N: usize = 174;
pub const K: usize = 91;
pub const M: usize = N - K;

/// Generator matrix parity part: `gen()[i][j]` for check row i (0..83) and info bit j (0..91).
fn gen() -> &'static [[u8; K]; M] {
    static GEN: OnceLock<[[u8; K]; M]> = OnceLock::new();
    GEN.get_or_init(|| {
        let mut g = [[0u8; K]; M];
        for (i, row) in GEN_HEX.iter().enumerate() {
            for (j, ch) in row.chars().enumerate() {
                let v = ch.to_digit(16).unwrap();
                let nb = if j == 22 { 3 } else { 4 };
                for jj in 0..nb {
                    if (v >> (3 - jj)) & 1 == 1 {
                        g[i][j * 4 + jj] = 1;
                    }
                }
            }
        }
        g
    })
}

/// Encode 91 information bits (77 message + 14 CRC) into a 174-bit codeword.
/// WSJT-X: `encode174_91_nocrc`.
pub fn encode(message: &[u8; K]) -> [u8; N] {
    let g = gen();
    let mut cw = [0u8; N];
    cw[..K].copy_from_slice(message);
    for i in 0..M {
        let mut s = 0u8;
        for j in 0..K {
            s ^= message[j] & g[i][j];
        }
        cw[K + i] = s;
    }
    cw
}

/// Add the CRC-14 to a 77-bit message and LDPC-encode it.
/// WSJT-X: `encode174_91`.
pub fn encode_with_crc(msg77: &[u8; 77]) -> [u8; N] {
    let crc = crc::crc14_77(msg77);
    let mut m91 = [0u8; K];
    m91[..77].copy_from_slice(msg77);
    for i in 0..14 {
        m91[77 + i] = ((crc >> (13 - i)) & 1) as u8;
    }
    encode(&m91)
}

/// Piecewise-linear approximation of atanh used by the WSJT-X BP decoder.
#[inline]
fn atanh_approx(x: f32) -> f32 {
    let (sign, z) = if x < 0.0 { (-1.0f32, -x) } else { (1.0f32, x) };
    if z <= 0.664 {
        x / 0.83
    } else if z <= 0.9217 {
        sign * (z - 0.4064) / 0.322
    } else if z <= 0.9951 {
        sign * (z - 0.8378) / 0.0524
    } else if z <= 0.9998 {
        sign * (z - 0.9914) / 0.0012
    } else {
        sign * 7.0
    }
}

/// Outcome of a successful LDPC decode.
#[derive(Clone, Debug)]
pub struct LdpcResult {
    pub message91: [u8; K],
    pub codeword: [u8; N],
    pub nharderror: i32,
    pub dmin: f32,
    /// 1 = belief propagation, 2 = OSD
    pub ntype: u8,
}

/// Hybrid BP/OSD decoder (`decode`).
///
/// * `maxosd < 0`: BP only; `maxosd == 0`: BP then one OSD on the channel LLRs;
///   `maxosd > 0`: BP then OSD on the accumulated BP outputs (up to 3 times).
/// * `norder`: OSD depth.
/// * `apmask[i] == 1` marks a bit as a-priori known (its LLR is not updated by BP).
/// WSJT-X: `decode174_91`.
pub fn decode(
    llr: &[f32; N],
    maxosd: i32,
    norder: i32,
    apmask: &[u8; N],
) -> Option<LdpcResult> {
    let maxiterations = 30;
    let mut maxosd = maxosd;
    if maxosd > 3 {
        maxosd = 3;
    }
    let mut zsave = [[0f32; N]; 3];
    let nosd: usize;
    if maxosd == 0 {
        nosd = 1;
        zsave[0] = *llr;
    } else if maxosd > 0 {
        nosd = maxosd as usize;
    } else {
        nosd = 0;
    }

    // 0-based tables
    let mut tov = [[0f32; 3]; N];
    let mut toc = [[0f32; 7]; M];
    let mut tanhtoc = [[0f32; 7]; M];
    for j in 0..M {
        for i in 0..NRW[j] as usize {
            toc[j][i] = llr[NM[j * 7 + i] as usize - 1];
        }
    }

    let mut ncnt = 0;
    let mut nclast = 0i32;
    let mut zsum = [0f32; N];
    let mut zn = [0f32; N];
    let mut cw = [0u8; N];

    for iter in 0..=maxiterations {
        for i in 0..N {
            if apmask[i] != 1 {
                zn[i] = llr[i] + tov[i][0] + tov[i][1] + tov[i][2];
            } else {
                zn[i] = llr[i];
            }
        }
        for i in 0..N {
            zsum[i] += zn[i];
        }
        if iter > 0 && (iter as i32) <= maxosd {
            zsave[iter - 1] = zsum;
        }

        for i in 0..N {
            cw[i] = (zn[i] > 0.0) as u8;
        }
        let mut ncheck = 0i32;
        for i in 0..M {
            let mut s = 0u8;
            for k in 0..NRW[i] as usize {
                s ^= cw[NM[i * 7 + k] as usize - 1];
            }
            if s != 0 {
                ncheck += 1;
            }
        }
        if ncheck == 0 {
            let mut nh = 0;
            let mut dmin = 0f32;
            for i in 0..N {
                let hd = (llr[i] >= 0.0) as u8;
                if (2 * cw[i] as i32 - 1) as f32 * llr[i] < 0.0 {
                    nh += 1;
                }
                if hd != cw[i] {
                    dmin += llr[i].abs();
                }
            }
            if crc::check91(&cw) {
                let mut m91 = [0u8; K];
                m91.copy_from_slice(&cw[..K]);
                return Some(LdpcResult {
                    message91: m91,
                    codeword: cw,
                    nharderror: nh,
                    dmin,
                    ntype: 1,
                });
            }
        }

        if iter > 0 {
            let nd = ncheck - nclast;
            if nd < 0 {
                ncnt = 0;
            } else {
                ncnt += 1;
            }
            if ncnt >= 5 && iter >= 10 && ncheck > 15 {
                break;
            }
        }
        nclast = ncheck;

        // bits -> checks
        for j in 0..M {
            for i in 0..NRW[j] as usize {
                let ibj = NM[j * 7 + i] as usize - 1;
                toc[j][i] = zn[ibj];
                for kk in 0..3 {
                    if MN[ibj * 3 + kk] as usize - 1 == j {
                        toc[j][i] -= tov[ibj][kk];
                    }
                }
            }
        }
        // checks -> bits
        for i in 0..M {
            for k in 0..7 {
                tanhtoc[i][k] = (-toc[i][k] / 2.0).tanh();
            }
        }
        for j in 0..N {
            for i in 0..3 {
                let ichk = MN[j * 3 + i] as usize - 1;
                let mut tmn = 1f32;
                for k in 0..NRW[ichk] as usize {
                    if NM[ichk * 7 + k] as usize - 1 != j {
                        tmn *= tanhtoc[ichk][k];
                    }
                }
                let y = atanh_approx(-tmn);
                tov[j][i] = 2.0 * y;
            }
        }
    }

    for i in 0..nosd {
        let zn = zsave[i];
        if let Some((m91, cw, nh, _)) = ordered_statistics(&zn, apmask, norder) {
            if nh > 0 {
                let mut dmin = 0f32;
                for b in 0..N {
                    let hd = (llr[b] >= 0.0) as u8;
                    if hd != cw[b] {
                        dmin += llr[b].abs();
                    }
                }
                return Some(LdpcResult {
                    message91: m91,
                    codeword: cw,
                    nharderror: nh,
                    dmin,
                    ntype: 2,
                });
            }
        }
    }
    None
}

/// Systematic generator rows (one per information bit), `[e_i | parity_i]`.
/// WSJT-X: the gen matrix of osd174_91.
fn systematic_generator() -> &'static Vec<[u8; N]> {
    static G: OnceLock<Vec<[u8; N]>> = OnceLock::new();
    G.get_or_init(|| {
        (0..K)
            .map(|i| {
                let mut m = [0u8; K];
                m[i] = 1;
                encode(&m)
            })
            .collect()
    })
}

/// WSJT-X: `mrbencode91`.
fn encode_reordered(me: &[u8; K], g2: &[[u8; K]; N]) -> [u8; N] {
    // g2[col][row]: codeword = XOR over rows i where me[i]==1 of generator row i.
    let mut cw = [0u8; N];
    for c in 0..N {
        let mut s = 0u8;
        let col = &g2[c];
        for i in 0..K {
            s ^= me[i] & col[i];
        }
        cw[c] = s;
    }
    cw
}

/// Next test error pattern of weight `iorder` (1-based `iflag` semantics of the Fortran code
/// are converted: `mi` is 0-based, `iflag` is the 0-based index of the lowest-index 1, or -1).
/// WSJT-X: `nextpat91`.
fn next_error_pattern(mi: &mut [u8; K], iorder: usize) -> i32 {
    let k = K;
    let mut ind: i32 = -1;
    for i in 0..k - 1 {
        if mi[i] == 0 && mi[i + 1] == 1 {
            ind = i as i32;
        }
    }
    if ind < 0 {
        return -1;
    }
    let ind = ind as usize;
    let mut ms = [0u8; K];
    ms[..ind].copy_from_slice(&mi[..ind]);
    ms[ind] = 1;
    ms[ind + 1] = 0;
    if ind + 2 < k {
        let sum: usize = ms.iter().map(|&x| x as usize).sum();
        let nz = iorder - sum;
        for x in ms[k - nz..].iter_mut() {
            *x = 1;
        }
    }
    *mi = ms;
    for i in 0..k {
        if mi[i] == 1 {
            return i as i32;
        }
    }
    -1
}

/// Ordered-statistics decoder (`ordered_statistics`, k = 91). Returns
/// `(message91, codeword, nhardmin, dmin)`. `nhardmin` is negated if the CRC fails.
/// WSJT-X: `osd174_91`.
pub fn ordered_statistics(
    llr: &[f32; N],
    apmask: &[u8; N],
    ndeep: i32,
) -> Option<([u8; K], [u8; N], i32, f32)> {
    let k = K;
    let gen = systematic_generator();
    let mut ndeep = ndeep;

    let mut hdec = [0u8; N];
    let mut absrx = [0f32; N];
    for i in 0..N {
        hdec[i] = (llr[i] >= 0.0) as u8;
        absrx[i] = llr[i].abs();
    }
    // ascending sort of reliabilities
    let mut indx: Vec<usize> = (0..N).collect();
    indx.sort_by(|&a, &b| absrx[a].partial_cmp(&absrx[b]).unwrap().then(a.cmp(&b)));

    // genmrb[row][col], columns ordered by decreasing reliability
    let mut genmrb = vec![[0u8; N]; k];
    let mut indices = [0usize; N];
    for i in 0..N {
        let src = indx[N - 1 - i];
        indices[i] = src;
        for r in 0..k {
            genmrb[r][i] = gen[r][src];
        }
    }

    // Gaussian elimination
    for id in 0..k {
        for icol in id..(k + 20).min(N) {
            if genmrb[id][icol] == 1 {
                if icol != id {
                    for r in 0..k {
                        let t = genmrb[r][id];
                        genmrb[r][id] = genmrb[r][icol];
                        genmrb[r][icol] = t;
                    }
                    indices.swap(id, icol);
                }
                for ii in 0..k {
                    if ii != id && genmrb[ii][id] == 1 {
                        let row_id = genmrb[id];
                        for c in 0..N {
                            genmrb[ii][c] ^= row_id[c];
                        }
                    }
                }
                break;
            }
        }
    }

    // g2[col][row]
    let mut g2 = vec![[0u8; K]; N];
    for r in 0..k {
        for c in 0..N {
            g2[c][r] = genmrb[r][c];
        }
    }
    let g2: &[[u8; K]; N] = g2.as_slice().try_into().unwrap();

    let hdec_o = hdec;
    let mut hdec_p = [0u8; N];
    let mut absrx_p = [0f32; N];
    let mut apmaskr = [0u8; N];
    for i in 0..N {
        hdec_p[i] = hdec_o[indices[i]];
        absrx_p[i] = absrx[indices[i]];
        apmaskr[i] = apmask[indices[i]];
    }
    let hdec = hdec_p;
    let absrx = absrx_p;

    let mut m0 = [0u8; K];
    m0.copy_from_slice(&hdec[..k]);
    let c0 = encode_reordered(&m0, g2);
    let mut nhardmin: i32 = 0;
    let mut dmin = 0f32;
    for i in 0..N {
        if c0[i] != hdec[i] {
            nhardmin += 1;
            dmin += absrx[i];
        }
    }
    let mut cw = c0;

    if ndeep != 0 {
        if ndeep > 6 {
            ndeep = 6;
        }
        // (nord, npre1, npre2, nt, ntheta, ntau)
        let (nord, npre1, npre2, nt, ntheta, ntau): (usize, usize, usize, usize, usize, usize) =
            match ndeep {
                1 => (1, 0, 0, 40, 12, 0),
                2 => (1, 1, 0, 40, 10, 0),
                3 => (1, 1, 1, 40, 12, 14),
                4 => (2, 1, 1, 40, 12, 17),
                5 => (3, 1, 1, 40, 12, 15),
                _ => (4, 1, 1, 95, 12, 15),
            };

        for iorder in 1..=nord {
            let mut misub = [0u8; K];
            for x in misub[k - iorder..].iter_mut() {
                *x = 1;
            }
            let mut iflag: i32 = (k - iorder) as i32; // 0-based index of lowest-index 1
            while iflag >= 0 {
                let iend: i32 = if iorder == nord && npre1 == 0 { iflag } else { 0 };
                let mut d1 = 0f32;
                let mut e2sub = [0u8; N - K];
                let mut n1 = iflag;
                while n1 >= iend {
                    let mut mi = misub;
                    mi[n1 as usize] = 1;
                    let mut skip = false;
                    for i in 0..k {
                        if apmaskr[i] & mi[i] == 1 {
                            skip = true;
                            break;
                        }
                    }
                    if skip {
                        n1 -= 1;
                        continue;
                    }
                    let mut me = [0u8; K];
                    for i in 0..k {
                        me[i] = m0[i] ^ mi[i];
                    }
                    let mut e2 = [0u8; N - K];
                    let nd1kpt: usize;
                    let mut ce = [0u8; N];
                    let mut have_ce = false;
                    if n1 == iflag {
                        ce = encode_reordered(&me, g2);
                        have_ce = true;
                        for i in 0..N - K {
                            e2sub[i] = ce[k + i] ^ hdec[k + i];
                        }
                        e2 = e2sub;
                        nd1kpt = e2sub[..nt].iter().map(|&x| x as usize).sum::<usize>() + 1;
                        d1 = 0.0;
                        for i in 0..k {
                            if me[i] != hdec[i] {
                                d1 += absrx[i];
                            }
                        }
                    } else {
                        for i in 0..N - K {
                            e2[i] = e2sub[i] ^ g2[k + i][n1 as usize];
                        }
                        nd1kpt = e2[..nt].iter().map(|&x| x as usize).sum::<usize>() + 2;
                    }
                    if nd1kpt <= ntheta {
                        if !have_ce {
                            ce = encode_reordered(&me, g2);
                        }
                        let dd: f32;
                        if n1 == iflag {
                            let mut s = 0f32;
                            for i in 0..N - K {
                                if e2sub[i] == 1 {
                                    s += absrx[k + i];
                                }
                            }
                            dd = d1 + s;
                        } else {
                            let mut s = 0f32;
                            for i in 0..N - K {
                                if e2[i] == 1 {
                                    s += absrx[k + i];
                                }
                            }
                            let nb = n1 as usize;
                            let t = if ce[nb] != hdec[nb] { absrx[nb] } else { 0.0 };
                            dd = d1 + t + s;
                        }
                        if dd < dmin {
                            dmin = dd;
                            cw = ce;
                            nhardmin = (0..N).filter(|&i| ce[i] != hdec[i]).count() as i32;
                        }
                    }
                    n1 -= 1;
                }
                iflag = next_error_pattern(&mut misub, iorder);
            }
        }

        if npre2 == 1 {
            // Second pre-processing rule (only used for ndeep >= 3).
            osd_preprocess_pairs(
                &mut cw,
                &mut dmin,
                &mut nhardmin,
                g2,
                &m0,
                &hdec,
                &absrx,
                &apmaskr,
                nord,
                npre1,
                npre2,
                ntau,
            );
        }
    }

    // Re-order codeword to [message][parity].
    let mut cw_out = [0u8; N];
    for i in 0..N {
        cw_out[indices[i]] = cw[i];
    }
    let mut m91 = [0u8; K];
    m91.copy_from_slice(&cw_out[..K]);
    if !crc::check91(&cw_out) {
        nhardmin = -nhardmin;
    }
    Some((m91, cw_out, nhardmin, dmin))
}

#[allow(clippy::too_many_arguments)]
/// WSJT-X: the npre2 block of osd174_91.
fn osd_preprocess_pairs(
    cw: &mut [u8; N],
    dmin: &mut f32,
    nhardmin: &mut i32,
    g2: &[[u8; K]; N],
    m0: &[u8; K],
    hdec: &[u8; N],
    absrx: &[f32; N],
    apmaskr: &[u8; N],
    nord: usize,
    npre1: usize,
    npre2: usize,
    ntau: usize,
) {
    use std::collections::HashMap;
    let k = K;
    // boxit: map from pattern of first ntau parity bits of g2[i1]^g2[i2] to list of (i1,i2),
    // preserving insertion order (i1 descending, i2 descending), 1-based indices in Fortran.
    let mut boxes: HashMap<u32, Vec<(usize, usize)>> = HashMap::new();
    for i1 in (1..=k).rev() {
        for i2 in (1..i1).rev() {
            let mut ipat = 0u32;
            for i in 0..ntau {
                let b = g2[k + i][i1 - 1] ^ g2[k + i][i2 - 1];
                if b == 1 {
                    ipat |= 1 << (ntau - 1 - i);
                }
            }
            boxes.entry(ipat).or_default().push((i1, i2));
        }
    }
    let mut misub = [0u8; K];
    for x in misub[k - nord..].iter_mut() {
        *x = 1;
    }
    let mut iflag: i32 = (k - nord) as i32;
    while iflag >= 0 {
        let mut me = [0u8; K];
        for i in 0..k {
            me[i] = m0[i] ^ misub[i];
        }
        let ce = encode_reordered(&me, g2);
        let mut e2sub = [0u8; N - K];
        for i in 0..N - K {
            e2sub[i] = ce[k + i] ^ hdec[k + i];
        }
        for i2 in 0..=ntau {
            let mut r2pat = e2sub;
            if i2 > 0 {
                r2pat[i2 - 1] ^= 1;
            }
            let mut ipat = 0u32;
            for i in 0..ntau {
                if r2pat[i] == 1 {
                    ipat |= 1 << (ntau - 1 - i);
                }
            }
            if let Some(list) = boxes.get(&ipat) {
                for &(in1, in2) in list {
                    let mut mi = misub;
                    mi[in1 - 1] = 1;
                    mi[in2 - 1] = 1;
                    let w: usize = mi.iter().map(|&x| x as usize).sum();
                    if w < nord + npre1 + npre2 {
                        continue;
                    }
                    if (0..k).any(|i| apmaskr[i] & mi[i] == 1) {
                        continue;
                    }
                    let mut me2 = [0u8; K];
                    for i in 0..k {
                        me2[i] = m0[i] ^ mi[i];
                    }
                    let ce2 = encode_reordered(&me2, g2);
                    let mut dd = 0f32;
                    let mut nh = 0;
                    for i in 0..N {
                        if ce2[i] != hdec[i] {
                            dd += absrx[i];
                            nh += 1;
                        }
                    }
                    if dd < *dmin {
                        *dmin = dd;
                        *cw = ce2;
                        *nhardmin = nh;
                    }
                }
            }
        }
        iflag = next_error_pattern(&mut misub, nord);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parity_checks_satisfied() {
        let mut m = [0u8; 77];
        for (i, b) in m.iter_mut().enumerate() {
            *b = ((i * 13 + 5) % 7 < 3) as u8;
        }
        let cw = encode_with_crc(&m);
        assert!(crc::check91(&cw));
        for i in 0..M {
            let mut s = 0;
            for k in 0..NRW[i] as usize {
                s ^= cw[NM[i * 7 + k] as usize - 1];
            }
            assert_eq!(s, 0, "check {i}");
        }
    }

    #[test]
    fn bp_decodes_clean_and_noisy() {
        let mut m = [0u8; 77];
        for (i, b) in m.iter_mut().enumerate() {
            *b = ((i * 5 + 1) % 3 == 0) as u8;
        }
        let cw = encode_with_crc(&m);
        let mut llr = [0f32; N];
        for i in 0..N {
            llr[i] = if cw[i] == 1 { 4.0 } else { -4.0 };
        }
        let r = decode(&llr, -1, 2, &[0; N]).unwrap();
        assert_eq!(&r.message91[..77], &m[..]);
        // flip 12 weak bits
        for i in (0..N).step_by(15) {
            llr[i] = -llr[i] * 0.3;
        }
        let r = decode(&llr, 2, 2, &[0; N]).unwrap();
        assert_eq!(&r.message91[..77], &m[..]);
    }
}
