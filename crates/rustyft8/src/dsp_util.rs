// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Small numerical helpers shared by the FT8 and FT4 front ends.

/// Unweighted least-squares polynomial fit via the normal equations.
pub fn polyfit(x: &[f64], y: &[f64], nterms: usize) -> Vec<f64> {
    let nmax = 2 * nterms - 1;
    let mut sumx = vec![0f64; nmax];
    let mut sumy = vec![0f64; nterms];
    for (&xi, &yi) in x.iter().zip(y.iter()) {
        let mut xt = 1.0;
        for n in 0..nmax {
            sumx[n] += xt;
            xt *= xi;
        }
        let mut yt = yi;
        for n in 0..nterms {
            sumy[n] += yt;
            yt *= xi;
        }
    }
    // Solve A a = b by Gaussian elimination with partial pivoting.
    let mut m = vec![vec![0f64; nterms + 1]; nterms];
    for j in 0..nterms {
        for k in 0..nterms {
            m[j][k] = sumx[j + k];
        }
        m[j][nterms] = sumy[j];
    }
    for c in 0..nterms {
        let mut piv = c;
        for r in c + 1..nterms {
            if m[r][c].abs() > m[piv][c].abs() {
                piv = r;
            }
        }
        if m[piv][c] == 0.0 {
            return vec![0.0; nterms];
        }
        m.swap(c, piv);
        for r in 0..nterms {
            if r != c {
                let f = m[r][c] / m[c][c];
                for k in c..=nterms {
                    let v = m[c][k];
                    m[r][k] -= f * v;
                }
            }
        }
    }
    (0..nterms).map(|i| m[i][nterms] / m[i][i]).collect()
}
