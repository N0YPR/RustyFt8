// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Two stations work a complete QSO over a simulated noisy channel: each side's transmit plan
//! is encoded to audio, mixed with noise and unrelated signals, decoded by the other side's
//! decoder, and fed back into its QSO engine.

use rustyft8::{Decoder, Params};
use rustyft8_server::qso::{QsoConfig, QsoEngine, QsoEvent, QsoRecord, Rx, Select};
use rustyft8::audio::sim::{simulate, SimSignal};

const T0: f64 = 1_700_000_010.0 - (1_700_000_010.0 % 30.0); // an even (:00/:30) slot boundary

struct Station {
    engine: QsoEngine,
    decoder: Decoder,
    params: Params,
    logs: Vec<QsoRecord>,
}

fn station(call: &str, grid: &str, answer: bool) -> Station {
    Station {
        engine: QsoEngine::new(QsoConfig {
            my_call: call.into(),
            my_grid: grid.into(),
            answer_cqs: answer.then_some(Select::First),
            ..QsoConfig::default()
        }),
        decoder: Decoder::new(),
        params: Params::default(),
        logs: Vec::new(),
    }
}

fn background(n: usize) -> Vec<SimSignal> {
    // A few unrelated QSOs on other frequencies, different every slot.
    let msgs = ["CQ DL1AAA JO62", "DL1AAA JA1ZZZ -08", "JA1ZZZ DL1AAA R-12", "CQ TEST N0YPR DM42"];
    (0..3)
        .map(|k| SimSignal {
            message: msgs[(n + k) % msgs.len()].into(),
            freq: 500.0 + 700.0 * k as f64 + 37.0 * n as f64 % 200.0,
            dt: 0.1 * k as f64,
            snr_db: -14.0 + 2.0 * k as f64,
        })
        .collect()
}

#[test]
fn qso_over_simulated_audio() {
    let mut s = [station("K1ABC", "FN42", false), station("W9XYZ", "EN37", true)];
    s[0].engine.call_cq(0);
    let mut sent: Vec<String> = Vec::new();

    for n in 0..8i64 {
        let slot_start = T0 + 15.0 * n as f64;
        // Transmissions this slot.
        let mut sigs = background(n as usize);
        let mut tx_by: Option<usize> = None;
        for (who, st) in s.iter_mut().enumerate() {
            let (plan, ev) = st.engine.tx_for_slot(slot_start);
            for e in ev {
                if let QsoEvent::Logged(r) = e {
                    st.logs.push(r);
                }
            }
            if let Some(p) = plan {
                sent.push(p.message.clone());
                sigs.push(SimSignal { message: p.message, freq: p.freq as f64, dt: 0.1, snr_db: -11.0 });
                tx_by = Some(who);
            }
        }
        // The station that was not transmitting listens.
        let audio = simulate(&sigs, 100 + n as u64, 100.0);
        for (who, st) in s.iter_mut().enumerate() {
            if tx_by == Some(who) {
                continue;
            }
            st.params.sequence = (n & 1) as usize;
            st.engine.apply_to_decoder(&mut st.decoder, &mut st.params);
            let decodes = st.decoder.decode(&audio, &st.params);
            let rx: Vec<Rx> = decodes.iter().map(|d| Rx::from_decoded(d, slot_start)).collect();
            for e in st.engine.on_decodes(&rx) {
                if let QsoEvent::Logged(r) = e {
                    st.logs.push(r);
                }
            }
        }
    }

    // Report values depend on the measured SNR; check everything else exactly.
    let shape: Vec<String> = sent
        .iter()
        .map(|m| m.split_whitespace().enumerate().map(|(i, w)| if i == 2 && (w.starts_with('-') || w.starts_with("R-") || w.starts_with('+') || w.starts_with("R+")) { if w.starts_with('R') { "R<rpt>" } else { "<rpt>" } } else { w }.to_string()).collect::<Vec<_>>().join(" "))
        .collect();
    assert_eq!(
        shape[..6],
        ["CQ K1ABC FN42", "K1ABC W9XYZ EN37", "W9XYZ K1ABC <rpt>", "K1ABC W9XYZ R<rpt>", "W9XYZ K1ABC RR73", "K1ABC W9XYZ 73"],
        "full exchange: {sent:?}"
    );
    // With the QSO done the hunter is idle again, so it auto-answers a CQ from the background
    // traffic; the other station has stopped transmitting.
    assert_eq!(shape.len(), 7, "{sent:?}");
    assert!(
        shape[6] == "N0YPR W9XYZ EN37" || shape[6] == "DL1AAA W9XYZ EN37",
        "unexpected follow-up: {}",
        shape[6]
    );
    assert!(!s[0].engine.tx_enabled());
    assert_eq!(s[0].logs.len(), 1, "{:?}", s[0].logs);
    assert_eq!(s[1].logs.len(), 1, "{:?}", s[1].logs);
    assert_eq!(s[0].logs[0].call, "W9XYZ");
    assert_eq!(s[1].logs[0].call, "K1ABC");
    assert_eq!(s[0].logs[0].grid.as_deref(), Some("EN37"));
    assert_eq!(s[1].logs[0].grid.as_deref(), Some("FN42"));
    for st in &s {
        let r = &st.logs[0];
        let sent_rpt: i32 = r.rpt_sent.as_ref().unwrap().parse().unwrap();
        let rcvd_rpt: i32 = r.rpt_rcvd.as_ref().unwrap().parse().unwrap();
        assert!((-16..=-6).contains(&sent_rpt) && (-16..=-6).contains(&rcvd_rpt), "{r:?}");
    }
}
